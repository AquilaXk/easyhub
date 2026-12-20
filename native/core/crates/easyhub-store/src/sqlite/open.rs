use super::*;

/// What starts the repairs a store owes at open, besides the commit of the start's withheld set ([`SqliteStore::withhold`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepairStart {
    /// Only that commit: an opener that always commits one before anything is served (the core's boot), so no access
    /// that waits can start a repair that would project a session it withholds.
    WithheldSet,
    /// Also the first access that waits for a repair: an opener that may never commit one, whose waiter would else wait
    /// for ever.
    FirstWait,
}

/// SPEC R31 append transaction bounds.
pub const APPEND_ROWS: usize = 512;
pub const APPEND_BYTES: usize = 1 << 20;
/// SPEC R31 maintenance step bound.
pub const STEP_ROWS: usize = 500;
/// SPEC R31: `wal_checkpoint(PASSIVE)` once the WAL holds this many pages.
pub const WAL_CHECKPOINT_PAGES: i32 = 1000;
/// Added to the [`rebuild_key`] value of a session a rebuild projects first (one that may hold a worker row): the order sorts
/// it ahead of every other, and a later start reads it back from the value.
pub(super) const REBUILD_FIRST: u64 = 1 << 52;
/// SM §11.8: one history page reads at most this many frame bytes.
pub const PAGE_MAX_BYTES: u64 = 4 << 20;
/// Session search: the empty query lists this many rows.
pub const RECENT_SESSION_ROWS: usize = 10;

pub(super) const READ_POOL: usize = 4;

#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    /// Another `application_id`/`user_version`. `SqliteStore::open` rebuilds the index
    /// from the logs instead of returning it; `state/core.sqlite` (user data) returns it.
    #[error("database needs a rebuild: {0}")]
    Rebuild(String),
    /// The transaction carrying this request failed (the writer reports it to every
    /// waiter of that transaction).
    #[error("index write failed: {0}")]
    Write(String),
    #[error("index writer stopped")]
    Stopped,
    /// The repair of a session the request rests on failed in this start ([`ProjectionError::Failed`]): the index has no
    /// answer, which is not to say the data is not there. It is not tried again before the next start.
    #[error("index recovery failed for {session}: {reason}")]
    Recovery { session: String, reason: String },
    /// The read lane's queue is full; the caller retries or reports busy.
    /// A lane refused the job as overloaded (its queue at the far bound, or no healthy worker);
    /// below that bound the job waits for a thread.
    #[error("overloaded: lane")]
    LaneFull,
    /// A job waiting for room on a lane was cancelled before it was queued or ran.
    #[error("lane job cancelled before it ran")]
    LaneCancelled,
    /// The lane shut down before the job ran.
    #[error("lane shut down before the job ran")]
    LaneShutDown,
    /// The lane has no healthy worker to run the job.
    #[error("lane has no healthy worker to run the job")]
    LaneWedged,
    /// The job was queued but its result never arrived (it was dropped, or its thread could not start).
    #[error("lane job result lost")]
    LaneJobLost,
    /// The history changed (a rewind) since the cursor was issued.
    #[error("history cursor is stale")]
    CursorStale,
}

/// Why a waiting submission ([`LaneToken::submit_wait`]) did not queue its job.
pub(super) fn lane_unrun(error: easyhub_rt::SubmitWaitError) -> DbError {
    match error {
        easyhub_rt::SubmitWaitError::Full(_) => DbError::LaneFull,
        easyhub_rt::SubmitWaitError::Wedged(_) => DbError::LaneWedged,
        easyhub_rt::SubmitWaitError::Cancelled => DbError::LaneCancelled,
        easyhub_rt::SubmitWaitError::ShutDown(_) => DbError::LaneShutDown,
    }
}

