//! The review store's files on the I/O lanes ([`ReviewDisk`]): reads on the interactive lane,
//! writes and removals on the durability lane, as every other store of the core.

use std::io::Read;
use std::path::Path;
use std::path::PathBuf;

use async_trait::async_trait;
use easyhub_fsio::ReadProof;
use easyhub_rt::InLane;
use easyhub_rt::InteractiveIo;
use easyhub_rt::LaneToken;
use easyhub_rt::LaneTokens;
use easyhub_statefile::Opts;
use tokio_util::sync::CancellationToken;

use super::nodepath;
use super::patch::change_path_key;
use super::ports::Appended;
use super::ports::BlockingFs;
use super::ports::BlockingJob;
use super::ports::CurrentFile;
use super::ports::CurrentText;
use super::ports::FileStamp;
use super::ports::LinkStat;
use super::ports::ReadFs;
use super::ports::ReadJob;
use super::ports::ReviewDisk;

/// Largest recorded file the legacy measure reads (`NET_TEXT_MAX_BYTES`).
const NET_TEXT_MAX_BYTES: u64 = 1024 * 1024;

/// Faults and pauses a test puts in the disk's writes; compiled out of the product.
#[cfg(test)]
#[derive(Default)]
pub(crate) struct Faults {
    /// Runs before every write of a change-record file (`changeWriteHookForTest`), under the file lock.
    pub before_write: std::sync::Mutex<Option<std::sync::Arc<dyn Fn() + Send + Sync>>>,
    /// Appends write one byte less than they are given and report success, as a full disk or a crash does.
    pub short_append: std::sync::atomic::AtomicBool,
    /// The longest a file lock is waited for, whatever the caller asks.
    pub lock_wait_cap: std::sync::Mutex<Option<std::time::Duration>>,
}

#[cfg(test)]
impl Faults {
    fn before_write(&self) {
        let hook = self.before_write.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(hook) = hook {
            hook();
        }
    }
}

pub struct LaneDisk {
    tokens: LaneTokens,
    #[cfg(test)]
    pub(crate) faults: std::sync::Arc<Faults>,
}

impl LaneDisk {
    pub fn new(tokens: LaneTokens) -> Self {
        Self {
            tokens,
            #[cfg(test)]
            faults: Default::default(),
        }
    }

    async fn interactive<R: Send + 'static>(&self, job: impl FnOnce(&InLane<InteractiveIo>) -> R + Send + 'static) -> std::io::Result<R> {
        let cancel = CancellationToken::new();
        let handle = self.tokens.interactive_io.submit_wait(&cancel, job).await.map_err(std::io::Error::other)?;
        handle.await.map_err(std::io::Error::other)
    }

    async fn durable<R: Send + 'static>(&self, job: impl FnOnce(&InLane<easyhub_rt::DurabilityIo>) -> R + Send + 'static) -> std::io::Result<R> {
        let cancel = CancellationToken::new();
        let handle = self.tokens.durability_io.submit_wait(&cancel, job).await.map_err(std::io::Error::other)?;
        handle.await.map_err(std::io::Error::other)
    }
}

fn mtime_ms(meta: &std::fs::Metadata) -> f64 {
    meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

/// ctimeMs: the inode change time where the platform has one, else the last write.
fn change_ms(meta: &std::fs::Metadata) -> f64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        meta.ctime() as f64 * 1000.0 + meta.ctime_nsec() as f64 / 1e6
    }
    #[cfg(not(unix))]
    {
        mtime_ms(meta)
    }
}

fn stamp(meta: &std::fs::Metadata) -> FileStamp {
    FileStamp { mtime_ms: mtime_ms(meta), size: meta.len() }
}

fn missing(error: &std::io::Error) -> bool {
    matches!(error.kind(), std::io::ErrorKind::NotFound) || error.raw_os_error().is_some_and(|c| c == 20 || c == 267)
}

