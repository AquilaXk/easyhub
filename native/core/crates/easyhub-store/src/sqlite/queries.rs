use super::*;

/// One live history row of a page, newest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryRow {
    pub session: String,
    pub ordinal: u64,
    pub iid: String,
    pub turn: Option<String>,
    pub form: Form,
    pub model: bool,
    pub pos: FramePos,
    pub frame_len: u64,
    /// The live amend whose body replaces the item's.
    pub amend: Option<(FramePos, u64)>,
    /// Every live amend of the row, oldest first (the last is `amend`): the bodies a reader folds when an amend's body
    /// extends the body before it (the store reads no body; the session's convention decides).
    pub amends: Vec<(FramePos, u64)>,
    /// A model message a compaction took out of the context: shown, but out of the
    /// context (1.4.5 `archived: true`). The rows the compaction kept are live.
    pub archived: bool,
    /// Its text row left the context (the message id is in a later compaction's identities,
    /// or the compaction takes every row before its divider).
    pub dropped_text: bool,
    /// The tool calls of this message that left the context. A message that lost only
    /// part of itself is not `archived`: the transcript shows these parts as archived rows.
    pub dropped_calls: Vec<String>,
    /// The compactions (oldest first) whose replacement kept this message: where its
    /// rewritten copies are. A kept message that lost part of itself shows that part as an
    /// archived row before the compaction's divider (1.4.5 `compactionArchiveProjection`:
    /// the copy before against the copy kept): copy 0 is this row, copy `n` is `kept[n-1]`.
    /// A dropped message (`archived`) is its newest copy, whole.
    pub kept: Vec<KeptCopy>,
    /// The display-only model-switch boundaries anchored on this row (the 1.4.5
    /// `meta.modelSwitches` of the message), in the order they were recorded: shown after
    /// the row's own items.
    pub model_switches: Vec<ModelSwitchEntry>,
    /// Where the row's turn stores its end (its `started` record's `end`), when not on a message of the turn: such
    /// a row shows no end of its own.
    pub end: Option<TurnEndForm>,
}

/// One rewritten copy of a message: entry `idx` of the replacement of the `compacted`
/// frame at `compaction`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptCopy {
    pub compaction: FramePos,
    pub frame_len: u64,
    pub idx: u32,
}

/// A `thread_ops` row: the op and the frame that carries it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadOp {
    pub method: String,
    pub payload_digest: String,
    pub state: crate::schema::record::OpState,
    pub pos: FramePos,
    pub frame_len: u64,
}

/// One level of a session's lineage: the session and, for a base, the end of the range
/// the child continues (`Base::end_ordinal_exclusive`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageLevel {
    pub session: String,
    pub end: Option<u64>,
}

/// The sessions of a lineage: those a read over it concerns.
pub(super) fn levels(lineage: &[LineageLevel]) -> Vec<&str> {
    lineage.iter().map(|level| level.session.as_str()).collect()
}

/// Where the next older page starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageCursor {
    pub history_rev: u64,
    pub level: usize,
    pub before: u64,
}

/// Where the next newer page starts: the rows of lineage level `level` at or above `from`, then each newer level's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AfterCursor {
    pub history_rev: u64,
    pub level: usize,
    pub from: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SearchCursor {
    pub archived: bool,
    pub activity: f64,
    pub id_key: Vec<u8>,
}

/// What a read-only look at the SQLite file at `path` finds: its `application_id` and the number of objects in `sqlite_master`, each as SQLite
/// answered it; `None` when the file cannot be opened at all. Changes nothing.
pub fn read_only_identity(path: &Path) -> Option<(rusqlite::Result<i64>, rusqlite::Result<i64>)> {
    let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    let id = conn.pragma_query_value(None, "application_id", |r| r.get(0));
    let objects = conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get(0));
    Some((id, objects))
}
pub(super) fn indexed_session(r: &rusqlite::Row<'_>) -> rusqlite::Result<crate::worker::IndexedSession> {
    let mut worker: Option<serde_json::Map<String, serde_json::Value>> = match r.get::<_, Option<String>>(2)? {
        Some(text) => Some(serde_json::from_str(&text).map_err(|e| rusqlite::Error::FromSqlConversionFailure(2, rusqlite::types::Type::Text, Box::new(e)))?),
        None => None,
    };
    let summary: Option<String> = r.get(4)?;
    let mut agent = match summary {
        Some(summary) => Some((r.get(3)?, summary)),
        None => None,
    };
    if r.get::<_, bool>(5)? {
        if let Some(worker) = worker.as_mut() {
            withheld::keep_structural(worker);
        }
        if let Some((_, summary)) = agent.as_mut() {
            *summary = withheld::blank_summary(summary);
        }
    }
    Ok(crate::worker::IndexedSession { session: r.get(0)?, created_at: r.get(1)?, worker, log_id: r.get(6)?, agent })
}