/// Why an admitted lane job gave no result.
pub(super) fn lane_lost(dropped: easyhub_rt::JobDropped) -> DbError {
    match dropped {
        easyhub_rt::JobDropped::Cancelled => DbError::LaneCancelled,
        easyhub_rt::JobDropped::ShutDown => DbError::LaneShutDown,
        easyhub_rt::JobDropped::Wedged => DbError::LaneWedged,
        easyhub_rt::JobDropped::NotStarted | easyhub_rt::JobDropped::Dropped => DbError::LaneJobLost,
    }
}

/// One read snapshot for a read of several statements: `None` when `c` already reads in one (a gated read's), else a
/// transaction of its own.
pub(crate) fn read_snapshot(c: &Connection) -> rusqlite::Result<Option<Transaction<'_>>> {
    if c.is_autocommit() { c.unchecked_transaction().map(Some) } else { Ok(None) }
}

/// How much of a database file a connection maps ([`open_connection`], [`open_reader`]).
pub(crate) const MMAP_BYTES: i64 = 256 * 1024 * 1024;
/// WHY: Bound each incremental vacuum maintenance pass to 128 pages (~512 KiB at 4 KiB pages) so
/// freelist reclamation after purges never stalls serving writes.
pub(crate) const INCREMENTAL_VACUUM_PAGES: i64 = 128;
/// WHY: `easyhub-store` connections execute more than rusqlite's default 16 cached statements across
/// catalog, history, search, and worker queries; 64 avoids LRU eviction thrashing.
pub(crate) const PREPARED_CACHE_CAPACITY: usize = 64;

fn configure_connection(conn: &Connection) -> Result<(), DbError> {
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "synchronous", crate::fsio::sqlite_synchronous())?;
    conn.pragma_update(None, "wal_autocheckpoint", 0)?;
    conn.pragma_update(None, "foreign_keys", "OFF")?;
    conn.pragma_update(None, "temp_store", "MEMORY")?;
    let page_size: i64 = conn.pragma_query_value(None, "page_size", |r| r.get(0))?;
    conn.pragma_update(None, "journal_size_limit", i64::from(WAL_CHECKPOINT_PAGES) * page_size)?;
    // Page reads come from the OS page cache by mapping, not by a read call and a copy into the connection's 2 MB cache:
    // a scan of the index costs no private memory and no I/O syscalls (the mapping is shared with the page cache).
    conn.pragma_update(None, "mmap_size", MMAP_BYTES)?;
    conn.set_prepared_statement_cache_capacity(PREPARED_CACHE_CAPACITY);
    conn.busy_timeout(std::time::Duration::ZERO)?;
    Ok(())
}

pub(crate) fn open_connection(path: &Path) -> Result<Connection, DbError> {
    let conn = Connection::open(path)?;
    configure_connection(&conn)?;
    Ok(conn)
}

/// Opens a strictly read-only connection for [`ReadPool`]: `SQLITE_OPEN_READ_ONLY` plus `PRAGMA query_only = 1`
/// so no reader can ever mutate the database or contend on write locks, with `temp_store = MEMORY` and mmap reads.
pub(crate) fn open_reader(path: &Path) -> Result<Connection, DbError> {
    let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    conn.pragma_update(None, "query_only", true)?;
    conn.pragma_update(None, "temp_store", "MEMORY")?;
    conn.pragma_update(None, "mmap_size", MMAP_BYTES)?;
    conn.set_prepared_statement_cache_capacity(PREPARED_CACHE_CAPACITY);
    conn.busy_timeout(std::time::Duration::ZERO)?;
    // Warm the connection's schema cache at open so the first query does not pay schema parsing cost.
    let _: Option<i64> = conn.query_row("SELECT 1 FROM sqlite_master LIMIT 1", [], |r| r.get(0)).optional()?;
    Ok(conn)
}