/// `realpath` without the `\\?\` prefix Windows' canonicalize adds.
fn real_path(proof: &impl ReadProof, path: &Path) -> std::io::Result<PathBuf> {
    let real = easyhub_fsio::canonicalize(proof, path)?;
    let text = real.display().to_string();
    Ok(match text.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC\\") => PathBuf::from(rest),
        _ => real,
    })
}

fn inside_directory(parent: &str, child: &str) -> bool {
    let rel = nodepath::relative_host(parent, child);
    rel.is_empty() || (!nodepath::is_absolute_host(&rel) && nodepath::split_segments(&rel)[0] != "..")
}

pub(super) fn is_outside_path(path: &str) -> bool {
    let mut chars = path.chars();
    nodepath::is_absolute_host(path) || matches!((chars.next(), chars.next(), chars.next()), (Some(d), Some(':'), Some('\\' | '/')) if d.is_ascii_alphabetic())
}

/// `safeCurrentFile`: the recorded file's absolute path when it may be read; `Ok(None)` when
/// absent, `Err(())` when it is reached through a link or cannot be told.
fn safe_current_file(proof: &impl ReadProof, root: &str, path: &str) -> Result<Option<PathBuf>, ()> {
    let outside = is_outside_path(path);
    let file = if outside { nodepath::resolve_host(&[path]) } else { nodepath::resolve_host(&[root, path]) };
    let meta = match easyhub_fsio::symlink_metadata(proof, &file) {
        Ok(meta) => meta,
        Err(e) if missing(&e) => return Ok(None),
        Err(_) => return Err(()),
    };
    if outside {
        // An outside file is read only at its exact recorded path, never through a link.
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(());
        }
        let real = real_path(proof, Path::new(&file)).map_err(|_| ())?;
        if change_path_key(&real.display().to_string()) != change_path_key(&file) {
            return Err(());
        }
    } else {
        // An in-root file is followed only while it stays inside the recorded root.
        let real_root = real_path(proof, Path::new(root)).map_err(|_| ())?;
        let real_file = match real_path(proof, Path::new(&file)) {
            Ok(f) => f,
            Err(e) if missing(&e) => return Ok(None),
            Err(_) => return Err(()),
        };
        if !inside_directory(&real_root.display().to_string(), &real_file.display().to_string()) {
            return Err(());
        }
    }
    Ok(Some(PathBuf::from(file)))
}

/// `readBounded`: at most `max_bytes` of a regular file, sized by the file plus one byte so a
/// file that grew since its stat is not read part-way; `None` when it is larger.
fn bounded_read(proof: &impl ReadProof, file: &Path, max_bytes: u64) -> std::io::Result<Option<Vec<u8>>> {
    let mut handle = easyhub_fsio::File::open(proof, file)?;
    let meta = handle.metadata(proof)?;
    if !meta.is_file() || meta.len() > max_bytes {
        return Ok(None);
    }
    let mut buffer = Vec::with_capacity(meta.len() as usize + 1);
    (&mut handle).take(meta.len() + 1).read_to_end(&mut buffer)?;
    Ok(if buffer.len() as u64 > meta.len() { None } else { Some(buffer) })
}

struct LaneFs<'a> {
    lane: &'a InLane<easyhub_rt::DurabilityIo>,
    #[cfg(test)]
    faults: std::sync::Arc<Faults>,
}

/// `rm(path, { recursive: true, force: true })`: a folder goes with what it holds, a file or
/// symlink goes as itself without following links (the baselines' blobs are files), and a path
/// that is not there is not an error.
fn rm_recursive(lane: &InLane<easyhub_rt::DurabilityIo>, path: &Path) -> std::io::Result<()> {
    let removed = match easyhub_statefile::symlink_metadata(lane, path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            #[cfg(windows)]
            if meta.is_dir() {
                easyhub_statefile::remove_dir(lane, path)
            } else {
                easyhub_statefile::remove_file(lane, path)
            }
            #[cfg(not(windows))]
            {
                easyhub_statefile::remove_file(lane, path)
            }
        }
        Ok(meta) if meta.is_dir() => easyhub_statefile::remove_dir_all(lane, path),
        Ok(_) => easyhub_statefile::remove_file(lane, path),
        Err(e) => Err(e),
    };
    match removed {
        Err(e) if missing(&e) => Ok(()),
        other => other,
    }
}

