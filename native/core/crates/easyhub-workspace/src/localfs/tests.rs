use easyhub_core_api::domain::conformance::FsLanes;
use easyhub_core_api::domain::conformance::check_file_service;

use std::fs;

use super::*;

const LANE: &easyhub_fsio::Unlaned = &easyhub_fsio::Unlaned;

/// grep-printer 0.2.2's mark after a long line's preview when no match is coloured (standard.rs:1373-1374).
const LONG_LINE_MARK: &str = " [... omitted end of long line]";

fn root() -> (tempfile::TempDir, AbsPath) {
    let dir = tempfile::tempdir().unwrap();
    let root = AbsPath::new(crate::pathguard::canonical(LANE, dir.path()).unwrap()).unwrap();
    (dir, root)
}

fn put(path: &AbsPath, content: &[u8], precondition: WritePrecondition) -> WriteRequest {
    WriteRequest { path: path.clone(), content: content.to_vec(), precondition }
}

/// A batch rollback puts a read-only file back, with its mode, and leaves no staging file.
#[cfg(unix)]
#[test]
fn a_read_only_file_is_restored_by_a_batch_rollback() {
    use std::os::unix::fs::PermissionsExt;
    let (dir, root) = root();
    let target = root.as_path().join("ro.txt");
    fs::write(&target, b"replaced").unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o444)).unwrap();
    restore_in_place(LANE, &target, b"original", Some(0o100444)).unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"original");
    assert_eq!(fs::metadata(&target).unwrap().permissions().mode() & 0o7777, 0o444);
    // A private file is staged private: the staging file never has the default permissions.
    restore_in_place(LANE, &target, b"private", Some(0o100600)).unwrap();
    assert_eq!(fs::metadata(&target).unwrap().permissions().mode() & 0o7777, 0o600);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

fn tmp_suffix_is_eight_hex(tmp_name: &str, target_name: &str) -> bool {
    tmp_name
        .strip_prefix(target_name)
        .and_then(|rest| rest.strip_prefix(".easyhub-tmp-"))
        .is_some_and(|id| id.len() == 8 && id.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// A directory link (symlink on Unix, junction on Windows, which needs no privilege).
fn make_dir_link(link: &Path, target: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    {
        let status = std::process::Command::new("cmd").arg("/C").arg("mklink").arg("/J").arg(link).arg(target).output().unwrap();
        assert!(status.status.success(), "{}", String::from_utf8_lossy(&status.stdout));
    }
}

fn remove_dir_link(link: &Path) {
    #[cfg(unix)]
    fs::remove_file(link).unwrap();
    #[cfg(windows)]
    fs::remove_dir(link).unwrap();
}

#[test]
fn a_missing_intermediate_directory_under_an_alias_has_the_canonical_key() {
    let dir = tempfile::tempdir().unwrap();
    let root = canonical(LANE, dir.path()).unwrap();
    let real = root.join("Real");
    fs::create_dir(real.as_path()).unwrap();
    let link = root.join("link");
    make_dir_link(link.as_path(), real.as_path());
    let canonical_spelling = resolve_write(LANE, &real.join("new1").join("new2").join("f.txt")).unwrap();
    let aliased = resolve_write(LANE, &link.join("new1").join("new2").join("f.txt")).unwrap();
    assert!(aliased.key.same(&canonical_spelling.key));
    assert_eq!(aliased.path, canonical_spelling.path);
    if cfg!(windows) {
        // A case alias of the existing ancestor resolves to its stored case.
        let cased = resolve_write(LANE, &root.join("REAL").join("new1").join("new2").join("f.txt")).unwrap();
        assert_eq!(cased.path, canonical_spelling.path);
    }
}

#[test]
fn names_that_differ_only_in_case_are_one_key_when_the_directory_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let root = canonical(LANE, dir.path()).unwrap();
    let (lower, upper) = (resolve_write(LANE, &root.join("foo.txt")).unwrap(), resolve_write(LANE, &root.join("FOO.TXT")).unwrap());
    fs::write(root.join("probe.tmp"), b"").unwrap();
    let insensitive = root.join("PROBE.TMP").exists();
    fs::remove_file(root.join("probe.tmp")).unwrap();
    // A name not yet there keeps its spelling, and the lock key compares spellings (Node's rule: lowercased on win32 only).
    assert_eq!(lower.key.same(&upper.key), cfg!(windows));
    // The key does not change once the file exists (and is found under the other spelling).
    fs::write(root.join("foo.txt"), b"x").unwrap();
    let created = resolve_write(LANE, &root.join("FOO.TXT")).unwrap();
    // Windows lowercases both spellings in the lock key whatever the directory's own case rule; elsewhere the existing file is found
    // under the other spelling only where the directory is insensitive.
    assert_eq!(created.key.same(&lower.key), cfg!(windows) || insensitive);
    assert!(resolve_write(LANE, &root.join("foo.txt")).unwrap().key.same(&lower.key));
}

fn needle_request(root: &AbsPath, deadline: Option<Instant>) -> SearchRequest {
    SearchRequest {
        root: root.clone(),
        pattern: "needle".into(),
        regex: false,
        case_sensitive: true,
        include_globs: Vec::new(),
        exclude_globs: Vec::new(),
        include_hidden: true,
        respect_ignore: false,
        multiline: false,
        pcre2: false,
        binary_as_text: false,
        limit: None,
        first_per_file: false,
        deadline,
        class: SearchClass::Interactive,
    }
}

/// `lines` lines of `b'x'`, 1 KiB each, read through a counter: a file of any size with no match.
struct Generated {
    left: u64,
    at: u64,
    read: Arc<AtomicU64>,
}

impl Read for Generated {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = buf.len().min(usize::try_from(self.left).unwrap_or(usize::MAX));
        for (i, b) in buf[..n].iter_mut().enumerate() {
            *b = if (self.at + i as u64) % 1024 == 1023 { b'\n' } else { b'x' };
        }
        self.at += n as u64;
        self.left -= n as u64;
        self.read.fetch_add(n as u64, Ordering::SeqCst);
        Ok(n)
    }
}

const GIB: u64 = 1 << 30;

/// One file of 1 GiB with no match, through the search's file seam.
fn one_gib_file(root: &AbsPath) -> (Listing, Opener, Arc<AtomicU64>) {
    let read = Arc::new(AtomicU64::new(0));
    let listing: Listing = Box::new(std::iter::once(Ok(Some(root.join("big.txt").as_path().to_path_buf()))));
    let counter = read.clone();
    let open: Opener = Box::new(move |_| Ok(Box::new(Generated { left: GIB, at: 0, read: counter.clone() }) as Box<dyn Read + Send>));
    (listing, open, read)
}

/// A walk whose directory read never returns until the sender is dropped; the receiver ends once the producer is
/// in that read.
fn hung_listing() -> (Listing, std::sync::mpsc::Sender<()>, oneshot::Receiver<()>) {
    let (listing, release, in_read, _) = hung_listing_gone();
    (listing, release, in_read)
}

/// [`hung_listing`], and a receiver that ends once the listing is dropped: the thread that held it has ended (its
/// share of the slot, which it lets go of first, included).
fn hung_listing_gone() -> (Listing, std::sync::mpsc::Sender<()>, oneshot::Receiver<()>, oneshot::Receiver<()>) {
    let (release, hung) = std::sync::mpsc::channel::<()>();
    let (entered, in_read) = oneshot::channel::<()>();
    let (ended, gone) = oneshot::channel::<()>();
    let state = Mutex::new((hung, Some(entered), ended));
    let listing: Listing = Box::new(std::iter::from_fn(move || {
        let mut state = state.lock().unwrap();
        state.1.take();
        let _ = state.0.recv();
        None
    }));
    (listing, release, in_read, gone)
}

/// A root on another volume than the temp folder's: only its volume is read ([`volume_of`]); the listings given name
/// the files.
fn other_volume() -> AbsPath {
    #[cfg(windows)]
    return AbsPath::new(r"\\easyhub-other-volume\share\x").unwrap();
    #[cfg(target_os = "linux")]
    return AbsPath::new("/proc/self").unwrap();
    #[cfg(target_os = "macos")]
    return AbsPath::new("/dev").unwrap();
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    AbsPath::new("/").unwrap()
}

/// A listing of `file` alone, read with `File::open`.
fn one_file(file: &Path) -> (Listing, Opener) {
    let listing: Listing = Box::new(std::iter::once(Ok(Some(file.to_path_buf()))));
    let open: Opener = Box::new(|path| Ok(Box::new(File::open(LANE, path)?) as Box<dyn Read + Send>));
    (listing, open)
}

fn no_files() -> Opener {
    Box::new(|_| unreachable!("no file is listed"))
}

const NODE_QUEUE: usize = 2_048;

/// What the stuck listings of a test count: the reads entered and not returned, and the producers that started (a
/// listing dropped on a stream's thread: a search refused before it started drops its listing with its stream).
#[derive(Default)]
struct StuckReads {
    in_read: std::sync::atomic::AtomicUsize,
    started: std::sync::atomic::AtomicUsize,
}

/// A producer that reads on the volume keyed `volume` ([`Ticket::read_on`]): refused, it answers the refusal; else,
/// with `held`, it tells it entered its read and holds it until the sender is dropped, or it ends with no item.
struct OnVolume {
    volume: &'static str,
    held: Option<(std::sync::mpsc::Receiver<()>, oneshot::Sender<()>)>,
}

/// A second fixed volume besides the temp folder's, where a folder can be made: its new folder, removed when dropped.
#[cfg(windows)]
fn folder_on_another_volume(than: &Path) -> Option<tempfile::TempDir> {
    use std::os::windows::ffi::OsStrExt as _;
    const DRIVE_FIXED: u32 = 3;
    let (ours, _) = volume_id(than)?;
    (b'A'..=b'Z').map(|letter| PathBuf::from(format!("{}:\\", char::from(letter)))).find_map(|drive| {
        let wide: Vec<u16> = drive.as_os_str().encode_wide().chain(Some(0)).collect();
        // SAFETY: a NUL-terminated drive root.
        let fixed = unsafe { windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(wide.as_ptr()) } == DRIVE_FIXED;
        (fixed && volume_id(&drive).is_some_and(|(id, _)| id != ours)).then(|| tempfile::tempdir_in(&drive).ok()).flatten()
    })
}

/// A call is charged to the volume below the deepest mount point its path lies at or under, the root's under none
/// (by whole components: `/r/mm` is not under `/r/m`); with no mount table, to its path itself, so a stall there
/// refuses only calls on that same path, never the root's volume.
#[test]
fn a_call_is_charged_to_the_volume_of_the_path_it_reads() {
    let mounts = vec![(PathBuf::from("/r/m"), "m".to_owned()), (PathBuf::from("/r/m/n"), "n".to_owned())];
    let known = |path: &str| charged(Some(&mounts), "root", Path::new(path));
    assert_eq!([known("/r"), known("/r/a.txt"), known("/r/mm")], ["root", "root", "root"]);
    assert_eq!([known("/r/m"), known("/r/m/x"), known("/r/m/n"), known("/r/m/n/y")], ["m", "m", "n", "n"]);
    let unknown = |path: &str| charged(None, "root", Path::new(path));
    assert_eq!(unknown("/r/dead"), unknown("/r/dead"));
    assert!(unknown("/r/dead") != unknown("/r/a.txt") && unknown("/r/dead") != unknown("/r") && unknown("/r") != "root");
}

struct Gated {
    gated: Vec<PathBuf>,
    untyped: Vec<PathBuf>,
    calls: Arc<AtomicUsize>,
    release: Arc<(Mutex<bool>, std::sync::Condvar)>,
}

impl Gated {
    fn hold(&self, path: &Path) {
        if self.gated.iter().any(|gated| path.starts_with(gated)) {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let (released, changed) = &*self.release;
            let mut released = released.lock().unwrap();
            while !*released {
                released = changed.wait(released).unwrap();
            }
        }
    }
}

impl tree::Dirs for Gated {
    fn root(&self, root: &tree::Asked<'_>) -> io::Result<(EntryKind, bool)> {
        self.hold(root.path());
        tree::Dirs::root(&tree::RealDirs, root)
    }

    fn list(&self, dir: &tree::Asked<'_>) -> io::Result<Vec<io::Result<tree::Listed>>> {
        self.hold(dir.path());
        let listed = tree::Dirs::list(&tree::RealDirs, dir)?;
        let untyped = |listed: tree::Listed| if self.untyped.iter().any(|path| path == listed.path()) { listed.untyped() } else { listed };
        Ok(listed.into_iter().map(|entry| entry.map(untyped)).collect())
    }

    fn kind(&self, entry: &tree::Asked<'_>) -> io::Result<EntryKind> {
        self.hold(entry.path());
        tree::Dirs::kind(&tree::RealDirs, entry)
    }
}

fn listing_request(root: &AbsPath, prune: Vec<AbsPath>) -> WalkRequest {
    WalkRequest {
        root: root.clone(),
        recursive: true,
        include_hidden: false,
        respect_ignore: true,
        require_git: true,
        include_dirs: true,
        prune,
        descent: Default::default(),
        server: None,
    }
}

/// Counts the folders a walk reads.
struct Reads(Arc<AtomicUsize>);

impl tree::Dirs for Reads {
    fn root(&self, root: &tree::Asked<'_>) -> io::Result<(EntryKind, bool)> {
        tree::Dirs::root(&tree::RealDirs, root)
    }

    fn list(&self, dir: &tree::Asked<'_>) -> io::Result<Vec<io::Result<tree::Listed>>> {
        self.0.fetch_add(1, Ordering::SeqCst);
        tree::Dirs::list(&tree::RealDirs, dir)
    }

    fn kind(&self, entry: &tree::Asked<'_>) -> io::Result<EntryKind> {
        tree::Dirs::kind(&tree::RealDirs, entry)
    }
}