/// Reclaims up to `pages` free pages when `auto_vacuum = INCREMENTAL` has accumulated a freelist.
/// Checks `auto_vacuum` and `freelist_count` first (O(1) header reads) so legacy `auto_vacuum = NONE`
/// files or an empty freelist never start a write transaction. Returns how many freelist pages were reclaimed.
pub(crate) fn incremental_vacuum(conn: &Connection, pages: i64) -> rusqlite::Result<i64> {
    if pages <= 0 {
        return Ok(0);
    }
    let mode: i64 = conn.pragma_query_value(None, "auto_vacuum", |r| r.get(0))?;
    if mode != 2 {
        return Ok(0);
    }
    let before: i64 = conn.pragma_query_value(None, "freelist_count", |r| r.get(0))?;
    if before == 0 {
        return Ok(0);
    }
    conn.execute_batch(&format!("PRAGMA incremental_vacuum({pages})"))?;
    let after: i64 = conn.pragma_query_value(None, "freelist_count", |r| r.get(0))?;
    Ok(before.saturating_sub(after))
}

/// Opens the writer connection, running the DDL on an empty file and checking the ids.
pub(crate) fn open_schema(path: &Path, ddl: &str, app_id: i32, user_version: i32) -> Result<Connection, DbError> {
    let conn = Connection::open(path)?;
    // On a new empty file, enable `auto_vacuum = INCREMENTAL` before `journal_mode = WAL` creates page 1;
    // existing files are untouched so foreign/newer-version files stay byte-identical.
    let page_count: i64 = conn.pragma_query_value(None, "page_count", |r| r.get(0))?;
    if page_count == 0 {
        conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
    }
    configure_connection(&conn)?;
    let tables: i64 = conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get(0))?;
    if tables == 0 {
        conn.execute_batch(ddl)?;
    }
    check_schema(conn, app_id, user_version)
}

pub(super) fn check_schema(mut conn: Connection, app_id: i32, user_version: i32) -> Result<Connection, DbError> {
    let app: i32 = conn.pragma_query_value(None, "application_id", |r| r.get(0))?;
    let version: i32 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if app != app_id || version != user_version {
        return Err(DbError::Rebuild(format!("application_id {app:#x}, user_version {version}")));
    }
    conn.wal_hook(Some(|wal: &mut rusqlite::hooks::Wal, pages| {
        if pages >= WAL_CHECKPOINT_PAGES {
            // The commit frame is already in the WAL: a failed checkpoint must not turn a committed transaction into an error.
            let _ = wal.checkpoint_v2(rusqlite::wal::CheckpointMode::PASSIVE);
        }
        Ok(())
    }))?;
    Ok(conn)
}

/// How long one statement of the writer connection ([`open_writer`]) lets SQLite's busy handler wait for a lock: a foreign
/// connection's write lock, or the readers of older WAL frames ([`truncate_wal`]). No bound on the wait as a whole: an
/// append transaction that still meets the lock keeps what is queued and begins again ([`Writer::append_transaction`]).
pub(super) const LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// `wal_checkpoint(TRUNCATE)`: every WAL frame into the database, then the WAL emptied. A reader's snapshot holds
/// the frames it may still read, so SQLite's busy handler waits for those readers (each read job is one bounded
/// query), up to [`LOCK_WAIT`].
pub(super) fn truncate_wal(conn: &Connection) -> Result<(), String> {
    match conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get::<_, i64>(0)).map_err(|e| e.to_string())? {
        0 => Ok(()),
        _ => Err(format!("the index WAL stayed in use by readers for {} s; it is truncated at the next attempt", LOCK_WAIT.as_secs())),
    }
}

