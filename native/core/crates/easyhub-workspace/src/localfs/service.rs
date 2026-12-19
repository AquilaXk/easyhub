//! The local file service entry points and basic filesystem operations.

use super::*;

/// The agent tools' file service. Stateless apart from the write locks and where its walks and text searches run
/// ([`Searches`]): construct one and share it.
pub struct LocalFileService {
    pub(super) locks: Arc<PathLocks>,
    pub(super) searches: Arc<dyn Searches>,
}

/// Where a [`LocalFileService`]'s walks and text searches run: in the core, the search helper process
/// (`easyhub-search-host`), which runs them on this module's engine ([`served_walk`], [`served_search`]); in a test,
/// that engine in the test's own process ([`LocalFileService::new`]).
pub trait Searches: Send + Sync {
    /// [`FileService::walk`].
    fn walk(&self, request: WalkRequest) -> Box<dyn EventSource<Result<DirEntry, FsError>>>;
    /// [`FileService::search_text`], or [`FileService::search_summary`] when `summary`.
    fn search(&self, request: SearchRequest, summary: bool) -> Box<dyn EventSource<Result<SearchMatch, FsError>>>;
}

#[cfg(any(test, feature = "test-support"))]
impl Default for LocalFileService {
    fn default() -> Self {
        Self::new()
    }
}

impl LocalFileService {
    pub fn with_searches(searches: Arc<dyn Searches>) -> Self {
        Self { locks: Arc::new(PathLocks::default()), searches }
    }

    /// A test's service: its walks and searches run on this module's engine in this process.
    #[cfg(any(test, feature = "test-support"))]
    pub fn new() -> Self {
        Self::with_searches(Arc::new(InProcess))
    }
}

/// A test's [`Searches`]: the engine, in the test's own process.
#[cfg(any(test, feature = "test-support"))]
pub(super) struct InProcess;

#[cfg(any(test, feature = "test-support"))]
impl Searches for InProcess {
    fn walk(&self, request: WalkRequest) -> Box<dyn EventSource<Result<DirEntry, FsError>>> {
        Box::new(walk_stream(&request))
    }

    fn search(&self, request: SearchRequest, summary: bool) -> Box<dyn EventSource<Result<SearchMatch, FsError>>> {
        Box::new(search_stream(&request, summary))
    }
}

/// Runs `job` on `lane`; dropping the future cancels a job that has not started.
pub(super) async fn on<L, R, F>(lane: L, job: F) -> Result<R, FsError>
where
    L: LaneToken,
    R: Send + 'static,
    F: FnOnce(&InLane<L>) -> R + Send + 'static,
{
    let cancel = CancellationToken::new();
    let _guard = cancel.clone().drop_guard();
    let handle = lane.submit(&cancel, move |in_lane| counted(|| job(in_lane))()).map_err(|_| FsError::new(FsErrorKind::Io { os_code: None }, None))?;
    handle.await.map_err(|_| FsError::new(FsErrorKind::Io { os_code: None }, None))
}

/// [`on`] for a read: a lane that holds its far bound of jobs is waited for, in order, where a write is refused.
pub(super) async fn on_read<R, F>(lane: InteractiveIo, job: F) -> Result<R, FsError>
where
    R: Send + 'static,
    F: FnOnce(&InLane<InteractiveIo>) -> R + Send + 'static,
{
    let cancel = CancellationToken::new();
    let _guard = cancel.clone().drop_guard();
    let handle =
        lane.submit_wait(&cancel, move |in_lane| counted(|| job(in_lane))()).await.map_err(|_| FsError::new(FsErrorKind::Io { os_code: None }, None))?;
    handle.await.map_err(|_| FsError::new(FsErrorKind::Io { os_code: None }, None))
}

/// `fs.stat` of `path` (links followed). The change time, inode and device are `fileVersion`'s own
/// reading (`stat_version`), so the two never disagree.
pub(super) fn stat_path<P: ReadProof>(lane: &P, path: &Path) -> Result<FileStat, FsError> {
    let (meta, version) = stat_with_version(lane, path).map_err(|e| io_error(&e, path))?;
    Ok(stat_from_version(&meta, &version))
}

pub(super) fn stat_from_version(meta: &Metadata, version: &StatVersion) -> FileStat {
    let ns = version.ctime_ns;
    let magnitude = std::time::Duration::from_nanos(u64::try_from(ns.unsigned_abs()).unwrap_or(u64::MAX));
    let ctime = if ns >= 0 { std::time::UNIX_EPOCH.checked_add(magnitude) } else { std::time::UNIX_EPOCH.checked_sub(magnitude) };
    FileStat {
        kind: entry_kind(meta.file_type()),
        len: meta.len(),
        modified: meta.modified().ok(),
        ctime,
        inode: version.ino,
        device: version.dev,
        readonly: meta.permissions().readonly(),
    }
}