/// A mapped drive's device target names its share; a network mount point is keyed as `\\server\share\`.
#[test]
fn a_mapped_drive_is_keyed_by_the_share_it_maps() {
    assert_eq!(redirected_share(r"\Device\LanmanRedirector\;Z:0000000000012345\Srv\Share").as_deref(), Some(r"\\srv\share\"));
    assert_eq!(redirected_share(r"\Device\Mup\;LanmanRedirector\;Z:00000000000a1b2c\srv\share\sub").as_deref(), Some(r"\\srv\share\"));
    assert_eq!(redirected_share(r"\Device\HarddiskVolume3"), None);
    assert_eq!(share_key(r"\\?\UNC\Srv\Share\"), r"\\srv\share\");
    assert_eq!(share_key(r"\\srv\share"), r"\\srv\share\");
}

/// A stream that never polls next, for the burst below: whether it was refused (its one item, at once) or holds or
/// waits for a slot (nothing yet).
fn refused(stream: &mut Box<dyn EventSource<Result<SearchMatch, FsError>>>) -> bool {
    let next = stream.next();
    let mut next = std::pin::pin!(next);
    match next.as_mut().poll(&mut std::task::Context::from_waker(std::task::Waker::noop())) {
        std::task::Poll::Ready(Some(Err(FsError { kind: FsErrorKind::Saturated, .. }))) => true,
        std::task::Poll::Pending => false,
        other => panic!("unexpected {other:?}"),
    }
}

/// A pipe's reading end that reports its first read as it starts, past the search's last check of its stop.
#[cfg(windows)]
struct Reading {
    pipe: io::PipeReader,
    started: Option<oneshot::Sender<()>>,
}

#[cfg(windows)]
impl Read for Reading {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if let Some(started) = self.started.take() {
            let _ = started.send(());
        }
        self.pipe.read(buf)
    }
}

fn blocked_read(root: &AbsPath) -> (Listing, Opener, oneshot::Receiver<()>, Box<dyn Send>) {
    let (started, in_read) = oneshot::channel::<()>();
    #[cfg(windows)]
    {
        let (reader, writer) = io::pipe().unwrap();
        let pipe = Mutex::new(Some(Reading { pipe: reader, started: Some(started) }));
        let listing: Listing = Box::new(std::iter::once(Ok(Some(root.join("pipe").as_path().to_path_buf()))));
        let open: Opener = Box::new(move |_| Ok(Box::new(pipe.lock().unwrap().take().unwrap()) as Box<dyn Read + Send>));
        (listing, open, in_read, Box::new(writer))
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt as _;
        let fifo = root.join("fifo").as_path().to_path_buf();
        let name = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
        // SAFETY: a NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0, "{}", io::Error::last_os_error());
        let started = Mutex::new(Some(started));
        let listing: Listing = Box::new(std::iter::once(Ok(Some(fifo))));
        let open: Opener = Box::new(move |path| {
            let opened = open_to_search(path);
            if let Some(started) = started.lock().unwrap().take() {
                let _ = started.send(());
            }
            opened
        });
        (listing, open, in_read, Box::new(()))
    }
}

fn lanes() -> FsLanes {
    let tokens = easyhub_rt::testing::tokens();
    FsLanes { interactive: tokens.interactive_io, durability: tokens.durability_io, maintenance: tokens.maintenance_io }
}
#[tokio::test]
async fn passes_the_shared_file_service_conformance() {
    let (_dir, root) = root();
    check_file_service(&LocalFileService::new(), lanes(), root).await;
}
#[tokio::test]
async fn concurrent_compare_and_set_has_one_winner() {
    let (_dir, root) = root();
    let fs = std::sync::Arc::new(LocalFileService::new());
    let file = root.join("f.txt");
    let l = lanes();
    let seed = |content: &[u8], precondition| WriteRequest { path: file.clone(), content: content.to_vec(), precondition };
    fs.write(l.durability, seed(b"base", WritePrecondition::Absent)).await.unwrap();
    let mut tasks = Vec::new();
    for i in 0..8u8 {
        let (fs, file) = (fs.clone(), file.clone());
        tasks.push(tokio::spawn(async move {
            let request = WriteRequest { path: file, content: vec![b'a' + i], precondition: WritePrecondition::ContentEquals(b"base".to_vec()) };
            fs.write(l.durability, request).await
        }));
    }
    let mut winners = 0;
    for task in tasks {
        match task.await.unwrap() {
            Ok(_) => winners += 1,
            Err(e) => assert!(matches!(e.kind, FsErrorKind::PreconditionFailed { .. })),
        }
    }
    assert_eq!(winners, 1);
}
#[tokio::test]
async fn batch_rolls_back_and_leaves_no_temp_files() {
    let (_dir, root) = root();
    let fs = LocalFileService::new();
    let l = lanes();
    let (a, b) = (root.join("a.txt"), root.join("sub"));
    fs.write(l.durability, WriteRequest { path: a.clone(), content: b"old".to_vec(), precondition: WritePrecondition::Unconditional }).await.unwrap();
    // The second target is a directory: its write fails after the first file was replaced.
    std::fs::create_dir(b.as_path()).unwrap();
    let err = fs
        .write_batch(
            l.durability,
            vec![
                WriteRequest { path: a.clone(), content: b"new".to_vec(), precondition: WritePrecondition::Unconditional },
                WriteRequest { path: b.clone(), content: b"x".to_vec(), precondition: WritePrecondition::Unconditional },
            ],
        )
        .await
        .unwrap_err();
    assert_eq!(err.kind, FsErrorKind::IsADirectory);
    assert_eq!(std::fs::read(a.as_path()).unwrap(), b"old");
    let names: Vec<_> = std::fs::read_dir(root.as_path()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert!(names.iter().all(|n| !n.contains("easyhub-tmp")), "{names:?}");
}
#[tokio::test]
async fn stat_reports_nodes_ctime_inode_and_device() {
    let (_dir, root) = root();
    let file = root.join("f.txt");
    fs::write(file.as_path(), b"one").unwrap();
    let service = LocalFileService::new();
    let stat = service.stat(lanes().interactive, file.clone()).await.unwrap();
    let ctime_ns = stat.ctime.unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() as i128;
    let version = stat_version(LANE, file.as_path()).unwrap();
    assert_eq!((ctime_ns, stat.inode, stat.device), (version.ctime_ns, version.ino, version.dev));
    assert!(stat.inode != 0);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = fs::metadata(file.as_path()).unwrap();
        assert_eq!((stat.inode, stat.device), (u128::from(meta.ino()), meta.dev()));
        assert_eq!(ctime_ns, i128::from(meta.ctime()) * 1_000_000_000 + i128::from(meta.ctime_nsec()));
    }
    // Another file is another inode on the same device; a rewrite moves the change time on.
    let other = root.join("g.txt");
    fs::write(other.as_path(), b"x").unwrap();
    let second = service.stat(lanes().interactive, other).await.unwrap();
    assert_eq!((second.device, second.inode == stat.inode), (stat.device, false));
    std::thread::sleep(Duration::from_millis(50));
    fs::write(file.as_path(), b"two").unwrap();
    let after = service.stat(lanes().interactive, file).await.unwrap();
    assert!(after.ctime > stat.ctime);
    assert_eq!((after.inode, after.device), (stat.inode, stat.device));
}
#[test]
fn a_temp_file_that_cannot_be_created_names_the_open_step_with_the_temp_path() {
    let dir = tempfile::tempdir().unwrap();
    // The temp name is the target's plus 20 characters: past the 255-character name limit.
    let name = "n".repeat(250);
    let target = dir.path().join(&name);
    let error = atomic_write(LANE, &target, b"x", &Expect::Nothing, None).unwrap_err();
    let Some(FsStep::Open { path }) = error.step.as_deref() else { panic!("{error:?}") };
    let tmp_name = path.as_path().file_name().unwrap().to_string_lossy().into_owned();
    assert!(tmp_suffix_is_eight_hex(&tmp_name, &name), "{tmp_name}");
    assert!(!target.exists());
}
#[test]
fn a_blocked_rename_names_the_rename_step_and_leaves_no_temp_file() {
    let dir = tempfile::tempdir().unwrap();
    // A non-empty directory cannot be replaced by a file.
    let target = dir.path().join("occupied");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("inner"), b"x").unwrap();
    let error = atomic_write(LANE, &target, b"x", &Expect::Nothing, None).unwrap_err();
    let Some(FsStep::Rename { from, to }) = error.step.as_deref() else { panic!("{error:?}") };
    assert_eq!(to.as_path(), target);
    assert!(tmp_suffix_is_eight_hex(&from.as_path().file_name().unwrap().to_string_lossy(), "occupied"));
    assert!(!from.as_path().exists(), "the temp file is removed");
}
/// A replaced file keeps its Hidden and System attributes, as the patch engine's writes keep them.
#[cfg(windows)]
#[test]
fn a_replaced_file_keeps_its_hidden_and_system_attributes() {
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_HIDDEN;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_SYSTEM;
    use windows_sys::Win32::Storage::FileSystem::SetFileAttributesW;
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("desktop.ini");
    fs::write(&target, b"old").unwrap();
    let marks = FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM;
    let wide: Vec<u16> = target.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: `wide` is a NUL-terminated path that outlives the call.
    assert_ne!(unsafe { SetFileAttributesW(wide.as_ptr(), marks) }, 0);
    let locks = Arc::new(PathLocks::default());
    let request = WriteRequest { path: AbsPath::new(&target).unwrap(), content: b"new".to_vec(), precondition: WritePrecondition::Unconditional };
    write_resolved(LANE, &locks, &resolve_write(LANE, &target).unwrap(), &request, None).unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"new");
    assert_eq!(fs::metadata(&target).unwrap().file_attributes() & marks, marks);
}
fn names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names
}

/// Cancels `cancel` when the write reaches `stage`.
fn cancel_at(stage: publish_barrier::Stage, cancel: &CancellationToken) -> publish_barrier::Guard {
    let cancel = cancel.clone();
    publish_barrier::set(move |at, _, _| {
        if at == stage {
            cancel.cancel();
        }
    })
}

/// A cancel that lands just before the rename publishes nothing: a replace leaves the old bytes, a create leaves
/// no file and no placeholder, and no temp file stays.
#[test]
fn a_write_cancelled_just_before_its_rename_publishes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("f.txt");
    fs::write(&target, b"old").unwrap();
    let cancel = CancellationToken::new();
    let _barrier = cancel_at(publish_barrier::Stage::BeforeRename, &cancel);
    let error = atomic_write(LANE, &target, b"new", &Expect::Nothing, Some(&cancel)).unwrap_err();
    assert_eq!(error.kind, FsErrorKind::Cancelled { left: Vec::new() });
    assert_eq!(fs::read(&target).unwrap(), b"old");
    assert_eq!(names_in(dir.path()), ["f.txt"]);

    let cancel = CancellationToken::new();
    let _barrier = cancel_at(publish_barrier::Stage::BeforeRename, &cancel);
    let created = dir.path().join("new.txt");
    let error = atomic_write(LANE, &created, b"x", &Expect::Absent, Some(&cancel)).unwrap_err();
    assert_eq!(error.kind, FsErrorKind::Cancelled { left: Vec::new() });
    assert_eq!(names_in(dir.path()), ["f.txt"]);
}

/// A cancel that lands after the rename, before the write returns, is too late: the write answers as done and the
/// new bytes are what the disk holds.
#[test]
fn a_cancel_after_the_rename_finds_the_write_done() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("f.txt");
    fs::write(&target, b"old").unwrap();
    let cancel = CancellationToken::new();
    let _barrier = cancel_at(publish_barrier::Stage::Renamed, &cancel);
    atomic_write(LANE, &target, b"new", &Expect::Nothing, Some(&cancel)).unwrap();
    assert!(cancel.is_cancelled());
    assert_eq!(fs::read(&target).unwrap(), b"new");
    assert_eq!(names_in(dir.path()), ["f.txt"]);
}

/// A cancelled write whose temp file cannot be removed says so: the answer names what is still on disk.
#[test]
fn a_cancelled_write_names_the_temp_file_it_could_not_remove() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("f.txt");
    fs::write(&target, b"old").unwrap();
    let cancel = CancellationToken::new();
    let seen = Rc::new(RefCell::new(None::<PathBuf>));
    let _barrier = {
        let (cancel, seen) = (cancel.clone(), seen.clone());
        publish_barrier::set(move |at, _, tmp| {
            if at == publish_barrier::Stage::BeforeRename {
                cancel.cancel();
                // A temp name that no longer removes as a file (a held file on Windows refuses the same way).
                fs::remove_file(tmp).unwrap();
                fs::create_dir(tmp).unwrap();
                fs::write(tmp.join("inner"), b"x").unwrap();
                *seen.borrow_mut() = Some(tmp.to_path_buf());
            }
        })
    };
    let error = atomic_write(LANE, &target, b"new", &Expect::Nothing, Some(&cancel)).unwrap_err();
    let tmp = seen.borrow().clone().unwrap();
    assert_eq!(error.kind, FsErrorKind::Cancelled { left: vec![AbsPath::new(&tmp).unwrap()] });
    assert_eq!(fs::read(&target).unwrap(), b"old");
    assert!(tmp.is_dir(), "the named leftover is on disk");
    assert_eq!(names_in(dir.path()).len(), 2);
}

/// A cancelled create whose placeholder is held open (a Windows sharing violation) names the placeholder, which is
/// still on disk, instead of answering a clean cancel.
#[cfg(windows)]
#[test]
fn a_cancelled_create_names_the_placeholder_it_could_not_remove() {
    let dir = tempfile::tempdir().unwrap();
    let created = dir.path().join("new.txt");
    let cancel = CancellationToken::new();
    let held = Rc::new(RefCell::new(None::<File>));
    let _barrier = {
        let (cancel, held) = (cancel.clone(), held.clone());
        publish_barrier::set(move |at, target, _| {
            if at == publish_barrier::Stage::BeforeRename {
                cancel.cancel();
                *held.borrow_mut() = Some(OpenOptions::new().read(true).share_mode(0).open(LANE, target).unwrap());
            }
        })
    };
    let error = atomic_write(LANE, &created, b"x", &Expect::Absent, Some(&cancel)).unwrap_err();
    assert_eq!(error.kind, FsErrorKind::Cancelled { left: vec![AbsPath::new(&created).unwrap()] });
    drop(held.borrow_mut().take());
    assert_eq!(fs::read(&created).unwrap(), b"", "the named placeholder is the empty file left at the target");
    assert_eq!(names_in(dir.path()), ["new.txt"]);
}

/// A batch cancelled once its first file is published replaces no further file and restores the first one.
#[test]
fn a_batch_cancelled_after_its_first_file_publishes_no_further_file() {
    let dir = tempfile::tempdir().unwrap();
    // The barrier names the target as published, at its real path (no `/var` link, no short name).
    let root = canonical(LANE, dir.path()).unwrap();
    let (a, b) = (root.join("a.txt"), root.join("b.txt"));
    fs::write(&a, b"a0").unwrap();
    fs::write(&b, b"b0").unwrap();
    let cancel = CancellationToken::new();
    let _barrier = {
        let (cancel, first) = (cancel.clone(), a.clone());
        publish_barrier::set(move |at, target, _| {
            if at == publish_barrier::Stage::Renamed && target == first {
                cancel.cancel();
            }
        })
    };
    let request = |path: &Path, content: &[u8]| WriteRequest {
        path: AbsPath::new(path).unwrap(),
        content: content.to_vec(),
        precondition: WritePrecondition::Unconditional,
    };
    let requests = [request(&a, b"a1"), request(&b, b"b1")];
    let error = write_batch_resolved(LANE, &Arc::new(PathLocks::default()), &requests, Some(&cancel)).unwrap_err();
    assert!(matches!(error.kind, FsErrorKind::Cancelled { .. }), "{error:?}");
    assert_eq!(fs::read(&a).unwrap(), b"a0");
    assert_eq!(fs::read(&b).unwrap(), b"b0");
    assert_eq!(names_in(dir.path()), ["a.txt", "b.txt"]);
}
#[test]
fn a_successful_write_and_other_failures_carry_no_step() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("f.txt");
    atomic_write(LANE, &target, b"x", &Expect::Nothing, None).unwrap();
    assert!(plain(FsErrorKind::NotFound, &target).step.is_none());
}
#[test]
fn version_catches_a_same_size_same_mtime_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("f.txt");
    fs::write(&target, b"one").unwrap();
    let before = stat_version(LANE, &target).unwrap();
    // A different file of the same size, given the same mtime, moved over the target: only the
    // inode and the change time tell the two apart (length and mtime alone cannot).
    let other = dir.path().join("other.txt");
    fs::write(&other, b"two").unwrap();
    OpenOptions::new().write(true).open(LANE, &other).unwrap().set_modified(LANE, fs::metadata(&target).unwrap().modified().unwrap()).unwrap();
    fs::rename(&other, &target).unwrap();
    let after = stat_version(LANE, &target).unwrap();
    assert_eq!((after.size, after.mtime_ns), (before.size, before.mtime_ns));
    assert_ne!(after, before);
    let err = atomic_write(LANE, &target, b"new", &Expect::Version(before), None).unwrap_err();
    assert!(matches!(err.kind, FsErrorKind::PreconditionFailed { actual: Some(ref a) } if a == b"two"), "{err:?}");
    assert_eq!(fs::read(&target).unwrap(), b"two");
    atomic_write(LANE, &target, b"new", &Expect::Version(after), None).unwrap();
}

#[test]
fn checked_write_refuses_a_different_file_with_the_same_bytes_including_empty() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("target.txt");
    let next = dir.path().join("replacement.txt");
    for bytes in [b"same".as_slice(), b"".as_slice()] {
        fs::write(&path, bytes).unwrap();
        let stat = stat_path(LANE, &path).unwrap();
        fs::write(&next, bytes).unwrap();
        fs::rename(&next, &path).unwrap();
        let request = WriteRequest {
            path: AbsPath::new(&path).unwrap(),
            content: b"must not be written".to_vec(),
            precondition: WritePrecondition::FileEquals { stat, bytes: bytes.to_vec() },
        };
        let error = write_resolved(LANE, &Arc::new(PathLocks::default()), &resolve_write(LANE, &path).unwrap(), &request, None).unwrap_err();
        assert!(matches!(error.kind, FsErrorKind::PreconditionFailed { .. }), "{error:?}");
        assert_eq!(fs::read(&path).unwrap().as_slice(), bytes);
    }
}