pub(super) fn indexed_since(tx: &Connection, since: i64, also: Vec<String>) -> Result<Vec<crate::worker::IndexedSession>, DbError> {
    use crate::worker::IndexedSession;
    let mut sessions: Vec<IndexedSession> = Vec::new();
    let mut at: HashMap<String, usize> = HashMap::new();
    let mut put = |sessions: &mut Vec<IndexedSession>, s: IndexedSession| match at.get(&s.session) {
        Some(&i) => sessions[i] = s,
        None => {
            at.insert(s.session.clone(), sessions.len());
            sessions.push(s);
        }
    };
    let gone = |id: String| IndexedSession { session: id, created_at: None, worker: None, log_id: None, agent: None };
    let removed: Vec<String> = tx.prepare_cached(crate::worker::REMOVED_SINCE_SQL)?.query_map([since], |r| r.get(0))?.collect::<Result<_, _>>()?;
    for id in removed {
        put(&mut sessions, gone(id));
    }
    let changed: Vec<IndexedSession> = tx.prepare_cached(crate::worker::INDEXED_SINCE_SQL)?.query_map([since], indexed_session)?.collect::<Result<_, _>>()?;
    for s in changed {
        put(&mut sessions, s);
    }
    for id in also {
        if sessions.iter().any(|s| s.session == id) {
            continue;
        }
        let found = tx.prepare_cached(crate::worker::INDEXED_ONE_SQL)?.query_row([&id], indexed_session).optional()?;
        put(&mut sessions, found.unwrap_or_else(|| gone(id)));
    }
    Ok(sessions)
}
pub(crate) const PROJECTED_SQL: &str = "SELECT projected_ordinal, projected_file_no, projected_offset FROM sessions WHERE id = ?1";

pub(crate) const THREAD_OP_SQL: &str = "SELECT method, payload_digest, state, ordinal, file_no, frame_offset,
     frame_len FROM thread_ops WHERE session = ?1 AND op_id = ?2";

/// The newest live occurrence of one prompt key.
pub(crate) const PROMPT_NEWEST_SQL: &str = "SELECT ordinal, text FROM prompt_occurrences
     WHERE session = ?1 AND key = ?2 AND superseded_rev IS NULL ORDER BY ordinal DESC LIMIT 1";

/// 1.4.5 `PROMPT_HISTORY_LIMIT`.
pub const PROMPT_HISTORY_LIMIT: usize = 50;

/// The newest distinct prompts of one session, newest first.
pub(crate) const PROMPTS_SQL: &str = "SELECT key, text FROM prompt_history WHERE session = ?1 ORDER BY ordinal DESC LIMIT ?2";

/// A base level's prompt occurrences below `?2`, live for a fork at `?3`, newest first;
/// read until the lineage has 50 distinct keys.
pub(crate) const BASE_PROMPTS_SQL: &str = "SELECT key, text FROM prompt_occurrences
     WHERE session = ?1 AND ordinal < ?2 AND (superseded_rev IS NULL OR superseded_rev >= ?3)
     ORDER BY ordinal DESC";

pub(crate) const LIVE_ROWS_SQL: &str = "SELECT count(*), coalesce(sum(visible), 0) FROM history
     WHERE session = ?1 AND ordinal >= ?2 AND ordinal < ?3 AND superseded_rev IS NULL";

pub(crate) const LIVE_COMPACTION_SQL: &str = "SELECT ordinal, file_no, frame_offset FROM compactions
     WHERE session = ?1 AND ordinal < ?2 AND superseded_rev IS NULL ORDER BY ordinal DESC LIMIT 1";

/// Session search SQL statements (FORMAT.md §8.2). Splitting first-page vs cursor-page queries
/// lets SQLite push `activity <= ?` into `sessions_search_order(deleted, archived, activity DESC, id_key)`
/// instead of scanning from the newest row on every page.
pub(crate) const SEARCH_EMPTY_FIRST_SQL: &str = "SELECT s.summary, EXISTS (SELECT 1 FROM withheld_sessions w WHERE w.id = s.id)
     FROM sessions s
     WHERE s.deleted = 0 AND s.classification IN ('task','project') AND s.archived = 0
     ORDER BY s.archived, s.activity DESC, s.id_key LIMIT ?1";