struct ReadOnlyFs<'a>(&'a InLane<InteractiveIo>);

fn fs_read(proof: &impl ReadProof, path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    match easyhub_fsio::read(proof, path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if missing(&e) => Ok(None),
        Err(e) => Err(e),
    }
}

fn fs_stat(proof: &impl ReadProof, path: &Path) -> std::io::Result<Option<FileStamp>> {
    match easyhub_fsio::metadata(proof, path) {
        Ok(meta) => Ok(Some(stamp(&meta))),
        Err(e) if missing(&e) => Ok(None),
        Err(e) => Err(e),
    }
}

fn fs_list(proof: &impl ReadProof, path: &Path) -> std::io::Result<Vec<(String, bool, bool)>> {
    let entries = match easyhub_fsio::read_dir(proof, path) {
        Ok(entries) => entries,
        Err(e) if missing(&e) => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut out = Vec::new();
    for entry in entries {
        let entry = entry?;
        let kind = entry.file_type(proof)?;
        out.push((entry.file_name().to_string_lossy().into_owned(), kind.is_file(), kind.is_dir()));
    }
    Ok(out)
}

impl ReadFs for ReadOnlyFs<'_> {
    fn read(&self, path: &Path) -> std::io::Result<Option<Vec<u8>>> {
        fs_read(self.0, path)
    }
    fn stat(&self, path: &Path) -> std::io::Result<Option<FileStamp>> {
        fs_stat(self.0, path)
    }
    fn list(&self, path: &Path) -> std::io::Result<Vec<(String, bool, bool)>> {
        fs_list(self.0, path)
    }
}

impl ReadFs for LaneFs<'_> {
    fn read(&self, path: &Path) -> std::io::Result<Option<Vec<u8>>> {
        fs_read(self.lane, path)
    }
    fn stat(&self, path: &Path) -> std::io::Result<Option<FileStamp>> {
        fs_stat(self.lane, path)
    }
    fn list(&self, path: &Path) -> std::io::Result<Vec<(String, bool, bool)>> {
        fs_list(self.lane, path)
    }
}

impl BlockingFs for LaneFs<'_> {
    fn write_atomic(&self, path: &Path, bytes: &[u8], create_only: bool, fsync: bool) -> std::io::Result<()> {
        #[cfg(test)]
        self.faults.before_write();
        let opts = Opts { create_only, fsync, ..Opts::default() };
        easyhub_statefile::write_file(self.lane, path, bytes, &opts).map(|_| ()).map_err(|e| std::io::Error::other(e.to_string()))
    }

    fn remove(&self, path: &Path) -> std::io::Result<()> {
        match easyhub_fsio::remove_file(self.lane, path) {
            Ok(()) => Ok(()),
            Err(e) if missing(&e) => Ok(()),
            Err(e) => Err(e),
        }
    }

    fn remove_tree(&self, path: &Path) -> std::io::Result<()> {
        rm_recursive(self.lane, path)
    }

    fn create_private_dir_all(&self, path: &Path) -> std::io::Result<()> {
        easyhub_statefile::create_private_dir_all(self.lane, path)
    }

    fn append_verified(&self, path: &Path, bytes: &[u8]) -> std::io::Result<Appended> {
        use std::io::Seek;
        use std::io::Write;
        #[cfg(test)]
        self.faults.before_write();
        let mut handle = easyhub_fsio::OpenOptions::new().append(true).create(true).open(self.lane, path)?;
        let prior = handle.metadata(self.lane)?.len();
        let landed = (|| -> std::io::Result<()> {
            #[cfg(test)]
            let bytes_written = if self.faults.short_append.load(std::sync::atomic::Ordering::SeqCst) { &bytes[..bytes.len() - 1] } else { bytes };
            #[cfg(not(test))]
            let bytes_written = bytes;
            handle.write_all(bytes_written)?;
            let mut held = vec![0u8; bytes.len()];
            let mut reader = easyhub_fsio::File::open(self.lane, path)?;
            reader.seek(std::io::SeekFrom::Start(prior))?;
            // A read-back that ends early is the line not whole, as Node's `bytesRead !== held.length`.
            if let Err(e) = reader.read_exact(&mut held) {
                return Err(if e.kind() == std::io::ErrorKind::UnexpectedEof { std::io::Error::other("turn change record was not written whole") } else { e });
            }
            if held != bytes {
                return Err(std::io::Error::other("turn change record was not written whole"));
            }
            Ok(())
        })();
        drop(handle);
        if let Err(error) = landed {
            // By the path: Windows refuses to truncate through a handle opened to append.
            let cut = easyhub_fsio::OpenOptions::new().write(true).open(self.lane, path).and_then(|file| file.set_len(self.lane, prior));
            return Err(match cut {
                Ok(()) => error,
                Err(cut) => std::io::Error::new(error.kind(), format!("{error} (the file was not cut back: {cut})")),
            });
        }
        Ok(Appended { prior_size: prior, stamp: stamp(&easyhub_fsio::metadata(self.lane, path)?) })
    }
}