#[cfg(unix)]
#[test]
fn a_checked_replacement_does_not_replace_a_leaf_that_became_a_link() {
    let dir = tempfile::tempdir().unwrap();
    let given = dir.path().join("target.txt");
    fs::write(&given, b"").unwrap();
    let path = canonical(LANE, &given).unwrap();
    let stat = stat_path(LANE, &path).unwrap();
    let expect = evaluate(LANE, &path, &WritePrecondition::FileEquals { stat, bytes: Vec::new() }).unwrap();
    let original = path.with_file_name("original.txt");
    fs::rename(&path, &original).unwrap();
    std::os::unix::fs::symlink(&original, &path).unwrap();
    let error = atomic_write(LANE, &path, b"must not be written", &expect, None).unwrap_err();
    assert!(matches!(error.kind, FsErrorKind::PreconditionFailed { actual: None }), "{error:?}");
    assert!(fs::symlink_metadata(path).unwrap().file_type().is_symlink());
    assert!(fs::read(original).unwrap().is_empty());
}
#[tokio::test]
async fn two_spellings_of_one_file_have_one_winner() {
    let (_dir, root) = root();
    let fs = Arc::new(LocalFileService::new());
    let l = lanes();
    std::fs::create_dir(root.join("sub").as_path()).unwrap();
    let plain = root.join("f.txt");
    let dotted = AbsPath::new(root.as_path().join("sub").join("..").join("f.txt")).unwrap();
    assert!(resolve_write(LANE, plain.as_path()).unwrap().key.same(&resolve_write(LANE, dotted.as_path()).unwrap().key));
    fs.write(l.durability, put(&plain, b"base", WritePrecondition::Absent)).await.unwrap();
    #[cfg(unix)]
    let mut spellings = vec![plain.clone(), dotted.clone()];
    #[cfg(not(unix))]
    let spellings = vec![plain.clone(), dotted.clone()];
    #[cfg(unix)]
    {
        let alias = root.join("alias");
        std::os::unix::fs::symlink(root.as_path(), alias.as_path()).unwrap();
        spellings.push(AbsPath::new(alias.as_path().join("f.txt")).unwrap());
    }
    let mut tasks = Vec::new();
    for i in 0..12u8 {
        let (fs, file) = (fs.clone(), spellings[usize::from(i) % spellings.len()].clone());
        tasks.push(tokio::spawn(async move { fs.write(l.durability, put(&file, &[b'a' + i], WritePrecondition::ContentEquals(b"base".to_vec()))).await }));
    }
    let mut winners = 0;
    for task in tasks {
        match task.await.unwrap() {
            Ok(_) => winners += 1,
            Err(e) => assert!(matches!(e.kind, FsErrorKind::PreconditionFailed { .. }), "{e:?}"),
        }
    }
    assert_eq!(winners, 1);
}
#[tokio::test]
async fn a_parent_link_retargeted_after_resolving_cannot_redirect_the_write() {
    let (_dir, root) = root();
    let (a, b) = (root.join("a"), root.join("b"));
    fs::create_dir(a.as_path()).unwrap();
    fs::create_dir(b.as_path()).unwrap();
    let link = root.join("link");
    make_dir_link(link.as_path(), a.as_path());
    let request = put(&AbsPath::new(link.as_path().join("f.txt")).unwrap(), b"payload", WritePrecondition::Absent);
    let resolved = resolve_write(LANE, request.path.as_path()).unwrap();
    // The link now points at B, as an attacker (or a racing process) would leave it.
    remove_dir_link(link.as_path());
    make_dir_link(link.as_path(), b.as_path());
    let locks = Arc::new(PathLocks::default());
    write_resolved(LANE, &locks, &resolved, &request, None).unwrap();
    assert_eq!(fs::read(a.join("f.txt").as_path()).unwrap(), b"payload", "the write must land where the path resolved");
    assert!(!b.join("f.txt").as_path().exists(), "the retargeted link redirected the write");
    assert!(fs::read_dir(b.as_path()).unwrap().next().is_none());
}
#[tokio::test]
async fn case_variants_of_a_new_file_have_one_winner_in_an_insensitive_directory() {
    let (_dir, root) = root();
    if !cfg!(windows) {
        return;
    }
    let fs = Arc::new(LocalFileService::new());
    let l = lanes();
    let mut tasks = Vec::new();
    for i in 0..12u8 {
        let name = if i % 2 == 0 { "new.txt" } else { "NEW.TXT" };
        let (fs, file) = (fs.clone(), root.join(name));
        tasks.push(tokio::spawn(async move { fs.write(l.durability, put(&file, &[b'a' + i], WritePrecondition::Absent)).await }));
    }
    let mut winners = 0;
    for task in tasks {
        match task.await.unwrap() {
            Ok(_) => winners += 1,
            Err(e) => assert!(matches!(e.kind, FsErrorKind::PreconditionFailed { .. }), "{e:?}"),
        }
    }
    assert_eq!(winners, 1);
}
#[tokio::test]
async fn a_held_file_does_not_stall_other_files_and_the_lock_map_empties() {
    let (_dir, root) = root();
    let fs = LocalFileService::new();
    let l = lanes();
    let busy = root.join("busy.txt");
    let held = fs.locks.acquire([resolve_write(LANE, busy.as_path()).unwrap().key]);
    for i in 0..80 {
        let file = root.join(&format!("other{i}.txt"));
        easyhub_rt::time::timeout(Duration::from_secs(5), fs.write(l.durability, put(&file, b"x", WritePrecondition::Unconditional)))
            .await
            .expect("a write to another file waited on the held one")
            .unwrap();
    }
    assert_eq!(fs.locks.len(), 1, "only the held file keeps a lock");
    let waiting = {
        let locks = fs.locks.clone();
        let key = resolve_write(LANE, busy.as_path()).unwrap().key;
        tokio::task::spawn_blocking(move || drop(locks.acquire([key])))
    };
    let locks = fs.locks.clone();
    tokio::task::spawn_blocking(move || locks.wait_for_waiters(1)).await.unwrap();
    assert!(!waiting.is_finished(), "the same file must wait");
    drop(held);
    waiting.await.unwrap();
    assert_eq!(fs.locks.len(), 0);
}
#[tokio::test]
async fn an_unparseable_pattern_is_reported_with_the_parser_text() {
    let (_dir, root) = root();
    let fs = LocalFileService::new();
    let request = SearchRequest {
        root: root.clone(),
        pattern: "(".into(),
        regex: true,
        case_sensitive: true,
        include_globs: Vec::new(),
        exclude_globs: Vec::new(),
        include_hidden: true,
        respect_ignore: true,
        multiline: false,
        pcre2: false,
        binary_as_text: false,
        limit: None,
        first_per_file: false,
        deadline: None,
        class: SearchClass::Interactive,
    };
    let mut stream = fs.search_text(lanes().maintenance, request);
    let err = stream.next().await.unwrap().unwrap_err();
    let FsErrorKind::InvalidPattern { message } = err.kind else { panic!("{err:?}") };
    assert!(message.starts_with("regex parse error:") && message.contains("unclosed group"), "{message}");
    assert!(stream.next().await.is_none());
}
#[tokio::test]
async fn the_git_directory_is_not_walked_when_a_listing_requires_git() {
    let (_dir, root) = root_with_git_directory();
    let fs = LocalFileService::new();
    let l = lanes();
    let mut walk = fs.walk(
        l.maintenance,
        WalkRequest {
            root: root.clone(),
            recursive: true,
            include_dirs: true,
            include_hidden: true,
            respect_ignore: false,
            require_git: true,
            prune: Vec::new(),
            descent: Default::default(),
            server: None,
        },
    );
    let mut names = Vec::new();
    while let Some(e) = walk.next().await {
        names.push(e.unwrap().path.as_path().file_name().unwrap().to_string_lossy().into_owned());
    }
    assert_eq!(names, vec!["a.txt"]);
}
fn root_with_git_directory() -> (tempfile::TempDir, AbsPath) {
    let (dir, root) = root();
    std::fs::create_dir_all(root.join(".git/refs").as_path()).unwrap();
    std::fs::write(root.join(".git/config").as_path(), "needle\n").unwrap();
    std::fs::write(root.join("a.txt").as_path(), "needle\n").unwrap();
    (dir, root)
}
#[tokio::test]
async fn the_git_directory_is_pruned_from_a_search_unless_the_root_is_inside_it() {
    let (_dir, root) = root_with_git_directory();
    let fs = LocalFileService::new();
    let l = lanes();
    let search = |root: AbsPath| {
        let request = SearchRequest {
            root,
            pattern: "needle".into(),
            regex: false,
            case_sensitive: true,
            include_globs: Vec::new(),
            exclude_globs: Vec::new(),
            include_hidden: true,
            respect_ignore: false,
            multiline: false,
            pcre2: false,
            binary_as_text: false,
            limit: None,
            first_per_file: false,
            deadline: None,
            class: SearchClass::Interactive,
        };
        let mut s = fs.search_text(l.maintenance, request);
        async move {
            let mut out = Vec::new();
            while let Some(m) = s.next().await {
                out.push(m.unwrap().path.as_path().file_name().unwrap().to_string_lossy().into_owned());
            }
            out
        }
    };
    assert_eq!(search(root.clone()).await, vec!["a.txt"]);
    assert_eq!(search(root.join(".git")).await, vec!["config"]);
}
#[tokio::test]
async fn only_the_line_terminator_is_removed_from_a_match() {
    let (_dir, root) = root();
    let fs = LocalFileService::new();
    std::fs::write(root.join("f.txt").as_path(), b"needle\r\r\nneedle\r\nneedle\r").unwrap();
    let request = SearchRequest {
        root: root.clone(),
        pattern: "needle".into(),
        regex: false,
        case_sensitive: true,
        include_globs: Vec::new(),
        exclude_globs: Vec::new(),
        include_hidden: true,
        respect_ignore: true,
        multiline: false,
        pcre2: false,
        binary_as_text: false,
        limit: None,
        first_per_file: false,
        deadline: None,
        class: SearchClass::Interactive,
    };
    let mut s = fs.search_text(lanes().maintenance, request);
    let mut texts = Vec::new();
    while let Some(m) = s.next().await {
        texts.push(m.unwrap().text);
    }
    // The last line has no terminator: the printer adds one, and `str::lines` drops the `\r` before it.
    assert_eq!(texts, vec!["needle\r", "needle", "needle"]);
}
#[cfg(unix)]
#[tokio::test]
async fn writes_through_a_leaf_symlink() {
    let (_dir, root) = root();
    let fs = LocalFileService::new();
    let (real, link) = (root.join("real.txt"), root.join("link.txt"));
    std::fs::write(real.as_path(), b"one").unwrap();
    std::os::unix::fs::symlink(real.as_path(), link.as_path()).unwrap();
    fs.write(lanes().durability, WriteRequest { path: link.clone(), content: b"two".to_vec(), precondition: WritePrecondition::Unconditional }).await.unwrap();
    assert!(std::fs::symlink_metadata(link.as_path()).unwrap().file_type().is_symlink());
    assert_eq!(std::fs::read(real.as_path()).unwrap(), b"two");
}
#[tokio::test]
async fn search_honours_ignore_files_globs_and_binary_files() {
    let (_dir, root) = root();
    let fs = LocalFileService::new();
    let l = lanes();
    std::fs::create_dir_all(root.join("src").as_path()).unwrap();
    std::fs::create_dir_all(root.join("skip").as_path()).unwrap();
    std::fs::create_dir_all(root.join(".git").as_path()).unwrap();
    std::fs::write(root.join(".gitignore").as_path(), "skip/\n").unwrap();
    std::fs::write(root.join("src/a.rs").as_path(), "let Needle = 1;\nneedle\r\n").unwrap();
    std::fs::write(root.join("src/b.txt").as_path(), "needle\n").unwrap();
    std::fs::write(root.join("skip/c.rs").as_path(), "needle\n").unwrap();
    std::fs::write(root.join("bin.rs").as_path(), b"needle\n\x00needle\n").unwrap();
    let run = |request: SearchRequest| {
        let mut s = fs.search_text(l.maintenance, request);
        async move {
            let mut out = Vec::new();
            while let Some(m) = s.next().await {
                let m = m.unwrap();
                out.push((m.path.as_path().file_name().unwrap().to_string_lossy().into_owned(), m.line, m.column, m.text));
            }
            out
        }
    };
    let base = SearchRequest {
        root: root.clone(),
        pattern: "needle".into(),
        regex: true,
        case_sensitive: false,
        include_globs: vec!["*.rs".into()],
        exclude_globs: Vec::new(),
        include_hidden: true,
        respect_ignore: true,
        multiline: false,
        pcre2: false,
        binary_as_text: false,
        limit: None,
        first_per_file: false,
        deadline: None,
        class: SearchClass::Interactive,
    };
    let found = run(base.clone()).await;
    // ripgrep quits a file at its first NUL, emitting a binary-skipped sentinel (line 0, column 0); skip/ is gitignored.
    let matched: Vec<_> = found.iter().filter(|m| m.1 > 0).cloned().collect();
    assert_eq!(matched, vec![("a.rs".into(), 1, 5, "let Needle = 1;".into()), ("a.rs".into(), 2, 1, "needle".into())]);
    assert!(found.contains(&("bin.rs".into(), 0, 0, String::new())), "{found:?}");
    let all = run(SearchRequest { respect_ignore: false, ..base }).await;
    assert!(all.iter().any(|m| m.0 == "c.rs") && all.iter().filter(|m| m.1 > 0).all(|m| m.0 != "bin.rs"));
}
/// Node's server's `-U --multiline-dotall`, `-P` and `--text`: a match spanning lines is a line each, its first line
/// counting the match; a lookahead compiles with PCRE2; a file holding a NUL is searched only as text.
#[tokio::test]
async fn search_spans_lines_takes_pcre2_and_reads_binary_files_as_text() {
    let (_dir, root) = root();
    let fs = LocalFileService::new();
    let l = lanes();
    std::fs::write(root.join("a.txt").as_path(), "a1\nb1\nmid\na1\nb1\n").unwrap();
    std::fs::write(root.join("bin.dat").as_path(), b"\x00\x01 needle in\n").unwrap();
    let run = |request: SearchRequest| {
        let mut s = fs.search_text(l.maintenance, request);
        async move {
            let mut out = Vec::new();
            while let Some(m) = s.next().await {
                let m = m.unwrap();
                out.push((m.path.as_path().file_name().unwrap().to_string_lossy().into_owned(), m.line, m.text, m.count));
            }
            out
        }
    };
    let base = SearchRequest { regex: true, ..needle_request(&root, None) };
    let spanning = run(SearchRequest { pattern: r"a1\nb1".into(), multiline: true, ..base.clone() }).await;
    let matched: Vec<_> = spanning.iter().filter(|m| m.1 > 0).cloned().collect();
    assert_eq!(
        matched,
        vec![
            ("a.txt".into(), 1, "a1".into(), 1),
            ("a.txt".into(), 2, "b1".into(), 0),
            ("a.txt".into(), 4, "a1".into(), 1),
            ("a.txt".into(), 5, "b1".into(), 0)
        ]
    );
    assert!(spanning.contains(&("bin.dat".into(), 0, String::new(), 0)), "{spanning:?}");
    let lookahead = SearchRequest { pattern: "needle(?= in)".into(), pcre2: true, ..base };
    assert_eq!(run(SearchRequest { binary_as_text: true, ..lookahead.clone() }).await, vec![("bin.dat".into(), 1, "\u{0}\u{1} needle in".into(), 1)]);
    assert_eq!(run(lookahead).await, vec![("bin.dat".into(), 0, String::new(), 0)]);
}

#[tokio::test]
async fn search_summary_emits_one_row_per_file_for_dense_and_multiline_matches() {
    let (_dir, root) = root();
    let fs = LocalFileService::new();
    let l = lanes();
    std::fs::write(root.join("a.txt").as_path(), "start\nend\n".repeat(1024)).unwrap();
    std::fs::write(root.join("b.txt").as_path(), "start\nend\n").unwrap();
    std::fs::write(root.join("c.txt").as_path(), "start\nnot a match\n").unwrap();
    let request = SearchRequest { pattern: r"start\nend".into(), regex: true, multiline: true, ..needle_request(&root, None) };
    for (first_per_file, expected) in [(false, [1024, 1]), (true, [1, 1])] {
        let mut stream = fs.search_summary(l.maintenance, SearchRequest { first_per_file, ..request.clone() });
        for (name, count) in ["a.txt", "b.txt"].into_iter().zip(expected) {
            let row = stream.next().await.unwrap().unwrap();
            assert_eq!(row.path, root.join(name));
            assert_eq!(row.count, count);
        }
        assert!(stream.next().await.is_none());
    }
}

#[test]
fn search_summary_stops_on_cancel_even_with_matches_already_buffered() {
    let ctl = Control::new(Deadline::default());
    let matcher = grep::regex::RegexMatcher::new("needle").unwrap();
    let mut sink = Summarize { matcher: &matcher, ctl: &ctl, first_per_file: false, count: None, binary: false };
    ctl.halt();
    let error = SearcherBuilder::new().build().search_slice(&matcher, b"needle\nneedle\n", &mut sink).unwrap_err();
    assert!(matches!(halt_of(&error), Some(Halt::Stopped)));
}

/// A file whose read fails after its first chunk.
struct Torn {
    file: File,
    read: bool,
}

impl Read for Torn {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if std::mem::replace(&mut self.read, true) {
            return Err(io::Error::other("torn"));
        }
        self.file.read(buf)
    }
}

/// 240 files in six folders: matches dense and sparse, spanning lines, past the preview's columns, before a NUL, in
/// other cases, none; some whose open fails (`broken`), some whose read fails after its first chunk (`torn`), and
/// some whose read fails so only the first time they are opened (`flaky`), through [`parity_opener`].
fn wide_tree(root: &AbsPath) {
    for i in 0..240 {
        let dir = root.join(format!("d{}", i / 40));
        fs::create_dir_all(dir.as_path()).unwrap();
        let name = if i % 37 == 5 {
            format!("f{i:03}-broken.txt")
        } else if i % 31 == 11 {
            format!("f{i:03}-flaky.txt")
        } else if i % 29 == 7 {
            format!("f{i:03}-torn.txt")
        } else {
            format!("f{i:03}.txt")
        };
        let content = match i % 6 {
            0 => "needle one\nfiller\n".repeat(i % 5 + 1),
            1 => "nothing here\n".to_owned(),
            2 => "start\nend\nneedle start\nend\n".to_owned(),
            3 => "needle\n\0needle\n".to_owned(),
            4 => format!("{}needle\n", "x".repeat(700)),
            _ => "Needle\nneedle in\nneedle out\n".to_owned(),
        };
        fs::write(dir.join(name).as_path(), content).unwrap();
    }
}

/// The threads that open files, and how often each file is opened.
#[derive(Default)]
struct Opens {
    threads: std::collections::HashSet<std::thread::ThreadId>,
    times: std::collections::HashMap<PathBuf, usize>,
}

/// Opens files for [`wide_tree`]'s search, noting them in `opens`.
fn parity_opener(opens: Arc<Mutex<Opens>>) -> SharedOpener {
    Arc::new(move |path: &Path| {
        let times = {
            let mut opens = opens.lock().unwrap();
            opens.threads.insert(std::thread::current().id());
            let times = opens.times.entry(path.to_path_buf()).or_default();
            *times += 1;
            *times
        };
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if name.contains("broken") {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "broken"));
        }
        let file = File::open(LANE, path)?;
        let torn = name.contains("torn") || (name.contains("flaky") && times == 1);
        Ok(if torn { Box::new(Torn { file, read: false }) as Box<dyn Read + Send> } else { Box::new(file) })
    })
}

/// Opens files as they are.
fn as_is() -> SharedOpener {
    Arc::new(|path: &Path| Ok(Box::new(File::open(LANE, path)?) as Box<dyn Read + Send>))
}

/// `request`'s search of its real tree through `open`, on several threads too when `parallel`.
fn searched(
    producers: &Arc<Producers>,
    request: &SearchRequest,
    summary: bool,
    open: SharedOpener,
    parallel: bool,
) -> Box<dyn EventSource<Result<SearchMatch, FsError>>> {
    searched_in(producers, request, text_listing(request, Box::new(tree::RealDirs)).unwrap(), summary, open, parallel)
}

/// [`searched`] of the walk `walked`.
fn searched_in(
    producers: &Arc<Producers>,
    request: &SearchRequest,
    walked: Walked,
    summary: bool,
    open: SharedOpener,
    parallel: bool,
) -> Box<dyn EventSource<Result<SearchMatch, FsError>>> {
    let alone = open.clone();
    Box::new(search_with_output(producers, request, walked, Box::new(move |path| alone(path)), summary, parallel.then_some(open)))
}

/// The name of the first file a parallel search reads on its readers: the one past [`PARALLEL_AFTER`].
fn first_parallel() -> String {
    format!("f{PARALLEL_AFTER:03}.txt")
}

/// `n` files at `root`, `f000.txt` on, each one line `needle <i>`.
fn numbered(root: &AbsPath, n: usize) {
    for i in 0..n {
        fs::write(root.join(format!("f{i:03}.txt")).as_path(), format!("needle {i}\n")).unwrap();
    }
}

/// Each item as its file's name and its line, or its error's kind and file's name: comparable across roots.
fn shown(items: &[Result<SearchMatch, FsError>]) -> Vec<String> {
    let name = |path: &AbsPath| path.as_path().file_name().unwrap().to_string_lossy().into_owned();
    items
        .iter()
        .map(|item| match item {
            Ok(m) => format!("{} {} {} {} {:?}", name(&m.path), m.line, m.column, m.count, m.text),
            Err(error) => format!("{:?} {:?}", error.kind, error.path.as_ref().map(name)),
        })
        .collect()
}

/// Opens through `open` once each open past `from` (by name) is let through ([`Gate::pass`]).
fn gated(gate: Arc<Gate>, from: String, open: SharedOpener) -> SharedOpener {
    Arc::new(move |path: &Path| {
        if path.file_name().unwrap().to_string_lossy().into_owned() >= from {
            gate.pass();
        }
        open(path)
    })
}

