use super::*;
/// Notes each of `sessions` as owed an archive projection, at read sequence `noted` or later.
pub(super) fn raise_debts(owed: &mut HashMap<String, u64>, sessions: impl IntoIterator<Item = String>, noted: u64) {
    for id in sessions {
        let debt = owed.entry(id).or_insert(noted);
        *debt = (*debt).max(noted);
    }
}

// ---------------------------------------------------------------------------------------
// Store handle and reads

pub(super) struct Shared {
    pub(super) path: PathBuf,
    /// The read pool and the writer channel, with the sessions still owed a repair.
    pub(super) gate: gate::Gate,
    pub(super) rows: RowSinkCell,
    /// The archive authority's snapshot, which the writer resolves each row through and the lead listing reads.
    pub(super) archive: ArchiveCell,
    /// The sessions whose archive projection failed ([`SqliteStore::project_archive`]), each with the writer's read sequence when
    /// the failure was noted: owed until a projection that read its state after that commits. A reader of the projected
    /// `archived` column settles them first ([`SqliteStore::search`]), so it never reads a row the authority disagrees with.
    pub(super) archive_owed: Mutex<HashMap<String, u64>>,
    /// How the sensitive rewrites of this start's withheld sessions ended, for those that wait for one ([`withheld::Rewrites`]).
    pub(super) rewrites: withheld::Rewrites,
    /// The writer's read sequence ([`Writer::archive_reads`]).
    pub(super) archive_reads: Arc<std::sync::atomic::AtomicU64>,
    /// Projections a test makes fail.
    #[cfg(any(test, feature = "test-support"))]
    pub(super) archive_faults: std::sync::atomic::AtomicUsize,
    #[cfg(feature = "test-support")]
    pub(super) refuse_reproject: std::sync::atomic::AtomicBool,
    /// What a test runs inside the next worker-index load, after its rows were read and before its read transaction ends.
    #[cfg(test)]
    pub(super) worker_read_hold: std::sync::Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// The next projection's bookkeeping a test holds once its write answered: `arrived` is told, then `go` is awaited.
    #[cfg(any(test, feature = "test-support"))]
    pub(super) archive_ack_hold: Mutex<Option<(oneshot::Sender<()>, oneshot::Receiver<()>)>>,
    /// The writer thread, joined by [`SqliteStore::close`].
    pub(super) writer: Mutex<Option<std::thread::JoinHandle<()>>>,
    /// The threads of the repairs owed at open, when there were any; joined by [`SqliteStore::close`].
    pub(super) repairs: Mutex<Vec<std::thread::JoinHandle<()>>>,
    /// [`SqliteStore::rebuilding`].
    pub(super) rebuilding: bool,
    /// [`SqliteStore::boot_steps`].
    pub(super) boot_steps: Vec<(&'static str, Instant)>,
}
/// Cloneable handle on `index/store.sqlite`. The writer thread finishes the queued
/// requests and exits when the last handle is dropped.
#[derive(Clone)]
pub struct SqliteStore {
    pub(super) shared: Arc<Shared>,
}

impl std::fmt::Debug for SqliteStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SqliteStore").field("path", &self.shared.path).finish()
    }
}
impl SqliteStore {
    /// The one entry point of the index: opens `<data>/index/store.sqlite` and starts its
    /// writer thread; reads run as jobs on `read_lane`. A missing or unreadable file, or
    /// one of another `application_id`/`user_version`, is first rebuilt on this maintenance
    /// job from every log under `<data>/sessions` (FORMAT.md §8.2): it is never opened or
    /// altered in place, and `DbError::Rebuild` never reaches the caller.
    ///
    /// The boot purge runs here, before the store is returned, so it precedes every thread
    /// open and create: every session folder without its first log file is removed (a
    /// create publishes `log.000000` before anything else, and a purge unlinks it first, so
    /// such a folder is a half-finished create or purge, which no rebuild indexes), with its
    /// id's index rows; then every deleted session no fork reads (`purge_deleted`).
    /// The repairs owed at open start at the first access that waits for one, or the withheld set's commit: for an opener
    /// that may never commit one (a tool, a test host).
    pub fn open(lane: &InLane<MaintenanceIo>, thread: SqliteWriterThread, read_lane: InteractiveIo, data: &Path) -> Result<SqliteStore, DbError> {
        Self::open_reporting(lane, thread, read_lane, data, None, RepairStart::FirstWait)
    }

    /// [`Self::open`], reporting a rebuild's sessions done and total to `progress` as the repairs that make it run.
    ///
    /// An index that has to be made anew (missing, of another identity or format, or unreadable) is published empty with
    /// every session owed its rows ([`fresh_index`]), so the open takes no longer than any other: the rows are projected
    /// behind the serving core by the repairs, most recently written session first, on several threads. Until a session's
    /// repair ends, an access that names it waits for that repair (asked for ahead of the rest), a listing does not hold it,
    /// and a reader that decides from every row waits for them all ([`Self::reconciled`]). What is owed outlives a stop.
    pub fn open_reporting(
        lane: &InLane<MaintenanceIo>,
        thread: SqliteWriterThread,
        read_lane: InteractiveIo,
        data: &Path,
        progress: Option<&Arc<RebuildProgress>>,
        start: RepairStart,
    ) -> Result<SqliteStore, DbError> {
        let path = data.join(INDEX_FILE);
        let path = path.as_path();
        let mut boot_steps = Vec::new();
        let writer = Writer::boot(lane, data, path, &mut boot_steps)?;
        let dirty = owed_repairs(&writer.conn)?;
        let rebuild = rebuild_order(&writer.conn)?;
        let workers = worker_order(&writer.conn)?;
        boot_steps.push(("repairs-listed", Instant::now()));
        let rebuilding = !rebuild.is_empty();
        let progress = progress.filter(|_| rebuilding).cloned();
        if let Some(progress) = &progress {
            progress.begin(dirty.len());
        }
        let rows = writer.sink.clone();
        let archive = writer.archive.clone();
        let archive_reads = writer.archive_reads.clone();
        let ranks = writer.ranks.clone();
        let (sender, rx) = mpsc::channel();
        let handle = thread.spawn_thread("easyhub-index-writer", move |_| writer.run(rx)).map_err(|e| DbError::Write(e.to_string()))?;
        let (gate, repairer) = gate::Gate::new(ReadPool::new(path, read_lane), sender, dirty, workers, rebuild, progress, start);
        let _ = ranks.set(gate.ranks());
        // The repairs' own threads, off the read lane: they wait there until they may start ([`gate::Repairer::next`]). A
        // rebuild reads its logs on one per core, as the one before serving did; a start's own repairs take one.
        let threads = if rebuilding { std::thread::available_parallelism().map_or(1, usize::from) } else { 1 };
        let mut repairs = Vec::new();
        if let Some(repairer) = repairer {
            let repairer = Arc::new(repairer);
            for _ in 0..threads {
                let (repairer, data) = (repairer.clone(), data.to_path_buf());
                repairs.push(thread.spawn_thread("easyhub-index-repair", move |_| repair_owed(&repairer, &data)).map_err(|e| DbError::Write(e.to_string()))?);
            }
        }
        Ok(SqliteStore {
            shared: Arc::new(Shared {
                path: path.to_path_buf(),
                gate,
                rows,
                archive,
                archive_owed: Mutex::default(),
                rewrites: withheld::Rewrites::default(),
                archive_reads,
                #[cfg(any(test, feature = "test-support"))]
                archive_faults: std::sync::atomic::AtomicUsize::new(0),
                #[cfg(feature = "test-support")]
                refuse_reproject: std::sync::atomic::AtomicBool::new(false),
                #[cfg(test)]
                worker_read_hold: std::sync::Mutex::default(),
                #[cfg(any(test, feature = "test-support"))]
                archive_ack_hold: Mutex::default(),
                writer: Mutex::new(Some(handle)),
                repairs: Mutex::new(repairs),
                rebuilding,
                boot_steps,
            }),
        })
    }