pub(crate) const SEARCH_EMPTY_AFTER_SQL: &str = "SELECT s.summary, EXISTS (SELECT 1 FROM withheld_sessions w WHERE w.id = s.id)
     FROM sessions s
     WHERE s.deleted = 0 AND s.classification IN ('task','project') AND s.archived = 0
       AND s.activity <= ?2 AND (s.activity < ?2 OR s.id_key > ?3)
     ORDER BY s.archived, s.activity DESC, s.id_key LIMIT ?1";

pub(crate) const SEARCH_SHORT_FIRST_SQL: &str = "SELECT s.summary, 0 FROM sessions s
     WHERE s.deleted = 0 AND s.classification IN ('task','project')
       AND (instr(s.title_fold, ?1) OR instr(s.preview_fold, ?1) OR instr(s.cwd_fold, ?1)
         OR instr(s.project_fold, ?1) OR instr(s.id_fold, ?1) OR instr(s.model_fold, ?1)
         OR instr(s.source_fold, ?1))
       AND NOT EXISTS (SELECT 1 FROM withheld_sessions w WHERE w.id = s.id)
     ORDER BY s.archived, s.activity DESC, s.id_key LIMIT ?2";

pub(crate) const SEARCH_SHORT_AFTER_PARTITION_SQL: &str = "SELECT s.summary, 0 FROM sessions s
     WHERE s.deleted = 0 AND s.classification IN ('task','project')
       AND s.archived = ?3 AND s.activity <= ?4 AND (s.activity < ?4 OR s.id_key > ?5)
       AND (instr(s.title_fold, ?1) OR instr(s.preview_fold, ?1) OR instr(s.cwd_fold, ?1)
         OR instr(s.project_fold, ?1) OR instr(s.id_fold, ?1) OR instr(s.model_fold, ?1)
         OR instr(s.source_fold, ?1))
       AND NOT EXISTS (SELECT 1 FROM withheld_sessions w WHERE w.id = s.id)
     ORDER BY s.archived, s.activity DESC, s.id_key LIMIT ?2";

pub(crate) const SEARCH_SHORT_ARCHIVED_SQL: &str = "SELECT s.summary, 0 FROM sessions s
     WHERE s.deleted = 0 AND s.classification IN ('task','project')
       AND s.archived = 1
       AND (instr(s.title_fold, ?1) OR instr(s.preview_fold, ?1) OR instr(s.cwd_fold, ?1)
         OR instr(s.project_fold, ?1) OR instr(s.id_fold, ?1) OR instr(s.model_fold, ?1)
         OR instr(s.source_fold, ?1))
       AND NOT EXISTS (SELECT 1 FROM withheld_sessions w WHERE w.id = s.id)
     ORDER BY s.archived, s.activity DESC, s.id_key LIMIT ?2";

pub(crate) const SEARCH_TRIGRAM_FIRST_SQL: &str = "SELECT s.summary, 0 FROM session_search f JOIN sessions s ON s.sid = f.rowid
     WHERE session_search MATCH ?1 AND s.deleted = 0 AND s.classification IN ('task','project')
       AND NOT EXISTS (SELECT 1 FROM withheld_sessions w WHERE w.id = s.id)
     ORDER BY s.archived, s.activity DESC, s.id_key LIMIT ?2";

pub(crate) const SEARCH_TRIGRAM_AFTER_SQL: &str = "SELECT s.summary, 0 FROM session_search f JOIN sessions s ON s.sid = f.rowid
     WHERE session_search MATCH ?1 AND s.deleted = 0 AND s.classification IN ('task','project')
       AND (s.archived > ?3 OR (s.archived = ?3 AND (s.activity < ?4 OR (s.activity = ?4 AND s.id_key > ?5))))
       AND NOT EXISTS (SELECT 1 FROM withheld_sessions w WHERE w.id = s.id)
     ORDER BY s.archived, s.activity DESC, s.id_key LIMIT ?2";