/// Opens that wait, as a call that does not return, until let through.
#[derive(Default)]
struct Gate {
    /// The opens that came, and the ones still to let through.
    state: Mutex<(usize, usize)>,
    changed: Condvar,
}

impl Gate {
    fn pass(&self) {
        let mut state = self.state.lock().unwrap();
        state.0 += 1;
        self.changed.notify_all();
        while state.1 == 0 {
            state = self.changed.wait(state).unwrap();
        }
        state.1 -= 1;
    }

    fn let_through(&self, n: usize) {
        self.state.lock().unwrap().1 += n;
        self.changed.notify_all();
    }

    fn came(&self) -> usize {
        self.state.lock().unwrap().0
    }
}

/// Waits until `f` holds, at most 10 s, failing with `what`.
async fn reached(what: &str, mut f: impl FnMut() -> bool) {
    assert!(eventually(&mut f).await, "{what} within 10 s");
}

async fn drained(mut stream: Box<dyn EventSource<Result<SearchMatch, FsError>>>) -> Vec<Result<SearchMatch, FsError>> {
    let mut items = Vec::new();
    while let Some(item) = within("the search's next item", stream.next()).await {
        items.push(item);
    }
    items
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_parallel_search_delivers_what_the_search_on_one_thread_does_for_every_request_shape() {
    let (_dir, root) = root();
    wide_tree(&root);
    let producers = Arc::new(Producers::new(scheduler(8, NODE_QUEUE, CLOSE_GRACE)));
    let base = SearchRequest { regex: true, ..needle_request(&root, None) };
    let spanning = SearchRequest { pattern: r"start\nend".into(), multiline: true, ..base.clone() };
    let shapes = [
        (base.clone(), false),
        (SearchRequest { limit: Some(1), ..base.clone() }, false),
        (SearchRequest { limit: Some(150), ..base.clone() }, false),
        (SearchRequest { limit: Some(250), ..base.clone() }, false),
        (SearchRequest { first_per_file: true, ..base.clone() }, false),
        (SearchRequest { first_per_file: true, limit: Some(70), ..base.clone() }, false),
        (SearchRequest { case_sensitive: false, ..base.clone() }, false),
        (spanning.clone(), false),
        (SearchRequest { pattern: "needle(?= in)".into(), pcre2: true, ..base.clone() }, false),
        (SearchRequest { binary_as_text: true, ..base.clone() }, false),
        (base.clone(), true),
        (SearchRequest { first_per_file: true, ..base.clone() }, true),
        (spanning, true),
    ];
    for (request, summary) in shapes {
        let shape = format!(
            "{} limit {:?} first {} multiline {} pcre2 {} text {} summary {summary}",
            request.pattern, request.limit, request.first_per_file, request.multiline, request.pcre2, request.binary_as_text
        );
        let alone = drained(searched(&producers, &request, summary, parity_opener(Arc::default()), false)).await;
        let opens = Arc::new(Mutex::new(Opens::default()));
        let parallel = drained(searched(&producers, &request, summary, parity_opener(opens.clone()), true)).await;
        assert!(alone.iter().any(Result::is_ok), "{shape}");
        assert_eq!(format!("{parallel:#?}"), format!("{alone:#?}"), "{shape}");
        let opens = opens.lock().unwrap();
        assert!(opens.times.values().all(|times| *times == 1), "{shape}: each file is opened once");
        if request.limit.is_none() {
            assert!(opens.threads.len() > 1, "{shape}: its files are read on several threads");
        }
    }
}

/// Opens through [`as_is`], the open of [`first_parallel`] held until two files after it are opened on other threads
/// (at most 2 s, well within [`within`]'s wait): `overlapped` tells whether they were.
fn overlapping(overlapped: Arc<AtomicBool>) -> SharedOpener {
    let opened = Arc::new((Mutex::new(Vec::<String>::new()), Condvar::new()));
    let held = first_parallel();
    let open = as_is();
    Arc::new(move |path: &Path| {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let (names, changed) = &*opened;
        names.lock().unwrap().push(name.clone());
        changed.notify_all();
        if name == held {
            let names = names.lock().unwrap();
            let later = |names: &mut Vec<String>| names.iter().filter(|n| **n > held).count() < 2;
            let (_names, waited) = changed.wait_timeout_while(names, Duration::from_secs(2), later).unwrap();
            overlapped.store(!waited.timed_out(), Ordering::SeqCst);
        }
        open(path)
    })
}

/// Files read at once on several threads are delivered in path order: the first file read in parallel is held open
/// until two files after it are opened on other threads, and every file is still delivered in its place.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn files_read_at_once_on_several_threads_are_delivered_in_path_order() {
    let (_dir, root) = root();
    numbered(&root, 100);
    let producers = Arc::new(Producers::new(scheduler(4, NODE_QUEUE, CLOSE_GRACE)));
    let overlapped = Arc::new(AtomicBool::new(false));
    let items = drained(searched(&producers, &needle_request(&root, None), false, overlapping(overlapped.clone()), true)).await;
    assert!(overlapped.load(Ordering::SeqCst), "two later files were opened while {} was held open", first_parallel());
    let delivered: Vec<(PathBuf, String)> = items.into_iter().map(|item| item.unwrap()).map(|m| (m.path.as_path().to_path_buf(), m.text)).collect();
    let expected: Vec<(PathBuf, String)> = (0..100).map(|i| (root.join(format!("f{i:03}.txt")).as_path().to_path_buf(), format!("needle {i}"))).collect();
    assert_eq!(delivered, expected);
}

/// A parallel search's deadline is answered as on one thread's: a replay's deadline that passes once
/// [`PARALLEL_AFTER`] + 8 files with lines were delivered, after the readers were seen reading at once, ends both
/// searches with the same items and the same `TimedOut`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_parallel_search_answers_its_deadline_as_the_search_on_one_thread_does() {
    let (_dir, root) = root();
    numbered(&root, 100);
    let producers = Arc::new(Producers::new(scheduler(4, NODE_QUEUE, CLOSE_GRACE)));
    deadline_script::set(root.as_path(), Some(deadline_script::Script::AfterFiles(PARALLEL_AFTER + 8)));
    let alone = drained(searched(&producers, &needle_request(&root, None), false, as_is(), false)).await;
    let overlapped = Arc::new(AtomicBool::new(false));
    let parallel = drained(searched(&producers, &needle_request(&root, None), false, overlapping(overlapped.clone()), true)).await;
    deadline_script::set(root.as_path(), None);
    assert!(overlapped.load(Ordering::SeqCst), "the deadline passed after reads at once");
    assert_eq!(shown(&parallel), shown(&alone));
    assert_eq!(alone.len(), PARALLEL_AFTER + 9);
    assert!(matches!(alone.last(), Some(Err(FsError { kind: FsErrorKind::TimedOut, .. }))), "{:?}", alone.last());
}

/// A file whose every read waits 20 ms.
struct Slow(File);

impl Read for Slow {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        std::thread::sleep(Duration::from_millis(20));
        self.0.read(buf)
    }
}

/// A parallel search stops at once on close: its readers end with it and give their places back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_parallel_search_stops_on_close_and_its_readers_give_their_places_back() {
    let (_dir, root) = root();
    numbered(&root, 400);
    let producers = Arc::new(Producers::new(scheduler(4, NODE_QUEUE, CLOSE_GRACE)));
    let first = first_parallel();
    let slow: SharedOpener = Arc::new(move |path: &Path| {
        let file = File::open(LANE, path)?;
        let late = path.file_name().unwrap().to_string_lossy().into_owned() >= first;
        Ok(if late { Box::new(Slow(file)) as Box<dyn Read + Send> } else { Box::new(file) })
    });
    let mut stream = searched(&producers, &needle_request(&root, None), false, slow, true);
    for i in 0..PARALLEL_AFTER + 8 {
        assert_eq!(within("an item", stream.next()).await.unwrap().unwrap().text, format!("needle {i}"));
    }
    assert_eq!(producers.readers_started.load(Ordering::SeqCst), 3, "total 4: the search and three readers");
    let started = Instant::now();
    stream.close().await;
    assert!(started.elapsed() < CLOSE_GRACE, "{:?}", started.elapsed());
    assert_eq!(producers.counts(), ProducerCounts::default(), "close returns once its readers have ended");
    assert_eq!(producers.lock().readers, 0, "its readers gave their places back");
}

/// Reader threads take places in the capacity searches are admitted by: with a total of two, a search and its one
/// reader leave none, so the next search waits until the file that reader is on is done.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reader_threads_take_the_places_waiting_searches_are_admitted_by() {
    let (_dir, root) = root();
    numbered(&root, 60);
    let producers = Arc::new(Producers::new(scheduler(2, NODE_QUEUE, CLOSE_GRACE)));
    let gate = Arc::new(Gate::default());
    let first = searched(&producers, &needle_request(&root, None), false, gated(gate.clone(), first_parallel(), as_is()), true);
    reached("the reader at its gate", || gate.came() == 1).await;
    assert_eq!(producers.readers_started.load(Ordering::SeqCst), 1);
    let (_other, other) = self::root();
    fs::write(other.join("a.txt").as_path(), "needle\n").unwrap();
    let (listing, open) = one_file(other.join("a.txt").as_path());
    let second = search_over(&producers, &needle_request(&other, None), listing, open);
    until(&producers, "the next search waits", |c| c.waiting == 1 && c.live == 1).await;
    gate.let_through(usize::MAX / 2);
    assert_eq!(drained(first).await.len(), 60);
    assert_eq!(drained(second).await.len(), 1, "admitted once the reader ended");
}

/// A search given up while its readers are stuck counts every stuck thread, its own and each reader's, and the
/// count falls as each returns.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_stuck_thread_of_a_given_up_search_is_counted_until_it_returns() {
    let (_dir, root) = root();
    numbered(&root, 60);
    let producers = Arc::new(Producers::new(scheduler(4, NODE_QUEUE, Duration::ZERO)));
    let gate = Arc::new(Gate::default());
    let stream = searched(&producers, &needle_request(&root, None), false, gated(gate.clone(), first_parallel(), as_is()), true);
    reached("three readers at their gate", || gate.came() == 3).await;
    drop(stream);
    // A given-up thread's end changes no count the scheduler keeps: `settled` sees it ([`probe::changed`]).
    settled(&producers, "the search given up, its thread and three readers stalled", ProducerCounts { stalled: 4, ..Default::default() }).await;
    assert_eq!(producers.lock().readers, 0, "the given-up readers' places are free");
    gate.let_through(1);
    settled(&producers, "one reader returned", ProducerCounts { stalled: 3, ..Default::default() }).await;
    gate.let_through(2);
    settled(&producers, "every thread returned", ProducerCounts::default()).await;
}

/// A search that arrives while a running one holds every reader place is not queued behind it: the readers give
/// their places back as each finishes its file, the newcomer starts and ends while the first still runs, on its
/// stream's thread alone, and the first takes places again once none waits, delivering every file in order.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_search_arriving_while_another_holds_every_reader_place_starts_while_it_runs() {
    let (_dir, root) = root();
    numbered(&root, 200);
    let producers = Arc::new(Producers::new(scheduler(2, NODE_QUEUE, CLOSE_GRACE)));
    let first = first_parallel();
    let slow: SharedOpener = Arc::new(move |path: &Path| {
        let file = File::open(LANE, path)?;
        let late = path.file_name().unwrap().to_string_lossy().into_owned() >= first;
        Ok(if late { Box::new(Slow(file)) as Box<dyn Read + Send> } else { Box::new(file) })
    });
    let mut running = searched(&producers, &needle_request(&root, None), false, slow, true);
    for i in 0..PARALLEL_AFTER + 4 {
        assert_eq!(within("an item", running.next()).await.unwrap().unwrap().text, format!("needle {i}"));
    }
    assert_eq!(producers.readers_started.load(Ordering::SeqCst), 1, "total 2: the search and its one reader");
    let (_other, other) = self::root();
    fs::write(other.join("a.txt").as_path(), "needle\n").unwrap();
    let (listing, open) = one_file(other.join("a.txt").as_path());
    let arriving = search_over(&producers, &needle_request(&other, None), listing, open);
    let arrived = within("the arriving search's answer", drained(arriving)).await;
    assert_eq!(arrived.len(), 1);
    assert_eq!(arrived[0].as_ref().unwrap().text, "needle");
    until(&producers, "the arriving search's end, the first still running", |c| c.live == 1).await;
    let rest: Vec<String> = drained(running).await.into_iter().map(|item| item.unwrap().text).collect();
    assert_eq!(rest, (PARALLEL_AFTER + 4..200).map(|i| format!("needle {i}")).collect::<Vec<_>>());
    assert!(producers.readers_started.load(Ordering::SeqCst) > 1, "a reader started again once none waited");
}

/// Opens the files from `from` on (by name) as a read that blocks until it is cancelled (as [`blocked_read`]'s),
/// the others as they are.
fn blocking_from(from: String, scratch: &Path) -> SharedOpener {
    #[cfg(windows)]
    {
        let _ = scratch;
        let writers = Mutex::new(Vec::new());
        Arc::new(move |path: &Path| {
            if path.file_name().unwrap().to_string_lossy().into_owned() < from {
                return Ok(Box::new(File::open(LANE, path)?) as Box<dyn Read + Send>);
            }
            let (reader, writer) = io::pipe()?;
            writers.lock().unwrap().push(writer);
            Ok(Box::new(reader) as Box<dyn Read + Send>)
        })
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt as _;
        let fifo = scratch.join("fifo");
        let name = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
        // SAFETY: a NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0, "{}", io::Error::last_os_error());
        Arc::new(move |path: &Path| if path.file_name().unwrap().to_string_lossy().into_owned() < from { open_to_search(path) } else { open_to_search(&fifo) })
    }
}

/// A search cut by its limit frees its slot while its stream is still held: the reads its readers have in flight
/// are cancelled as soon as it has its answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_search_cut_by_its_limit_frees_its_slot_while_its_stream_is_held() {
    let (_dir, root) = root();
    numbered(&root, 60);
    let scratch = tempfile::tempdir().unwrap();
    let producers = Arc::new(Producers::new(scheduler(4, NODE_QUEUE, CLOSE_GRACE)));
    let request = SearchRequest { limit: Some(PARALLEL_AFTER + 1), ..needle_request(&root, None) };
    let blocking = blocking_from(format!("f{:03}.txt", PARALLEL_AFTER + 1), scratch.path());
    let mut stream = searched(&producers, &request, false, blocking, true);
    for i in 0..=PARALLEL_AFTER {
        assert_eq!(within("an item", stream.next()).await.unwrap().unwrap().text, format!("needle {i}"));
    }
    assert!(within("the answer's end", stream.next()).await.is_none());
    until(&producers, "the slot freed, the stream held", |c| c.live == 0).await;
    assert_eq!(producers.lock().readers, 0);
    assert_eq!(producers.readers_started.load(Ordering::SeqCst), 3);
    drop(stream);
}

/// What a parallel search holds ahead of a consumer that stops reading is what the search on one thread holds: its
/// queue and the one item its next file waits to queue, the readers of the files after it waiting at their first
/// match with nothing of it built.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_parallel_search_holds_its_queue_and_one_item_ahead_of_a_stopped_consumer() {
    // Lines of 80,208 bytes, each its whole preview ([`a_consumer_that_stops_reading_holds_the_producer_at_its_queue_bytes`]).
    let line = format!("needle {}\n", format!("e{}", "\u{301}".repeat(200)).repeat(200));
    let producers = Arc::new(Producers::new(scheduler(4, NODE_QUEUE, CLOSE_GRACE)));
    for parallel in [false, true] {
        let (_dir, root) = root();
        for i in 0..PARALLEL_AFTER {
            fs::write(root.join(format!("f{i:03}.txt")).as_path(), "x\n").unwrap();
        }
        for i in PARALLEL_AFTER..PARALLEL_AFTER + 16 {
            fs::write(root.join(format!("f{i:03}.txt")).as_path(), line.repeat(20)).unwrap();
        }
        let opens = Arc::new(Mutex::new(Opens::default()));
        let mut stream = searched(&producers, &needle_request(&root, None), false, parity_opener(opens.clone()), parallel);
        let first = within("the first match", stream.next()).await.unwrap().unwrap();
        let fits = QUEUE_BYTES / first.weight();
        let found = || probe::search(root.as_path()).found;
        reached("the queue full", || found() == fits as u64 + 1).await;
        if parallel {
            reached("readers at the files after the next", || opens.lock().unwrap().times.len() >= PARALLEL_AFTER + 3).await;
        }
        reached("the producer parked on a full queue", || pause::parked(root.as_path()) >= 1).await;
        assert_eq!(found(), fits as u64 + 1, "parallel {parallel}: the queue and one item, nothing more");
        stream.close().await;
    }
}

/// A consumer paused past the deadline gets from a parallel search what it gets from one thread: the queue, the
/// rest of the chunk the next file's search was in, then `TimedOut` naming that file.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_consumer_paused_past_the_deadline_gets_what_one_thread_answers() {
    let big: String = (0..3000).map(|n| format!("needle {n:05} {}\n", "y".repeat(100))).collect();
    let producers = Arc::new(Producers::new(scheduler(4, NODE_QUEUE, CLOSE_GRACE)));
    let mut answers = Vec::new();
    for parallel in [false, true] {
        let (_dir, root) = root();
        for i in 0..PARALLEL_AFTER + 8 {
            let content = if i == PARALLEL_AFTER { big.as_str() } else { "x\n" };
            fs::write(root.join(format!("f{i:03}.txt")).as_path(), content).unwrap();
        }
        let stream = searched(&producers, &needle_request(&root, None), false, as_is(), parallel);
        reached("the queue full", || probe::search(root.as_path()).found >= QUEUE as u64).await;
        reached("the producer parked on a full queue", || pause::parked(root.as_path()) >= 1).await;
        pause::expire(root.as_path());
        answers.push(shown(&drained(stream).await));
    }
    assert_eq!(answers[1], answers[0]);
    let last = answers[0].last().unwrap();
    assert_eq!(*last, format!("TimedOut {:?}", Some(first_parallel())), "{} items", answers[0].len());
    assert!(answers[0].len() < 3001);
}