    /// Whether this open owes a rebuild of the index (made anew now, or by an earlier start that did not finish it): its rows
    /// are being projected behind the serving core until [`Self::reconciled`] resolves.
    pub fn rebuilding(&self) -> bool {
        self.shared.rebuilding
    }

    /// Moves whenever the repairs owed at open move ([`Self::repairs`]): one ended, one was released, they stopped.
    pub fn repairs_changed(&self) -> tokio::sync::watch::Receiver<u64> {
        self.shared.gate.changes()
    }

    /// The steps of this open, each with when it ended, in order: for the boot's phase log.
    pub fn boot_steps(&self) -> Vec<(&'static str, Instant)> {
        self.shared.boot_steps.clone()
    }

    /// Resolves once every session owed a repair at open ([`owed_repairs`]) is ready, the ones held for a sensitive
    /// rewrite included: `Ok` when none failed, else the failure of one that did. It is the gate's verdict on
    /// [`Need::All`], waited for with no read: every read whose answer is about the set of sessions takes the same verdict
    /// with its snapshot, and a read that names sessions takes it on those alone.
    ///
    /// The repairs run on threads of their own: the sessions an access waits for and what they need first, then the
    /// worker candidates, then the rest. They start once this start's withheld set is committed ([`Self::withhold`]), or,
    /// for a store opened with [`RepairStart::FirstWait`], at the first access that waits for one, this one included. A
    /// repair that fails is not tried again in this start: every access that rests on its session fails with
    /// [`DbError::Recovery`], and what the session is owed stays in the index for the next start.
    pub fn reconciled(&self) -> impl Future<Output = Result<(), DbError>> + Send + 'static {
        let settled = self.shared.gate.settled(Need::All);
        async move { Ok(settled.await?) }
    }

    /// Where the repairs owed at open stand.
    pub fn repairs(&self) -> RepairReport {
        self.shared.gate.report()
    }

    /// The number of reads and writes that waited for a session's repair so far.
    #[cfg(test)]
    pub(crate) fn reconcile_waiters(&self) -> watch::Receiver<usize> {
        self.shared.gate.waiters()
    }

    /// The gate's verdict on the worker rows ([`Need::Workers`]), with no read.
    #[cfg(test)]
    pub(crate) fn worker_rows_projected(&self) -> impl Future<Output = Result<(), DbError>> + Send + 'static {
        let settled = self.shared.gate.settled(Need::Workers);
        async move { Ok(settled.await?) }
    }

    /// Resolves once no repair is queued or running; what is held for a rewrite or failed stays so, and certifies nothing.
    #[cfg(test)]
    pub(crate) async fn repairs_idle(&self) {
        let mut changes = self.shared.gate.changes();
        while self.shared.gate.report().pending != 0 {
            changes.changed().await.expect("the gate lives");
        }
    }

    /// The sessions repaired so far, in the order their repairs ended.
    #[cfg(test)]
    pub(crate) fn repair_order(&self) -> Vec<String> {
        self.shared.gate.order()
    }

    /// The sessions the repair threads took so far, in the order they were handed out: a rebuild repairs on several
    /// threads, so the order repairs end in is not the order they were given.
    #[cfg(test)]
    pub(crate) fn repair_taken(&self) -> Vec<String> {
        self.shared.gate.taken()
    }

    /// The writer stops at once (what is queued behind the close is dropped, its waiters answered `Stopped`) and its connection
    /// closes, and the read pool's idle connections close, so the database files can be removed while other handles still exist
    /// (a test's teardown; the exec's private root after its core stopped). Returns once the writer thread has ended.
    pub fn close(&self) {
        self.shared.gate.close(|| {
            let handle = self.shared.writer.lock().expect("writer handle").take();
            if let Some(handle) = handle {
                let _ = handle.join();
            }
        });
        // After the pool closed: a repair in flight fails its next step, and its thread holds no file of the data dir on.
        let repairs = std::mem::take(&mut *self.shared.repairs.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
        for repairs in repairs {
            let _ = repairs.join();
        }
    }

    /// Connects the sink of the catalog row writes. Set once; the second call is refused.
    pub fn observe_rows(&self, sink: Arc<dyn RowSink>) -> Result<(), &'static str> {
        self.shared.rows.set(sink).map_err(|_| "the row sink is already set")
    }

    /// A writer request that concerns no session in particular: sent at once.
    pub(super) async fn ask(&self, make: impl FnOnce(Ack) -> Command) -> Result<(), DbError> {
        self.shared.gate.ask(&[], make).await
    }

    /// A writer request that concerns `session`: sent once its repair, when it is owed one, ended.
    pub(super) async fn ask_of(&self, session: &str, make: impl FnOnce(Ack) -> Command) -> Result<(), DbError> {
        self.shared.gate.ask(&[session], make).await
    }

    /// Binds the archive authority's snapshot ([`crate::archive_state::ArchiveStates::bind_index`]). Set once.
    pub fn bind_archive(&self, view: crate::archive_state::ArchiveView) -> Result<(), &'static str> {
        self.shared.archive.set(view).map_err(|_| "the archive authority is already bound")
    }

    /// The archive snapshot the listings resolve through; none before the authority is bound.
    pub(crate) fn archive_snapshot(&self) -> Option<Arc<ArchiveSnapshot>> {
        bound_archive(&self.shared.archive)
    }

    /// The rows of `sessions` take their archive entries as the authority holds them when the writer gets to them; each row that
    /// changed is told to the row sink. Resolves once committed. The sessions a failed projection left owed go with it. A debt is
    /// settled only by a projection that read its state after the failure was noted (its read sequence is past the debt's), so an
    /// older projection answered late never clears a newer failure; a failure leaves every one of them owed.
    pub async fn project_archive(&self, sessions: Vec<String>) -> Result<(), DbError> {
        let mut seen = HashSet::new();
        let mut all: Vec<String> = self.owed().keys().cloned().collect();
        seen.extend(all.iter().cloned());
        all.extend(sessions.into_iter().filter(|id| seen.insert(id.clone())));
        if all.is_empty() {
            return Ok(());
        }
        let read = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let projected = self.project_archive_once(all, read.clone()).await;
        #[cfg(any(test, feature = "test-support"))]
        {
            let held = self.shared.archive_ack_hold.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
            if let Some((arrived, go)) = held {
                let _ = arrived.send(());
                let _ = go.await;
            }
        }
        let mut owed = self.owed();
        match &projected {
            Ok(()) => {
                let read = read.load(std::sync::atomic::Ordering::SeqCst);
                owed.retain(|id, debt| !(seen.contains(id) && *debt < read));
            }
            Err(_) => {
                raise_debts(&mut owed, seen, self.shared.archive_reads.load(std::sync::atomic::Ordering::SeqCst));
            }
        }
        projected
    }

    /// Records `sessions` as owed a projection without waiting for the writer: [`search`](Self::search) and the next
    /// [`project_archive`](Self::project_archive) settle them.
    pub fn owe_archive(&self, sessions: Vec<String>) {
        raise_debts(&mut self.owed(), sessions, self.shared.archive_reads.load(std::sync::atomic::Ordering::SeqCst));
    }

    pub(super) fn owed(&self) -> std::sync::MutexGuard<'_, HashMap<String, u64>> {
        self.shared.archive_owed.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(super) async fn project_archive_once(&self, sessions: Vec<String>, read: Arc<std::sync::atomic::AtomicU64>) -> Result<(), DbError> {
        #[cfg(any(test, feature = "test-support"))]
        if self.shared.archive_faults.try_update(std::sync::atomic::Ordering::SeqCst, std::sync::atomic::Ordering::SeqCst, |n| n.checked_sub(1)).is_ok() {
            return Err(DbError::Write("the test's injected archive projection failure".into()));
        }
        self.ask(|ack| Command::Archive { sessions, read, ack }).await
    }

    /// The next archive projection holds its bookkeeping once its write answered (a test's): `.0` tells it arrived, `.1` lets it go.
    #[cfg(any(test, feature = "test-support"))]
    pub fn hold_archive_ack(&self) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        let (arrived_tx, arrived) = oneshot::channel();
        let (go, go_rx) = oneshot::channel();
        *self.shared.archive_ack_hold.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some((arrived_tx, go_rx));
        (arrived, go)
    }

    /// The next `n` archive projections fail (a test's).
    #[cfg(any(test, feature = "test-support"))]
    pub fn fail_archive_projections(&self, n: usize) {
        self.shared.archive_faults.store(n, std::sync::atomic::Ordering::SeqCst);
    }

    /// Whether a failed archive projection is still owed.
    pub fn archive_owed(&self) -> bool {
        !self.owed().is_empty()
    }

    /// Catalog row write, coalesced per session; resolves once committed.
    /// The row is built by `summary::catalog_row` from `head` and the session's projected
    /// message state when it is written.
    pub async fn upsert(&self, head: CatalogHead, dirty: DirtyMark) -> Result<(), DbError> {
        let session = head.session.clone();
        self.ask_of(&session, |ack| Command::Upsert { head: Arc::new(head), dirty, ack: Some(ack) }).await
    }

    /// RL §9.2 rule 1: committed before the activation's first append. An error when the index holds no row of `session`
    /// for the log `log_id`: nothing is marked, and nothing may be appended.
    /// The mark names `activation` ([`new_activation`]), in the same transaction: only the retirement of that activation
    /// clears it, whichever process marked the session meanwhile.
    pub async fn mark_dirty(&self, session: &str, log_id: &str, activation: u64) -> Result<(), DbError> {
        let (id, log_id) = (session.to_owned(), log_id.to_owned());
        self.ask_of(session, |ack| Command::MarkDirty { session: id, log_id, activation, ack }).await
    }

    /// The last projection of a journal writer that closed cleanly (`LogWriter::close`): `projection` holds the frame the
    /// close appended, or none, and the session's final head. Queued in the order of the session's projections; the wait
    /// resolves `Ok` once the session's row is committed clean, in one transaction with the row, which is only when the
    /// index holds the log `retirement` names through its end (every projection before it, and the fork view the row is
    /// built from). Otherwise the mark stays, the row is written as any other, and the wait resolves with the reason.
    pub async fn queue_retirement(&self, projection: Projection, retirement: Retirement) -> Result<Committed, DbError> {
        let session = projection.session.clone();
        let answer = self.shared.gate.queue(&[&session], |ack| Command::Retire { projection, retirement, ack }).await?;
        Ok(Box::pin(gate::answered(answer)))
    }

    pub async fn set_status(&self, session: &str, status: SessionStatus, damage: Option<String>) -> Result<(), DbError> {
        let id = session.to_owned();
        self.ask_of(session, |ack| Command::Status { session: id, status, damage, ack }).await
    }

    pub async fn mark_deleted(&self, session: &str) -> Result<(), DbError> {
        let id = session.to_owned();
        self.ask_of(session, |ack| Command::Delete { session: id, ack }).await
    }

    /// The projection of a barrier; resolves when every frame is committed, and the session's catalog row with them (built from
    /// this head or a newer one; a fork whose inherited state is still being computed keeps its row until that is done).
    pub async fn project(&self, projection: Projection) -> Result<(), DbError> {
        let session = projection.session.clone();
        self.ask_of(&session, |ack| Command::Project { projection, ack: Some(ack) }).await
    }

    /// [`project`](Self::project) in two steps: resolves once the projection is queued at the writer, with the wait until every
    /// frame and the session's row are committed. The writer applies projections in the order they were queued, and a transaction
    /// takes every one queued when it starts, within its bounds.
    pub async fn queue_projection(&self, projection: Projection) -> Result<Committed, DbError> {
        let session = projection.session.clone();
        let answer = self.shared.gate.queue(&[&session], |ack| Command::Project { projection, ack: Some(ack) }).await?;
        Ok(Box::pin(gate::answered(answer)))
    }

    /// The rows of `session` (under `<data>/sessions`) rebuilt from its rewritten log, the replaced rows overwritten in
    /// the database and gone from the WAL; resolves once that is done.
    pub async fn reproject(&self, rewrite: Rewritten) -> Result<(), DbError> {
        #[cfg(feature = "test-support")]
        if self.shared.refuse_reproject.swap(false, std::sync::atomic::Ordering::SeqCst) {
            return Err(DbError::Write("the test's injected rewrite projection failure".into()));
        }
        // The rewriter's own work on a session it may hold: it goes to the writer by the private way and waits at no gate
        // (the session is not ready before this and its release are done). The log is decoded in this lane job, and the
        // writer applies what it reads a transaction at a time, behind the serving core's writes.
        let (pool, sender) = self.shared.gate.private();
        pool.run_in_lane(move |_, _| replay_rewritten(&sender, &rewrite).map_err(DbError::Write)).await
    }

    /// Refuse the next request to replace a rewritten session's rows.
    #[cfg(feature = "test-support")]
    pub fn refuse_next_reproject(&self) {
        self.shared.refuse_reproject.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// The UI language changed: placeholder titles refold in maintenance steps.
    pub async fn set_placeholder_labels(&self, labels: PlaceholderLabels) -> Result<(), DbError> {
        self.ask(|ack| Command::Labels { labels, ack }).await
    }

    /// The gated read of this store ([`gate::Gate::read_exact`]): each method names what its answer rests on, and no
    /// caller chooses it.
    pub(super) fn read<T: Send + 'static>(
        &self,
        need: Need,
        f: impl FnOnce(&Connection) -> Result<T, DbError> + Send + 'static,
    ) -> impl Future<Output = Result<T, DbError>> + Send + 'static {
        let read = self.shared.gate.read_exact(need, f);
        async move { Ok(read.await?) }
    }

    /// A read over `lineage`: a fork is ready only with the bases it reads.
    pub(super) fn read_lineage<T: Send + 'static>(
        &self,
        lineage: Vec<LineageLevel>,
        f: impl FnOnce(&Connection, &[LineageLevel]) -> Result<T, DbError> + Send + 'static,
    ) -> impl Future<Output = Result<T, DbError>> + Send + 'static {
        self.read(Need::of(&levels(&lineage)), move |c| f(c, &lineage))
    }

    /// A read of `sessions` by name.
    pub(super) fn read_of<T: Send + 'static>(
        &self,
        sessions: &[&str],
        f: impl FnOnce(&Connection) -> Result<T, DbError> + Send + 'static,
    ) -> impl Future<Output = Result<T, DbError>> + Send + 'static {
        self.read(Need::of(sessions), f)
    }

    /// [`read_of`](Self::read_of) on the calling thread, for code already inside a lane job: the same verdict.
    pub(super) fn with_of<T>(&self, sessions: &[&str], f: impl FnOnce(&Connection) -> Result<T, DbError>) -> Result<T, DbError> {
        Ok(self.shared.gate.with_exact(&Need::of(sessions), f)?)
    }

    /// What the next start would have to repair if the process ended now ([`owed_repairs`]): the marked sessions and those
    /// whose rows hold frames past their cursor, in id order. Empty: the next start repairs nothing. The debts themselves,
    /// not a projection: read as they stand.
    pub async fn owed_repairs(&self) -> Result<Vec<String>, DbError> {
        self.shared.gate.manifest(|c| Ok(owed_repairs(c)?)).await
    }

    /// RL §9.2 rule 5.
    pub async fn dirty_sessions(&self) -> Result<Vec<String>, DbError> {
        self.read(Need::All, |c| {
            let mut stmt = c.prepare_cached("SELECT id FROM sessions WHERE dirty = 1")?;
            let rows = stmt.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
            Ok(rows)
        })
        .await
    }

    /// The next frame to project.
    pub async fn projected(&self, session: &str) -> Result<Option<FramePos>, DbError> {
        let id = session.to_owned();
        self.read_of(&[session], move |c| projected_on(c, &id)).await
    }

    /// Whether the projection has reached this exact durable log end, including its identity.
    pub fn history_projected_through_on_lane(&self, _lane: &InLane<InteractiveIo>, session: &str, log_id: &str, end: FramePos) -> Result<bool, DbError> {
        self.with_of(&[session], |c| {
            Ok(c.prepare_cached(
                "SELECT EXISTS (SELECT 1 FROM sessions WHERE id = ?1 AND log_id = ?2
             AND projected_ordinal = ?3 AND projected_file_no = ?4 AND projected_offset = ?5)",
            )?
            .query_row(params![session, log_id, end.ordinal as i64, end.file_no, end.offset as i64], |r| r.get(0))?)
        })
    }

    /// The session's prompt history (`OpenedLog.prompts`): the newest 50 distinct prompts
    /// of its lineage, newest first: its own (`prompt_history`), then each base's below
    /// the fork point and `cut`, live as of the fork (as history pages). Inside the open's
    /// J2 job on the read lane.
    pub fn prompts_on_lane(&self, _lane: &InLane<InteractiveIo>, lineage: &[LineageLevel], cut: Option<u64>) -> Result<Vec<String>, DbError> {
        self.with_of(&levels(lineage), |c| {
            let mut seen = std::collections::HashSet::new();
            let mut out = Vec::new();
            let mut own = c.prepare_cached(PROMPTS_SQL)?;
            let mut rows = own.query(params![lineage[0].session, PROMPT_HISTORY_LIMIT as i64])?;
            while let Some(r) = rows.next()? {
                let (key, text): (String, String) = (r.get(0)?, r.get(1)?);
                if seen.insert(key) {
                    out.push(text);
                }
            }
            for level in &lineage[1..] {
                if out.len() >= PROMPT_HISTORY_LIMIT {
                    break;
                }
                let end = level.end.unwrap_or(u64::MAX);
                let before = cut.map_or(end, |c| c.min(end));
                let mut stmt = c.prepare_cached(BASE_PROMPTS_SQL)?;
                let mut rows = stmt.query(params![level.session, before.min(i64::MAX as u64) as i64, end.min(i64::MAX as u64) as i64])?;
                while out.len() < PROMPT_HISTORY_LIMIT
                    && let Some(r) = rows.next()?
                {
                    let (key, text): (String, String) = (r.get(0)?, r.get(1)?);
                    if seen.insert(key) {
                        out.push(text);
                    }
                }
            }
            Ok(out)
        })
    }

    /// P §9.2 thread-scope lookup: the indexed op of `session` (records not yet projected
    /// are the session actor's to check).
    pub async fn thread_op(&self, session: &str, op_id: &str) -> Result<Option<ThreadOp>, DbError> {
        let (id, op_id) = (session.to_owned(), op_id.to_owned());
        self.read_of(&[session], move |c| thread_op_on(c, &id, &op_id)).await
    }

    /// The receipt of submission `submission` of `session` as projected so far ([`Self::submission_on_lane`]).
    pub async fn submission(&self, session: &str, submission: &str) -> Result<Option<serde_json::Value>, DbError> {
        let (id, submission) = (session.to_owned(), submission.to_owned());
        self.read_of(&[session], move |c| submission_on(c, &id, &submission)).await
    }

    /// `thread_op` inside a job already on the read lane: answered on the job's thread, so the job never waits for a lane slot
    /// behind itself.
    pub fn thread_op_on_lane(&self, _lane: &InLane<InteractiveIo>, session: &str, op_id: &str) -> Result<Option<ThreadOp>, DbError> {
        self.with_of(&[session], |c| thread_op_on(c, session, op_id))
    }

    /// The answer the first acceptance of submission `submission` of `session` got (`submissions`), on the read lane.
    pub fn submission_on_lane(&self, _lane: &InLane<InteractiveIo>, session: &str, submission: &str) -> Result<Option<serde_json::Value>, DbError> {
        self.with_of(&[session], |c| submission_on(c, session, submission))
    }

    /// The ops of `session` that `op/status{fence}` fenced (P §9.4): an actor refuses them at
    /// load, so a fence survives a reload.
    pub async fn fenced_ops(&self, session: &str) -> Result<Vec<String>, DbError> {
        let id = session.to_owned();
        self.read_of(&[session], move |c| fenced_ops_on(c, &id)).await
    }

    /// `fenced_ops` inside a job already on the read lane.
    pub fn fenced_ops_on_lane(&self, _lane: &InLane<InteractiveIo>, session: &str) -> Result<Vec<String>, DbError> {
        self.with_of(&[session], |c| fenced_ops_on(c, session))
    }

    /// The compaction dividers of the display history placed before rows of
    /// `lineage[level]` with ordinals in `[from, to)` (a page's span, `to` exclusive;
    /// `u64::MAX` for the newest page), in display order. Each live `compacted` frame of the
    /// lineage is one divider (1.4.5's "Conversation compacted" row), shown immediately
    /// before the first displayed row of `lineage[level]` with ordinal ≥ `boundary`: the
    /// oldest message row its replacement kept, wherever the lineage holds it (a fork keeps
    /// rows it inherited: 1.4.5 restores the fork's own copy of them after the divider), else
    /// the end of the rows before the compaction. A compaction a rewind or `clear`
    /// superseded has none. Finding an inherited kept row costs one indexed lookup per
    /// replacement entry and deeper level, on the read lane.
    pub async fn dividers(&self, lineage: Vec<LineageLevel>, cut: Option<u64>, level: usize, from: u64, to: u64) -> Result<Vec<Divider>, DbError> {
        self.read_lineage(lineage, move |c, lineage| dividers_on(c, lineage, cut, level, from, to)).await
    }

    /// `dividers` inside a job already on the read lane.
    pub fn dividers_on_lane(
        &self,
        _lane: &InLane<InteractiveIo>,
        lineage: &[LineageLevel],
        cut: Option<u64>,
        level: usize,
        from: u64,
        to: u64,
    ) -> Result<Vec<Divider>, DbError> {
        self.with_of(&levels(lineage), |c| counted(c, lineage, |c| dividers_on(c, lineage, cut, level, from, to)))
    }

    /// The JSON list row of a session; `None` for a session whose log has no readable
    /// `session` frame (1.4.5 reads such a file as no session) or that was deleted.
    pub async fn summary(&self, session: &str) -> Result<Option<String>, DbError> {
        let id = session.to_owned();
        let found: Option<(String, bool)> = self
            .read_of(&[session], move |c| {
                Ok(c.prepare_cached(&format!("SELECT summary, {WITHHELD_COL} FROM sessions WHERE id = ?1 AND log_id <> '' AND deleted = 0"))?
                    .query_row([&id], |r| Ok((r.get(0)?, r.get(1)?)))
                    .optional()?)
            })
            .await?;
        Ok(found.map(|(summary, withheld)| if withheld { withheld::blank_summary(&summary) } else { summary }))
    }

    /// The header members a listing reads of a session (`worker::LISTED_FIELDS`), from its catalog row. The outer `None`:
    /// the index cannot answer for the session (no row, a row behind its log, or a deleted one) and its record is the
    /// source; the inner `None`: a session kept only to host a worker row. A session whose repair is owed and not done
    /// (or failed) is one the index cannot answer for, as a marked one: a listing does not wait for it.
    pub async fn listed(&self, session: &str) -> Result<Option<Option<String>>, DbError> {
        // Read before the row: a session repaired in between is answered as not answerable, never from the row before.
        if self.shared.gate.unavailable().contains(session) {
            return Ok(None);
        }
        let sessions = vec![session.to_owned()];
        Ok(self.shared.gate.manifest(move |c| listed_on(c, &sessions)).await?.pop().flatten())
    }

    /// [`listed`](Self::listed) of every session of a listing, in order and in one read, on the calling thread (a job of
    /// the read lane): a listing names hundreds of sessions, and a read each filled the lane's queue. The caller queues
    /// the one job, so a full queue is waited out there and never answered as "the index cannot say".
    pub fn listed_many(&self, _lane: &InLane<InteractiveIo>, sessions: &[String]) -> Result<Vec<Option<Option<String>>>, DbError> {
        let unavailable = self.shared.gate.unavailable();
        let mut listed = self.shared.gate.manifest_here(|c| listed_on(c, sessions))?;
        for (session, row) in sessions.iter().zip(&mut listed) {
            if unavailable.contains(session) {
                *row = None;
            }
        }
        Ok(listed)
    }

    /// What the index knows of the sessions that may name the sidecars of session `own` (no session log is opened):
    /// the sessions whose reference set names it, in id order, a deleted one and `own` left out; the first session it
    /// holds as not readable (`status` other than `ok`); a copy whose set names it that the process of boot `boot` is
    /// still making; and every other listed session whose set is unknown (its header holds none and no scan of its
    /// transcript is current), with the ordinal it is projected to.
    pub async fn offload_referencers(&self, own: &str, boot: &str) -> Result<OffloadReferencers, DbError> {
        // It decides from every session's row: a row not yet repaired may lack a reference its log holds.
        let (own, boot) = (own.to_owned(), boot.to_owned());
        let segment = crate::offload_sources::segment_key(&crate::offload_sources::safe_segment(&own));
        self.read(Need::All, move |c| {
            let unreadable: Option<String> =
                c.prepare_cached("SELECT id FROM sessions WHERE deleted = 0 AND status <> 'ok' ORDER BY id LIMIT 1")?.query_row([], |r| r.get(0)).optional()?;
            let mut rows = c.prepare_cached(
                "SELECT r.session FROM offload_refs r LEFT JOIN sessions s ON s.id = r.session
                 WHERE r.source = ?1 AND r.session <> ?2 AND coalesce(s.deleted, 0) = 0 ORDER BY r.session",
            )?;
            let sessions = rows.query_map(params![segment, own], |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?;
            let copying = c
                .prepare_cached(
                    "SELECT m.session, m.source FROM offload_marks m JOIN offload_refs r ON r.session = m.session AND r.source = ?1
                     WHERE m.boot = ?2 AND m.session <> ?3 ORDER BY m.session LIMIT 1",
                )?
                .query_row(params![segment, boot, own], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
                .optional()?;
            let mut rows = c.prepare_cached(
                "SELECT s.id, s.projected_ordinal FROM sessions s LEFT JOIN offload_known k ON k.session = s.id
                 WHERE s.deleted = 0 AND s.status = 'ok' AND s.log_id <> '' AND s.id <> ?1
                   AND (k.session IS NULL OR k.rules <> ?2 OR (k.ordinal IS NOT NULL AND k.ordinal <> s.projected_ordinal)
                        OR (k.ordinal IS NOT NULL AND EXISTS (SELECT 1 FROM meta m WHERE m.key = 'hole:' || s.id)))
                 ORDER BY s.id",
            )?;
            let unknown = rows
                .query_map(params![own, crate::offload_sources::RULES], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(OffloadReferencers { sessions, unreadable, copying, unknown })
        })
        .await
    }

    /// Stores what a scan of the transcript of `session` (a session whose header holds no set) at `ordinal` names
    /// (`record_offload_scan`).
    pub async fn record_offload_scan(&self, session: &str, ordinal: i64, sources: Vec<String>) -> Result<(), DbError> {
        let id = session.to_owned();
        self.ask_of(session, |ack| Command::OffloadScan { session: id, ordinal, sources, ack }).await
    }

    /// The raw header `title` of a session (1.4.5 `readStoredSessionMetadata`'s
    /// `session.title || null`); `None` when it has none, is not listed or was deleted.
    pub async fn title(&self, session: &str) -> Result<Option<String>, DbError> {
        let id = session.to_owned();
        self.read_of(&[session], move |c| {
            Ok(c.prepare_cached(
                "SELECT title FROM sessions WHERE id = ?1 AND log_id <> '' AND deleted = 0
                 AND NOT EXISTS (SELECT 1 FROM withheld_sessions w WHERE w.id = sessions.id)",
            )?
            .query_row([&id], |r| r.get(0))
            .optional()?
            .flatten())
        })
        .await
    }

    /// The sessions not deleted whose header carries `child`'s archived result (`archived_agents`). A lookup from the
    /// child to its parents: any session may be one, so an empty answer is one only with every session owed its rows
    /// projected, and the failure of one of them is the answer instead.
    pub async fn archived_agent_parents(&self, child: &str) -> Result<Vec<String>, DbError> {
        let child = child.to_owned();
        self.read(Need::All, move |c| {
            let mut stmt = c.prepare_cached(
                "SELECT a.session FROM archived_agents a JOIN sessions s ON s.id = a.session
                 WHERE a.child = ?1 AND s.deleted = 0 AND s.log_id <> '' ORDER BY a.session",
            )?;
            let rows = stmt.query_map([&child], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    /// Whether the session was deleted (its header's delete mark, or `mark_deleted`);
    /// `None` for a session the index does not hold (never created, or purged).
    pub async fn deleted(&self, session: &str) -> Result<Option<bool>, DbError> {
        let id = session.to_owned();
        self.read_of(&[session], move |c| Ok(c.prepare_cached("SELECT deleted FROM sessions WHERE id = ?1")?.query_row([&id], |r| r.get(0)).optional()?)).await
    }

    /// Every session the index holds as deleted, in one read ([`deleted`](Self::deleted) for all of them).
    pub async fn deleted_ids(&self) -> Result<std::collections::HashSet<String>, DbError> {
        self.read(Need::All, move |c| {
            let mut stmt = c.prepare_cached("SELECT id FROM sessions WHERE deleted = 1")?;
            Ok(stmt.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?)
        })
        .await
    }

    /// The purge the boot defers while projections are owed ([`Writer::boot_purge`]): it waits for the gate's verdict on
    /// every session ([`Need::All`]) and then purges as any other does, each removal decided again on a certified read. A
    /// failed repair defers it to the next start (`Err` with that failure): nothing is removed.
    pub async fn purge_once_projected(&self, lane: MaintenanceIo, data: PathBuf) -> Result<Vec<String>, DbError> {
        self.shared.gate.settled(Need::All).await?;
        self.purge_deleted(lane, data).await
    }

    /// Whether a session owed its rows at open is not ready: queued, running, held for its rewrite, or failed. While
    /// one is, a missing fork edge or reference proves nothing, and nothing is removed for the lack of one.
    pub fn owes_projection(&self) -> bool {
        !matches!(self.shared.gate.settled_now(&Need::All), Ok(true))
    }

    /// Removes the files and index rows of every deleted session no live thread's lineage
    /// reads, and returns their ids in removal order. A deleted session that is a fork base
    /// stays while any session forked from it (at any depth) is not deleted: the fork reads
    /// its base's logs. Each removal unlinks the first log file (a rebuild then no longer
    /// sees the folder), then the folder, on the maintenance lane; then the writer drops the
    /// index rows in maintenance steps of `STEP_ROWS` rows, the catalog row last. A base whose
    /// last fork went is removed in the same call. Run it after a delete; `open` runs the
    /// same purge at boot, so an interrupted removal resumes.
    pub async fn purge_deleted(&self, lane: MaintenanceIo, data: PathBuf) -> Result<Vec<String>, DbError> {
        let mut purged = Vec::new();
        // As at boot ([`Writer::boot_purge`]): that no fork reads a deleted session is known only with every session's
        // fork edge in. Until then (and for good in a start in which a repair failed) it is deferred, never concluded: a
        // later purge (the next delete's, the deferred one, or the next start's) removes what this leaves.
        if self.owes_projection() {
            return Ok(purged);
        }
        loop {
            // A session owing its sensitive rewrite is not removed while its rewrite may be moving its folder
            // (`PURGEABLE_ALL_SQL` leaves it out): a later purge (the next delete's, or the next start's) removes it once
            // it is released. Each removal is decided on its own certified read of every session.
            let found = self.read(Need::All, move |c| Ok(c.prepare_cached(PURGEABLE_ALL_SQL)?.query_row([], |r| r.get::<_, String>(0)).optional()?));
            let Some(session) = found.await? else { return Ok(purged) };
            let dir = data.join("sessions").join(&session);
            lane.submit_wait(&CancellationToken::new(), move |lane| remove_session_dir(lane, &dir)).await.map_err(lane_unrun)?.await.map_err(lane_lost)??;
            let id = session.clone();
            self.ask_of(&session, |ack| Command::Purge { session: id, ack }).await?;
            purged.push(session);
        }
    }

    /// The worker rows (FORMAT.md §8.2 worker index) in `scope`, of tag `tag` when given
    /// (a cleaned tag; '' finds the rows without one), newest session first.
    pub async fn worker_rows(&self, tag: Option<&str>, scope: WorkerScope) -> Result<Vec<WorkerRow>, DbError> {
        let tag = tag.map(str::to_owned);
        self.read(Need::Workers, move |c| {
            let sql = crate::worker::ROWS_SQL[usize::from(tag.is_some())][match scope {
                WorkerScope::Owner(_) => 0,
                WorkerScope::HostPid(_) => 1,
                WorkerScope::All => 2,
            }];
            let mut args: Vec<rusqlite::types::Value> = Vec::with_capacity(2);
            match scope {
                WorkerScope::Owner(owner) => args.push(owner.into()),
                WorkerScope::HostPid(pid) => args.push(pid.into()),
                WorkerScope::All => {}
            }
            args.extend(tag.map(rusqlite::types::Value::from));
            let mut stmt = c.prepare_cached(sql)?;
            // The row and its withheld state are one statement (`rows_sql!`'s fourth column).
            let rows = stmt.query_map(rusqlite::params_from_iter(args), |r| {
                let mut worker = serde_json::from_str(r.get_ref(1)?.as_str()?)
                    .map_err(|e| rusqlite::Error::FromSqlConversionFailure(1, rusqlite::types::Type::Text, Box::new(e)))?;
                let mut summary: String = r.get(2)?;
                if r.get::<_, bool>(3)? {
                    withheld::keep_structural(&mut worker);
                    summary = withheld::blank_summary(&summary);
                }
                Ok(WorkerRow { session: r.get(0)?, worker, summary })
            })?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
        .await
    }

    /// The worker index the agent registry loads, from the revision it holds (`None`: none yet): the revision now and
    /// every session written since, with the sessions in `also` read again whatever their revision; every listed session
    /// when `since` is `None` or a revision this index never reached. The revision and the rows are one read transaction,
    /// so they are one committed state, whichever connection or process wrote it (FORMAT.md §8.2 worker index revision).
    ///
    /// A row's withheld state is a column of the statement that reads it, in the same read transaction as the revision:
    /// a release commits the cleared state and the moved revision together, so a load sees a row blank at the revision
    /// before the release or in full at the one after, never blank at the later one.
    pub async fn worker_index_since(&self, since: Option<(u64, u64)>, also: Vec<String>) -> Result<crate::worker::WorkerIndexRead, DbError> {
        #[cfg(test)]
        let hold = self.shared.worker_read_hold.lock().expect("hold").take();
        self.read(Need::Workers, move |c| {
            let own = read_snapshot(c)?;
            let tx: &Connection = own.as_deref().unwrap_or(c);
            let (revision, floor, generation) =
                tx.query_row(crate::worker::REVISION_SQL, [], |r| Ok((r.get::<_, i64>(0)? as u64, r.get::<_, i64>(1)? as u64, r.get::<_, i64>(2)? as u64)))?;
            let full = since.is_none_or(|(held, rev)| held != generation || rev > revision || rev < floor);
            let sessions = if full {
                let mut stmt = tx.prepare_cached(crate::worker::INDEXED_ALL_SQL)?;
                stmt.query_map([], indexed_session)?.collect::<Result<_, _>>()?
            } else {
                indexed_since(tx, since.map_or(0, |(_, rev)| rev) as i64, also)?
            };
            #[cfg(test)]
            if let Some(hold) = hold {
                hold();
            }
            Ok(crate::worker::WorkerIndexRead { revision, generation, full, sessions })
        })
        .await
    }

    /// Test support: the index row of `session`'s op `op_id` removed, as a projection the index never took leaves it. Written
    /// by the index writer, in order with its appends. Refused when there is no such row.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn forget_thread_op(&self, session: &str, op_id: &str) -> Result<(), DbError> {
        let (id, op_id) = (session.to_owned(), op_id.to_owned());
        self.ask_of(session, |ack| Command::ForgetThreadOp { session: id, op_id, ack }).await
    }

    /// Test support: `session`'s `worker` map replaced (`None`: removed) by a connection of its own, committed as another
    /// process writing the index would.
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_worker_elsewhere(&self, session: &str, worker: Option<&serde_json::Map<String, serde_json::Value>>) {
        let mut header = serde_json::Map::new();
        if let Some(map) = worker {
            header.insert("worker".into(), serde_json::Value::Object(map.clone()));
        }
        let keys = crate::worker::WorkerKeys::of(&header);
        let conn = Connection::open(&self.shared.path).expect("the index opens");
        conn.execute(
            "UPDATE sessions SET worker = ?1, worker_tag = ?2, worker_owner = ?3, worker_host_pid = ?4 WHERE id = ?5",
            params![
                keys.as_ref().map(|k| &k.map),
                keys.as_ref().map(|k| &k.tag),
                keys.as_ref().and_then(|k| k.owner.as_ref()),
                keys.as_ref().and_then(|k| k.host_pid),
                session
            ],
        )
        .expect("the other connection's write");
    }

    /// The newest session `owner` ran under `tag` (1.4.5 `lastTagSession`, open or closed),
    /// by the session's own `agentTag` (a cleaned tag) and owner.
    pub async fn newest_tag_session(&self, tag: &str, owner: &str) -> Result<Option<TagSession>, DbError> {
        let (tag, owner) = (tag.to_owned(), owner.to_owned());
        // Any session may carry the tag: "none ran under it" is an answer only over every session.
        self.read(Need::All, move |c| {
            Ok(c.prepare_cached(crate::worker::NEWEST_TAG_SQL)?
                .query_row([&tag, &owner], |r| {
                    let summary: String = r.get(1)?;
                    let summary = if r.get::<_, bool>(2)? { withheld::blank_summary(&summary) } else { summary };
                    Ok(TagSession { session: r.get(0)?, summary })
                })
                .optional()?)
        })
        .await
    }

    /// The list rows of the agent-only sessions (`visibility` 'agent-only'), the
    /// candidates of 1.4.5 agent rehydration; most recent activity first.
    pub async fn agent_only_sessions(&self) -> Result<Vec<String>, DbError> {
        self.agent_only(AGENT_ONLY_SQL).await
    }

    /// [`Self::agent_only_sessions`] of the sessions not closed.
    pub async fn open_agent_only_sessions(&self) -> Result<Vec<String>, DbError> {
        self.agent_only(AGENT_ONLY_OPEN_SQL).await
    }

    pub(super) async fn agent_only(&self, sql: &'static str) -> Result<Vec<String>, DbError> {
        self.read(Need::Workers, move |c| {
            let mut stmt = c.prepare_cached(sql)?;
            let rows = stmt.query_map([], |r| {
                let summary: String = r.get(0)?;
                Ok(if r.get::<_, bool>(1)? { withheld::blank_summary(&summary) } else { summary })
            })?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
        .await
    }

    /// Session search (FORMAT.md §8.2): summaries in result order.
    pub async fn search(&self, query: &str, limit: usize, after: Option<SearchCursor>) -> Result<Vec<String>, DbError> {
        // It filters and orders by the projected `archived` column: an owed projection is settled first, or the search fails.
        if self.archive_owed() {
            self.project_archive(Vec::new()).await?;
        }
        let (sql, arg, limit) = search_statement(query, limit);
        // A page of matches over every session: it waits for each one owed its rows, and a failed one fails it.
        self.read(Need::All, move |c| {
            let mut stmt = c.prepare_cached(&sql)?;
            let rows = stmt
                .query_map(
                    params![
                        arg,
                        limit as i64,
                        after.as_ref().map(|a| a.archived),
                        after.as_ref().map(|a| a.activity),
                        after.as_ref().map(|a| a.id_key.clone())
                    ],
                    |r| {
                        let summary: String = r.get(0)?;
                        Ok(if r.get::<_, bool>(1)? { withheld::blank_summary(&summary) } else { summary })
                    },
                )?
                .collect::<Result<_, _>>()?;
            Ok(rows)
        })
        .await
    }
}
impl SqliteStore {
    /// Lists the sessions the migration has still to convert, each by the row the earlier version kept of it: a head's
    /// `header` and its stats are that row's fields, and its `log_id` is [`PENDING_LOG_ID`]. A session the index holds a
    /// row of is left as it is. All of them are written in one transaction.
    pub async fn list_pending(&self, sessions: Vec<(CatalogHead, crate::summary::MessageStats)>) -> Result<(), DbError> {
        self.ask(|ack| Command::Pending { sessions, ack }).await
    }

    /// The sessions still listed by a pending row that have no log under `<data>/sessions`: listed, and not there. What
    /// its caller withdraws: the complete set, read once every session owed its rows is ready, or an error and nothing.
    pub async fn pending_sessions(&self, data: &Path) -> Result<Vec<String>, DbError> {
        let sessions = data.join("sessions");
        Ok(self
            .shared
            .gate
            .read_exact_in_lane(Need::All, move |lane, c| {
                let mut stmt = c.prepare_cached("SELECT id FROM sessions WHERE log_id = ?1 AND deleted = 0")?;
                let listed: Vec<String> = stmt.query_map([PENDING_LOG_ID], |r| r.get(0))?.collect::<Result<_, _>>()?;
                Ok(listed.into_iter().filter(|id| !easyhub_fsio::is_file(lane, sessions.join(id).join(crate::log::log_name(0)))).collect())
            })
            .await?)
    }

    /// Brings a session whose folder another writer published under `<data>/sessions` while the index is open (the
    /// migration, converting behind a serving core) into the index: its row, then every frame of its log, then the row again
    /// from the folded log, written clean. The row goes through the writer's own upsert, so the row sink is told of it as of
    /// any created session. A session the index already holds a row of is left as it is, unless the row is a pending one
    /// ([`PENDING_LOG_ID`]): that row stays as listed while the frames go in from the cursor it holds, and the folded row
    /// replaces it. A process that ends in between leaves the row to be taken in again, from its cursor.
    ///
    /// Blocks the calling thread on the log's reads and the writer's answers: it must be no runtime's thread.
    pub fn adopt(&self, data: &Path, session: &str) -> Result<(), DbError> {
        let held: Option<String> =
            self.with_of(&[session], |c| Ok(c.prepare_cached("SELECT log_id FROM sessions WHERE id = ?1")?.query_row([session], |r| r.get(0)).optional()?))?;
        // A pending row holds no frame: the row takes the log's identity at its first frame, dirty from there on, so a process
        // that ends after it leaves a session the boot reconcile finishes (and this, on the next run, leaves alone).
        let pending = match held.as_deref() {
            None => false,
            Some(PENDING_LOG_ID) => true,
            Some(_) => return Ok(()),
        };
        let mut to = Adopting { sender: self.shared.gate.feed(&[session])?, pending };
        let dir = data.join("sessions").join(session);
        let mut fold = None;
        let damage = project_session(&mut to, &dir, &crate::blobs::BlobStore::new(data), &mut fold, None)
            .map_err(DbError::Write)?
            .err()
            .map(|(error, at)| damage_text(&dir, at, &error));
        let head = fold.as_ref().map_or_else(|| unreadable_head(session), CatalogHead::of);
        if pending && fold.is_none() {
            // A log with no readable first frame: the row is that of an unreadable session, which is never listed.
            to.arrived(session, &head.log_id, None).map_err(DbError::Write)?;
        }
        to.row(&head, DirtyMark::Clear).map_err(DbError::Write)?;
        if let Some(damage) = damage {
            let session = session.to_owned();
            to.ask(|ack| Command::Status { session, status: SessionStatus::Damaged, damage: Some(damage), ack }).map_err(DbError::Write)?;
        }
        Ok(())
    }
}
