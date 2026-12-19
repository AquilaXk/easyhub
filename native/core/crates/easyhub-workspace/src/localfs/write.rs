//! Atomic writes, compare-and-set preconditions and batch rollback.

use super::*;

/// Node: `WINDOWS_RENAME_RETRY_BACKOFFS_MS`.
pub(super) const RENAME_BACKOFFS_MS: [u64; 8] = [25, 50, 100, 200, 400, 800, 1200, 1600];
/// Windows `ERROR_SHARING_VIOLATION`, Node's `EBUSY`.
pub(super) const SHARING_VIOLATION: i32 = 32;

/// The files being written right now, one entry per resolved file, so writers of different files
/// never wait on each other (the mutex only guards this list; waiting is for the same file alone).
/// Across processes the version check before the rename is the guard (as in Node).
#[derive(Default)]
pub(super) struct PathLocks {
    pub(super) held: Mutex<Vec<LockKey>>,
    pub(super) released: Condvar,
    #[cfg(test)]
    pub(super) waiters: AtomicUsize,
    #[cfg(test)]
    pub(super) waiter_entered: Condvar,
}

/// A file as the file system names it: its resolved directory and leaf name, with the directory's
/// own case rule. Two spellings of one file, or `foo` and `FOO` in a case-insensitive directory,
/// are the same key whether or not the file exists yet.
#[derive(Clone, Debug)]
pub(super) struct LockKey {
    pub(super) dir: PathBuf,
    pub(super) leaf: OsString,
}

impl LockKey {
    pub(super) fn same(&self, other: &Self) -> bool {
        // Node's key is the whole resolved path, lowercased on win32 only
        // (`path-locks.mjs:5-7`, `advisory-lock.mjs:47`).
        names_equal(self.dir.join(&self.leaf).as_os_str(), other.dir.join(&other.leaf).as_os_str())
    }
}

/// The locks of one operation; released on drop.
pub(super) struct Held {
    pub(super) locks: Arc<PathLocks>,
    pub(super) keys: Vec<LockKey>,
}

impl PathLocks {
    /// Takes every key at once or waits: a batch holds nothing while it waits, so two batches cannot
    /// deadlock.
    pub(super) fn acquire(self: &Arc<Self>, keys: impl IntoIterator<Item = LockKey>) -> Held {
        let mut unique: Vec<LockKey> = Vec::new();
        for key in keys {
            if !unique.iter().any(|k| k.same(&key)) {
                unique.push(key);
            }
        }
        let mut held = self.held.lock().unwrap_or_else(|e| e.into_inner());
        while unique.iter().any(|k| held.iter().any(|h| h.same(k))) {
            #[cfg(test)]
            {
                self.waiters.fetch_add(1, Ordering::SeqCst);
                self.waiter_entered.notify_all();
            }
            held = self.released.wait(held).unwrap_or_else(|e| e.into_inner());
            #[cfg(test)]
            self.waiters.fetch_sub(1, Ordering::SeqCst);
        }
        held.extend(unique.iter().cloned());
        drop(held);
        Held { locks: self.clone(), keys: unique }
    }

    #[cfg(test)]
    pub(super) fn wait_for_waiters(&self, expected: usize) {
        let held = self.held.lock().unwrap_or_else(|e| e.into_inner());
        let (_held, timed_out) = self
            .waiter_entered
            .wait_timeout_while(held, Duration::from_secs(5), |_| self.waiters.load(Ordering::SeqCst) < expected)
            .unwrap_or_else(|e| e.into_inner());
        assert!(!timed_out.timed_out(), "path lock did not reach {expected} waiter(s)");
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.held.lock().unwrap_or_else(|e| e.into_inner()).len()
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        let mut held = self.locks.held.lock().unwrap_or_else(|e| e.into_inner());
        held.retain(|h| !self.keys.iter().any(|k| k.same(h)));
        drop(held);
        self.locks.released.notify_all();
    }
}