/// The writer overwrites what it deletes (`secure_delete`): a row a sensitive rewrite replaces leaves no readable page.
/// Measured on a turn's index writes (one transaction: session row, 8 message rows, the search row replaced), its cost
/// was within the run-to-run noise (median 0.163-0.175 ms per turn either way).
pub(super) fn open_writer(path: &Path, ddl: Option<&str>) -> Result<Connection, DbError> {
    let conn = match ddl {
        Some(ddl) => open_schema(path, ddl, INDEX_APPLICATION_ID, INDEX_USER_VERSION)?,
        // An empty file at the published path is not a valid empty projection. Rebuild
        // it from the logs just like a missing file, rather than installing DDL here.
        None => {
            let conn = check_schema(open_connection(path)?, INDEX_APPLICATION_ID, INDEX_USER_VERSION)?;
            let has_sessions = conn.query_row("SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'sessions'", [], |_| Ok(())).optional()?.is_some();
            if !has_sessions {
                return Err(DbError::Rebuild("missing sessions table".to_owned()));
            }
            conn
        }
    };
    conn.pragma_update(None, "secure_delete", "ON").map_err(|e| DbError::Write(e.to_string()))?;
    // The index has one writer in this process, and the data dir one process: a lock this connection meets is a foreign
    // one (a tool's, a test's). It is waited for inside SQLite, where a failed transaction would lose what it held.
    conn.busy_timeout(LOCK_WAIT)?;
    // Every index a writer opens holds it, a projection's included, so a rebuilt index and a fresh projection have the
    // same tables.
    conn.execute_batch(withheld::WITHHELD_DDL)?;
    Ok(conn)
}

/// The DDL the runtime builds an index with: a fresh generation (odd, so never the migration's 0) on top of the
/// schema, because a reader may hold a revision of the index this one replaces (this process's registry across a
/// reopen, or another process); the migration's index is built before any reader and keeps the DDL's fixed 0.
pub(super) fn runtime_ddl() -> String {
    format!("{INDEX_DDL}\nUPDATE worker_revision SET gen = (random() & 0x7fffffffffffffff) | 1;")
}

/// The index database of a data dir.
pub const INDEX_FILE: &str = "index/store.sqlite";

/// The index at `path` opened for an in-place upgrade; `None` when there is no file or it is not an index of `version`.
pub(super) fn open_at_version(lane: &InLane<MaintenanceIo>, path: &Path, version: i32) -> Result<Option<Connection>, DbError> {
    if !easyhub_fsio::exists(lane, path).unwrap_or(false) {
        return Ok(None);
    }
    let conn = open_connection(path)?;
    let app: i32 = conn.pragma_query_value(None, "application_id", |r| r.get(0))?;
    let found: i32 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    Ok((app == INDEX_APPLICATION_ID && found == version).then_some(conn))
}

/// The `modelParameters` member a version 19 `sessions.listed` takes, from the row's `summary` (which normalises the
/// header's member: an object as it is, an array as an object keyed by index, anything else and absence as null): the
/// header's object when only an object gives that summary, `None` when the summary does not tell which member the header
/// held (null: absent, null or a scalar; an object keyed `0..n`: an object or an array). An empty object is taken as the
/// header's: only an empty array also gives it, which the routes that write the member never do (they write objects), and
/// either says the session has no parameters; repairing the rows that hold it was most rows of a long-used index.
pub(super) fn listed_model_parameters(summary: &serde_json::Value) -> Option<serde_json::Value> {
    let Some(serde_json::Value::Object(parameters)) = summary.get("modelParameters") else { return None };
    let from_array = !parameters.is_empty() && (0..parameters.len()).all(|i| parameters.contains_key(&i.to_string()));
    (!from_array).then(|| serde_json::Value::Object(parameters.clone()))
}