pub(super) fn list_entries<P: ReadProof>(lane: &P, path: &Path) -> Result<Vec<DirEntry>, FsError> {
    if easyhub_fsio::metadata(lane, path).is_ok_and(|m| !m.is_dir()) {
        return Err(plain(FsErrorKind::NotADirectory, path));
    }
    let mut out = Vec::new();
    for entry in easyhub_fsio::read_dir(lane, path).map_err(|e| io_error(&e, path))? {
        let entry = entry.map_err(|e| io_error(&e, path))?;
        let kind = entry.file_type(lane).map(entry_kind).map_err(|e| io_error(&e, &entry.path()))?;
        if let Some(path) = AbsPath::new(entry.path()) {
            out.push(DirEntry { path, kind });
        }
    }
    Ok(out)
}

pub(super) fn order_entries(entries: &mut [DirEntry]) {
    entries.sort_unstable_by(|a, b| a.path.as_path().cmp(b.path.as_path()));
}

pub(super) fn open_read<P: ReadProof>(lane: &P, path: &Path) -> Result<File, FsError> {
    let meta = easyhub_fsio::metadata(lane, path).map_err(|e| io_error(&e, path))?;
    if meta.is_dir() {
        return Err(plain(FsErrorKind::IsADirectory, path));
    }
    if !meta.is_file() {
        return Err(plain(FsErrorKind::Special, path));
    }
    File::open(lane, path).map_err(|e| io_error(&e, path))
}

pub(super) fn read_at(file: &mut File, offset: u64, max_len: Option<u64>, total_len: u64) -> io::Result<FileBytes> {
    if offset != 0 {
        file.seek(SeekFrom::Start(offset))?;
    }
    let mut bytes = Vec::new();
    match max_len {
        Some(n) => file.take(n).read_to_end(&mut bytes)?,
        None => file.read_to_end(&mut bytes)?,
    };
    Ok(FileBytes { offset, bytes, total_len })
}

#[async_trait]
impl FileService for LocalFileService {
    async fn stat(&self, lane: InteractiveIo, path: AbsPath) -> Result<FileStat, FsError> {
        on_read(lane, move |in_lane| {
            let p = path.as_path();
            stat_path(in_lane, p)
        })
        .await?
    }

    async fn stat_for_locator(&self, lane: InteractiveIo, path: AbsPath) -> Result<LocatorStat, FsError> {
        on_read(lane, move |in_lane| {
            let p = path.as_path();
            #[cfg(windows)]
            let meta = crate::ident::open_attributes(in_lane, p, 0).and_then(|file| file.metadata(in_lane));
            #[cfg(not(windows))]
            let meta = easyhub_fsio::metadata(in_lane, p);
            let meta = meta.map_err(|e| io_error(&e, p))?;
            Ok(LocatorStat { kind: entry_kind(meta.file_type()), len: meta.len(), modified: meta.modified().ok(), readonly: meta.permissions().readonly() })
        })
        .await?
    }

    async fn lstat_for_locator(&self, lane: InteractiveIo, path: AbsPath) -> Result<LocatorStat, FsError> {
        on_read(lane, move |in_lane| {
            let p = path.as_path();
            let meta = easyhub_fsio::symlink_metadata(in_lane, p).map_err(|e| io_error(&e, p))?;
            Ok(LocatorStat { kind: entry_kind(meta.file_type()), len: meta.len(), modified: meta.modified().ok(), readonly: meta.permissions().readonly() })
        })
        .await?
    }

    async fn read(&self, lane: InteractiveIo, path: AbsPath, range: ReadRange) -> Result<FileBytes, FsError> {
        on_read(lane, move |in_lane| {
            let p = path.as_path();
            let mut file = open_read(in_lane, p)?;
            let total = file.metadata(in_lane).map_err(|e| io_error(&e, p))?.len();
            read_at(&mut file, range.offset.min(total), range.max_len, total).map_err(|e| io_error(&e, p))
        })
        .await?
    }

    async fn read_versioned(&self, lane: InteractiveIo, path: AbsPath, offset: u64, max_len: u64) -> Result<(FileStat, FileBytes), FsError> {
        on_read(lane, move |in_lane| {
            let p = path.as_path();
            let mut file = open_read(in_lane, p)?;
            let (meta, before) = handle_stat_with_version(in_lane, &file).map_err(|e| io_error(&e, p))?;
            let bytes = read_at(&mut file, offset, Some(max_len), meta.len()).map_err(|e| io_error(&e, p))?;
            let (_, after) = handle_stat_with_version(in_lane, &file).map_err(|e| io_error(&e, p))?;
            if before != after {
                return Err(FsError::new(FsErrorKind::OutcomeUnknown, Some(path)));
            }
            Ok((stat_from_version(&meta, &before), bytes))
        })
        .await?
    }

    async fn list_dir(&self, lane: InteractiveIo, path: AbsPath) -> Result<Vec<DirEntry>, FsError> {
        on_read(lane, move |in_lane| {
            let mut entries = list_entries(in_lane, path.as_path())?;
            order_entries(&mut entries);
            Ok(entries)
        })
        .await?
    }