fn fs_current_text(proof: &impl ReadProof, root: &str, path: &str) -> CurrentText {
    let file = match safe_current_file(proof, root, path) {
        Ok(Some(file)) => file,
        Ok(None) => return CurrentText::Absent,
        Err(()) => return CurrentText::Unreadable,
    };
    let read = || -> std::io::Result<Option<Vec<u8>>> {
        let mut handle = easyhub_fsio::File::open(proof, &file)?;
        let meta = handle.metadata(proof)?;
        if !meta.is_file() || meta.len() > NET_TEXT_MAX_BYTES {
            return Ok(None);
        }
        // Sized by the file, one byte over: a file that grew since its stat is not read part-way.
        let mut buffer = Vec::with_capacity(meta.len() as usize + 1);
        (&mut handle).take(meta.len() + 1).read_to_end(&mut buffer)?;
        Ok(if buffer.len() as u64 > meta.len() { None } else { Some(buffer) })
    };
    match read() {
        Ok(Some(bytes)) => match std::str::from_utf8(&bytes) {
            Ok(text) if !text.contains('\0') => CurrentText::Text(text.to_owned()),
            _ => CurrentText::Unreadable,
        },
        Ok(None) => CurrentText::Unreadable,
        Err(e) if missing(&e) => CurrentText::Absent,
        Err(_) => CurrentText::Unreadable,
    }
}

#[async_trait]
impl ReviewDisk for LaneDisk {
    async fn read(&self, path: &Path) -> std::io::Result<Option<Vec<u8>>> {
        let path = path.to_owned();
        self.interactive(move |lane| match easyhub_fsio::read(lane, &path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if missing(&e) => Ok(None),
            Err(e) => Err(e),
        })
        .await?
    }

    async fn stat(&self, path: &Path) -> std::io::Result<Option<FileStamp>> {
        let path = path.to_owned();
        self.interactive(move |lane| match easyhub_fsio::metadata(lane, &path) {
            Ok(meta) => Ok(Some(stamp(&meta))),
            Err(e) if missing(&e) => Ok(None),
            Err(e) => Err(e),
        })
        .await?
    }

    async fn write_atomic(&self, path: &Path, bytes: Vec<u8>) -> std::io::Result<()> {
        let path = path.to_owned();
        self.durable(move |lane| {
            if let Some(dir) = path.parent() {
                easyhub_fsio::create_dir_all(lane, dir)?;
            }
            easyhub_statefile::write_file(lane, &path, &bytes, &Opts::default()).map(|_| ()).map_err(|e| std::io::Error::other(e.to_string()))
        })
        .await?
    }