/// Brings an index of version 18 to 19 in place, in one transaction: `sessions.listed` gains `modelParameters`, derived from
/// the row's summary where that is lossless ([`listed_model_parameters`]); a row it cannot be derived for is marked dirty, so
/// the start's repairs write it from its log. A dirty row is left to its repair, which writes the member; a row with no log
/// under `data` (a pending row of the migration, which its adoption writes whole) keeps its members as they are. `Ok(false)`:
/// the file is not an index of version 18, and is left as it is.
pub(super) fn upgrade_from_18(lane: &InLane<MaintenanceIo>, data: &Path, path: &Path) -> Result<bool, DbError> {
    let Some(mut conn) = open_at_version(lane, path, 18)? else { return Ok(false) };
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    {
        let rows: Vec<(String, Option<String>, String)> = tx
            .prepare("SELECT id, summary, listed FROM sessions WHERE listed IS NOT NULL AND dirty = 0 AND log_id <> ?1")?
            .query_map([PENDING_LOG_ID], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<_, _>>()?;
        let mut set = tx.prepare("UPDATE sessions SET listed = ?2 WHERE id = ?1")?;
        let mut repair = tx.prepare("UPDATE sessions SET dirty = 1 WHERE id = ?1")?;
        for (id, summary, listed) in rows {
            let summary = summary.and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok());
            let parameters = summary.as_ref().and_then(listed_model_parameters);
            match (parameters, serde_json::from_str::<serde_json::Value>(&listed)) {
                (Some(parameters), Ok(serde_json::Value::Object(mut members))) => {
                    members.insert("modelParameters".to_owned(), parameters);
                    set.execute(params![id, serde_json::Value::Object(members).to_string()])?;
                }
                _ if easyhub_fsio::is_dir(lane, data.join("sessions").join(&id)) => drop(repair.execute([id])?),
                _ => {}
            }
        }
    }
    tx.pragma_update(None, "user_version", 19)?;
    tx.commit()?;
    Ok(true)
}

/// The index version 20 adds, as `sql/index.sql` declares it; one that is there already (a file of the newer shape
/// stamped with the older version) is left.
pub(super) const HISTORY_TURN_INDEX: &str = "CREATE INDEX IF NOT EXISTS history_turn ON history(session, turn, ordinal) WHERE model = 1";

/// Brings an index of version 19 to 20 in place, in one transaction: `history` gains its `history_turn` index, built from
/// the rows it holds (one pass over the table). `Ok(false)`: the file is not an index of version 19, and is left as it is.
pub(super) fn upgrade_from_19(lane: &InLane<MaintenanceIo>, path: &Path) -> Result<bool, DbError> {
    let Some(mut conn) = open_at_version(lane, path, 19)? else { return Ok(false) };
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    tx.execute_batch(HISTORY_TURN_INDEX)?;
    tx.pragma_update(None, "user_version", 20)?;
    tx.commit()?;
    Ok(true)
}

/// The columns version 21 adds, as `sql/index.sql` declares them: `(table, column, declaration)`.
pub(super) const VERSION_21_COLUMNS: [(&str, &str, &str); 2] =
    [("history", "end_form", "INTEGER NOT NULL DEFAULT 0"), ("turns", "end_form", "INTEGER NOT NULL DEFAULT 0")];

/// Brings an index of version 20 to 21 in place, in one transaction: the rows of `history` and `turns` gain the
/// columns of [`VERSION_21_COLUMNS`] at their defaults, which is what their logs say (a build that wrote an index of
/// 20 reads no log holding a turn's end form), and `compactions` its `cid` index. A
/// column that is there already is left. `Ok(false)`: the file is not an index of version 20, and is left as it is.
pub(super) fn upgrade_from_20(lane: &InLane<MaintenanceIo>, path: &Path) -> Result<bool, DbError> {
    let Some(mut conn) = open_at_version(lane, path, 20)? else { return Ok(false) };
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    for (table, column, declaration) in VERSION_21_COLUMNS {
        let held: bool = tx.query_row("SELECT EXISTS (SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2)", params![table, column], |r| r.get(0))?;
        if !held {
            tx.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {declaration}"))?;
        }
    }
    tx.execute_batch("CREATE INDEX IF NOT EXISTS compactions_cid ON compactions(session, cid)")?;
    tx.pragma_update(None, "user_version", 21)?;
    tx.commit()?;
    Ok(true)
}

/// The six unused indexes version 22 drops, and the narrowed partial `sessions_worker_rev` index it replaces.
pub(super) const VERSION_22_DDL: &str = "
DROP INDEX IF EXISTS history_page;
DROP INDEX IF EXISTS history_model;
DROP INDEX IF EXISTS sessions_created;
DROP INDEX IF EXISTS sessions_owner;
DROP INDEX IF EXISTS sessions_parent;
DROP INDEX IF EXISTS sessions_cwd_recent;
DROP INDEX IF EXISTS sessions_worker_rev;
CREATE INDEX sessions_worker_rev ON sessions(worker_rev) WHERE worker_rev > 0;
";