/// Where a write lands, resolved once: every step of the write (lock, precondition, temp file,
/// rename, restore) uses [`Resolved::path`], never the caller's spelling, so a link retargeted
/// after this point cannot redirect it.
#[derive(Debug)]
pub(super) struct Resolved {
    pub(super) path: PathBuf,
    pub(super) key: LockKey,
}

/// Node: the write target is [`canonical_lock_target`]: resolved through junctions, symlinks (a
/// leaf symlink is written through) and `..`, names in the case the file system stores. A parent
/// that does not exist is kept as given, so the write fails with `NotFound` before it touches
/// anything.
pub(super) fn resolve_write<P: ReadProof>(lane: &P, path: &Path) -> Result<Resolved, FsError> {
    let full = canonical_lock_target(lane, path);
    let (Some(dir), Some(leaf)) = (full.parent(), full.file_name()) else {
        return Ok(Resolved { path: full.clone(), key: LockKey { dir: full, leaf: OsString::new() } });
    };
    let (dir, leaf) = (dir.to_path_buf(), leaf.to_owned());
    Ok(Resolved { path: full, key: LockKey { dir, leaf } })
}

/// Node `canonicalLockTarget` (`advisory-lock.mjs:17`): the deepest existing component (the target
/// itself when present, so a leaf symlink shares its referent's lock) is resolved, and components
/// not created yet are appended as given.
pub(super) fn canonical_lock_target<P: ReadProof>(lane: &P, path: &Path) -> PathBuf {
    let resolved = lexical(path);
    let mut tail: Vec<OsString> = Vec::new();
    let mut dir = resolved.clone();
    loop {
        if let Ok(real) = canonical(lane, &dir) {
            return tail.iter().rev().fold(real, |acc, part| acc.join(part));
        }
        let (Some(parent), Some(name)) = (dir.parent().map(Path::to_path_buf), dir.file_name().map(OsString::from)) else {
            return resolved;
        };
        tail.push(name);
        dir = parent;
    }
}

pub(super) enum Expect {
    Nothing,
    /// `wx`: the target must still be absent right before the rename.
    Absent,
    /// The target must still be this version (mtime, ctime, size, inode, device: Node's `fileVersion`).
    Version(StatVersion),
    /// Keep the verified original open until the last name/version check.
    EditVersion {
        version: StatVersion,
        original: File,
    },
}

pub(super) fn current_content<P: ReadProof>(lane: &P, path: &Path) -> Result<Option<Vec<u8>>, FsError> {
    match easyhub_fsio::read(lane, path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io_error(&e, path)),
    }
}

pub(super) fn precondition_failed<P: ReadProof>(lane: &P, path: &Path) -> FsError {
    match current_content(lane, path) {
        Ok(actual) => plain(FsErrorKind::PreconditionFailed { actual }, path),
        Err(e) => e,
    }
}

pub(super) fn changed_edit(path: &Path) -> FsError {
    plain(FsErrorKind::PreconditionFailed { actual: None }, path)
}

pub(super) fn checked_name<P: ReadProof>(lane: &P, target: &Path, version: StatVersion) -> bool {
    target.parent().is_some_and(|parent| canonical(lane, parent).is_ok_and(|real| names_equal(real.as_os_str(), parent.as_os_str())))
        && stat_leaf_with_version(lane, target).is_ok_and(|(meta, seen)| regular_leaf(&meta) && seen == version)
}

pub(super) fn checked_handle<P: ReadProof>(lane: &P, target: &Path, file: &File, expected: StatVersion) -> bool {
    // Only supported hosts can prove the location of the held handle.
    crate::ident::handle_path(lane, file).is_ok_and(|path| names_equal(path.as_os_str(), target.as_os_str()))
        && handle_stat_with_version(lane, file).is_ok_and(|(meta, seen)| regular_leaf(&meta) && seen == expected)
        && checked_name(lane, target, expected)
}