    async fn list_dir_for_ranking(&self, lane: InteractiveIo, path: AbsPath, cap: usize) -> Result<(Vec<DirEntry>, bool), FsError> {
        on_read(lane, move |in_lane| {
            let mut entries = list_entries(in_lane, path.as_path())?;
            let unsorted = entries.len() < cap;
            if !unsorted {
                order_entries(&mut entries);
            }
            Ok((entries, unsorted))
        })
        .await?
    }

    async fn write(&self, lane: DurabilityIo, request: WriteRequest) -> Result<FileStat, FsError> {
        let locks = self.locks.clone();
        on(lane, move |in_lane| write_resolved(in_lane, &locks, &resolve_write(in_lane, request.path.as_path())?, &request, None)).await?
    }

    async fn write_cancellable(&self, lane: DurabilityIo, request: WriteRequest, cancel: CancellationToken) -> Result<FileStat, FsError> {
        let locks = self.locks.clone();
        on(lane, move |in_lane| write_resolved(in_lane, &locks, &resolve_write(in_lane, request.path.as_path())?, &request, Some(&cancel))).await?
    }

    async fn write_batch(&self, lane: DurabilityIo, requests: Vec<WriteRequest>) -> Result<Vec<FileStat>, FsError> {
        let locks = self.locks.clone();
        on(lane, move |in_lane| write_batch_resolved(in_lane, &locks, &requests, None)).await?
    }

    async fn write_batch_cancellable(&self, lane: DurabilityIo, requests: Vec<WriteRequest>, cancel: CancellationToken) -> Result<Vec<FileStat>, FsError> {
        let locks = self.locks.clone();
        on(lane, move |in_lane| write_batch_resolved(in_lane, &locks, &requests, Some(&cancel))).await?
    }

    async fn create_dir(&self, lane: DurabilityIo, path: AbsPath, recursive: bool) -> Result<(), FsError> {
        on(lane, move |in_lane| {
            let p = path.as_path();
            let made = if recursive { easyhub_fsio::create_dir_all(in_lane, p) } else { easyhub_fsio::create_dir(in_lane, p) };
            made.map_err(|e| io_error(&e, p))
        })
        .await?
    }

    async fn rename(&self, lane: DurabilityIo, from: AbsPath, to: AbsPath, overwrite: bool) -> Result<(), FsError> {
        on(lane, move |in_lane| {
            let (f, t) = (from.as_path(), to.as_path());
            if !exists(in_lane, f) {
                return Err(plain(FsErrorKind::NotFound, f));
            }
            if !overwrite && exists(in_lane, t) {
                return Err(plain(FsErrorKind::AlreadyExists, t));
            }
            match easyhub_fsio::rename(in_lane, f, t) {
                Ok(()) => Ok(()),
                Err(e) if crosses_devices(&e) => copy_tree(in_lane, f, t).and_then(|()| remove_any(in_lane, f)).map_err(|e| io_error(&e, f)),
                Err(e) => Err(io_error(&e, f)),
            }
        })
        .await?
    }

    async fn copy(&self, lane: DurabilityIo, from: AbsPath, to: AbsPath, overwrite: bool) -> Result<(), FsError> {
        on(lane, move |in_lane| {
            let (f, t) = (from.as_path(), to.as_path());
            if !exists(in_lane, f) {
                return Err(plain(FsErrorKind::NotFound, f));
            }
            if !overwrite && exists(in_lane, t) {
                return Err(plain(FsErrorKind::AlreadyExists, t));
            }
            copy_tree(in_lane, f, t).map_err(|e| io_error(&e, t))
        })
        .await?
    }

    async fn remove(&self, lane: DurabilityIo, path: AbsPath, recursive: bool) -> Result<(), FsError> {
        on(lane, move |in_lane| {
            let p = path.as_path();
            let meta = easyhub_fsio::symlink_metadata(in_lane, p).map_err(|e| io_error(&e, p))?;
            let removed = if meta.is_dir() && !recursive { easyhub_fsio::remove_dir(in_lane, p) } else { remove_any(in_lane, p) };
            removed.map_err(|e| io_error(&e, p))
        })
        .await?
    }

    /// Run by the service's [`Searches`] ([`walk_stream`]).
    fn walk(&self, _lane: MaintenanceIo, request: WalkRequest) -> Box<dyn EventSource<Result<DirEntry, FsError>>> {
        self.searches.walk(request)
    }

    /// Run by the service's [`Searches`] ([`search_stream`]).
    fn search_text(&self, _lane: MaintenanceIo, request: SearchRequest) -> Box<dyn EventSource<Result<SearchMatch, FsError>>> {
        self.searches.search(request, false)
    }

    fn search_summary(&self, _lane: MaintenanceIo, request: SearchRequest) -> Box<dyn EventSource<Result<SearchMatch, FsError>>> {
        self.searches.search(request, true)
    }
}