/// Brings an index of version 21 to 22 in place, in one transaction: drops the six unused indexes and narrows
/// `sessions_worker_rev` to rows with `worker_rev > 0`. `Ok(false)`: the file is not an index of version 21, and is
/// left as it is.
pub(super) fn upgrade_from_21(lane: &InLane<MaintenanceIo>, path: &Path) -> Result<bool, DbError> {
    let Some(mut conn) = open_at_version(lane, path, 21)? else { return Ok(false) };
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    tx.execute_batch(VERSION_22_DDL)?;
    tx.pragma_update(None, "user_version", 22)?;
    tx.commit()?;
    Ok(true)
}

/// The partial covering index version 23 adds for `offload_referencers`'s unreadable check.
/// Leading `deleted` lets SQLite score an equality SEARCH ahead of `sessions_recent(deleted, ...)` without ANALYZE.
pub(super) const VERSION_23_DDL: &str = "CREATE INDEX IF NOT EXISTS sessions_unreadable ON sessions(deleted, id) WHERE deleted = 0 AND status <> 'ok';";

/// Brings an index of version 22 to 23 in place, in one transaction: adds `sessions_unreadable`.
/// `Ok(false)`: the file is not an index of version 22, and is left as it is.
pub(super) fn upgrade_from_22(lane: &InLane<MaintenanceIo>, path: &Path) -> Result<bool, DbError> {
    let Some(mut conn) = open_at_version(lane, path, 22)? else { return Ok(false) };
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    tx.execute_batch(VERSION_23_DDL)?;
    tx.pragma_update(None, "user_version", 23)?;
    tx.commit()?;
    Ok(true)
}

/// Whether an open of the index failed because of the file itself: another identity, or
/// bytes SQLite cannot read as a database.
pub(crate) fn needs_rebuild(e: &DbError) -> bool {
    match e {
        DbError::Rebuild(_) => true,
        DbError::Sqlite(e) => matches!(e.sqlite_error_code(), Some(rusqlite::ErrorCode::NotADatabase | rusqlite::ErrorCode::DatabaseCorrupt)),
        _ => false,
    }
}

/// How far one boot's index rebuild has come, in sessions. The boot makes one and hands it to its discovery publication (which
/// reads it) and to its store open (whose readers advance it as each session's log is read); no other open reports into it.
/// Absent (`None`) until a rebuild has begun, and so on a start that needs none.
#[derive(Default)]
pub struct RebuildProgress {
    pub(super) done: std::sync::atomic::AtomicU64,
    pub(super) total: std::sync::atomic::AtomicU64,
    /// Sessions of the work that failed: counted apart from `done`, never done in this boot.
    pub(super) failed: std::sync::atomic::AtomicU64,
    /// Told after every change; set once by whoever publishes. It must not block: it runs on the rebuild's reader threads.
    pub(super) changed: std::sync::OnceLock<Box<dyn Fn() + Send + Sync>>,
}

impl RebuildProgress {
    /// `(done, total)` sessions while a rebuild has begun; `None` before. It ends at `(total, total)`.
    pub fn snapshot(&self) -> Option<(u64, u64)> {
        use std::sync::atomic::Ordering::SeqCst;
        let total = self.total.load(SeqCst);
        (total > 0).then(|| (self.done.load(SeqCst).min(total), total))
    }

    /// Sets what is told after every change (the first call only).
    pub fn on_change(&self, changed: Box<dyn Fn() + Send + Sync>) {
        let _ = self.changed.set(changed);
    }

    pub fn begin(&self, total: usize) {
        use std::sync::atomic::Ordering::SeqCst;
        self.done.store(0, SeqCst);
        self.failed.store(0, SeqCst);
        self.total.store(total as u64, SeqCst);
        self.tell();
    }