pub(super) fn evaluate_edit<P: ReadProof>(lane: &P, target: &Path, stat: &FileStat, expected: &[u8]) -> Result<Expect, FsError> {
    let (meta, version) =
        stat_leaf_with_version(lane, target).map_err(|e| if e.kind() == io::ErrorKind::NotFound { changed_edit(target) } else { io_error(&e, target) })?;
    if !regular_leaf(&meta) || stat_from_version(&meta, &version) != *stat || !checked_name(lane, target, version) {
        return Err(changed_edit(target));
    }
    #[cfg(unix)]
    let open = File::open_with_flags(lane, target, libc::O_NOFOLLOW | libc::O_NONBLOCK);
    #[cfg(windows)]
    let open = {
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        File::open_with_flags(lane, target, FILE_FLAG_OPEN_REPARSE_POINT)
    };
    #[cfg(not(any(unix, windows)))]
    let open = File::open(lane, target);
    let mut original = open.map_err(|e| if checked_name(lane, target, version) { io_error(&e, target) } else { changed_edit(target) })?;
    if !checked_handle(lane, target, &original, version) {
        return Err(changed_edit(target));
    }
    let mut actual = Vec::new();
    (&mut original).take(version.size.saturating_add(1)).read_to_end(&mut actual).map_err(|e| io_error(&e, target))?;
    if !checked_handle(lane, target, &original, version) {
        return Err(changed_edit(target));
    }
    if actual.as_slice() != expected {
        return Err(plain(FsErrorKind::PreconditionFailed { actual: Some(actual) }, target));
    }
    Ok(Expect::EditVersion { version, original })
}

/// Checks the caller's compare-and-set condition and returns what must still hold at the rename.
pub(super) fn evaluate<P: ReadProof>(lane: &P, target: &Path, precondition: &WritePrecondition) -> Result<Expect, FsError> {
    if let WritePrecondition::FileEquals { stat, bytes } = precondition {
        return evaluate_edit(lane, target, stat, bytes);
    }
    let existing = match easyhub_fsio::metadata(lane, target) {
        Ok(meta) => Some(meta),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(io_error(&e, target)),
    };
    if let Some(meta) = &existing {
        if meta.is_dir() {
            return Err(plain(FsErrorKind::IsADirectory, target));
        }
        if !meta.is_file() {
            return Err(plain(FsErrorKind::Special, target));
        }
    }
    match (precondition, existing) {
        (WritePrecondition::Unconditional, _) => Ok(Expect::Nothing),
        (WritePrecondition::Absent, None) => Ok(Expect::Absent),
        (WritePrecondition::Absent, Some(_)) => Err(precondition_failed(lane, target)),
        (WritePrecondition::ContentEquals(_), None) => Err(plain(FsErrorKind::PreconditionFailed { actual: None }, target)),
        (WritePrecondition::ContentEquals(expected), Some(_)) => {
            // Version first, content second: a change in between fails the check at the rename.
            let (meta, version) = stat_with_version(lane, target).map_err(|e| io_error(&e, target))?;
            if !meta.is_file() {
                return Err(plain(FsErrorKind::PreconditionFailed { actual: None }, target));
            }
            let actual = easyhub_fsio::read(lane, target).map_err(|e| io_error(&e, target))?;
            if &actual == expected { Ok(Expect::Version(version)) } else { Err(plain(FsErrorKind::PreconditionFailed { actual: Some(actual) }, target)) }
        }
        (WritePrecondition::FileEquals { .. }, _) => unreachable!("checked on the opened file above"),
    }
}

/// Filesystems that refuse fsync answer with one of these; durability is best-effort there.
pub(super) fn sync_tolerated(error: &io::Error) -> bool {
    matches!(error.kind(), io::ErrorKind::PermissionDenied | io::ErrorKind::Unsupported | io::ErrorKind::InvalidInput)
}

pub(super) fn sync<P: WriteProof>(lane: &P, file: &File) -> io::Result<()> {
    match file.sync_all(lane) {
        Err(e) if sync_tolerated(&e) => Ok(()),
        other => other,
    }
}