/// No reader thread starts for a tree that ends at [`PARALLEL_AFTER`] files, or for one with a mount point below
/// its root, which stays on one thread; both answer as one thread does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_reader_starts_for_a_tree_that_ends_at_the_threshold_or_stays_on_one_thread() {
    let producers = Arc::new(Producers::new(scheduler(4, NODE_QUEUE, CLOSE_GRACE)));
    let (_small, small) = root();
    numbered(&small, PARALLEL_AFTER);
    let request = needle_request(&small, None);
    let alone = drained(searched(&producers, &request, false, as_is(), false)).await;
    assert_eq!(alone.len(), PARALLEL_AFTER);
    assert_eq!(shown(&drained(searched(&producers, &request, false, as_is(), true)).await), shown(&alone));

    let (_mounted, mounted) = root();
    numbered(&mounted, PARALLEL_AFTER + 20);
    let request = needle_request(&mounted, None);
    let walked = text_listing(&request, Box::new(tree::RealDirs)).unwrap();
    let point = mounted.join("mnt").as_path().to_path_buf();
    locked(&walked.volumes).table = Box::new(move || Some(vec![(point.clone(), "mounted".to_owned())]));
    let parallel = drained(searched_in(&producers, &request, walked, false, as_is(), true)).await;
    let alone = drained(searched(&producers, &request, false, as_is(), false)).await;
    assert_eq!(shown(&parallel), shown(&alone));
    assert_eq!(alone.len(), PARALLEL_AFTER + 20);
    assert_eq!(producers.readers_started.load(Ordering::SeqCst), 0);
}

/// A one-way signal between a test and the threads it holds at a point.
#[derive(Default)]
struct Latch {
    open: Mutex<bool>,
    changed: Condvar,
}

impl Latch {
    fn open(&self) {
        *self.open.lock().unwrap() = true;
        self.changed.notify_all();
    }

    fn is_open(&self) -> bool {
        *self.open.lock().unwrap()
    }

    /// A product thread held until the test opens it: no watchdog of its own, the test's waits have one.
    fn hold(&self) {
        let mut open = self.open.lock().unwrap();
        while !*open {
            open = self.changed.wait(open).unwrap();
        }
    }

    /// The test waits for a point to be reached, at most 10 s.
    fn wait(&self, what: &str) {
        let open = self.open.lock().unwrap();
        let (open, _) = self.changed.wait_timeout_while(open, Duration::from_secs(10), |open| !*open).unwrap();
        assert!(*open, "{what} within 10 s");
    }
}

fn latch() -> Arc<Latch> {
    Arc::default()
}

/// Waits until `f` holds, at most 10 s, blocking the thread: for a test whose clock is paused.
fn poll_until(what: &str, mut f: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(10);
    while !f() {
        assert!(Instant::now() < until, "{what} within 10 s");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// `walked` with its walk held as it lists `held`: the walker is in a listing call nothing cancels until `release`
/// opens, `entered` opened once it is.
fn walk_held_at(walked: Walked, held: String, entered: Arc<Latch>, release: Arc<Latch>) -> Walked {
    let Walked { mut listing, volumes } = walked;
    let listing: Listing = Box::new(std::iter::from_fn(move || {
        let next = listing.next();
        if let Some(Ok(Some(file))) = &next
            && file.file_name().is_some_and(|name| name == held.as_str())
        {
            entered.open();
            release.hold();
        }
        next
    }));
    Walked { listing, volumes }
}

/// The name of the file after `n` past [`first_parallel`].
fn after_first(n: usize) -> String {
    format!("f{:03}.txt", PARALLEL_AFTER + n)
}

/// A reader that ends while [`Producers::give_up`] has taken its search's scheduler finds none and waits for the
/// readers' notes `give_up` holds: it is marked a given-up thread with the rest, its place freed, and its mark goes
/// when it exits; the scheduler then admits a search with its full capacity.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reader_ending_while_its_search_is_given_up_is_counted_until_it_exits() {
    let (_dir, root) = root();
    numbered(&root, 60);
    let producers = Arc::new(Producers::new(scheduler(2, NODE_QUEUE, Duration::ZERO)));
    let gate = Arc::new(Gate::default());
    let (paused, resume, unowned) = (latch(), latch(), latch());
    {
        let (paused, resume) = (paused.clone(), resume.clone());
        pause::set(root.as_path(), pause::Point::GiveUpOwnerTaken, move |_| {
            paused.open();
            resume.hold();
        });
        let unowned = unowned.clone();
        pause::set(root.as_path(), pause::Point::ReaderEndUnowned, move |_| unowned.open());
    }
    let mut stream = searched(&producers, &needle_request(&root, None), false, gated(gate.clone(), first_parallel(), as_is()), true);
    for i in 0..PARALLEL_AFTER {
        assert_eq!(within("an item", stream.next()).await.unwrap().unwrap().text, format!("needle {i}"));
    }
    reached("the reader at its gate", || gate.came() == 1).await;
    drop(stream);
    paused.wait("give_up past its taking of the scheduler");
    gate.let_through(1);
    unowned.wait("the reader's end finding no scheduler");
    resume.open();
    settled(&producers, "the reader's mark gone with it, and its search's", ProducerCounts::default()).await;
    assert_eq!(producers.lock().readers, 0, "no place left counted for a thread that is gone");
    pause::clear(root.as_path());

    let (_other, other) = self::root();
    numbered(&other, 60);
    let before = producers.readers_started.load(Ordering::SeqCst);
    assert_eq!(drained(searched(&producers, &needle_request(&other, None), false, as_is(), true)).await.len(), 60);
    assert_eq!(producers.readers_started.load(Ordering::SeqCst) - before, 1, "total 2: the search and one reader");
}

/// A search, total 2, whose walk is held as it lists the file after its head file, whose sole reader gave its place
/// to a newcomer held in its read, and whose scan is at its retry for a reader ([`yielded`]).
struct Yielded {
    producers: Arc<Producers>,
    root: AbsPath,
    running: Box<dyn EventSource<Result<SearchMatch, FsError>>>,
    /// The newcomer's items, taken by a task of its own: a stream starts its producer only when it is polled.
    arriving: tokio::task::JoinHandle<Vec<Result<SearchMatch, FsError>>>,
    /// Releases the walk.
    walk: Arc<Latch>,
    /// Releases the newcomer's read.
    newcomer: Arc<Latch>,
    _dirs: (tempfile::TempDir, tempfile::TempDir),
}

async fn yielded() -> Yielded {
    let (dir, root) = root();
    numbered(&root, 100);
    let producers = Arc::new(Producers::new(scheduler(2, NODE_QUEUE, CLOSE_GRACE)));
    let (walking, walk, at_take, take, retry) = (latch(), latch(), latch(), latch(), latch());
    {
        let (at_take, take) = (at_take.clone(), take.clone());
        let first = AtomicBool::new(true);
        pause::set(root.as_path(), pause::Point::ReaderTake, move |_| {
            if first.swap(false, Ordering::SeqCst) {
                at_take.open();
                take.hold();
            }
        });
        let retry = retry.clone();
        pause::set(root.as_path(), pause::Point::Regrow, move |_| retry.open());
    }
    let request = needle_request(&root, None);
    let walked = walk_held_at(text_listing(&request, Box::new(tree::RealDirs)).unwrap(), after_first(1), walking.clone(), walk.clone());
    let mut running = searched_in(&producers, &request, walked, false, as_is(), true);
    for i in 0..PARALLEL_AFTER {
        assert_eq!(within("an item", running.next()).await.unwrap().unwrap().text, format!("needle {i}"));
    }
    walking.wait("the walk held as it lists the file after the head file");
    at_take.wait("the sole reader before its first file");

    let (other_dir, other) = self::root();
    fs::write(other.join("a.txt").as_path(), "needle\n").unwrap();
    let (reading, newcomer) = (latch(), latch());
    let open: Opener = {
        let (reading, newcomer) = (reading.clone(), newcomer.clone());
        Box::new(move |path| {
            reading.open();
            newcomer.hold();
            Ok(Box::new(File::open(LANE, path)?) as Box<dyn Read + Send>)
        })
    };
    let listing: Listing = Box::new(std::iter::once(Ok(Some(other.join("a.txt").as_path().to_path_buf()))));
    let arriving = tokio::spawn(drained(search_over(&producers, &needle_request(&other, None), listing, open)));
    until(&producers, "the newcomer waits for a slot", |c| c.waiting == 1).await;
    take.open();
    reading.wait("the newcomer admitted in the reader's place, held in its read");
    retry.wait("the scan at its retry for a reader");
    Yielded { producers, root, running, arriving, walk, newcomer, _dirs: (dir, other_dir) }
}

/// Once the newcomer that took the sole reader's place ends, the scan's retry takes the place again and the head
/// file's result arrives while the walk is still held.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_search_whose_readers_yielded_takes_a_place_again_while_its_walk_is_held() {
    let Yielded { producers, root, mut running, arriving, walk, newcomer, _dirs } = yielded().await;
    newcomer.open();
    assert_eq!(arriving.await.unwrap().len(), 1);
    let head = within("the head file's result", running.next()).await.unwrap().unwrap();
    assert_eq!(head.text, format!("needle {PARALLEL_AFTER}"));
    assert!(!walk.is_open(), "the walk is still held");
    walk.open();
    let rest: Vec<String> = drained(running).await.into_iter().map(|item| item.unwrap().text).collect();
    assert_eq!(rest, (PARALLEL_AFTER + 1..100).map(|i| format!("needle {i}")).collect::<Vec<_>>());
    settled(&producers, "every thread ended", ProducerCounts::default()).await;
    pause::clear(root.as_path());
}

/// A deadline that passes while the head file has no reader and the walk and the newcomer are both held is
/// answered: the timeout naming the head file, the search's last item.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_search_whose_readers_yielded_answers_its_deadline_with_everything_held() {
    let Yielded { producers, root, mut running, arriving, walk, newcomer, _dirs } = yielded().await;
    pause::expire(root.as_path());
    let answer = within("a terminal answer", running.next()).await.unwrap().unwrap_err();
    assert!(matches!(answer.kind, FsErrorKind::TimedOut), "{answer:?}");
    assert_eq!(answer.path.map(|path| path.as_path().to_path_buf()), Some(root.join(first_parallel()).as_path().to_path_buf()));
    assert!(within("the end after the timeout", running.next()).await.is_none());
    assert!(!walk.is_open() && !newcomer.is_open(), "answered with both still held");
    newcomer.open();
    walk.open();
    assert_eq!(arriving.await.unwrap().len(), 1);
    settled(&producers, "every thread ended", ProducerCounts::default()).await;
    pause::clear(root.as_path());
}

/// A stop that ends the scan's wait for its handoff after the stream's thread took it, before its answer: the scan
/// ends the window; the stream's thread, answering, finds it over, walks nothing, and the slot comes back as the
/// threads end, with no give-up (the grace is ten seconds).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_handoff_stopped_before_its_answer_ends_the_walk_without_a_give_up() {
    let (_dir, root) = root();
    numbered(&root, 60);
    let producers = Arc::new(Producers::new(scheduler(2, NODE_QUEUE, Duration::from_secs(10))));
    let (asked, answer, failed, scan, walking) = (latch(), latch(), latch(), latch(), latch());
    {
        let (asked, answer) = (asked.clone(), answer.clone());
        pause::set(root.as_path(), pause::Point::ServeParallel, move |_| {
            asked.open();
            answer.hold();
        });
        let (failed, scan) = (failed.clone(), scan.clone());
        pause::set(root.as_path(), pause::Point::StartAskFailed, move |_| {
            failed.open();
            scan.hold();
        });
        let walking = walking.clone();
        pause::set(root.as_path(), pause::Point::Walk, move |_| walking.open());
    }
    let mut stream = searched(&producers, &needle_request(&root, None), false, as_is(), true);
    for i in 0..PARALLEL_AFTER {
        assert_eq!(within("an item", stream.next()).await.unwrap().unwrap().text, format!("needle {i}"));
    }
    asked.wait("the stream's thread holding the handoff");
    drop(stream);
    failed.wait("the scan ending the window of its unanswered handoff");
    answer.open();
    walking.wait("the stream's thread walking into the ended window");
    scan.open();
    settled(&producers, "the slot back with no give-up", ProducerCounts::default()).await;
    assert_eq!(producers.lock().readers, 0);
    assert_eq!(producers.readers_started.load(Ordering::SeqCst), 0, "no reader started for a handoff not answered");
    pause::clear(root.as_path());
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_timeout_before_the_window_is_published_frees_the_slot_with_the_walk_held() {
    let (_dir, root) = root();
    numbered(&root, 60);
    let producers = Arc::new(Producers::new(scheduler(2, NODE_QUEUE, Duration::ZERO)));
    let (handed, publish, walking, walk) = (latch(), latch(), latch(), latch());
    {
        let (handed, publish) = (handed.clone(), publish.clone());
        pause::set(root.as_path(), pause::Point::StartHanded, move |_| {
            handed.open();
            publish.hold();
        });
    }
    let request = needle_request(&root, Some(Instant::now() + Duration::from_secs(3600)));
    let walked = walk_held_at(text_listing(&request, Box::new(tree::RealDirs)).unwrap(), after_first(1), walking.clone(), walk.clone());
    let mut stream = searched_in(&producers, &request, walked, false, as_is(), true);
    handed.wait("the handoff answered, the window not published");
    walking.wait("the walk in its listing call");
    for i in 0..PARALLEL_AFTER {
        assert_eq!(stream.next().await.unwrap().unwrap().text, format!("needle {i}"));
    }
    let timeout = stream.next().await.unwrap().unwrap_err();
    assert!(matches!(timeout.kind, FsErrorKind::TimedOut), "{timeout:?}");
    poll_until("the slot free with the walk still held", || {
        let counts = producers.counts();
        counts.live == 0 && counts.abandoned == 0 && counts.stalled > 0
    });
    assert!(!walk.is_open() && !publish.is_open());
    publish.open();
    walk.open();
    poll_until("the stalled count back to zero", || producers.counts() == ProducerCounts::default());
    drop(stream);
    pause::clear(root.as_path());
}

/// A file whose first read is held until `release` opens, `reading` opened once it is.
struct HeldRead {
    file: File,
    reading: Arc<Latch>,
    release: Arc<Latch>,
    first: bool,
}

impl Read for HeldRead {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if std::mem::take(&mut self.first) {
            self.reading.open();
            self.release.hold();
        }
        self.file.read(buf)
    }
}

/// The head file given its turn on time, its first read held across the deadline, returning its matching line: a
/// parallel search delivers exactly what one thread does, ending in the timeout naming the file.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_first_read_held_across_the_deadline_answers_as_one_thread_does() {
    let producers = Arc::new(Producers::new(scheduler(4, NODE_QUEUE, CLOSE_GRACE)));
    let mut answers = Vec::new();
    for parallel in [false, true] {
        let (_dir, root) = root();
        numbered(&root, 60);
        let (reading, release, granted) = (latch(), latch(), latch());
        if parallel {
            let (granted, head) = (granted.clone(), root.join(first_parallel()).as_path().to_path_buf());
            pause::set(root.as_path(), pause::Point::Granted, move |path| {
                if path == head {
                    granted.open();
                }
            });
        } else {
            granted.open();
        }
        let open: SharedOpener = {
            let (reading, release, held) = (reading.clone(), release.clone(), first_parallel());
            Arc::new(move |path: &Path| {
                let file = File::open(LANE, path)?;
                Ok(if path.file_name().is_some_and(|name| name == held.as_str()) {
                    Box::new(HeldRead { file, reading: reading.clone(), release: release.clone(), first: true }) as Box<dyn Read + Send>
                } else {
                    Box::new(file)
                })
            })
        };
        let stream = searched(&producers, &needle_request(&root, None), false, open, parallel);
        reading.wait("the head file's first read under way");
        granted.wait("the head file's turn given");
        pause::expire(root.as_path());
        release.open();
        answers.push(shown(&drained(stream).await));
        pause::clear(root.as_path());
    }
    assert_eq!(answers[1], answers[0]);
    // What one thread answers is the measure, whichever it is: the searcher fills its buffer before it reports a
    // line, so a file of one short line is read again, past the deadline, before the line is delivered.
    assert_eq!(answers[0].last(), Some(&format!("TimedOut {:?}", Some(first_parallel()))), "{} items", answers[0].len());
}

/// A file whose second read fails, opening `errored` as it does.
struct TornSignal {
    file: File,
    read: bool,
    errored: Arc<Latch>,
}

impl Read for TornSignal {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if std::mem::replace(&mut self.read, true) {
            self.errored.open();
            return Err(io::Error::other("torn"));
        }
        self.file.read(buf)
    }
}

/// A file read ahead that ended with a read error, whose turn comes after the deadline passed (between the scan's
/// check before the entry and the turn), is answered only with the timeout naming it: on one thread its first
/// read's check would have answered it so.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_failed_ahead_whose_turn_comes_late_answers_only_its_timeout() {
    let (_dir, root) = root();
    numbered(&root, 60);
    let torn = after_first(2);
    fs::write(root.join(&torn).as_path(), "x\n").unwrap();
    let producers = Arc::new(Producers::new(scheduler(4, NODE_QUEUE, CLOSE_GRACE)));
    let errored = latch();
    let open: SharedOpener = {
        let (errored, torn) = (errored.clone(), torn.clone());
        Arc::new(move |path: &Path| {
            let file = File::open(LANE, path)?;
            Ok(if path.file_name().is_some_and(|name| name == torn.as_str()) {
                Box::new(TornSignal { file, read: false, errored: errored.clone() }) as Box<dyn Read + Send>
            } else {
                Box::new(file)
            })
        })
    };
    {
        let (scope, head) = (root.as_path().to_path_buf(), root.join(&torn).as_path().to_path_buf());
        pause::set(root.as_path(), pause::Point::DeliverEntry, move |path| {
            if path == head {
                errored.hold();
                pause::expire(&scope);
            }
        });
    }
    let items = drained(searched(&producers, &needle_request(&root, None), false, open, true)).await;
    pause::clear(root.as_path());
    let mut expected: Vec<String> = (0..PARALLEL_AFTER + 2).map(|i| format!("f{i:03}.txt 1 1 1 {:?}", format!("needle {i}"))).collect();
    expected.push(format!("TimedOut {:?}", Some(torn)));
    assert_eq!(shown(&items), expected);
}