    /// Adds `more` sessions of further work to what is counted, keeping what is done: a second step of the same boot (the owed rewrites of
    /// the sensitive marks) shows on the same bar, which never goes back.
    pub fn extend(&self, more: usize) {
        self.total.fetch_add(more as u64, std::sync::atomic::Ordering::SeqCst);
        self.tell();
    }

    pub fn advance(&self) {
        self.done.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.tell();
    }

    /// One session of the work failed: it is no longer to come, and it is not done.
    pub fn fail(&self) {
        self.failed.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.tell();
    }

    /// How many sessions of the work failed ([`Self::fail`]).
    pub fn failed(&self) -> u64 {
        self.failed.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub(super) fn tell(&self) {
        if let Some(changed) = self.changed.get() {
            changed();
        }
    }
}
/// Publishes over `path` an index that holds no session yet and owes each of `sessions` its rows ([`rebuild_key`]): the repairs
/// project them from their logs behind the serving core, those of `first` (all of them when `None`) before the rest. The old
/// file is marked unusable in itself, then its WAL and shared memory go, so they never pair with the new file; a crash
/// before the publish leaves a file that fails its open and is made anew again.
pub(super) fn fresh_index(
    lane: &InLane<MaintenanceIo>,
    data: &Path,
    path: &Path,
    sessions: &[String],
    first: Option<&std::collections::HashSet<String>>,
) -> Result<(), DbError> {
    let failed = |e: String| DbError::Write(format!("index rebuild: {e}"));
    let dir = path.parent().expect("index file in a directory");
    crate::fsio::create_dir_durable(dir).map_err(|e| failed(e.to_string()))?;
    crate::fsio::sweep_tmp(lane, dir).map_err(|e| failed(e.to_string()))?;
    let staged = crate::fsio::tmp_path(path);
    {
        let mut conn = open_writer(&staged, Some(&runtime_ddl())).map_err(|e| failed(e.to_string()))?;
        let tx = conn.transaction().map_err(|e| failed(e.to_string()))?;
        {
            let mut owe = tx.prepare("INSERT INTO meta (key, value) VALUES (?1, ?2)").map_err(|e| failed(e.to_string()))?;
            for session in sessions {
                let mut written = last_written_ms(lane, &data.join("sessions").join(session));
                if first.is_none_or(|first| first.contains(session)) {
                    written += REBUILD_FIRST;
                }
                owe.execute(params![rebuild_key(session), written.to_string()]).map_err(|e| failed(e.to_string()))?;
            }
        }
        tx.commit().map_err(|e| failed(e.to_string()))?;
        conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(())).map_err(|e| failed(e.to_string()))?;
        conn.pragma_update(None, "journal_mode", "DELETE").map_err(|e| failed(e.to_string()))?;
    }
    let whole = easyhub_fsio::OpenOptions::new().read(true).write(true).open(lane, &staged).map_err(|e| failed(e.to_string()))?;
    crate::fsio::sync_file(&whole, &staged).map_err(|e| failed(e.to_string()))?;
    drop(whole);
    // Until the publish the old main file must not open as a clean index without its WAL: it is marked unusable first.
    if easyhub_fsio::exists(lane, path).unwrap_or(false) {
        match Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE).and_then(|old| {
            // Out of WAL mode first: the mark lands in the main file, not in the WAL removed next.
            old.pragma_update(None, "journal_mode", "DELETE")?;
            old.pragma_update(None, "user_version", 0)
        }) {
            Err(rusqlite::Error::SqliteFailure(e, _)) if matches!(e.code, rusqlite::ErrorCode::NotADatabase | rusqlite::ErrorCode::DatabaseCorrupt) => {}
            Err(e) => return Err(failed(e.to_string())),
            Ok(()) => {}
        }
    }
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut side = path.as_os_str().to_owned();
        side.push(suffix);
        match easyhub_fsio::remove_file(lane, &side) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(failed(e.to_string())),
            _ => {}
        }
    }
    crate::fsio::durable_rename(&staged, path).map_err(|e| failed(e.to_string()))
}