pub(crate) fn search_on(c: &Connection, query: &str, limit: usize, after: Option<&SearchCursor>) -> Result<Vec<String>, DbError> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let needle = fold(query.trim_matches(|c: char| (c.is_whitespace() && c != '\u{85}') || c == '\u{FEFF}'));
    let map = |r: &rusqlite::Row<'_>| {
        let summary: String = r.get(0)?;
        Ok(if r.get::<_, bool>(1)? { withheld::blank_summary(&summary) } else { summary })
    };
    let cap_all = i64::try_from(limit).unwrap_or(i64::MAX);
    match needle.chars().count() {
        0 => {
            let cap = limit.min(RECENT_SESSION_ROWS) as i64;
            match after {
                None => Ok(c.prepare_cached(SEARCH_EMPTY_FIRST_SQL)?.query_map([cap], map)?.collect::<Result<_, _>>()?),
                Some(a) if a.archived => Ok(Vec::new()),
                Some(a) => {
                    Ok(c.prepare_cached(SEARCH_EMPTY_AFTER_SQL)?.query_map(params![cap, a.activity, a.id_key.as_slice()], map)?.collect::<Result<_, _>>()?)
                }
            }
        }
        1 | 2 => match after {
            None => Ok(c.prepare_cached(SEARCH_SHORT_FIRST_SQL)?.query_map(params![needle, cap_all], map)?.collect::<Result<_, _>>()?),
            Some(a) if a.archived => Ok(c
                .prepare_cached(SEARCH_SHORT_AFTER_PARTITION_SQL)?
                .query_map(params![needle, cap_all, true, a.activity, a.id_key.as_slice()], map)?
                .collect::<Result<_, _>>()?),
            Some(a) => {
                // One read snapshot across the unarchived tail and archived head so no session is
                // missed or duplicated if its archived flag changes concurrently.
                let own = read_snapshot(c)?;
                let tx: &Connection = own.as_deref().unwrap_or(c);
                let mut rows: Vec<String> = tx
                    .prepare_cached(SEARCH_SHORT_AFTER_PARTITION_SQL)?
                    .query_map(params![&needle, cap_all, false, a.activity, a.id_key.as_slice()], map)?
                    .collect::<Result<_, _>>()?;
                if rows.len() < limit {
                    let rem = i64::try_from(limit - rows.len()).unwrap_or(i64::MAX);
                    rows.extend(tx.prepare_cached(SEARCH_SHORT_ARCHIVED_SQL)?.query_map(params![&needle, rem], map)?.collect::<Result<Vec<_>, _>>()?);
                }
                Ok(rows)
            }
        },
        _ => {
            let arg = format!("\"{}\"", needle.replace('"', "\"\""));
            match after {
                None => Ok(c.prepare_cached(SEARCH_TRIGRAM_FIRST_SQL)?.query_map(params![arg, cap_all], map)?.collect::<Result<_, _>>()?),
                Some(a) => Ok(c
                    .prepare_cached(SEARCH_TRIGRAM_AFTER_SQL)?
                    .query_map(params![arg, cap_all, a.archived, a.activity, a.id_key.as_slice()], map)?
                    .collect::<Result<_, _>>()?),
            }
        }
    }
}

pub(super) fn projected_on(c: &Connection, session: &str) -> Result<Option<FramePos>, DbError> {
    Ok(c.prepare_cached(PROJECTED_SQL)?
        .query_row([session], |r| Ok(FramePos { ordinal: r.get::<_, i64>(0)? as u64, file_no: r.get(1)?, offset: r.get::<_, i64>(2)? as u64 }))
        .optional()?)
}

pub(super) fn thread_op_on(c: &Connection, session: &str, op_id: &str) -> Result<Option<ThreadOp>, DbError> {
    Ok(c.prepare_cached(THREAD_OP_SQL)?
        .query_row([session, op_id], |r| {
            let state: String = r.get(2)?;
            Ok(ThreadOp {
                method: r.get(0)?,
                payload_digest: r.get(1)?,
                state: serde_json::from_value(serde_json::Value::String(state))
                    .map_err(|e| rusqlite::Error::FromSqlConversionFailure(2, rusqlite::types::Type::Text, Box::new(e)))?,
                pos: FramePos { ordinal: r.get::<_, i64>(3)? as u64, file_no: r.get(4)?, offset: r.get::<_, i64>(5)? as u64 },
                frame_len: r.get::<_, i64>(6)? as u64,
            })
        })
        .optional()?)
}

pub(super) fn submission_on(c: &Connection, session: &str, submission: &str) -> Result<Option<serde_json::Value>, DbError> {
    let answer: Option<String> = c
        .prepare_cached("SELECT answer FROM submissions WHERE session = ?1 AND submission_id = ?2")?
        .query_row([session, submission], |r| r.get(0))
        .optional()?;
    answer.map(|answer| serde_json::from_str(&answer).map_err(|e| DbError::Rebuild(format!("a stored submission answer does not parse: {e}")))).transpose()
}