/// Waits until `f` holds, at most 10 s.
async fn eventually(mut f: impl FnMut() -> bool) -> bool {
    let until = Instant::now() + Duration::from_secs(10);
    while Instant::now() < until {
        if f() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    f()
}
/// The memory a search holds ahead of its consumer is its queue: at most [`QUEUE_BYTES`] (1,048,576) bytes of
/// matches' text and paths, or one match when one is larger, however long its line: a long line's preview is kept
/// whole. A consumer that stops reading without dropping the stream holds the producer there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_consumer_that_stops_reading_holds_the_producer_at_its_queue_bytes() {
    let (_dir, root) = root();
    // 300 matching lines of 80,208 bytes each: 207 grapheme clusters (200 of a letter and 200 combining marks), so
    // the whole line is its preview.
    let line = format!("needle {}\n", format!("e{}", "\u{301}".repeat(200)).repeat(200));
    std::fs::write(root.join("a.txt").as_path(), line.repeat(300)).unwrap();
    let producers = Arc::new(Producers::new(scheduler(16, NODE_QUEUE, Duration::from_secs(30))));
    let mut stream = searched(&producers, &needle_request(&root, None), false, as_is(), true);
    let first = stream.next().await.unwrap().unwrap();
    assert_eq!(first.text, format!("{}{LONG_LINE_MARK}", &line[..line.len() - 1]), "the preview is not cut short");
    let fits = QUEUE_BYTES / first.weight();
    let found = || probe::search(root.as_path()).found;
    assert!(eventually(|| found() == fits as u64 + 1).await, "found {}", found());
    assert!(eventually(|| pause::parked(root.as_path()) >= 1).await, "producer did not park on full queue");
    assert_eq!(found(), fits as u64 + 1, "the producer waits while the queue's bytes are taken");
    let mut queued_bytes = 0;
    for _ in 0..fits {
        let item = stream.next().await.unwrap().unwrap();
        assert_eq!(item.text, first.text);
        queued_bytes += item.weight();
    }
    assert!(queued_bytes <= QUEUE_BYTES, "{queued_bytes}");
    within("close stops the parked producer", stream.close()).await;
    assert_eq!(producers.counts(), ProducerCounts::default(), "close returns once the producer has ended, not given up");
    assert_eq!(probe::search(root.as_path()).live, 0, "close returns once the producer has ended");

    // A preview larger than the whole queue's bytes (1,200,008 bytes in 8 clusters) is queued whole, alone.
    let (_other, root) = self::root();
    let line = format!("needle {}", format!("e{}", "\u{301}".repeat(600_000)));
    assert!(line.len() > QUEUE_BYTES);
    std::fs::write(root.join("b.txt").as_path(), format!("{line}\n{line}\n")).unwrap();
    let mut stream = searched(&producers, &needle_request(&root, None), false, as_is(), true);
    for _ in 0..2 {
        let item = within("a match larger than the queue", stream.next()).await.unwrap().unwrap();
        assert_eq!(item.text, format!("{line}{LONG_LINE_MARK}"));
    }
    assert!(within("the search's end", stream.next()).await.is_none());
    within("close returns once the producer has ended", stream.close()).await;
    assert_eq!(producers.counts(), ProducerCounts::default());
}
/// A file of 1 GiB with no match is read in checked chunks: a stop or a deadline that arrives mid-file ends the
/// search at the next chunk.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_or_a_deadline_mid_file_ends_the_search_of_a_huge_file() {
    let (_dir, root) = root();
    let producers = Arc::new(Producers::new(scheduler(16, NODE_QUEUE, Duration::from_secs(30))));
    // Pause mid-file so the stop is armed before the in-flight read returns, making the chunk bound exact.
    struct Paused {
        inner: Box<dyn Read + Send>,
        read: Arc<AtomicU64>,
        reached: Option<oneshot::Sender<()>>,
        release: std::sync::mpsc::Receiver<()>,
    }
    impl Read for Paused {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.read.load(Ordering::SeqCst) >= 16 << 20
                && let Some(reached) = self.reached.take()
            {
                let _ = reached.send(());
                let _ = self.release.recv();
            }
            self.inner.read(buf)
        }
    }
    let (listing, open, read) = one_gib_file(&root);
    let (reached_tx, reached_rx) = oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let paused_read = read.clone();
    let paused_state = Mutex::new(Some((reached_tx, release_rx)));
    let open: Opener = Box::new(move |path| {
        let (reached, release) = paused_state.lock().unwrap().take().expect("one open");
        Ok(Box::new(Paused { inner: open(path)?, read: paused_read.clone(), reached: Some(reached), release }) as Box<dyn Read + Send>)
    });
    let mut stream = search_over(&producers, &needle_request(&root, None), listing, open);
    within("16 MiB read", reached_rx).await.unwrap();
    let before_close = read.load(Ordering::SeqCst);
    {
        let close = stream.close();
        let mut close = std::pin::pin!(close);
        let polled = close.as_mut().poll(&mut std::task::Context::from_waker(std::task::Waker::noop()));
        assert!(polled.is_pending(), "close waits for the in-flight read");
        drop(release_tx);
        within("the stop ends the producer", close).await;
    }
    assert_eq!(producers.counts(), ProducerCounts::default(), "the stop is seen at the next read, not given up");
    let at_close = read.load(Ordering::SeqCst);
    assert!(at_close <= before_close + READ_CHUNK as u64, "read {} bytes past stop", at_close - before_close);
    assert_eq!(probe::search(root.as_path()).live, 0);
    assert_eq!(read.load(Ordering::SeqCst), at_close, "nothing is read after close returns");
    assert!(at_close < GIB);

    // The file's first read returns once the deadline has passed, so the deadline arrives mid-file however slowly the
    // search started.
    struct Held(Box<dyn Read + Send>, Instant);
    impl Read for Held {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            std::thread::sleep(self.1.saturating_duration_since(Instant::now()));
            self.0.read(buf)
        }
    }
    let (listing, open, read) = one_gib_file(&root);
    let deadline = Instant::now() + Duration::from_secs(2);
    let open: Opener = Box::new(move |path| Ok(Box::new(Held(open(path)?, deadline)) as Box<dyn Read + Send>));
    let mut stream = search_over(&producers, &needle_request(&root, Some(deadline)), listing, open);
    let err = stream.next().await.unwrap().unwrap_err();
    assert!(matches!(err.kind, FsErrorKind::TimedOut), "{err:?}");
    assert_eq!(err.path.map(|p| p.as_path().to_path_buf()), Some(root.join("big.txt").as_path().to_path_buf()), "the cut file is named");
    assert!(stream.next().await.is_none());
    within("close after deadline", stream.close()).await;
    assert_eq!(producers.counts(), ProducerCounts::default());
    assert!(read.load(Ordering::SeqCst) < GIB);
    assert_eq!(probe::search(root.as_path()).live, 0);

    // Dropping the stream stops the producer without waiting for it: it ends at its next read.
    let (listing, open, read) = one_gib_file(&root);
    let stream = search_over(&producers, &needle_request(&root, None), listing, open);
    assert!(eventually(|| read.load(Ordering::SeqCst) >= 16 << 20).await);
    drop(stream);
    until(&producers, "the dropped stream's producer ends at its next read", |c| c == ProducerCounts::default()).await;
    assert_eq!(probe::search(root.as_path()).live, 0);
    assert!(read.load(Ordering::SeqCst) < GIB);
}
/// Waits until `test` holds of `producers`' counts, at most 10 s.
async fn until(producers: &Producers, what: &str, test: impl Fn(ProducerCounts) -> bool) {
    let wait = async {
        loop {
            let changed = producers.changed.notified();
            let mut changed = std::pin::pin!(changed);
            changed.as_mut().enable();
            if test(producers.counts()) {
                return;
            }
            changed.await;
        }
    };
    if tokio::time::timeout(Duration::from_secs(10), wait).await.is_err() {
        panic!("{what} within 10 s: {:?}", producers.counts());
    }
}
/// `wait`'s outcome, at most 10 s.
async fn within<T>(what: &str, wait: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(10), wait).await.unwrap_or_else(|_| panic!("{what} within 10 s"))
}
/// Node's scheduler with `total` searches at once and no interactive reserve, `queue` waiting places, its other
/// defaults (the bulk limit 2 within `total`, the priority reserve of `queue`, the AIMD target and step), and a
/// cancel grace of `grace`.
fn scheduler(total: usize, queue: usize, grace: Duration) -> SchedulerConfig {
    SchedulerConfig {
        total,
        per_stream: total,
        interactive_reserve: 0,
        bulk: 2.min(total),
        queue,
        priority_reserve: if queue <= 1 { 0 } else { queue.div_ceil(8).clamp(1, 64).min(queue - 1) },
        aimd_target: Duration::from_millis(250),
        aimd_increase_every: 8,
        grace,
        local: MAX_LOCAL_PRODUCERS,
        stuck_per_volume: MAX_STUCK_PER_VOLUME,
        stuck_total: MAX_STUCK_TOTAL,
    }
}
/// A directory read that never returns: the deadline answers at once, and `close` waits its grace, then gives the
/// thread up: its slot is free, and it is counted as stalled until its read returns.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_directory_read_that_never_returns_is_given_up_after_the_grace() {
    let (_dir, root) = root();
    let producers = Arc::new(Producers::new(scheduler(16, NODE_QUEUE, CLOSE_GRACE)));
    let (listing, release, in_read) = hung_listing();
    let mut stream = search_over(&producers, &needle_request(&root, Some(Instant::now() + Duration::from_secs(3600))), listing, no_files());
    // A producer the deadline finds not yet started never starts, and `close` has nothing to wait for: the deadline
    // passes only once the producer is in its read.
    let _ = within("the producer in its read", in_read).await;
    pause::expire_stream(root.as_path());
    let err = within("the deadline does not wait for the walk", stream.next()).await.unwrap().unwrap_err();
    assert!(matches!(err.kind, FsErrorKind::TimedOut) && err.path.is_none(), "{err:?}");
    let closing = Instant::now();
    within("close gives up after the grace", stream.close()).await;
    assert!(closing.elapsed() >= CLOSE_GRACE, "{:?}", closing.elapsed());
    assert_eq!(producers.counts(), ProducerCounts { stalled: 1, ..Default::default() }, "given up, still in its read, no slot");
    drop(release);
    settled(&producers, "the given-up thread ends once its read returns", ProducerCounts::default()).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_producer_its_stream_lets_go_of_is_counted_until_it_ends_or_is_given_up() {
    let (_dir, root) = root();
    let producers = Arc::new(Producers::new(scheduler(16, NODE_QUEUE, CLOSE_GRACE)));
    let mut released = Vec::new();
    let mut search = async || {
        let (listing, release, in_read) = hung_listing();
        released.push(release);
        let stream = search_over(&producers, &needle_request(&root, None), listing, no_files());
        let _ = within("the producer in its read", in_read).await;
        stream
    };
    let mut closed = search().await;
    closed.close().await;
    assert_eq!(producers.counts(), ProducerCounts { stalled: 1, ..Default::default() }, "a close that waited out its grace");
    let mut cut = search().await;
    {
        let close = cut.close();
        let mut close = std::pin::pin!(close);
        let polled = close.as_mut().poll(&mut std::task::Context::from_waker(std::task::Waker::noop()));
        assert!(polled.is_pending(), "the close waits for its producer");
    }
    assert_eq!(producers.counts(), ProducerCounts { live: 1, abandoned: 1, waiting: 0, stalled: 1 }, "a close its caller dropped");
    drop(search().await);
    assert_eq!(producers.counts(), ProducerCounts { live: 2, abandoned: 2, waiting: 0, stalled: 1 }, "a dropped stream");
    until(&producers, "the canceller gives both up after the grace", |c| c == ProducerCounts { stalled: 3, ..Default::default() }).await;
    drop(released);
    settled(&producers, "every producer ends once its read returns", ProducerCounts::default()).await;
    drop((closed, cut));
}
/// Waits until `producers`' counts are `want`, at most 10 s, woken at each change of the counts and at each end a
/// test can see ([`probe::changed`]): a given-up producer's end changes no count the scheduler keeps and is reported
/// to no one, so it is seen there.
async fn settled(producers: &Producers, what: &str, want: ProducerCounts) {
    let wait = async {
        loop {
            let ended = probe::changed().notified();
            let mut ended = std::pin::pin!(ended);
            ended.as_mut().enable();
            let changed = producers.changed.notified();
            let mut changed = std::pin::pin!(changed);
            changed.as_mut().enable();
            if producers.counts() == want {
                return;
            }
            tokio::select! {
                () = ended => {}
                () = changed => {}
            }
        }
    };
    if tokio::time::timeout(Duration::from_secs(10), wait).await.is_err() {
        panic!("{what} within 10 s: {:?}", producers.counts());
    }
}
/// Waits until the searches of `root` whose scan is alive are `live`, at most 10 s.
async fn until_live(root: &AbsPath, live: u64) {
    let wait = async {
        loop {
            let changed = probe::changed().notified();
            let mut changed = std::pin::pin!(changed);
            changed.as_mut().enable();
            if probe::search(root.as_path()).live == live {
                return;
            }
            changed.await;
        }
    };
    within("the scans' end", wait).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ten_thousand_reads_that_ignore_the_cancel_hold_eight_threads_and_spare_other_volumes() {
    let (_dir, root) = root();
    let file = root.join("a.txt").as_path().to_path_buf();
    std::fs::write(&file, "needle\n").unwrap();
    let producers = Arc::new(Producers::new(scheduler(1, NODE_QUEUE, Duration::ZERO)));
    let mut held = Vec::new();
    let mut refusals = 0;
    for n in 0..10_000 {
        let (listing, release, in_read, gone) = hung_listing_gone();
        let mut stream = search_over(&producers, &needle_request(&root, None), listing, no_files());
        if n < MAX_STUCK_PER_VOLUME {
            let _ = within("a stuck search in its read", in_read).await;
            stream.close().await;
            held.push((release, gone));
        } else {
            let refusal = within("a refusal", stream.next()).await;
            let stalled = FsErrorKind::CancelStalled { search: CONTENT.to_owned(), grace_ms: 0 };
            assert!(matches!(&refusal, Some(Err(FsError { kind, path: None, .. })) if *kind == stalled), "{refusal:?}");
            assert!(within("the refused stream's end", stream.next()).await.is_none());
            refusals += 1;
        }
        assert!(producers.counts().stalled <= MAX_STUCK_PER_VOLUME);
    }
    assert_eq!(refusals, 10_000 - MAX_STUCK_PER_VOLUME);
    assert_eq!(producers.counts(), ProducerCounts { stalled: MAX_STUCK_PER_VOLUME, ..Default::default() });
    until_live(&root, 0).await;
    // Another volume answers.
    let (listing, open) = one_file(&file);
    let mut other = search_over(&producers, &needle_request(&other_volume(), None), listing, open);
    let hit = within("the other volume's match", other.next()).await.unwrap().unwrap();
    assert_eq!((hit.path.as_path(), hit.line), (file.as_path(), 1));
    assert!(within("the other volume's end", other.next()).await.is_none());
    other.close().await;
    // A late return.
    let before = producers.counts();
    let changed = producers.changed.notified();
    let mut changed = std::pin::pin!(changed);
    changed.as_mut().enable();
    let (release, gone) = held.pop().unwrap();
    drop(release);
    let _ = within("the released thread's end", gone).await;
    // Its volume's mark went with it, and no count the scheduler keeps moved.
    settled(&producers, "the released thread's mark", ProducerCounts { stalled: MAX_STUCK_PER_VOLUME - 1, ..before }).await;
    let polled = changed.as_mut().poll(&mut std::task::Context::from_waker(std::task::Waker::noop()));
    assert!(polled.is_pending(), "a given-up thread's end notifies the scheduler's waiters of nothing");
    let (listing, open) = one_file(&file);
    let mut again = search_over(&producers, &needle_request(&root, None), listing, open);
    assert!(within("the volume's search again", again.next()).await.unwrap().is_ok());
    again.close().await;
    drop(held);
    settled(&producers, "every given-up thread's end", ProducerCounts::default()).await;
}
/// A walk whose first step never returns until the sender is dropped, counted in `reads`; the receiver ends once the
/// producer is in that step.
fn stuck_listing(reads: &Arc<StuckReads>) -> (Listing, std::sync::mpsc::Sender<()>, oneshot::Receiver<()>) {
    struct Stuck {
        reads: Arc<StuckReads>,
        hung: Mutex<(std::sync::mpsc::Receiver<()>, Option<oneshot::Sender<()>>)>,
    }
    impl Iterator for Stuck {
        type Item = Result<Option<PathBuf>, FsError>;
        fn next(&mut self) -> Option<Self::Item> {
            let hung = self.hung.get_mut().unwrap();
            self.reads.in_read.fetch_add(1, Ordering::SeqCst);
            if let Some(entered) = hung.1.take() {
                let _ = entered.send(());
            }
            let _ = hung.0.recv();
            self.reads.in_read.fetch_sub(1, Ordering::SeqCst);
            None
        }
    }
    impl Drop for Stuck {
        fn drop(&mut self) {
            if std::thread::current().name() == Some("easyhub-fs-stream") {
                self.reads.started.fetch_add(1, Ordering::SeqCst);
            }
        }
    }
    let (release, hung) = std::sync::mpsc::channel::<()>();
    let (entered, in_read) = oneshot::channel::<()>();
    (Box::new(Stuck { reads: reads.clone(), hung: Mutex::new((hung, Some(entered))) }), release, in_read)
}
/// Answers each of `streams` as a caller with a deadline does: its first item, or, once its producer is stuck in its
/// read, nothing; then closes it (a stuck one is given up after the grace). How many were refused with Node's stalled
/// answer, the others having been stuck.
async fn answer_or_give_up(streams: Vec<(Box<dyn EventSource<Result<SearchMatch, FsError>>>, oneshot::Receiver<()>)>) -> usize {
    let mut searches = tokio::task::JoinSet::new();
    for (mut stream, mut in_read) in streams {
        searches.spawn(async move {
            // A producer refused before its read drops the listing, and with it the read's signal, unsent.
            let first = tokio::select! {
                item = stream.next() => Some(item),
                entered = &mut in_read => match entered {
                    Ok(()) => None,
                    Err(_) => Some(stream.next().await),
                },
            };
            stream.close().await;
            match first {
                None => false,
                Some(Some(Err(FsError { kind: FsErrorKind::CancelStalled { .. }, path: None, .. }))) => true,
                other => panic!("{other:?}"),
            }
        });
    }
    let all = async {
        let mut refused = 0;
        while let Some(answered) = searches.join_next().await {
            refused += usize::from(answered.unwrap());
        }
        refused
    };
    tokio::time::timeout(Duration::from_secs(60), all).await.expect("every search answered or given up within 60 s")
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ten_thousand_searches_queued_on_a_volume_whose_reads_never_return_strand_at_most_the_stated_bound() {
    const SEARCHES: usize = 10_000;
    const AT_ONCE: usize = 2;
    let (_dir, root) = root();
    let config = scheduler(AT_ONCE, SEARCHES, Duration::from_millis(10));
    let producers = Arc::new(Producers::new(config));
    let reads = Arc::new(StuckReads::default());
    let mut releases = Vec::new();
    let streams: Vec<_> = (0..SEARCHES)
        .map(|_| {
            let (listing, release, in_read) = stuck_listing(&reads);
            releases.push(release);
            (search_over(&producers, &needle_request(&root, None), listing, no_files()), in_read)
        })
        .collect();
    assert_eq!(producers.counts(), ProducerCounts { live: AT_ONCE, waiting: SEARCHES - AT_ONCE, ..Default::default() }, "all queued");
    let refused = answer_or_give_up(streams).await;
    let stranded = producers.counts().stalled;
    assert_eq!(producers.counts(), ProducerCounts { stalled: stranded, ..Default::default() });
    assert!(eventually(|| reads.in_read.load(Ordering::SeqCst) == stranded).await, "each given-up thread is in its read");
    assert!((MAX_STUCK_PER_VOLUME..=MAX_STUCK_PER_VOLUME - 1 + AT_ONCE).contains(&stranded), "{stranded} stranded");
    assert!(stranded <= config.max_stranded_per_volume());
    assert_eq!(refused, SEARCHES - stranded);
    drop(releases);
    settled(&producers, "every stranded thread ends once its read returns", ProducerCounts::default()).await;
    assert!(eventually(|| reads.started.load(Ordering::SeqCst) >= stranded).await);
    let started = reads.started.load(Ordering::SeqCst);
    assert!(started - stranded <= AT_ONCE, "{started} started: a refused search starts no thread unless admitted before the bound");
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nine_running_searches_that_stall_at_once_strand_at_most_the_stated_bound() {
    const AT_ONCE: usize = 9;
    const QUEUED: usize = 1_000;
    let (_dir, root) = root();
    let config = scheduler(AT_ONCE, NODE_QUEUE, Duration::ZERO);
    let producers = Arc::new(Producers::new(config));
    let reads = Arc::new(StuckReads::default());
    let mut releases = Vec::new();
    let mut search = || {
        let (listing, release, in_read) = stuck_listing(&reads);
        releases.push(release);
        (search_over(&producers, &needle_request(&root, None), listing, no_files()), in_read)
    };
    let mut running = Vec::new();
    for _ in 0..AT_ONCE {
        let (stream, in_read) = search();
        within("a running search in its read", in_read).await.unwrap();
        running.push(stream);
    }
    let queued: Vec<_> = (0..QUEUED).map(|_| search()).collect();
    assert_eq!(producers.counts(), ProducerCounts { live: AT_ONCE, waiting: QUEUED, ..Default::default() });
    // Their callers let go of all nine at once; the canceller gives them up together.
    drop(running);
    let refused = answer_or_give_up(queued).await;
    until(&producers, "the nine given up", |c| c.live == 0).await;
    let stranded = producers.counts().stalled;
    assert_eq!(producers.counts(), ProducerCounts { stalled: stranded, ..Default::default() });
    // A thread given up as it was admitted reaches its read a moment after it is counted.
    assert!(eventually(|| reads.in_read.load(Ordering::SeqCst) == stranded).await, "each given-up thread is in its read");
    assert!((AT_ONCE..=MAX_STUCK_PER_VOLUME - 1 + AT_ONCE).contains(&stranded), "{stranded} stranded");
    assert!(stranded <= config.max_stranded_per_volume());
    assert_eq!(refused, QUEUED - (stranded - AT_ONCE));
    let (listing, release, _) = stuck_listing(&reads);
    let mut after = search_over(&producers, &needle_request(&root, None), listing, no_files());
    assert!(matches!(within("a search made after", after.next()).await, Some(Err(FsError { kind: FsErrorKind::CancelStalled { .. }, .. }))));
    drop((after, release, releases));
    settled(&producers, "every stranded thread ends once its read returns", ProducerCounts::default()).await;
    assert!(eventually(|| reads.started.load(Ordering::SeqCst) >= stranded).await);
    let started = reads.started.load(Ordering::SeqCst);
    assert!(started - stranded <= AT_ONCE, "{started} started: a refused search starts no thread unless admitted before the bound");
}
impl Produce<SearchMatch> for OnVolume {
    fn run(self: Box<Self>, out: Out<SearchMatch>, hold: Hold) {
        if let Err(Some(refusal)) = hold.ticket.read_on(self.volume) {
            out.send(Err(FsError::new(refusal, None)));
            return;
        }
        if let Some((release, entered)) = self.held {
            let _ = entered.send(());
            let _ = release.recv();
        }
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn three_stalled_volumes_reach_the_process_wide_bound_and_refuse_every_volume() {
    let (_dir, root) = root();
    let config = scheduler(16, NODE_QUEUE, Duration::ZERO);
    let producers = Arc::new(Producers::new(config));
    let make = |volume: &'static str, held| {
        let origin = Origin::new(Some(SearchClass::Interactive), root.as_path(), CONTENT);
        streamed(&producers, Box::new(OnVolume { volume, held }), Deadline::default(), origin, false)
    };
    let mut releases = Vec::new();
    let mut stall = async |volume: &'static str| {
        let (release, hung) = std::sync::mpsc::channel::<()>();
        let (entered, in_read) = oneshot::channel::<()>();
        let mut stream = make(volume, Some((hung, entered)));
        within("a stalled read", in_read).await.unwrap();
        stream.close().await;
        releases.push((volume, release));
    };
    for (volume, stalls) in [("a", MAX_STUCK_PER_VOLUME), ("b", MAX_STUCK_PER_VOLUME), ("c", MAX_STUCK_PER_VOLUME - 1)] {
        for _ in 0..stalls {
            stall(volume).await;
        }
    }
    assert_eq!(MAX_STUCK_TOTAL, 3 * MAX_STUCK_PER_VOLUME);
    assert_eq!(producers.counts(), ProducerCounts { stalled: MAX_STUCK_TOTAL - 1, ..Default::default() });
    let refused = async |volume: &'static str| {
        let before = producers.counts();
        let mut stream = make(volume, None);
        let first = within("the search's answer", stream.next()).await;
        stream.close().await;
        // With no grace, a close that finds the answering thread not yet ended gives it up, and it is counted
        // against the bounds until it ends a moment later.
        settled(&producers, "the answering thread ends", before).await;
        match first {
            None => false,
            Some(Err(FsError { kind: FsErrorKind::CancelStalled { .. }, path: None, .. })) => true,
            other => panic!("{other:?}"),
        }
    };
    assert!(!refused("d").await, "a fourth volume under the process-wide bound");
    assert!(!refused("c").await, "the third, under its bound");
    assert!(refused("a").await, "a volume at its bound");
    stall("c").await;
    assert_eq!(producers.counts().stalled, MAX_STUCK_TOTAL);
    assert!(MAX_STUCK_TOTAL <= config.max_stranded_total());
    assert!(refused("d").await, "a fourth volume at the process-wide bound");
    assert!(refused("c").await, "the third at the process-wide bound");
    let at = releases.iter().position(|(volume, _)| *volume == "b").unwrap();
    drop(releases.remove(at));
    settled(&producers, "one stuck read returns", ProducerCounts { stalled: MAX_STUCK_TOTAL - 1, ..Default::default() }).await;
    assert!(!refused("d").await, "the fourth again");
    assert!(!refused("b").await, "the volume whose read returned");
    drop(releases);
    settled(&producers, "every given-up thread ends", ProducerCounts::default()).await;
}
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reads_stalled_under_a_junction_are_charged_to_the_volume_it_leads_to() {
    let (_dir, root) = root();
    let Some(other) = folder_on_another_volume(root.as_path()) else {
        eprintln!("skipped: no second fixed volume");
        return;
    };
    let target = AbsPath::new(crate::pathguard::canonical(LANE, other.path()).unwrap()).unwrap();
    let junction = root.join("j");
    let made = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(junction.as_path()).arg(target.as_path()).output().unwrap();
    assert!(made.status.success(), "{made:?}");
    let parent_file = root.join("a.txt").as_path().to_path_buf();
    let target_file = target.join("b.txt").as_path().to_path_buf();
    std::fs::write(&parent_file, "needle\n").unwrap();
    std::fs::write(&target_file, "needle\n").unwrap();
    let producers = Arc::new(Producers::new(scheduler(16, NODE_QUEUE, Duration::ZERO)));
    let reads = Arc::new(StuckReads::default());
    let mut releases = Vec::new();
    for _ in 0..MAX_STUCK_PER_VOLUME {
        let (listing, release, in_read) = stuck_listing(&reads);
        releases.push(release);
        let mut stream = search_over(&producers, &needle_request(&junction, None), listing, no_files());
        within("a search through the junction in its read", in_read).await.unwrap();
        stream.close().await;
    }
    assert_eq!(producers.counts(), ProducerCounts { stalled: MAX_STUCK_PER_VOLUME, ..Default::default() });
    let first = |root: &AbsPath, file: &Path| {
        let (listing, open) = one_file(file);
        search_over(&producers, &needle_request(root, None), listing, open)
    };
    let mut parent = first(&root, parent_file.as_path());
    let hit = within("the parent's match", parent.next()).await.unwrap().unwrap();
    assert_eq!(hit.path.as_path(), parent_file.as_path());
    parent.close().await;
    for (root, file) in [(&target, &target_file), (&junction, &target_file)] {
        let mut refused = first(root, file.as_path());
        let answer = within("a search on the junction's volume", refused.next()).await;
        assert!(matches!(&answer, Some(Err(FsError { kind: FsErrorKind::CancelStalled { .. }, path: None, .. }))), "{root:?}: {answer:?}");
        refused.close().await;
    }
    let healthy = root.join("healthy");
    std::fs::create_dir(healthy.as_path()).unwrap();
    std::fs::write(healthy.join("b.txt").as_path(), "needle\n").unwrap();
    std::fs::remove_dir(junction.as_path()).unwrap();
    let made = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(junction.as_path()).arg(healthy.as_path()).output().unwrap();
    assert!(made.status.success(), "{made:?}");
    let through = junction.join("b.txt").as_path().to_path_buf();
    let mut served = first(&junction, through.as_path());
    let hit = within("the retargeted junction's match", served.next()).await;
    assert!(matches!(&hit, Some(Ok(m)) if m.path.as_path() == through.as_path()), "{hit:?}");
    served.close().await;
    drop(releases);
    settled(&producers, "every given-up thread ends", ProducerCounts::default()).await;
    std::fs::remove_dir(junction.as_path()).unwrap();
}
/// A file that tells whether anything opened it: on Windows under a batch oplock, which an open breaks (the open then
/// waits until the oplock is let go of); on Unix a FIFO with no writer, whose open for reading waits for one, which a
/// writer's non-blocking open then finds.
struct Tripwire {
    #[cfg(unix)]
    path: PathBuf,
    #[cfg(windows)]
    hold: deadline_script::OplockHold,
}
impl Tripwire {
    fn new(path: PathBuf) -> Self {
        #[cfg(windows)]
        let tripwire = {
            std::fs::write(&path, "").unwrap();
            Self { hold: deadline_script::OplockHold::new(&path).unwrap() }
        };
        #[cfg(unix)]
        let tripwire = {
            let name = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
            // SAFETY: a NUL-terminated path.
            assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0, "{}", io::Error::last_os_error());
            Self { path }
        };
        tripwire
    }

    fn opened(&self) -> bool {
        #[cfg(windows)]
        return self.hold.wait_broken(Duration::ZERO);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(&self.path).is_ok()
        }
    }
}
/// A deep list's walk stops at its depth and at the folders it leaves unread: the folders read are the root and the
/// one folder of depth 1, whatever lies in the noise folder, the dotted folder and below depth 2.
#[test]
fn a_depth_bounded_walk_reads_no_folder_it_cannot_list_from() {
    let (_dir, root) = root();
    let chain = |top: &str| root.join(top).as_path().join("a/b/c/d/e/f/g/h/i/j/k/l/m/n/o/p");
    for dir in [chain("node_modules"), chain(".hidden"), chain("src/too/deep"), root.join("src/ok").as_path().to_path_buf()] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let reads = Arc::new(AtomicUsize::new(0));
    let descent = easyhub_core_api::domain::fs::Descent { max_depth: Some(2), bare: vec!["node_modules".into()], bare_dotted: true, guard: None };
    let request = WalkRequest { descent, ..listing_request(&root, Vec::new()) };
    let request = WalkRequest { include_hidden: true, respect_ignore: false, ..request };
    let listed: Vec<PathBuf> = walking(&request, Box::new(Reads(reads.clone()))).unwrap().walk.map(|e| e.unwrap().path).collect();
    let rel: Vec<String> = listed.iter().map(|p| p.strip_prefix(root.as_path()).unwrap().to_string_lossy().replace('\\', "/")).collect();
    assert_eq!(rel, ["", ".hidden", "node_modules", "src", "src/ok", "src/too"]);
    // root, then `src` (`.hidden` and `node_modules` are bare, `src/ok` and `src/too` lie at the depth).
    assert_eq!(reads.load(Ordering::SeqCst), 2);
}
/// A name rule's walk reads no folder the rule fails (one inside a noise folder, or a dotted one, that the name does not
/// match), where the same walk without the rule reads them all; a rule that does not compile is the walk's error.
#[test]
fn a_guarded_walk_reads_no_folder_the_name_rule_fails_and_a_bad_rule_is_an_error() {
    let (_dir, root) = root();
    for dir in ["node_modules/pkg/deep", "node_modules/foo/inner", ".dot/sub", "src/foo/in", "src/other"] {
        std::fs::create_dir_all(root.join(dir).as_path()).unwrap();
    }
    let rule = easyhub_core_api::domain::fs::NameGuard { fragment: Some("foo".into()), noise: vec!["node_modules".into()], dotted: true, ..Default::default() };
    let count = |guard: Option<easyhub_core_api::domain::fs::NameGuard>| {
        let reads = Arc::new(AtomicUsize::new(0));
        let descent = easyhub_core_api::domain::fs::Descent { guard, ..Default::default() };
        let request = WalkRequest { descent, include_hidden: true, respect_ignore: false, ..listing_request(&root, Vec::new()) };
        walking(&request, Box::new(Reads(reads.clone()))).unwrap().walk.for_each(|e| drop(e.unwrap()));
        reads.load(Ordering::SeqCst)
    };
    // All twelve folders, the root included.
    assert_eq!(count(None), 12);
    // `node_modules/pkg`, `node_modules/foo/inner` (inside noise, no match) and `.dot` fail and stay unread.
    assert_eq!(count(Some(rule)), 7);
    let bad = easyhub_core_api::domain::fs::NameGuard { whole: Some("(".into()), ..Default::default() };
    let request =
        WalkRequest { descent: easyhub_core_api::domain::fs::Descent { guard: Some(bad), ..Default::default() }, ..listing_request(&root, Vec::new()) };
    assert!(matches!(walking(&request, Box::new(tree::RealDirs)), Err(e) if matches!(e.kind, FsErrorKind::InvalidPattern { .. })));
}
/// A walk that requires no repository honours a `.gitignore` outside one (Node's fuzzy inventory, `--no-require-git`).
#[test]
fn a_walk_that_requires_no_repository_honours_a_gitignore_outside_one() {
    let (_dir, root) = root();
    std::fs::write(root.join(".gitignore").as_path(), "*.log\n").unwrap();
    std::fs::write(root.join("a.txt").as_path(), "").unwrap();
    std::fs::write(root.join("b.log").as_path(), "").unwrap();
    let request = WalkRequest { include_hidden: true, require_git: false, ..listing_request(&root, Vec::new()) };
    let listed: Vec<PathBuf> = walking(&request, Box::new(tree::RealDirs)).unwrap().walk.map(|e| e.unwrap().path).collect();
    let rel: Vec<String> = listed.iter().map(|p| p.strip_prefix(root.as_path()).unwrap().to_string_lossy().replace('\\', "/")).collect();
    assert_eq!(rel, ["", ".gitignore", "a.txt"]);
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn excluded_children_are_never_listed_typed_or_opened() {
    let (_dir, root) = root();
    let files = [
        ("a.txt", "needle\n"),
        ("b/c.txt", "needle\n"),
        ("z/d.txt", "needle\n"),
        (".h/e.txt", "needle\n"),
        ("q/f.txt", "needle\n"),
        ("dead/g.txt", "needle\n"),
        (".ignore", "q\ndead/\n"),
    ];
    for (path, text) in files {
        let path = root.join(path).as_path().to_path_buf();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
    }
    let gated: Vec<PathBuf> = ["z", ".h", "q", "dead"].iter().map(|name| root.join(name).as_path().to_path_buf()).collect();
    let tripwires: Vec<Tripwire> = gated.iter().map(|child| Tripwire::new(child.join(".ignore"))).collect();
    let dead = root.join("dead").as_path().to_path_buf();
    // The mount table names `dead` a mount point (on Unix by its canonical path, as the kernel's table does).
    #[cfg(unix)]
    let point = std::fs::canonicalize(&dead).unwrap();
    #[cfg(not(unix))]
    let point = dead.clone();
    let table = || -> MountTable {
        let point = point.clone();
        Box::new(move || Some(vec![(point.clone(), "dead".to_owned())]))
    };
    let calls = Arc::new(AtomicUsize::new(0));
    let release = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
    let gate = || Box::new(Gated { gated: gated.clone(), untyped: vec![dead.clone()], calls: calls.clone(), release: release.clone() });
    let producers = Arc::new(Producers::new(scheduler(4, NODE_QUEUE, CLOSE_GRACE)));

    let request = SearchRequest { exclude_globs: vec!["z".into()], include_hidden: false, respect_ignore: true, ..needle_request(&root, None) };
    let opened = Arc::new(AtomicUsize::new(0));
    let (counted, excluded) = (opened.clone(), gated.clone());
    let open: Opener = Box::new(move |path| {
        if excluded.iter().any(|gated| path.starts_with(gated)) {
            counted.fetch_add(1, Ordering::SeqCst);
        }
        Ok(Box::new(File::open(LANE, path)?) as Box<dyn Read + Send>)
    });
    let walked = text_listing(&request, gate()).unwrap();
    locked(&walked.volumes).table = table();
    let mut search = search_with(&producers, &request, walked, open);
    let mut found = Vec::new();
    while let Some(hit) = within("the search's matches", search.next()).await {
        found.push(hit.unwrap().path);
    }
    search.close().await;
    let expected: Vec<PathBuf> = ["a.txt", "b/c.txt"].iter().map(|p| root.join(p).as_path().to_path_buf()).collect();
    assert_eq!(found.iter().map(|p| p.as_path().to_path_buf()).collect::<Vec<_>>(), expected);

    let prune = vec![root.join("z")];
    let origin = Origin::new(None, root.as_path(), "file inventory");
    let walk = walking(&listing_request(&root, prune), gate()).unwrap();
    locked(&walk.volumes).table = table();
    let mut walk = streamed(&producers, Box::new(walk), Deadline::default(), origin, false);
    let mut listed = Vec::new();
    while let Some(entry) = within("the listing's entries", walk.next()).await {
        listed.push(entry.unwrap().path.as_path().to_path_buf());
    }
    walk.close().await;
    let expected: Vec<PathBuf> = ["a.txt", "b", "b/c.txt"].iter().map(|p| root.join(p).as_path().to_path_buf()).collect();
    assert_eq!(listed, expected);

    assert_eq!((calls.load(Ordering::SeqCst), opened.load(Ordering::SeqCst)), (0, 0), "a call on an excluded child");
    assert!(tripwires.iter().all(|tripwire| !tripwire.opened()), "an ignore file of an excluded child was opened");
    *release.0.lock().unwrap() = true;
    release.1.notify_all();
    settled(&producers, "every producer ends", ProducerCounts::default()).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn with_no_mount_table_a_stall_judging_an_entry_is_charged_to_that_entry() {
    let (_other_dir, other) = root();
    let (_dir, root) = root();
    std::fs::write(root.join("a.txt").as_path(), "needle\n").unwrap();
    std::fs::write(root.join(".ignore").as_path(), "dead/\n").unwrap();
    std::fs::create_dir(root.join("dead").as_path()).unwrap();
    std::fs::write(other.join("b.txt").as_path(), "needle\n").unwrap();
    let dead = root.join("dead").as_path().to_path_buf();
    let calls = Arc::new(AtomicUsize::new(0));
    let release = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
    let producers = Arc::new(Producers::new(scheduler(16, NODE_QUEUE, Duration::ZERO)));
    let request = |root: &AbsPath| SearchRequest { include_hidden: false, respect_ignore: true, ..needle_request(root, None) };
    let search = |root: &AbsPath| {
        let dirs = Box::new(Gated { gated: vec![dead.clone()], untyped: vec![dead.clone()], calls: calls.clone(), release: release.clone() });
        let walked = text_listing(&request(root), dirs).unwrap();
        locked(&walked.volumes).table = Box::new(|| None);
        search_with(&producers, &request(root), walked, Box::new(open_to_search))
    };
    let answers = async |stream: &mut Box<dyn EventSource<Result<SearchMatch, FsError>>>| {
        let mut answers = Vec::new();
        while let Some(answer) = within("the search's answers", stream.next()).await {
            answers.push(answer.map(|hit| hit.path.as_path().to_path_buf()).map_err(|error| error.kind));
        }
        stream.close().await;
        answers
    };
    for stalled in 1..=MAX_STUCK_PER_VOLUME {
        let mut stream = search(&root);
        assert!(eventually(|| calls.load(Ordering::SeqCst) >= stalled).await, "search {stalled} in its call on dead");
        stream.close().await;
    }
    assert_eq!(producers.counts(), ProducerCounts { stalled: MAX_STUCK_PER_VOLUME, ..Default::default() });
    let found = answers(&mut search(&root)).await;
    assert_eq!(found.len(), 2, "{found:?}");
    assert_eq!(found[0], Ok(root.join("a.txt").as_path().to_path_buf()));
    assert!(matches!(found[1], Err(FsErrorKind::CancelStalled { .. })), "{found:?}");
    assert_eq!(calls.load(Ordering::SeqCst), MAX_STUCK_PER_VOLUME, "the refused search made no call on dead");
    assert_eq!(answers(&mut search(&other)).await, [Ok(other.join("b.txt").as_path().to_path_buf())]);
    *release.0.lock().unwrap() = true;
    release.1.notify_all();
    settled(&producers, "every given-up thread ends", ProducerCounts::default()).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_burst_is_refused_at_the_search_nodes_scheduler_refuses() {
    let (_dir, root) = root();
    let config = SchedulerConfig { interactive_reserve: 1, ..scheduler(2, 4, Duration::ZERO) };
    assert_eq!((config.bulk, config.priority_reserve), (2, 1));
    for (class, running, refused_at) in [(SearchClass::Interactive, 3, 8), (SearchClass::Fuzzy, 2, 7), (SearchClass::Bulk, 2, 6)] {
        let producers = Arc::new(Producers::new(config));
        let mut held = Vec::new();
        let mut first_refused = None;
        for n in 1..=10 {
            let (listing, release, _) = hung_listing();
            let mut stream = search_over(&producers, &SearchRequest { class, ..needle_request(&root, None) }, listing, no_files());
            if refused(&mut stream) && first_refused.is_none() {
                first_refused = Some(n);
                assert_eq!(producers.counts(), ProducerCounts { live: running, waiting: refused_at - 1 - running, ..Default::default() }, "{class:?}");
            }
            held.push((stream, release));
        }
        assert_eq!(first_refused, Some(refused_at), "{class:?}");
        drop(held);
        settled(&producers, "the burst's producers end", ProducerCounts::default()).await;
    }
}
/// A producer held in a real blocking read (a pipe whose writer never writes, [`blocked_read`]) is cancelled once its
/// stream lets go of it: the read fails, the thread ends and frees its slot, and the next search, which had no slot,
/// runs. On Unix this is the FIFO's `poll` ended by the thread's interrupt, no signal.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_producer_in_a_blocked_pipe_read_is_cancelled_and_its_slot_serves_the_next_search() {
    let (_dir, root) = root();
    let file = root.join("a.txt").as_path().to_path_buf();
    std::fs::write(&file, "needle\n").unwrap();
    let producers = Arc::new(Producers::new(scheduler(1, NODE_QUEUE, CLOSE_GRACE)));
    let (listing, open, in_read, writer) = blocked_read(&root);
    let mut blocked = search_over(&producers, &needle_request(&root, None), listing, open);
    within("the producer in its pipe read", in_read).await.unwrap();
    let listing: Listing = Box::new(std::iter::once(Ok(Some(file.clone()))));
    let open: Opener = Box::new(|path| Ok(Box::new(File::open(LANE, path)?) as Box<dyn Read + Send>));
    let mut next = search_over(&producers, &needle_request(&root, None), listing, open);
    assert_eq!(producers.counts(), ProducerCounts { live: 1, waiting: 1, ..Default::default() }, "the next search has no slot");
    blocked.close().await;
    // Cancelled within the grace: it ended, nothing was given up, and its slot went to the waiting search.
    until(&producers, "the producer in its pipe read is cancelled and ends", |c| c == ProducerCounts { live: 1, ..Default::default() }).await;
    let hit = within("the next search's match", next.next()).await.unwrap().unwrap();
    assert_eq!((hit.path.as_path(), hit.line), (file.as_path(), 1));
    assert!(within("the next search's end", next.next()).await.is_none());
    next.close().await;
    drop(writer);
}
/// Past the slots, searches wait while fewer than the queue's capacity wait; the next is refused as Node's server
/// refuses it, a bulk one already at the capacity less its reserve (9 less 2), and a walk Node does not queue runs on
/// its own slots. Once the slot frees, the waiting searches run and the queue takes searches again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_search_past_the_queue_capacity_is_refused_as_saturated_and_the_queue_recovers() {
    const QUEUE: usize = 9;
    let (_dir, root) = root();
    let file = root.join("a.txt").as_path().to_path_buf();
    std::fs::write(&file, "needle\n").unwrap();
    let producers = Arc::new(Producers::new(scheduler(1, QUEUE, CLOSE_GRACE)));
    let (listing, open, in_read, writer) = blocked_read(&root);
    let mut blocked = search_over(&producers, &needle_request(&root, None), listing, open);
    within("the producer in its pipe read", in_read).await.unwrap();
    let one_file = |class| {
        let listing: Listing = Box::new(std::iter::once(Ok(Some(file.clone()))));
        let open: Opener = Box::new(|path| Ok(Box::new(File::open(LANE, path)?) as Box<dyn Read + Send>));
        search_over(&producers, &SearchRequest { class, ..needle_request(&root, None) }, listing, open)
    };
    let saturated = |item: Option<Result<SearchMatch, FsError>>| matches!(item, Some(Err(FsError { kind: FsErrorKind::Saturated, .. })));
    let mut waiting: Vec<_> = (0..7).map(|_| one_file(SearchClass::Interactive)).collect();
    assert!(saturated(within("a bulk search past 7 waiting", one_file(SearchClass::Bulk).next()).await));
    waiting.extend((0..2).map(|_| one_file(SearchClass::Fuzzy)));
    assert_eq!(producers.counts(), ProducerCounts { live: 1, waiting: QUEUE, ..Default::default() });
    assert!(saturated(within("a search past 9 waiting", one_file(SearchClass::Interactive).next()).await));
    assert!(saturated(within("a fuzzy search past 9 waiting", one_file(SearchClass::Fuzzy).next()).await));
    let walking = walking(&listing_request(&root, Vec::new()), Box::new(tree::RealDirs)).unwrap();
    let origin = Origin::new(None, root.as_path(), "file inventory");
    let mut walk = streamed(&producers, Box::new(walking), Deadline::default(), origin, false);
    assert_eq!(producers.counts().waiting, QUEUE, "a walk Node does not queue runs at once");
    let mut walked = Vec::new();
    while let Some(entry) = within("the walk's entries", walk.next()).await {
        walked.push(entry.unwrap().path);
    }
    assert!(walked.iter().any(|p| p.as_path() == file.as_path()), "{walked:?}");
    walk.close().await;
    blocked.close().await;
    until(&producers, "the slot goes to the first waiting search", |c| c == ProducerCounts { live: 1, waiting: QUEUE - 1, ..Default::default() }).await;
    for stream in &mut waiting {
        let hit = within("a waiting search's match", stream.next()).await.unwrap().unwrap();
        assert_eq!((hit.path.as_path(), hit.line), (file.as_path(), 1));
        assert!(within("a waiting search's end", stream.next()).await.is_none());
        stream.close().await;
    }
    let mut again = one_file(SearchClass::Bulk);
    assert!(within("the queue takes searches again", again.next()).await.unwrap().is_ok());
    again.close().await;
    until(&producers, "every producer ends", |c| c == ProducerCounts::default()).await;
    drop(writer);
}
/// The native traversal over a real directory of 2,000 files: every file, in path order.
#[tokio::test]
async fn a_walk_lists_a_directory_of_two_thousand_files_in_path_order() {
    let (_dir, root) = root();
    let dir = root.join("many");
    std::fs::create_dir(dir.as_path()).unwrap();
    for i in 0..2_000 {
        std::fs::File::create(dir.as_path().join(format!("{i:04}.txt"))).unwrap();
    }
    let fs = LocalFileService::new();
    let request = WalkRequest {
        root: root.clone(),
        recursive: true,
        include_dirs: false,
        include_hidden: true,
        respect_ignore: false,
        require_git: true,
        prune: Vec::new(),
        descent: Default::default(),
        server: None,
    };
    let mut walk = fs.walk(lanes().maintenance, request);
    let mut names = Vec::new();
    while let Some(entry) = walk.next().await {
        names.push(entry.unwrap().path.as_path().file_name().unwrap().to_string_lossy().into_owned());
    }
    walk.close().await;
    let expected: Vec<String> = (0..2_000).map(|i| format!("{i:04}.txt")).collect();
    assert_eq!(names, expected);
}
/// A walk whose scheduler gives it reader places lists folders on helper threads and gives what the walk on its own
/// thread gives, in the same order: nested ignore files, hidden entries and folders the rules leave out judged as
/// there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_walk_listed_on_helper_threads_gives_what_the_walk_on_one_thread_gives() {
    let (_dir, root) = root();
    std::fs::create_dir(root.join(".git").as_path()).unwrap();
    std::fs::write(root.join(".gitignore").as_path(), "*.log\nbuild/\n").unwrap();
    for a in 0..12 {
        for b in 0..6 {
            let dir = root.join(format!("d{a:02}/e{b}")).as_path().to_path_buf();
            std::fs::create_dir_all(dir.join("f")).unwrap();
            std::fs::write(dir.join("a.txt"), "").unwrap();
            std::fs::write(dir.join("b.log"), "").unwrap();
            std::fs::write(dir.join("f/c.txt"), "").unwrap();
        }
        std::fs::create_dir_all(root.join(format!("d{a:02}/build/x")).as_path()).unwrap();
        std::fs::create_dir_all(root.join(format!("d{a:02}/.hid/y")).as_path()).unwrap();
        std::fs::write(root.join(format!("d{a:02}/.gitignore")).as_path(), "e5/\n").unwrap();
    }
    let walked = |total: usize| {
        let root = root.clone();
        async move {
            let producers = Arc::new(Producers::new(scheduler(total, NODE_QUEUE, CLOSE_GRACE)));
            let walk = walking(&listing_request(&root, Vec::new()), Box::new(tree::RealDirs)).unwrap();
            let origin = Origin::new(None, root.as_path(), "file inventory");
            let mut stream = streamed(&producers, Box::new(walk), Deadline::default(), origin, false);
            let mut entries = Vec::new();
            while let Some(entry) = within("the walk's entries", stream.next()).await {
                entries.push(entry.unwrap());
            }
            stream.close().await;
            until(&producers, "the walk ends", |c| c == ProducerCounts::default()).await;
            assert_eq!(producers.lock().readers, 0, "every helper gave its place back");
            (entries, producers.helpers_started.load(Ordering::SeqCst))
        }
    };
    let (alone, none) = walked(1).await;
    let (helped, started) = walked(4).await;
    assert_eq!(none, 0, "a total of 1 leaves the walk no reader place");
    assert!(started > 0, "a total of 4 gives the walk helper threads");
    assert_eq!(helped, alone);
    let rel: Vec<String> = alone.iter().map(|e| e.path.as_path().strip_prefix(root.as_path()).unwrap().to_string_lossy().replace('\\', "/")).collect();
    assert!(rel.iter().any(|p| p == "d00/e0/f/c.txt"), "{rel:?}");
    assert!(!rel.iter().any(|p| p.ends_with(".log") || p.contains("/build") || p.contains("/.hid") || p.contains("/e5")), "{rel:?}");
}
/// A walk whose consumer stops reading lists at most the folders its queue holds past where it stopped and the two per
/// thread listing its helpers list ahead, and once let go of it ends at once, its helpers with it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_walk_its_consumer_stops_lists_a_bounded_number_of_folders_and_ends_with_its_helpers() {
    const FOLDERS: usize = 2_000;
    const TOTAL: usize = 4;
    let (_dir, root) = root();
    for i in 0..FOLDERS {
        std::fs::create_dir(root.join(format!("d{i:04}")).as_path()).unwrap();
    }
    let producers = Arc::new(Producers::new(scheduler(TOTAL, NODE_QUEUE, CLOSE_GRACE)));
    let reads = Arc::new(AtomicUsize::new(0));
    let request = WalkRequest { include_hidden: true, respect_ignore: false, ..listing_request(&root, Vec::new()) };
    let walk = walking(&request, Box::new(Reads(reads.clone()))).unwrap();
    let origin = Origin::new(None, root.as_path(), "file inventory");
    let mut stream = streamed(&producers, Box::new(walk), Deadline::default(), origin, false);
    within("the first entry", stream.next()).await.unwrap().unwrap();
    let started = Instant::now();
    stream.close().await;
    assert!(started.elapsed() < CLOSE_GRACE, "{:?}", started.elapsed());
    until(&producers, "the walk and its helpers end", |c| c == ProducerCounts::default()).await;
    assert!(producers.helpers_started.load(Ordering::SeqCst) > 0, "the walk listed on helper threads");
    assert_eq!(producers.lock().readers, 0, "the walk's end waits for its helpers, which gave their places back");
    // The root; each folder the walk reached, an entry of its own in the queue, the item it waits to queue, or the one
    // taken; and two per thread listing (the walk and at most `TOTAL - 1` helpers) ahead of it.
    let bound = 1 + QUEUE + 2 + 2 * TOTAL;
    let read = reads.load(Ordering::SeqCst);
    assert!(read <= bound, "{read} of {FOLDERS} folders read, past a bound of {bound}");
}