/// The sessions of `complete` that may hold a worker row, by the index being replaced at `path`: its worker and agent-only
/// rows, the rows behind their log (dirty, or holed), and the sessions it does not list. `None` when it cannot tell (no
/// file, or one it cannot read so): every session may then.
pub(super) fn worker_candidates(path: &Path, complete: &[String]) -> Option<std::collections::HashSet<String>> {
    // Opened as it was left (its WAL read in): the file is replaced next, so nothing written to it here outlives the open.
    let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE).ok()?;
    // A file that is not this index says nothing of any session: no "not a worker" is taken from it.
    let identity: i32 = conn.pragma_query_value(None, "application_id", |r| r.get(0)).ok()?;
    if identity != INDEX_APPLICATION_ID {
        return None;
    }
    let ids = |sql: &str| -> Option<std::collections::HashSet<String>> {
        let mut stmt = conn.prepare(sql).ok()?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0)).ok()?;
        rows.collect::<Result<_, _>>().ok()
    };
    let listed = ids("SELECT id FROM sessions")?;
    let mut first = ids("SELECT id FROM sessions WHERE worker IS NOT NULL OR worker_tag IS NOT NULL OR visibility = 'agent-only' OR dirty = 1")?;
    first.extend(ids("SELECT substr(key, 6) FROM meta WHERE key >= 'hole:' AND key < 'hole;'")?);
    first.extend(complete.iter().filter(|session| !listed.contains(*session)).cloned());
    Some(first)
}

/// The sessions whose rows are behind their log at open: marked dirty, or holed.
pub(super) fn behind_their_log(c: &Connection) -> rusqlite::Result<Vec<String>> {
    c.prepare_cached("SELECT id FROM sessions WHERE dirty = 1 UNION SELECT substr(key, 6) FROM meta WHERE key >= 'hole:' AND key < 'hole;'")?
        .query_map([], |r| r.get(0))?
        .collect()
}

/// The sessions a rebuild still owes that could hold a worker row ([`REBUILD_FIRST`]), most recently written first. A debt
/// whose value does not say (it is no number) is one of them: only a recorded "not a candidate" leaves a session out.
pub(super) fn rebuild_first(c: &Connection) -> rusqlite::Result<Vec<String>> {
    c.prepare_cached(
        "SELECT substr(key, 9) FROM meta WHERE key >= 'rebuild:' AND key < 'rebuild;'
         AND (CAST(value AS INTEGER) >= ?1 OR value NOT GLOB '[0-9]*')
         ORDER BY CAST(value AS INTEGER) DESC, key",
    )?
    .query_map([REBUILD_FIRST as i64], |r| r.get(0))?
    .collect()
}

/// The one set of worker candidates of an open, in the order they are repaired: what a reader of the worker rows waits for
/// ([`Need::Workers`]) and what the repairs take ahead of the rest of a rebuild. Every session behind its log (dirty, or
/// holed), whichever start projected or made it (its worker change may be in its log and not in the index), then the
/// sessions the rebuild recorded as candidates when it replaced the index.
pub(super) fn worker_order(c: &Connection) -> rusqlite::Result<Vec<String>> {
    let mut order = behind_their_log(c)?;
    let behind: HashSet<String> = order.iter().cloned().collect();
    order.extend(rebuild_first(c)?.into_iter().filter(|session| !behind.contains(session)));
    Ok(order)
}

/// When the session's log was last written (its newest log file's modification, ms since the epoch); 0 when unreadable.
pub(super) fn last_written_ms(lane: &InLane<MaintenanceIo>, dir: &Path) -> u64 {
    let Ok(entries) = easyhub_fsio::read_dir(lane, dir) else { return 0 };
    entries
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("log."))
        .filter_map(|entry| entry.metadata(lane).ok()?.modified().ok())
        .filter_map(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|at| at.as_millis() as u64)
        .max()
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------------------
// Catalog rows