pub(super) fn fenced_ops_on(c: &Connection, session: &str) -> Result<Vec<String>, DbError> {
    let fenced = serde_name(&crate::schema::record::OpState::Fenced);
    let mut rows = c.prepare_cached("SELECT op_id FROM thread_ops WHERE session = ?1 AND state = ?2")?;
    let ids = rows.query_map([session, fenced.as_str()], |r| r.get::<_, String>(0))?;
    Ok(ids.collect::<Result<Vec<_>, _>>()?)
}

pub(crate) struct ReadPool {
    pub(super) path: PathBuf,
    pub(super) lane: InteractiveIo,
    pub(super) conns: Mutex<Vec<Connection>>,
    /// `true` once [`close`](Self::close) has run. Every read holds it shared from before it takes or opens a connection until
    /// that connection is back or closed, and `close` takes it exclusively, so `close` waits for the reads in flight and no read
    /// opens a connection after it returned. A pool nobody closes keeps its connections until the last owner of the store drops it.
    pub(super) closed: std::sync::RwLock<bool>,
}

impl ReadPool {
    pub(crate) fn new(path: &Path, lane: InteractiveIo) -> Arc<ReadPool> {
        Arc::new(ReadPool { path: path.to_path_buf(), lane, conns: Mutex::new(Vec::new()), closed: std::sync::RwLock::new(false) })
    }

    /// Waits for the reads in flight, closes every pooled connection, and makes every later read fail as the stopped writer
    /// does (a test's data folder, and the exec's private root, are removed while the process lives on).
    pub(crate) fn close(&self) {
        let mut closed = self.closed.write().unwrap_or_else(std::sync::PoisonError::into_inner);
        *closed = true;
        self.conns.lock().expect("pool lock").clear();
    }

    pub(crate) fn with<T>(&self, f: impl FnOnce(&Connection) -> Result<T, DbError>) -> Result<T, DbError> {
        let closed = self.closed.read().unwrap_or_else(std::sync::PoisonError::into_inner);
        if *closed {
            return Err(DbError::Stopped);
        }
        let conn = self.conns.lock().expect("pool lock").pop();
        let conn = match conn {
            Some(c) => c,
            None => open_connection(&self.path)?,
        };
        let out = f(&conn);
        let mut pool = self.conns.lock().expect("pool lock");
        if pool.len() < READ_POOL {
            pool.push(conn);
        }
        out
    }

    pub(crate) fn run<T: Send + 'static>(
        self: &Arc<Self>,
        f: impl FnOnce(&Connection) -> Result<T, DbError> + Send + 'static,
    ) -> impl Future<Output = Result<T, DbError>> + Send + 'static {
        self.run_in_lane(move |_, c| f(c))
    }

    /// [`run`](Self::run) for a read that also touches files: the job gets the lane proof.
    pub(crate) fn run_in_lane<T: Send + 'static>(
        self: &Arc<Self>,
        f: impl FnOnce(&InLane<InteractiveIo>, &Connection) -> Result<T, DbError> + Send + 'static,
    ) -> impl Future<Output = Result<T, DbError>> + Send + 'static {
        let pool = self.clone();
        let lane = self.lane;
        async move {
            let cancel = CancellationToken::new();
            let job = lane.submit_wait(&cancel, move |lane| pool.with(|c| f(lane, c))).await.map_err(lane_unrun)?;
            job.await.map_err(lane_lost)?
        }
    }
}

impl LineageIndex for SqliteStore {
    fn live_rows(&self, session: &str, from: u64, to: u64) -> Result<(u64, u64), LookupError> {
        self.with_of(&[session], |c| {
            let projected = projected_on(c, session)?.map_or(0, |p| p.ordinal);
            if projected < to {
                return Ok(Err(LookupError::Behind { projected, needed: to }));
            }
            Ok(Ok(c
                .prepare_cached(LIVE_ROWS_SQL)?
                .query_row(params![session, from as i64, to as i64], |r| Ok((r.get::<_, i64>(0)? as u64, r.get::<_, i64>(1)? as u64)))?))
        })?
    }

    fn live_compaction_before(&self, session: &str, before: u64) -> Result<Option<FramePos>, LookupError> {
        self.with_of(&[session], |c| {
            let projected = projected_on(c, session)?.map_or(0, |p| p.ordinal);
            if projected < before {
                return Ok(Err(LookupError::Behind { projected, needed: before }));
            }
            Ok(Ok(c
                .prepare_cached(LIVE_COMPACTION_SQL)?
                .query_row(params![session, before as i64], |r| {
                    Ok(FramePos { ordinal: r.get::<_, i64>(0)? as u64, file_no: r.get(1)?, offset: r.get::<_, i64>(2)? as u64 })
                })
                .optional()?))
        })?
    }
}