pub(super) fn temp_name(target: &Path) -> PathBuf {
    let id = uuid::Uuid::new_v4().simple().to_string();
    let name = target.file_name().unwrap_or_default().to_string_lossy();
    // No leading dot: sync-drive folders refuse dot-prefixed names (Node).
    target.with_file_name(format!("{name}.easyhub-tmp-{}", &id[..8]))
}

/// Mode of the temp file: the existing target's, else 0o644 (Node).
pub(super) fn create_temp<P: WriteProof>(lane: &P, tmp: &Path, existing: Option<&Metadata>) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        options.mode(existing.map_or(0o644, |m| m.mode() & 0o777));
    }
    #[cfg(not(unix))]
    let _ = existing;
    options.open(lane, tmp)
}

/// Removes an empty `wx` placeholder; another writer's content is never deleted (Node). An error means an empty
/// file may still sit at `target`.
pub(super) fn cleanup_empty_placeholder<P: WriteProof>(lane: &P, target: &Path) -> io::Result<()> {
    match easyhub_fsio::metadata(lane, target) {
        Ok(meta) if meta.len() == 0 => match easyhub_fsio::remove_file(lane, target) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        },
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// The cleanup of a write cancelled before its rename: the temp file and a create's placeholder are removed, and
/// whatever could not be removed is named in the answer, since it is still on disk.
pub(super) fn cancelled_write<P: WriteProof>(lane: &P, target: &Path, tmp: &Path, placeholder: bool) -> FsError {
    let mut left = Vec::new();
    if let Err(e) = easyhub_fsio::remove_file(lane, tmp)
        && e.kind() != io::ErrorKind::NotFound
    {
        left.push(AbsPath::new(tmp).expect("a resolved target is absolute"));
    }
    if placeholder && cleanup_empty_placeholder(lane, target).is_err() {
        left.push(AbsPath::new(target).expect("a resolved target is absolute"));
    }
    plain(FsErrorKind::Cancelled { left }, target)
}

/// Makes the rename itself durable across power loss; unsupported on Windows (Node: best effort).
pub(super) fn sync_directory<P: WriteProof>(lane: &P, target: &Path) {
    if let Some(dir) = target.parent()
        && let Ok(handle) = File::open(lane, dir)
    {
        let _ = handle.sync_all(lane);
    }
}

/// Node: `writeRestoredFile` + chmod. The restore is published by rename, as the batch replaced the file: a read-only
/// file cannot be opened for writing, and a truncating open leaves a torn file when the write fails.
pub(super) fn restore_in_place<P: WriteProof>(lane: &P, path: &Path, content: &[u8], mode: Option<u32>) -> io::Result<()> {
    let tmp = temp_name(path);
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    // Private from the first byte: the staging file has the file's own permissions, never the default ones.
    #[cfg(unix)]
    {
        options.mode(mode.map_or(0o600, |mode| mode & 0o7777));
    }
    #[cfg(not(unix))]
    let _ = mode;
    // A name that exists is not ours: the failed open returns before anything is removed.
    let mut file = options.open(lane, &tmp)?;
    let staged = (|| -> io::Result<()> {
        file.write_all(content)?;
        sync(lane, &file)?;
        #[cfg(unix)]
        if let Some(mode) = mode {
            use std::os::unix::fs::PermissionsExt;
            easyhub_fsio::set_permissions(lane, &tmp, std::fs::Permissions::from_mode(mode & 0o7777))?;
        }
        Ok(())
    })()
    .and_then(|()| {
        drop(file);
        easyhub_fsio::rename(lane, &tmp, path)
    });
    if staged.is_err() {
        let _ = easyhub_fsio::remove_file(lane, &tmp);
    }
    staged
}

pub(super) struct PreImage {
    pub(super) target: PathBuf,
    /// `None`: the file did not exist.
    pub(super) content: Option<Vec<u8>>,
    pub(super) mode: Option<u32>,
}

pub(super) fn pre_image<P: ReadProof>(lane: &P, target: &Path) -> Result<PreImage, FsError> {
    match easyhub_fsio::metadata(lane, target) {
        Ok(meta) if meta.is_file() => {
            #[cfg(unix)]
            let mode = {
                use std::os::unix::fs::MetadataExt;
                Some(meta.mode())
            };
            #[cfg(not(unix))]
            let mode = None;
            let content = easyhub_fsio::read(lane, target).map_err(|e| io_error(&e, target))?;
            Ok(PreImage { target: target.to_path_buf(), content: Some(content), mode })
        }
        Ok(meta) if meta.is_dir() => Err(plain(FsErrorKind::IsADirectory, target)),
        Ok(_) => Err(plain(FsErrorKind::Special, target)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(PreImage { target: target.to_path_buf(), content: None, mode: None }),
        Err(e) => Err(io_error(&e, target)),
    }
}

pub(super) fn copy_tree<P: WriteProof>(lane: &P, from: &Path, to: &Path) -> io::Result<()> {
    let meta = easyhub_fsio::symlink_metadata(lane, from)?;
    if meta.file_type().is_symlink() {
        let target = easyhub_fsio::read_link(lane, from)?;
        if easyhub_fsio::metadata(lane, from).is_ok_and(|m| m.is_dir()) {
            easyhub_fsio::symlink_dir(lane, target, to)?;
        } else {
            easyhub_fsio::symlink_file(lane, target, to)?;
        }
    } else if meta.is_dir() {
        easyhub_fsio::create_dir_all(lane, to)?;
        for entry in easyhub_fsio::read_dir(lane, from)? {
            let entry = entry?;
            copy_tree(lane, &entry.path(), &to.join(entry.file_name()))?;
        }
    } else {
        easyhub_fsio::copy(lane, from, to)?;
    }
    Ok(())
}

pub(super) fn exists<P: ReadProof>(lane: &P, path: &Path) -> bool {
    easyhub_fsio::symlink_metadata(lane, path).is_ok()
}

/// `EXDEV` / `ERROR_NOT_SAME_DEVICE`.
pub(super) fn crosses_devices(error: &io::Error) -> bool {
    matches!(error.raw_os_error(), Some(18) if cfg!(unix)) || matches!(error.raw_os_error(), Some(17) if cfg!(windows))
}

pub(super) fn remove_any<P: WriteProof>(lane: &P, path: &Path) -> io::Result<()> {
    let meta = easyhub_fsio::symlink_metadata(lane, path)?;
    if meta.is_dir() {
        easyhub_fsio::remove_dir_all(lane, path)
    } else if meta.file_type().is_symlink() && easyhub_fsio::metadata(lane, path).is_ok_and(|m| m.is_dir()) {
        // A directory symlink or junction is removed as a directory entry, never followed.
        easyhub_fsio::remove_dir(lane, path)
    } else {
        easyhub_fsio::remove_file(lane, path)
    }
}

/// Node: `atomicWriteShouldFsync`; `EASYHUB_ATOMIC_FSYNC=0|false|no|off` opts out.
pub(super) fn fsync_wanted() -> bool {
    !matches!(std::env::var("EASYHUB_ATOMIC_FSYNC").map(|v| v.to_lowercase()).as_deref(), Ok("0" | "false" | "no" | "off"))
}
/// One single-file write at its resolved path.
pub(super) fn write_resolved<P: WriteProof>(
    lane: &P,
    locks: &Arc<PathLocks>,
    resolved: &Resolved,
    request: &WriteRequest,
    cancel: Option<&CancellationToken>,
) -> Result<FileStat, FsError> {
    let _held = locks.acquire([resolved.key.clone()]);
    let target = resolved.path.as_path();
    let expect = evaluate(lane, target, &request.precondition)?;
    atomic_write(lane, target, &request.content, &expect, cancel)?;
    stat_path(lane, target)
}
/// The multi-file write: every precondition first, then the files one by one; a failure, or a cancel seen before a
/// file is published, restores the files already replaced.
pub(super) fn write_batch_resolved<P: WriteProof>(
    lane: &P,
    locks: &Arc<PathLocks>,
    requests: &[WriteRequest],
    cancel: Option<&CancellationToken>,
) -> Result<Vec<FileStat>, FsError> {
    let resolved = requests.iter().map(|r| resolve_write(lane, r.path.as_path())).collect::<Result<Vec<Resolved>, FsError>>()?;
    let targets: Vec<PathBuf> = resolved.iter().map(|r| r.path.clone()).collect();
    let _held = locks.acquire(resolved.iter().map(|r| r.key.clone()));
    // Every precondition and pre-image first: a failed condition writes nothing.
    let mut images = Vec::with_capacity(requests.len());
    let mut expects = Vec::with_capacity(requests.len());
    for (request, target) in requests.iter().zip(&targets) {
        expects.push(evaluate(lane, target, &request.precondition)?);
        images.push(pre_image(lane, target)?);
    }
    let mut written = 0;
    let mut failure = None;
    for (index, (request, target)) in requests.iter().zip(&targets).enumerate() {
        // Between files (Node's `throwIfAborted` per entry), and again inside the write just before its rename.
        if cancel.is_some_and(CancellationToken::is_cancelled) {
            failure = Some(plain(FsErrorKind::Cancelled { left: Vec::new() }, target));
            break;
        }
        if let Err(e) = atomic_write(lane, target, &request.content, &expects[index], cancel) {
            failure = Some(e);
            break;
        }
        written = index + 1;
    }
    if let Some(error) = failure {
        // Rollback: put every earlier file back in place, remove what the batch created.
        let mut unrestored = None;
        for image in images[..written].iter().rev() {
            let outcome = match &image.content {
                Some(content) => restore_in_place(lane, &image.target, content, image.mode),
                None => match easyhub_fsio::remove_file(lane, &image.target) {
                    Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
                    _ => Ok(()),
                },
            };
            if outcome.is_err() {
                unrestored.get_or_insert_with(|| image.target.clone());
            }
        }
        return Err(match unrestored {
            Some(path) => plain(FsErrorKind::OutcomeUnknown, &path),
            None => error,
        });
    }
    targets.iter().map(|t| stat_path(lane, t)).collect()
}
/// Node: `atomicWrite`. The caller holds the write lock of `target`.
pub(super) fn atomic_write<P: WriteProof>(lane: &P, target: &Path, content: &[u8], expect: &Expect, cancel: Option<&CancellationToken>) -> Result<(), FsError> {
    let existing = match expect {
        Expect::EditVersion { version, original } => {
            if !checked_handle(lane, target, original, *version) {
                return Err(changed_edit(target));
            }
            Some(original.metadata(lane).map_err(|e| io_error(&e, target))?)
        }
        _ => easyhub_fsio::metadata(lane, target).ok(),
    };
    let tmp = temp_name(target);
    let fsync = fsync_wanted();
    write_temp(lane, target, &tmp, content, existing.as_ref(), fsync)?;
    #[cfg(windows)]
    if let Some(meta) = &existing {
        // The target's attributes (hidden, system, read-only) go to the temp file, as the patch
        // engine's `atomic_write_replace` keeps them; a read-only target then fails the rename
        // below exactly as it does for Node.
        let _ = easyhub_fsio::set_permissions(lane, &tmp, meta.permissions());
    }
    if matches!(expect, Expect::Absent) {
        // assertExclusiveCreate: the placeholder claims the name.
        if let Err(e) = OpenOptions::new().write(true).create_new(true).open(lane, target) {
            let _ = easyhub_fsio::remove_file(lane, &tmp);
            return Err(if e.kind() == io::ErrorKind::AlreadyExists { precondition_failed(lane, target) } else { io_error(&e, target) });
        }
    }
    publish_temp(lane, target, &tmp, expect, cancel, fsync)
}
pub(super) fn write_temp<P: WriteProof>(lane: &P, target: &Path, tmp: &Path, content: &[u8], existing: Option<&Metadata>, fsync: bool) -> Result<(), FsError> {
    let written = (|| -> Result<(), (FsStep, io::Error)> {
        let open_step = || FsStep::Open { path: AbsPath::new(tmp).expect("a resolved target is absolute") };
        let mut file = create_temp(lane, tmp, existing).map_err(|e| (open_step(), e))?;
        let result = file
            .write_all(content)
            .map_err(|e| (FsStep::Write, e))
            .and_then(|()| if fsync { sync(lane, &file).map_err(|e| (FsStep::Fsync, e)) } else { Ok(()) });
        drop(file);
        if result.is_err() {
            let _ = easyhub_fsio::remove_file(lane, tmp);
        }
        result
    })();
    written.map_err(|(step, e)| io_error(&e, target).at(step))
}
pub(super) fn publish_temp<P: WriteProof>(
    lane: &P,
    target: &Path,
    tmp: &Path,
    expect: &Expect,
    cancel: Option<&CancellationToken>,
    fsync: bool,
) -> Result<(), FsError> {
    let attempts = if cfg!(windows) { RENAME_BACKOFFS_MS.len() + 1 } else { 1 };
    // The final attempt has no backoff; Unix takes only that first, non-retried attempt.
    for (attempt, backoff) in RENAME_BACKOFFS_MS.iter().copied().map(Some).chain(std::iter::once(None)).take(attempts).enumerate() {
        // The lock serializes our own writes. This last check and the OS rename are
        // separate operations; portable rename has no compare-by-file-identity form.
        let conflict = match expect {
            Expect::EditVersion { version, original } if !checked_handle(lane, target, original, *version) => Some(changed_edit(target)),
            Expect::Version(version) if !stat_version(lane, target).is_ok_and(|seen| seen == *version) => Some(precondition_failed(lane, target)),
            _ => None,
        };
        if let Some(conflict) = conflict {
            let _ = easyhub_fsio::remove_file(lane, tmp);
            return Err(conflict);
        }
        #[cfg(test)]
        publish_barrier::reach(publish_barrier::Stage::BeforeRename, target, tmp);
        // Immediately before publishing (Node rechecks its signal here): a cancelled write never replaces the target.
        // A cancel that lands after this check finds the rename done, and the write answers as done.
        if cancel.is_some_and(CancellationToken::is_cancelled) {
            return Err(cancelled_write(lane, target, tmp, matches!(expect, Expect::Absent)));
        }
        match easyhub_fsio::rename(lane, tmp, target) {
            Ok(()) => {
                if fsync {
                    sync_directory(lane, target);
                }
                #[cfg(test)]
                publish_barrier::reach(publish_barrier::Stage::Renamed, target, tmp);
                return Ok(());
            }
            Err(e) => {
                let transient = cfg!(windows) && (e.kind() == io::ErrorKind::PermissionDenied || e.raw_os_error() == Some(SHARING_VIOLATION));
                if transient && attempt + 1 < attempts {
                    let jitter = u64::from(uuid::Uuid::new_v4().as_bytes()[0]) % 40;
                    easyhub_fsio::sleep(lane, Duration::from_millis(backoff.expect("a retried attempt has a backoff") + jitter));
                    continue;
                }
                let _ = easyhub_fsio::remove_file(lane, tmp);
                if matches!(expect, Expect::Absent) {
                    let _ = cleanup_empty_placeholder(lane, target);
                }
                let step = FsStep::Rename {
                    from: AbsPath::new(tmp).expect("a resolved target is absolute"),
                    to: AbsPath::new(target).expect("a resolved target is absolute"),
                };
                return Err(io_error(&e, target).at(step));
            }
        }
    }
    unreachable!("the last attempt returns")
}