    async fn remove(&self, path: &Path) -> std::io::Result<()> {
        let path = path.to_owned();
        self.durable(move |lane| match easyhub_fsio::remove_file(lane, &path) {
            Ok(()) => Ok(()),
            Err(e) if missing(&e) => Ok(()),
            Err(e) => Err(e),
        })
        .await?
    }

    async fn list(&self, dir: &Path) -> std::io::Result<Vec<(String, FileStamp)>> {
        let dir = dir.to_owned();
        self.interactive(move |lane| {
            let mut out = Vec::new();
            for entry in easyhub_fsio::read_dir(lane, &dir)? {
                let entry = entry?;
                let name = entry.file_name().to_string_lossy().into_owned();
                // Inspect the entry itself without following symlinks so broken symlinks are
                // still reported and never make a non-empty directory appear empty.
                let entry_stamp = match easyhub_fsio::symlink_metadata(lane, entry.path()) {
                    Ok(meta) => stamp(&meta),
                    Err(e) if missing(&e) => continue,
                    Err(_) if entry.file_type(lane).is_ok() => FileStamp { mtime_ms: 0.0, size: 0 },
                    Err(e) => return Err(e),
                };
                out.push((name, entry_stamp));
            }
            Ok(out)
        })
        .await?
    }

    async fn create_dir_all(&self, dir: &Path) -> std::io::Result<()> {
        let dir = dir.to_owned();
        self.durable(move |lane| easyhub_fsio::create_dir_all(lane, &dir)).await?
    }

    async fn lstat(&self, path: &Path) -> std::io::Result<Option<LinkStat>> {
        let path = path.to_owned();
        self.interactive(move |lane| match easyhub_fsio::symlink_metadata(lane, &path) {
            Ok(meta) => {
                #[cfg(unix)]
                let inode = {
                    use std::os::unix::fs::MetadataExt;
                    Some((meta.dev(), meta.ino()))
                };
                #[cfg(not(unix))]
                let inode = None;
                Ok(Some(LinkStat {
                    is_file: meta.is_file(),
                    is_dir: meta.is_dir(),
                    is_symlink: meta.file_type().is_symlink(),
                    size: meta.len(),
                    mtime_ms: mtime_ms(&meta),
                    change_ms: change_ms(&meta),
                    inode,
                }))
            }
            Err(e) if missing(&e) => Ok(None),
            Err(e) => Err(e),
        })
        .await?
    }

    async fn blocking_read(&self, job: ReadJob) -> std::io::Result<()> {
        self.interactive(move |lane| job(&ReadOnlyFs(lane))).await
    }

    async fn blocking(&self, lock: Option<(&Path, std::time::Duration)>, job: BlockingJob) -> std::io::Result<()> {
        let lock = lock.map(|(path, wait)| (path.to_owned(), wait));
        #[cfg(test)]
        let faults = self.faults.clone();
        self.durable(move |lane| {
            #[cfg(test)]
            let lock = lock.map(|(path, wait)| (path, faults.lock_wait_cap.lock().unwrap_or_else(|e| e.into_inner()).map_or(wait, |cap| cap.min(wait))));
            let fs = LaneFs {
                lane,
                #[cfg(test)]
                faults,
            };
            match lock {
                None => {
                    job(&fs);
                    Ok(())
                }
                Some((path, wait)) => {
                    let opts = easyhub_statefile::LockOpts { timeout: Some(wait), ..Default::default() };
                    easyhub_statefile::with_lock(lane, &path, &opts, || job(&fs)).map_err(|e| std::io::Error::other(e.to_string()))
                }
            }
        })
        .await?
    }

    async fn current_file(&self, root: &str, path: &str) -> CurrentFile {
        let (root, path) = (root.to_owned(), path.to_owned());
        self.interactive(move |lane| {
            let file = match safe_current_file(lane, &root, &path) {
                Ok(Some(file)) => file,
                Ok(None) => return CurrentFile::Absent,
                Err(()) => return CurrentFile::Unsafe,
            };
            match easyhub_fsio::metadata(lane, &file) {
                Ok(meta) if meta.is_file() => {
                    let sig = format!("{}:{}:{}", meta.len(), mtime_ms(&meta), change_ms(&meta));
                    CurrentFile::Present { file, size: meta.len(), sig }
                }
                Ok(_) => CurrentFile::Unsafe,
                Err(e) if missing(&e) => CurrentFile::Absent,
                Err(_) => CurrentFile::Unsafe,
            }
        })
        .await
        .unwrap_or(CurrentFile::Unsafe)
    }

    async fn read_bounded(&self, file: &Path, max_bytes: u64) -> Option<Vec<u8>> {
        let file = file.to_owned();
        self.interactive(move |lane| bounded_read(lane, &file, max_bytes).ok().flatten()).await.ok().flatten()
    }

    async fn file_digest(&self, file: &Path, max_bytes: u64) -> Option<String> {
        use sha2::Digest;
        let file = file.to_owned();
        self.interactive(move |lane| {
            let mut handle = easyhub_fsio::File::open(lane, &file).ok()?;
            let meta = handle.metadata(lane).ok()?;
            if !meta.is_file() || meta.len() > max_bytes {
                return None;
            }
            let mut hash = sha2::Sha256::new();
            let mut buffer = vec![0u8; 1024 * 1024];
            loop {
                let read = handle.read(&mut buffer).ok()?;
                if read == 0 {
                    break;
                }
                hash.update(&buffer[..read]);
            }
            Some(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
        })
        .await
        .ok()
        .flatten()
    }

    async fn rename(&self, from: &Path, to: &Path) -> std::io::Result<()> {
        let (from, to) = (from.to_owned(), to.to_owned());
        self.durable(move |lane| easyhub_fsio::rename(lane, &from, &to)).await?
    }

    async fn copy_file(&self, from: &Path, to: &Path) -> std::io::Result<()> {
        let (from, to) = (from.to_owned(), to.to_owned());
        self.durable(move |lane| easyhub_fsio::copy(lane, &from, &to).map(|_| ())).await?
    }

    async fn remove_tree(&self, dir: &Path) -> std::io::Result<()> {
        let dir = dir.to_owned();
        // maxRetries: 5, retryDelay: 100.
        self.durable(move |lane| {
            for attempt in 0..6 {
                easyhub_rt::job_progress();
                match rm_recursive(lane, &dir) {
                    Ok(()) => return Ok(()),
                    Err(e) if missing(&e) => return Ok(()),
                    Err(e) if attempt == 5 => return Err(e),
                    Err(_) => easyhub_fsio::sleep(lane, std::time::Duration::from_millis(100)),
                }
            }
            Ok(())
        })
        .await?
    }

    async fn remove_empty_dir(&self, dir: &Path) -> std::io::Result<()> {
        let dir = dir.to_owned();
        self.durable(move |lane| match easyhub_statefile::remove_dir(lane, &dir) {
            Ok(()) => Ok(()),
            // Only ignore NotFound: ENOTDIR / DirectoryNotEmpty must fail closed.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        })
        .await?
    }

    async fn is_dir(&self, path: &Path) -> bool {
        let path = path.to_owned();
        self.interactive(move |lane| easyhub_fsio::metadata(lane, &path).is_ok_and(|m| m.is_dir())).await.unwrap_or(false)
    }

    async fn current_text(&self, root: &str, path: &str) -> CurrentText {
        let (root, path) = (root.to_owned(), path.to_owned());
        self.interactive(move |lane| fs_current_text(lane, &root, &path)).await.unwrap_or(CurrentText::Unreadable)
    }

    fn now_ms(&self) -> f64 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_millis() as f64)
    }
}
