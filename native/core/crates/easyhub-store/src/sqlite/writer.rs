use super::*;
mod repair;
// ---------------------------------------------------------------------------------------
// Writer
pub(super) type Ack = oneshot::Sender<Result<(), DbError>>;
/// The answer to a repair's work, which goes back to the queue with it until it is done.
pub(super) type RepairAck = mpsc::Sender<Result<(), DbError>>;

/// The wait for the writer's answer to a projection already queued at it ([`SqliteStore::queue_projection`]).
pub type Committed = std::pin::Pin<Box<dyn Future<Output = Result<(), DbError>> + Send>>;

/// A session whose log a sensitive rewrite replaced (`log_rewrite`'s step 6): its rows to rebuild under `<data>/sessions`.
/// The rewrite deletes no blob (the ownership ledger's roots change, `log_rewrite::finish`).
pub struct Rewritten {
    pub data: PathBuf,
    pub session: String,
    pub dirty: DirtyMark,
}

pub(super) enum Command {
    Upsert {
        head: Arc<CatalogHead>,
        dirty: DirtyMark,
        ack: Option<Ack>,
    },
    /// Refused when the index holds no row of `session` for the log `log_id`: nothing was marked. The mark names
    /// `activation` ([`mark_key`]).
    MarkDirty {
        session: String,
        log_id: String,
        activation: u64,
        ack: Ack,
    },
    Status {
        session: String,
        status: SessionStatus,
        damage: Option<String>,
        ack: Ack,
    },
    Delete {
        session: String,
        ack: Ack,
    },
    Project {
        projection: Projection,
        ack: Option<Ack>,
    },
    /// The last projection of a journal writer that closed cleanly ([`SqliteStore::queue_retirement`]): its frames in the
    /// session's projection order, then the session's row, written clean when the index holds the log through its end.
    Retire {
        projection: Projection,
        retirement: Retirement,
        ack: Ack,
    },
    Labels {
        labels: PlaceholderLabels,
        ack: Ack,
    },
    OffloadScan {
        session: String,
        ordinal: i64,
        sources: Vec<String>,
        ack: Ack,
    },
    /// A pending row takes the identity of the log that is there now ([`Adopting::arrived`]).
    Arrived {
        session: String,
        log_id: String,
        base_session: Option<String>,
        ack: Ack,
    },
    /// The list rows of the sessions still to be converted ([`SqliteStore::list_pending`]).
    Pending {
        sessions: Vec<(CatalogHead, crate::summary::MessageStats)>,
        ack: Ack,
    },
    /// The rows of these sessions take their archive entries ([`SqliteStore::project_archive`]).
    Archive {
        sessions: Vec<String>,
        read: Arc<std::sync::atomic::AtomicU64>,
        ack: Ack,
    },
    /// Drop the index rows of a deleted session whose folder is gone.
    Purge {
        session: String,
        ack: Ack,
    },
    /// Exactly these sessions are withheld ([`SqliteStore::withhold`]).
    Withhold {
        sessions: Vec<String>,
        ack: Ack,
    },
    /// A withheld session, its rows rebuilt from its rewritten log, is answered in full from the commit on, and its row is
    /// told as changed ([`SqliteStore::release_withheld`]).
    Release {
        session: String,
        ack: Ack,
    },
    /// Test support: `session`'s index row of the op `op_id` removed ([`SqliteStore::forget_thread_op`]); refused when there is none.
    #[cfg(any(test, feature = "test-support"))]
    ForgetThreadOp {
        session: String,
        op_id: String,
        ack: Ack,
    },
    /// One piece of the work of rebuilding a session's rows from its log ([`RepairWork`]): applied a transaction at a
    /// time behind what the serving core writes ([`Writer::repair_step`]). Answered, after the commit that completes it,
    /// on a channel its sender (a repair thread, a lane job) blocks on.
    Repair {
        work: RepairWork,
        ack: mpsc::Sender<Result<(), DbError>>,
    },
    /// The writer stops at once and closes its connection ([`SqliteStore::close`]).
    Close,
}
impl Command {
    pub(super) fn closes(&self) -> bool {
        matches!(self, Command::Close)
    }
}
/// Rows a transaction keeps for a session's row, its damage and its debt.
pub(super) const ROW_ROOM: usize = 4;

/// Work a repair hands the writer. Each is resumable: a dispatch applies one transaction of it within a [`Budget`], and
/// the writer looks at what the serving core queued before the next.
pub(super) enum RepairWork {
    /// The rows of a session about to be replayed from its log go, [`STEP_ROWS`] a transaction, its fork edge kept. Its
    /// hole is recorded in the first of those transactions, before any row goes.
    Purge { session: String, started: bool },
    /// Frames of a session's log, in order.
    Replay(Box<Replay>),
    /// The folded row, with which the session's debt is cleared.
    Finish(Box<Finish>),
    /// What a session whose folder is gone was owed.
    Forget { session: String },
}

impl RepairWork {
    pub(super) fn session(&self) -> &str {
        match self {
            RepairWork::Purge { session, .. } | RepairWork::Forget { session } => session,
            RepairWork::Replay(replay) => &replay.session,
            RepairWork::Finish(finish) => &finish.session,
        }
    }
}

/// Frames of the session `session`, read from its log ([`RepairWork::Replay`]).
pub(super) struct Replay {
    pub(super) session: String,
    /// The session the frames were folded as.
    pub(super) frames_session: String,
    /// The head at the log's `session` frame, for a session the index holds no row of: written dirty before the frames.
    pub(super) start: Option<CatalogHead>,
    pub(super) frames: Vec<ProjectedFrame>,
    /// Where it goes on: the next frame, and how much of that frame is in ([`apply_frame_part`]).
    pub(super) next: usize,
    pub(super) part: usize,
    /// The folded row, when the session was read whole: it is then tried as one savepoint of a transaction shared with
    /// other whole sessions, and nothing of it is committed apart.
    pub(super) finish: Option<Finish>,
    /// It does not fit one transaction: it is applied in parts.
    pub(super) split: bool,
    /// Part of it is committed: the session is holed until its complete row.
    pub(super) partial: bool,
}

impl Replay {
    /// A session read whole of which nothing is committed, to be tried as one savepoint.
    pub(super) fn whole(&self) -> bool {
        self.finish.is_some() && !self.split && !self.partial
    }
}

/// The row of a session's folded log ([`RepairWork::Finish`]).
pub(super) struct Finish {
    pub(super) session: String,
    pub(super) head: CatalogHead,
    pub(super) damage: Option<String>,
    pub(super) dirty: DirtyMark,
    /// A repair owed at open, which the gate certifies: the row sink is told of the row it leaves, and the session's debt
    /// goes only in the transaction that writes its row, a fork's after its view.
    pub(super) recovery: bool,
    /// The rows were replaced from a rewritten or refolded log: the WAL is truncated once the row is in.
    pub(super) replaced: bool,
    /// The row waits for the fork's view, which the next dispatches compute.
    pub(super) viewing: bool,
}

/// The end of a journal writer that was closed cleanly: the log it wrote and where its last frame ends (the position the
/// next frame would take). The session's dirty mark is cleared only with the row of an index that holds exactly that.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Retirement {
    pub log_id: String,
    pub end: FramePos,
    /// The activation whose mark this retirement clears ([`SqliteStore::mark_dirty`]): no other's.
    pub activation: u64,
}

/// A number for one activation of a session's journal writer, unlike any other this process or another gives: the process
/// id, and a count that starts at the clock.
pub fn new_activation() -> u64 {
    static NEXT: std::sync::OnceLock<std::sync::atomic::AtomicU64> = std::sync::OnceLock::new();
    let next = NEXT.get_or_init(|| {
        let micros = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_micros() as u64);
        std::sync::atomic::AtomicU64::new(micros)
    });
    let count = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed) & ((1 << 47) - 1);
    (u64::from(std::process::id() & 0xFFFF) << 47) | count
}

/// A retirement whose frames are in and whose row is still to be written.
pub(super) struct Retiring {
    pub(super) retirement: Retirement,
    pub(super) ack: Ack,
}

/// The sessions a start has to repair, in id order: those marked dirty, and those whose rows hold frames past their cursor
/// ([`hole_key`]), whatever a repair that was cut off left of their row (none, or a clean one with its frames not yet in).
pub(super) fn owed_repairs(c: &Connection) -> rusqlite::Result<Vec<String>> {
    c.prepare_cached(
        "SELECT id FROM sessions WHERE dirty = 1 UNION SELECT substr(key, 6) FROM meta WHERE key >= 'hole:' AND key < 'hole;'
         UNION SELECT substr(key, 9) FROM meta WHERE key >= 'rebuild:' AND key < 'rebuild;' ORDER BY 1",
    )?
    .query_map([], |r| r.get(0))?
    .collect()
}

/// The sessions a rebuild of the index still owes ([`rebuild_key`]), most recently written first: the order they are projected
/// in, so the top of the session list fills in first.
pub(super) fn rebuild_order(c: &Connection) -> rusqlite::Result<Vec<String>> {
    c.prepare_cached("SELECT substr(key, 9) FROM meta WHERE key >= 'rebuild:' AND key < 'rebuild;' ORDER BY CAST(value AS INTEGER) DESC, key")?
        .query_map([], |r| r.get(0))?
        .collect()
}

/// The `meta` key of a session a rebuild of the index owes its rows (its value: when its log was last written, in ms). Written
/// for every session when the index is made anew, it goes in the transaction that writes the session's complete row, so a stop
/// or a kill leaves the rest owed to the next start.
pub(crate) fn rebuild_key(session: &str) -> String {
    format!("rebuild:{session}")
}

/// The `meta` key naming the activation that marked `session` (FORMAT.md §8.2), written in the mark's transaction.
pub(super) fn mark_key(session: &str) -> String {
    format!("mark:{session}")
}

/// Whether the index holds every frame of `session` before its cursor and none after it: no projection of it was missed
/// with later ones taken ([`hole_key`]). Only then is the row's state the log's state at the cursor.
pub(crate) fn contiguous(tx: &Transaction<'_>, session: &str) -> rusqlite::Result<bool> {
    Ok(!tx.prepare_cached("SELECT 1 FROM meta WHERE key = ?1")?.exists([hole_key(session)])?)
}

/// Why the row of `session` cannot be written clean for `retiring`, read in the transaction that writes the row: the mark
/// is another activation's (this process's or another's, set since the writer closed), or the index does not hold the
/// retired log through its end (a projection of it was never taken, so the cursor stopped at the first one missing).
pub(super) fn retire_refusal(tx: &Transaction<'_>, session: &str, retiring: &Retiring) -> rusqlite::Result<Option<String>> {
    let Retirement { log_id, end, activation } = &retiring.retirement;
    let marked: Option<String> = tx.prepare_cached("SELECT value FROM meta WHERE key = ?1")?.query_row([mark_key(session)], |r| r.get(0)).optional()?;
    if marked.as_deref() != Some(activation.to_string().as_str()) {
        return Ok(Some(format!("{session}: the mark is not this writer's activation {activation} (it names {marked:?})")));
    }
    let row = tx
        .prepare_cached("SELECT log_id, projected_ordinal, projected_file_no, projected_offset FROM sessions WHERE id = ?1")?
        .query_row([session], |r| {
            Ok((r.get::<_, String>(0)?, FramePos { ordinal: r.get::<_, i64>(1)? as u64, file_no: r.get(2)?, offset: r.get::<_, i64>(3)? as u64 }))
        })
        .optional()?;
    Ok(match row {
        None => Some(format!("{session}: the index holds no row of it")),
        Some((held, _)) if held != *log_id => Some(format!("{session}: the index holds the log {held}, not {log_id}")),
        Some((_, cursor)) if cursor != *end => Some(format!("{session}: the index holds the log to {cursor:?}, not to its end {end:?}")),
        Some(_) => None,
    })
}

/// Where the first frame of a projection lies against the index's cursor of its session.
pub(super) enum Placed {
    /// It continues what the index holds: it takes the ordinal the index projects next, or it is the `session` frame of a
    /// row nothing was projected into (or the session has no row yet).
    Next,
    /// It lies past the cursor: the projection was queued after one the index never took, and the cursor is at the first
    /// frame missing.
    Past(FramePos),
    /// It lies before the cursor: the index holds it.
    Behind(FramePos),
}

pub(super) fn placed(tx: &Transaction<'_>, session: &str, frame: &ProjectedFrame) -> rusqlite::Result<Placed> {
    let cursor = tx
        .prepare_cached(PROJECTED_SQL)?
        .query_row([session], |r| Ok(FramePos { ordinal: r.get::<_, i64>(0)? as u64, file_no: r.get(1)?, offset: r.get::<_, i64>(2)? as u64 }))
        .optional()?;
    Ok(match cursor {
        None => Placed::Next,
        Some(FramePos { file_no: 0, offset: 0, .. }) if matches!(frame.kind, FrameKind::Session { .. }) => Placed::Next,
        Some(cursor @ FramePos { file_no: 0, offset: 0, .. }) => Placed::Past(cursor),
        Some(cursor) if frame.pos.ordinal > cursor.ordinal => Placed::Past(cursor),
        Some(cursor) if frame.pos.ordinal < cursor.ordinal => Placed::Behind(cursor),
        Some(_) => Placed::Next,
    })
}

/// What an append transaction was doing when it failed: whose failure it is ([`Writer::append_transaction`]).
pub(super) enum Failing {
    /// It did not begin. Still locked by a foreign connection after [`LOCK_WAIT`], nothing was tried and nothing queued
    /// is at fault; any other error is the failure of everything queued.
    Begin,
    /// A small command, which is answered with the failure.
    Small,
    /// The frames or the row of this session.
    Session(String),
    /// The commit of everything it held.
    Commit,
}

/// A catalog row an append transaction wrote, held until its commit: put back as it was queued when the transaction fails
/// on another session.
pub(super) struct WrittenRow {
    pub(super) id: String,
    pub(super) upsert: Upsert,
    pub(super) retiring: Option<Retiring>,
    pub(super) refusal: Option<String>,
    pub(super) written: usize,
}

/// The `meta` key of a session whose rows hold frames past its cursor (FORMAT.md §8.2): a projection of it was never taken
/// and later ones were. Its rows cannot be continued from the cursor; they are rebuilt from its log ([`Writer::reproject`]).
pub(crate) fn hole_key(session: &str) -> String {
    format!("hole:{session}")
}

/// The `meta` keys of a session whose rows are complete or purged for good: it is neither marked nor owed a repair.
pub(super) fn forget_keys(c: &Connection, session: &str) -> rusqlite::Result<()> {
    c.prepare_cached("DELETE FROM meta WHERE key IN (?1, ?2, ?3)")?.execute([hole_key(session), mark_key(session), rebuild_key(session)])?;
    Ok(())
}

/// The end of what a session was owed (its hole and its rebuild): nothing is left to rebuild its rows from.
pub(super) fn clear_debt(c: &Connection, session: &str) -> rusqlite::Result<()> {
    c.prepare_cached("DELETE FROM meta WHERE key IN (?1, ?2)")?.execute([hole_key(session), rebuild_key(session)])?;
    Ok(())
}

/// A projection being applied: frames before `next` are committed.
pub(super) struct Pending {
    pub(super) projection: Projection,
    pub(super) next: usize,
    pub(super) ack: Option<Ack>,
    /// Arrival order among projections and upserts.
    pub(super) seq: u64,
    /// The projection is its writer's last ([`Command::Retire`]).
    pub(super) retire: Option<Retirement>,
    /// The cursor the session keeps while this projection's frames go in ([`hole_before`]).
    pub(super) hole: Option<FramePos>,
}

/// What the small commands of one append transaction read: the archive snapshot, the sequence it was read at, and whether a sink watches.
pub(super) struct SmallEnv<'a> {
    pub(super) archive: Option<&'a ArchiveSnapshot>,
    pub(super) read_seq: u64,
    pub(super) watch: bool,
}

/// What the small commands of one append transaction leave for its commit: the acks to send, the requests it answers
/// with a refusal of their own, and the rows they changed.
pub(super) struct SmallOut<'a> {
    pub(super) acks: &'a mut Vec<Ack>,
    pub(super) refused: &'a mut Vec<(Ack, String)>,
    pub(super) edges: &'a mut Vec<RowEdge>,
}

/// What every session of one [`Writer::replay_whole`] transaction is written with: the labels, whether a sink watches, and
/// the archive snapshot.
#[derive(Clone, Copy)]
pub(super) struct WholeEnv<'a> {
    pub(super) labels: &'a PlaceholderLabels,
    pub(super) watch: bool,
    pub(super) archive: Option<&'a ArchiveSnapshot>,
}

/// One whole session of a rebuild inside a savepoint of [`Writer::replay_whole`]: the row dirty at the log's first frame,
/// the frames, then the folded row clean with its damage, and with that row the session's debt and mark. Every row is
/// taken from `budget` before it is written; `false` as soon as one does not fit, and the caller undoes the savepoint. The
/// row changes join `edges`.
pub(super) fn whole_on(
    tx: &Transaction<'_>,
    replay: &Replay,
    finish: &Finish,
    env: WholeEnv<'_>,
    edges: &mut Vec<RowEdge>,
    budget: &mut Budget,
) -> rusqlite::Result<bool> {
    let WholeEnv { labels, watch, archive } = env;
    if !budget.reserve(ROW_ROOM + usize::from(replay.start.is_some())) {
        return Ok(false);
    }
    let watch = watch && !withheld::is_withheld_in(tx, &replay.session)?;
    let started = match &replay.start {
        Some(start) => upsert_edge(tx, start, DirtyMark::Set, labels, watch, archive)?.1,
        None => None,
    };
    let (mut next, mut part) = (0, 0);
    if !apply_frames(tx, &replay.frames_session, &replay.frames, &mut next, &mut part, budget)? {
        return Ok(false);
    }
    let (written, finished) = upsert_edge(tx, &finish.head, DirtyMark::Clear, labels, watch, archive)?;
    if written > budget.bytes {
        return Ok(false);
    }
    budget.bytes -= written;
    // One change is told, from the row a reader saw before the savepoint (none, for a session the rebuild has not reached) to
    // the folded one: the row written at the first frame is gone before the commit.
    edges.extend(match (started, finished) {
        (Some(started), Some(finished)) => Some(RowEdge { before: started.before, ..finished }),
        (Some(started), None) => Some(started),
        (None, finished) => finished,
    });
    if let Some(damage) = &finish.damage {
        set_status_on(tx, &replay.session, SessionStatus::Damaged, Some(damage))?;
    }
    forget_keys(tx, &replay.session)?;
    Ok(true)
}

/// One bounded step of purging `session`'s index rows: at most `rows` deletions, its fork edge (one per child) and
/// catalog row counted, those two last. `true` once the catalog row is gone. With `keep_edge` (the purge that starts a
/// replay of the session's log) the fork edge stays, so the base it names is at no moment a session nothing forks from.
pub(super) fn purge_slice(tx: &Transaction<'_>, session: &str, keep_edge: bool, rows: usize) -> rusqlite::Result<bool> {
    let mut budget = rows;
    if budget == 0 {
        return Ok(false);
    }
    for entry in PURGE_TABLES {
        let limit = i64::try_from(budget).unwrap_or(i64::MAX);
        let deleted = match entry.delete {
            PurgeDelete::SessionOnly(sql) => tx.prepare_cached(sql)?.execute([session])?,
            PurgeDelete::SessionAndOne(sql) => tx.prepare_cached(sql)?.execute(params![session, limit])?,
            PurgeDelete::CompositeTwo { select, delete } => {
                let keys: Vec<(rusqlite::types::Value, rusqlite::types::Value)> =
                    tx.prepare_cached(select)?.query_map(params![session, limit], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
                let mut del = tx.prepare_cached(delete)?;
                let mut removed = 0;
                for (k1, k2) in keys {
                    removed += del.execute(params![session, k1, k2])?;
                }
                removed
            }
            PurgeDelete::CompositeThree { select, delete } => {
                let keys: Vec<(rusqlite::types::Value, rusqlite::types::Value, rusqlite::types::Value)> =
                    tx.prepare_cached(select)?.query_map(params![session, limit], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?;
                let mut del = tx.prepare_cached(delete)?;
                let mut removed = 0;
                for (k1, k2, k3) in keys {
                    removed += del.execute(params![session, k1, k2, k3])?;
                }
                removed
            }
        };
        budget -= deleted;
        if budget == 0 {
            return Ok(false);
        }
    }
    if !keep_edge {
        budget -= tx.prepare_cached("DELETE FROM fork_edges WHERE child = ?1")?.execute([session])?;
        if budget == 0 {
            return Ok(false);
        }
    }
    tx.prepare_cached("DELETE FROM sessions WHERE id = ?1")?.execute([session])?;
    if !keep_edge {
        forget_keys(tx, session)?;
    }
    Ok(true)
}

/// Applies one small command inside the append transaction: its ack joins `acks`, a row it changed joins `edges`.
pub(super) fn apply_small(
    tx: &Transaction<'_>,
    cmd: Command,
    env: &SmallEnv<'_>,
    current_labels: &mut PlaceholderLabels,
    refold: &mut bool,
    out: SmallOut<'_>,
) -> rusqlite::Result<()> {
    let SmallEnv { archive, read_seq, watch } = *env;
    let SmallOut { acks, refused, edges } = out;
    match cmd {
        Command::MarkDirty { session, log_id, activation, ack } => {
            let marked = tx.prepare_cached("UPDATE sessions SET dirty = 1 WHERE id = ?1 AND log_id = ?2")?.execute([&session, &log_id])?;
            if marked == 0 {
                refused.push((ack, format!("{session}: the index holds no row of its log {log_id} to mark dirty")));
            } else {
                // The mark is this activation's from here: a retirement of any other no longer clears it.
                tx.prepare_cached("INSERT INTO meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value")?
                    .execute(params![mark_key(&session), activation.to_string()])?;
                acks.push(ack);
            }
        }
        Command::Status { session, status, damage, ack } => {
            set_status_on(tx, &session, status, damage.as_deref())?;
            acks.push(ack);
        }
        Command::Delete { session, ack } => {
            tx.prepare_cached("UPDATE sessions SET deleted = 1, dirty = 0 WHERE id = ?1")?.execute([&session])?;
            acks.push(ack);
        }
        Command::Labels { labels, ack } => {
            let json = serde_json::to_string(&[&labels.image, &labels.video, &labels.file]).expect("labels encode");
            let mut meta = tx.prepare_cached("INSERT INTO meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value")?;
            meta.execute([LABELS_KEY, json.as_str()])?;
            meta.execute([REFOLD_JOB, "0"])?;
            *current_labels = labels;
            *refold = true;
            acks.push(ack);
        }
        Command::OffloadScan { session, ordinal, sources, ack } => {
            record_offload_scan(tx, &session, ordinal, &sources)?;
            acks.push(ack);
        }
        Command::Arrived { session, log_id, base_session, ack } => {
            tx.prepare_cached("UPDATE sessions SET log_id = ?2, base_session = ?3, dirty = 1 WHERE id = ?1 AND log_id = ?4")?.execute(params![
                session,
                log_id,
                base_session,
                PENDING_LOG_ID
            ])?;
            acks.push(ack);
        }
        Command::Pending { sessions, ack } => {
            // One transaction for them all: they are listed once, before the first client reads the list.
            for (head, stats) in &sessions {
                // A row there is (taken in already, or listed by an earlier start) is left as it is.
                if !tx.prepare_cached("SELECT 1 FROM sessions WHERE id = ?1")?.exists([&head.session])? {
                    let mut row = crate::summary::catalog_row(head, stats, now_ms());
                    resolve_archive(&mut row, archive);
                    write_row(tx, &row, DirtyMark::Clear, current_labels)?;
                }
            }
            acks.push(ack);
        }
        Command::Archive { sessions, read, ack } => {
            read.store(read_seq, std::sync::atomic::Ordering::SeqCst);
            for session in &sessions {
                let Some(entry) = archive.and_then(|archive| archive.entry(session)) else { continue };
                let archived_at = entry.archived_at();
                let before = stored_row(tx, session)?;
                let changed = tx
                    .prepare_cached("UPDATE sessions SET archived = ?2, archived_at = ?3 WHERE id = ?1 AND (archived <> ?2 OR archived_at IS NOT ?3)")?
                    .execute(params![session, archived_at.is_some(), archived_at])?;
                if let Some(mut before) = before.filter(|before| watch && changed > 0 && before.archived != archived_at.is_some()) {
                    // The row of a session owing its sensitive rewrite is told without its content.
                    if withheld::is_withheld_in(tx, session)? {
                        before.summary = withheld::blank_summary(&before.summary);
                        before.user_name = None;
                    }
                    let after = StoredRow { archived: archived_at.is_some(), ..before.clone() };
                    edges.push(RowEdge { id: session.clone(), before: Some(before), after });
                }
            }
            acks.push(ack);
        }
        Command::Withhold { sessions, ack } => {
            Writer::withhold_on(tx, &sessions)?;
            acks.push(ack);
        }
        Command::Release { session, ack } => {
            edges.extend(Writer::release_on(tx, &session, watch)?);
            acks.push(ack);
        }
        #[cfg(any(test, feature = "test-support"))]
        Command::ForgetThreadOp { session, op_id, ack } => {
            if tx.prepare_cached("DELETE FROM thread_ops WHERE session = ?1 AND op_id = ?2")?.execute([&session, &op_id])? == 0 {
                refused.push((ack, format!("{session}: the index holds no row of the op {op_id}")));
            } else {
                acks.push(ack);
            }
        }
        Command::Close => unreachable!("the writer stops before it queues a close"),
        Command::Upsert { .. } | Command::Project { .. } | Command::Retire { .. } | Command::Purge { .. } | Command::Repair { .. } => {
            unreachable!("queued separately")
        }
    }
    Ok(())
}

/// A catalog row to write: its head, the dirty mark, the acks to answer, and the arrival
/// order of the head.
pub(super) type Upsert = (Arc<CatalogHead>, DirtyMark, Vec<Ack>, u64);

pub(super) struct Writer {
    pub(super) conn: Connection,
    pub(super) labels: PlaceholderLabels,
    pub(super) upserts: HashMap<String, Upsert>,
    pub(super) small: VecDeque<Command>,
    pub(super) projections: VecDeque<Pending>,
    pub(super) refold: bool,
    /// Sessions whose row waits for an inherited state still being computed, with the head
    /// the row is to be built from and its arrival order.
    pub(super) waiting: HashMap<String, (Arc<CatalogHead>, u64)>,
    /// Pending fork views may need a maintenance step.
    pub(super) views: bool,
    /// Deleted sessions whose rows go in maintenance steps, oldest request first.
    pub(super) purges: VecDeque<(String, Ack)>,
    /// The retirements whose frames are in, by session, until the row is written.
    pub(super) retires: HashMap<String, Retiring>,
    /// The repairs' work taken and not yet done, in arrival order ([`Self::repair_step`]).
    pub(super) repairs: VecDeque<(RepairWork, RepairAck)>,
    /// The row a listing may have answered of each session whose rows a repair is replacing: what its complete row is told
    /// as a change from.
    pub(super) replaced: HashMap<String, Option<StoredRow>>,
    /// Where the repairs' work is taken first, once the store's gate is there ([`gate::Ranks`]).
    pub(super) ranks: Arc<std::sync::OnceLock<gate::Ranks>>,
    /// Which kind of work behind the serving core's took the last transaction ([`Self::dispatch`]).
    pub(super) turn: usize,
    /// The data dir, for the seams of a test ([`reconcile_seam`]).
    #[cfg(test)]
    pub(super) seam: Option<PathBuf>,
    pub(super) seq: u64,
    /// Rows per append transaction and per maintenance step (tests shrink them).
    pub(super) append_rows: usize,
    pub(super) step_rows: usize,
    /// Told of the rows an append transaction changed, once it committed.
    pub(super) sink: RowSinkCell,
    /// The archive authority every row written resolves through.
    pub(super) archive: ArchiveCell,
    /// Moves each time a transaction reads the archive snapshot: the sequence an archive projection read its state at.
    pub(super) archive_reads: Arc<std::sync::atomic::AtomicU64>,
    /// The answers of the last append transaction, sent once [`Self::run`] took what arrived before them.
    pub(super) answers: Vec<(Ack, Result<(), DbError>)>,
}

pub(super) const LABELS_KEY: &str = "ui:placeholder_labels";
pub(super) const REFOLD_JOB: &str = "job:refold_titles";
/// The row of `session` a listing reads, as the connection's transaction holds it.
pub(super) fn stored_row(c: &Connection, session: &str) -> rusqlite::Result<Option<StoredRow>> {
    c.prepare_cached("SELECT summary, archived, deleted, user_name FROM sessions WHERE id = ?1")?
        .query_row([session], |r| Ok(StoredRow { summary: r.get(0)?, archived: r.get(1)?, deleted: r.get(2)?, user_name: r.get(3)? }))
        .optional()
}

/// Commits `tx`, the row sink told of the row change `edge` around the commit as an append transaction tells its own.
pub(super) fn commit_told(sink: &RowSinkCell, tx: Transaction<'_>, edge: Option<RowEdge>) -> rusqlite::Result<()> {
    let sink = sink.get().filter(|_| edge.is_some());
    if let Some(sink) = sink {
        sink.writing(1);
    }
    let committed = tx.commit();
    match (sink, edge) {
        (Some(sink), Some(edge)) if committed.is_ok() => sink.written(edge),
        (Some(sink), _) => sink.dropped(1),
        _ => {}
    }
    committed
}
impl Writer {
    pub(super) fn start(path: &Path) -> Result<Writer, DbError> {
        let conn = open_writer(path, None)?;
        let stored: Option<String> = conn.query_row("SELECT value FROM meta WHERE key = ?1", [LABELS_KEY], |r| r.get(0)).optional()?;
        let labels = match stored {
            Some(json) => {
                let [image, video, file]: [String; 3] = serde_json::from_str(&json).map_err(|e| DbError::Rebuild(e.to_string()))?;
                PlaceholderLabels { image, video, file }
            }
            None => PlaceholderLabels::default(),
        };
        let refold: bool = conn.query_row("SELECT 1 FROM meta WHERE key = ?1", [REFOLD_JOB], |_| Ok(())).optional()?.is_some();
        let views: bool = conn.query_row("SELECT 1 FROM message_views WHERE state = 'pending' LIMIT 1", [], |_| Ok(())).optional()?.is_some();
        Ok(Writer {
            conn,
            labels,
            upserts: HashMap::new(),
            small: VecDeque::new(),
            projections: VecDeque::new(),
            refold,
            waiting: HashMap::new(),
            views,
            purges: VecDeque::new(),
            retires: HashMap::new(),
            repairs: VecDeque::new(),
            replaced: HashMap::new(),
            ranks: Arc::default(),
            turn: 0,
            #[cfg(test)]
            seam: None,
            seq: 0,
            archive_reads: Arc::default(),
            append_rows: APPEND_ROWS,
            step_rows: STEP_ROWS,
            sink: RowSinkCell::default(),
            archive: ArchiveCell::default(),
            answers: Vec::new(),
        })
    }

    pub(super) fn answer(&mut self) {
        for (ack, answer) in self.answers.drain(..) {
            let _ = ack.send(answer);
        }
    }

    /// [`Self::append_transaction`] answered at once, as [`Self::run`] answers it before its next decision: a test that
    /// drives the writer a transaction at a time.
    #[cfg(test)]
    pub(super) fn append_answered(&mut self) {
        self.append_transaction();
        self.answer();
    }

    pub(super) fn take(&mut self, cmd: Command) {
        self.seq += 1;
        let seq = self.seq;
        match cmd {
            // Queued behind what the serving core writes ([`Self::dispatch`]): every request that names its session waits at
            // the gate until that session's repair is done, so nothing else reads its rows meanwhile.
            Command::Repair { work, ack } => self.repairs.push_back((work, ack)),
            Command::Upsert { head, dirty, ack } => {
                let entry = self.upserts.entry(head.session.clone()).or_insert_with(|| (head.clone(), dirty, Vec::new(), seq));
                // Coalesce: newest fields; a Set/Clear outranks an earlier Keep.
                entry.0 = head;
                entry.3 = seq;
                if dirty != DirtyMark::Keep {
                    entry.1 = dirty;
                }
                entry.2.extend(ack);
            }
            Command::Project { projection, ack } => {
                self.projections.push_back(Pending { projection, next: 0, ack, seq, retire: None, hole: None });
            }
            Command::Retire { projection, retirement, ack } => {
                self.projections.push_back(Pending { projection, next: 0, ack: Some(ack), seq, retire: Some(retirement), hole: None });
            }
            Command::Purge { session, ack } => self.purges.push_back((session, ack)),
            other => self.small.push_back(other),
        }
    }

    /// Whether the serving core has a write queued: it goes before any work behind it.
    pub(super) fn serving_queued(&self) -> bool {
        !(self.upserts.is_empty() && self.small.is_empty() && self.projections.is_empty())
    }

    pub(super) fn idle(&self) -> bool {
        self.repairs.is_empty() && !self.serving_queued() && !self.refold && !self.views && self.purges.is_empty()
    }
    pub(super) fn boot(lane: &InLane<MaintenanceIo>, data: &Path, path: &Path, steps: &mut Vec<(&'static str, Instant)>) -> Result<Writer, DbError> {
        let blobs = crate::blobs::BlobStore::new(data);
        let rewritten = crate::log_rewrite::recover(lane, data, &crate::log::OsIo, &blobs).map_err(|e| DbError::Write(e.to_string()))?;
        steps.push(("rewrites-recovered", Instant::now()));
        // An index the upgrade cannot read or write is the rebuild's, as any other it cannot open.
        // Each step in turn: an index of version 18 takes them all.
        let steps_taken = upgrade_from_18(lane, data, path)
            .and_then(|from_18| Ok(upgrade_from_19(lane, path)? || from_18))
            .and_then(|earlier| Ok(upgrade_from_20(lane, path)? || earlier))
            .and_then(|earlier| Ok(upgrade_from_21(lane, path)? || earlier));
        match steps_taken.and_then(|earlier| Ok(upgrade_from_22(lane, path)? || earlier)) {
            Ok(true) => steps.push(("upgraded-in-place", Instant::now())),
            Ok(false) => {}
            Err(_) => steps.push(("in-place-upgrade-refused", Instant::now())),
        }
        let existing = match easyhub_fsio::exists(lane, path).unwrap_or(false).then(|| Writer::start(path)) {
            Some(Ok(writer)) => Some(writer),
            Some(Err(e)) if !needs_rebuild(&e) => return Err(e),
            _ => None,
        };
        steps.push(("writer-opened", Instant::now()));
        let (incomplete, complete) = scan_session_dirs(lane, &data.join("sessions"), existing.is_none())?;
        steps.push(("session-dirs-scanned", Instant::now()));
        let mut writer = match existing {
            Some(writer) => writer,
            None => {
                let first = worker_candidates(path, &complete);
                fresh_index(lane, data, path, &complete, first.as_ref())?;
                Writer::start(path).map_err(|e| match e {
                    DbError::Rebuild(why) => DbError::Write(format!("rebuilt index refused: {why}")),
                    e => e,
                })?
            }
        };
        steps.push(("rebuilt", Instant::now()));
        writer.boot_purge(lane, data, &incomplete)?;
        steps.push(("purged", Instant::now()));
        for session in rewritten {
            crate::log_rewrite::finish(lane, data, &session, &mut || {
                let rewrite = Rewritten { data: data.to_path_buf(), session: session.clone(), dirty: DirtyMark::Clear };
                writer.reproject_before_serving(&rewrite)
            })
            .map_err(|e| DbError::Write(e.to_string()))?;
        }
        #[cfg(test)]
        {
            writer.seam = Some(data.to_path_buf());
        }
        Ok(writer)
    }
    /// The answers of an append transaction go out after the drain that follows it: a request sent in reply to one is
    /// taken only after the next transaction is chosen, whichever thread runs first once the answer wakes its sender.
    /// With nothing else queued or due, that next transaction is the first step of what the answered one made due (the
    /// title refold, a fork view); a request another caller had already sent, another due step, or a later step of the
    /// same work can still run on either side of the reply.
    pub(super) fn run(mut self, rx: mpsc::Receiver<Command>) {
        'serve: loop {
            if self.idle() {
                self.answer();
                match rx.recv() {
                    Ok(cmd) if !cmd.closes() => self.take(cmd),
                    _ => break,
                }
            }
            // Taking a command only queues it, so the drain ends with what has arrived.
            while let Ok(cmd) = rx.try_recv() {
                if cmd.closes() {
                    break 'serve;
                }
                self.take(cmd);
            }
            self.answer();
            self.dispatch();
        }
        self.answer();
    }

    /// One transaction, after which [`Self::run`] takes what arrived meanwhile and decides again. What the serving core
    /// queued goes first: a write queued when a step of the work behind it is chosen is committed before another such
    /// step, and one that arrives just after waits behind that one transaction and no more. With nothing of the serving
    /// core queued, one step of the work behind it: the fork views, the purges, the title refold and the repairs, each
    /// kind in its turn.
    pub(super) fn dispatch(&mut self) {
        if self.serving_queued() {
            self.append_transaction();
            return;
        }
        for _ in 0..4 {
            self.turn = (self.turn + 1) % 4;
            let ran = match self.turn {
                0 if self.views => {
                    self.view_step();
                    true
                }
                1 if !self.purges.is_empty() => {
                    self.purge_step();
                    true
                }
                2 if self.refold => {
                    self.maintenance_step();
                    true
                }
                3 if !self.repairs.is_empty() => {
                    self.repair_step();
                    true
                }
                _ => false,
            };
            if ran {
                return;
            }
        }
    }

    /// One append transaction within the R31 bounds.
    pub(super) fn append_transaction(&mut self) {
        if self.upserts.is_empty() && self.small.is_empty() && self.projections.is_empty() {
            return;
        }
        let mut acks = Vec::new();
        // Requests the committed transaction answers with a refusal of their own.
        let mut refused: Vec<(Ack, String)> = Vec::new();
        let mut done_projections = 0usize;
        // How many projections, from the front, this transaction applied frames of.
        let mut reached = 0usize;
        let mut rows = 0usize;
        let mut bytes = 0usize;
        let mut waiting: Vec<(String, (Arc<CatalogHead>, u64))> = Vec::new();
        let mut edges: Vec<RowEdge> = Vec::new();
        // The edges the sink was told are about to commit.
        let mut told = 0usize;
        let watch = self.sink.get().is_some();
        // One snapshot for the whole transaction: a commit of the authority after it is projected by its own command, queued after.
        let archive = bound_archive(&self.archive);
        let read_seq = self.archive_reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        let env = SmallEnv { archive: archive.as_deref(), read_seq, watch };
        let mut failing = Failing::Begin;
        // What the transaction moves in memory, put back when it fails, so that what it did not fail on is queued as it
        // was. Where each queued projection stood;
        let stood: Vec<(usize, Option<FramePos>)> = self.projections.iter().map(|pending| (pending.next, pending.hole)).collect();
        // the retirements its projections handed over, by the projection's place, each with the one it replaced;
        let mut retired: Vec<(usize, Option<Retiring>)> = Vec::new();
        // the rows its projections queued (`None`) or gave a newer head, with the head and order they had;
        type Stood = Option<(Arc<CatalogHead>, u64)>;
        let mut raised: Vec<(String, Stood)> = Vec::new();
        // and the rows it wrote.
        let mut wrote: Vec<WrittenRow> = Vec::new();
        let result = (|| -> rusqlite::Result<()> {
            #[cfg(test)]
            reconcile_seam::append_fault(&self.seam, reconcile_seam::AppendFault::Begin)?;
            let tx = self.conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            failing = Failing::Small;
            // Small commands (dirty marks, status): one row each.
            while rows < self.append_rows
                && let Some(cmd) = self.small.pop_front()
            {
                rows += 1;
                let out = SmallOut { acks: &mut acks, refused: &mut refused, edges: &mut edges };
                apply_small(&tx, cmd, &env, &mut self.labels, &mut self.refold, out)?;
            }
            // Projections in arrival order, frame by frame. A projection is answered once its catalog row is written, so past
            // the transaction's first frame (not held back, so a frame larger than the room the rows leave still goes in) a
            // frame goes in only while the rows still fit after it: one per session with a row to write, and this projection's.
            let mut first = true;
            'outer: for (at, pending) in self.projections.iter_mut().enumerate() {
                failing = Failing::Session(pending.projection.session.clone());
                #[cfg(test)]
                reconcile_seam::append_fault(&self.seam, reconcile_seam::AppendFault::Frames(pending.projection.session.clone()))?;
                // A projection queued after one of its session the index never took: its frames go in as before, and the
                // cursor stays at the first frame missing, with the session noted as one whose rows the next start rebuilds
                // from its log. No later projection moves the cursor across the missing one.
                if pending.next == 0
                    && pending.hole.is_none()
                    && let Some(frame) = pending.projection.frames.first()
                {
                    match placed(&tx, &pending.projection.session, frame)? {
                        Placed::Next => {}
                        Placed::Past(cursor) => {
                            tx.prepare_cached("INSERT INTO meta (key, value) VALUES (?1, '1') ON CONFLICT(key) DO NOTHING")?
                                .execute([hole_key(&pending.projection.session)])?;
                            pending.hole = Some(cursor);
                        }
                        // The index holds these frames already (another process's start projected them from the log):
                        // they are not written a second time.
                        Placed::Behind(cursor) => {
                            pending.next = pending.projection.frames.iter().take_while(|frame| frame.pos.ordinal < cursor.ordinal).count();
                        }
                    }
                }
                while pending.next < pending.projection.frames.len() {
                    let frame = &pending.projection.frames[pending.next];
                    let owed = if first { 0 } else { self.upserts.len() + usize::from(!self.upserts.contains_key(&pending.projection.session)) };
                    let budget = self.append_rows.saturating_sub(rows + owed);
                    if budget == 0 || bytes >= APPEND_BYTES {
                        break 'outer;
                    }
                    first = false;
                    reached = done_projections + 1;
                    let (used, complete) = apply_frame(&tx, &pending.projection.session, frame, budget, self.append_rows)?;
                    rows += used;
                    bytes += 64 * used;
                    if !complete {
                        break 'outer;
                    }
                    if let Some(cursor) = pending.hole {
                        let (ordinal, file_no, offset) = pos_params(&cursor);
                        tx.prepare_cached("UPDATE sessions SET projected_file_no = ?2, projected_offset = ?3, projected_ordinal = ?4 WHERE id = ?1")?
                            .execute(params![pending.projection.session, file_no, offset, ordinal])?;
                    }
                    pending.next += 1;
                }
                done_projections += 1;
                // The frames are in: the row is built from this projection's own head (a
                // newer explicit upsert of the session wins).
                let latest = pending.projection.head.clone();
                let seq = pending.seq;
                if let Some(retirement) = pending.retire.take()
                    && let Some(ack) = pending.ack.take()
                {
                    // An older retirement of the session still waiting is another writer's: this one replaces it, and the
                    // commit refuses the older.
                    retired.push((at, self.retires.insert(pending.projection.session.clone(), Retiring { retirement, ack })));
                }
                raised.push((pending.projection.session.clone(), self.upserts.get(&pending.projection.session).map(|entry| (entry.0.clone(), entry.3))));
                let entry = self.upserts.entry(pending.projection.session.clone()).or_insert_with(|| (latest.clone(), DirtyMark::Keep, Vec::new(), seq));
                if entry.3 < seq {
                    entry.0 = latest;
                    entry.3 = seq;
                }
            }
            let held: std::collections::HashSet<&str> = self
                .projections
                .iter()
                .skip(done_projections)
                .filter(|p| p.next > 0 || self.upserts.get(&p.projection.session).is_some_and(|entry| entry.3 > p.seq))
                .map(|p| p.projection.session.as_str())
                .collect();
            let ids: Vec<String> = self.upserts.keys().filter(|id| !held.contains(id.as_str())).cloned().collect();
            for id in ids {
                if rows >= self.append_rows || bytes >= APPEND_BYTES {
                    break;
                }
                failing = Failing::Session(id.clone());
                #[cfg(test)]
                let place = wrote.len();
                // The row of a retired writer is written clean only here, with the row, once the index holds its log
                // through its end; otherwise the mark stays and the retirement is refused.
                wrote.push(WrittenRow {
                    upsert: self.upserts.remove(&id).expect("listed"),
                    retiring: self.retires.remove(&id),
                    refusal: None,
                    written: 0,
                    id: id.clone(),
                });
                let row = wrote.last_mut().expect("pushed");
                rows += 1;
                #[cfg(test)]
                reconcile_seam::append_fault(&self.seam, reconcile_seam::AppendFault::RowAt(place))?;
                if let Some(retiring) = &row.retiring {
                    row.refusal = retire_refusal(&tx, &id, retiring)?;
                    // A row that waits for a fork view no step of this process can run (its base is behind the fork point,
                    // holed, or waits itself) is not waited for: the retirement is refused now, and the mark stays.
                    if row.refusal.is_none() && crate::message_index::has_pending_view(&tx, &id)? && !crate::message_index::view_runnable(&tx, &id)? {
                        row.refusal = Some(format!("{id}: its row waits for a fork view that cannot be computed before the next start"));
                    }
                }
                let dirty = if row.retiring.is_some() && row.refusal.is_none() { DirtyMark::Clear } else { row.upsert.1 };
                // An anonymous mark (a creation's row) is no activation's until that activation names it.
                if dirty != DirtyMark::Keep {
                    tx.prepare_cached("DELETE FROM meta WHERE key = ?1")?.execute([mark_key(&id)])?;
                }
                let (written, edge) = upsert_edge(&tx, &row.upsert.0, dirty, &self.labels, watch, archive.as_deref())?;
                edges.extend(edge);
                row.written = written;
                // The row waits for its fork view, which the next steps compute: the retirement waits with it, its mark
                // kept until then.
                if let Some(retiring) = &row.retiring
                    && row.refusal.is_none()
                    && written == 0
                {
                    tx.prepare_cached("INSERT INTO meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value")?
                        .execute(params![mark_key(&id), retiring.retirement.activation.to_string()])?;
                }
                bytes += written;
            }
            if let Some(sink) = self.sink.get().filter(|_| !edges.is_empty()) {
                sink.writing(edges.len());
                told = edges.len();
            }
            failing = Failing::Commit;
            #[cfg(test)]
            reconcile_seam::append_fault(&self.seam, reconcile_seam::AppendFault::Commit)?;
            tx.commit()
        })();
        // Still locked after SQLite's own wait: the lock is a foreign connection's, and no fault of what is queued.
        let locked =
            matches!(failing, Failing::Begin) && matches!(&result, Err(rusqlite::Error::SqliteFailure(e, _)) if e.code == rusqlite::ErrorCode::DatabaseBusy);
        #[cfg(test)]
        let injected = matches!(&result, Err(rusqlite::Error::SqliteFailure(_, Some(why))) if why == reconcile_seam::INJECTED);
        #[cfg(not(test))]
        let injected = false;
        let result = result.map_err(|e| e.to_string());
        // The count told to the sink is given back before anything can leave this function: the assertion below panics in a
        // debug build, and a count never given back makes every later listing wait for ever.
        if result.is_err()
            && told > 0
            && let Some(sink) = self.sink.get()
        {
            sink.dropped(told);
        }
        // The only failure a test build lets by is the lock of a foreign connection (and one a test injected): any other
        // is a defect of what the transaction wrote.
        debug_assert!(result.is_ok() || locked || injected, "append transaction failed: {result:?}");
        #[cfg(test)]
        if result.is_ok() {
            self.trace("serving", "", rows);
        } else if locked {
            self.trace("locked", "", 0);
        }
        let finished: Vec<Pending> = if result.is_ok() {
            for (at, older) in retired {
                if let Some(older) = older {
                    refused.push((older.ack, format!("{}: retired again before its row was written", self.projections[at].projection.session)));
                }
            }
            for WrittenRow { id, upsert: (head, _, waiters, seq), retiring, refusal, written } in wrote {
                if written == 0 {
                    waiting.push((id.clone(), (head, seq)));
                }
                match (retiring, refusal) {
                    (Some(retiring), None) if written == 0 => drop(self.retires.insert(id, retiring)),
                    (Some(retiring), None) => acks.push(retiring.ack),
                    (Some(retiring), Some(why)) => refused.push((retiring.ack, why)),
                    (None, _) => {}
                }
                acks.extend(waiters);
            }
            self.projections.drain(..done_projections).collect()
        } else {
            // Nothing of the transaction is in. What it failed on is lost to the index: the session it was writing; when
            // the commit failed, every session it held; when it did not begin for a reason other than a lock, everything
            // queued. Each failure so takes its work off the queue, and the next transaction is another. Everything else
            // is queued as it was and goes in with that one. A projection dropped here leaves its session with a later
            // one past its cursor: that one is applied, the session is noted as holed, and the next start purges its rows
            // and replays its log from the first frame, behind the serving core.
            let unbegun = matches!(failing, Failing::Begin) && !locked;
            let mut failed: std::collections::HashSet<String> = match &failing {
                Failing::Begin | Failing::Small => std::collections::HashSet::new(),
                Failing::Session(session) => std::collections::HashSet::from([session.clone()]),
                Failing::Commit => self.projections.iter().take(reached.max(done_projections)).map(|p| p.projection.session.clone()).collect(),
            };
            if matches!(failing, Failing::Commit) {
                failed.extend(wrote.iter().map(|row| row.id.clone()));
            }
            for row in wrote.into_iter().rev() {
                if let Some(retiring) = row.retiring {
                    self.retires.insert(row.id.clone(), retiring);
                }
                self.upserts.insert(row.id, row.upsert);
            }
            for (session, before) in raised.into_iter().rev() {
                match before {
                    Some((head, seq)) => {
                        if let Some(entry) = self.upserts.get_mut(&session) {
                            (entry.0, entry.3) = (head, seq);
                        }
                    }
                    None => drop(self.upserts.remove(&session)),
                }
            }
            for (at, older) in retired.into_iter().rev() {
                let pending = &mut self.projections[at];
                if let Some(Retiring { retirement, ack }) = self.retires.remove(&pending.projection.session) {
                    (pending.retire, pending.ack) = (Some(retirement), Some(ack));
                }
                if let Some(older) = older {
                    self.retires.insert(pending.projection.session.clone(), older);
                }
            }
            for (pending, (next, hole)) in self.projections.iter_mut().zip(stood) {
                (pending.next, pending.hole) = (next, hole);
            }
            if unbegun {
                failed.extend(self.projections.iter().map(|p| p.projection.session.clone()));
                failed.extend(self.upserts.keys().cloned());
                failed.extend(self.retires.keys().cloned());
                // A small command's answer is its own to send: dropped, its sender is told the writer did not answer.
                self.small.clear();
            }
            for session in &failed {
                acks.extend(self.upserts.remove(session).into_iter().flat_map(|upsert| upsert.2));
                acks.extend(self.retires.remove(session).map(|retiring| retiring.ack));
            }
            // The small commands that ran are answered with the failure, their own refusals among them.
            acks.extend(refused.drain(..).map(|(ack, _)| ack));
            let (dropped, kept): (VecDeque<Pending>, VecDeque<Pending>) = self.projections.drain(..).partition(|p| failed.contains(&p.projection.session));
            self.projections = kept;
            dropped.into()
        };
        self.answers.extend(refused.into_iter().map(|(ack, why)| (ack, Err(DbError::Write(why)))));
        // A projection that finished may have opened a view, or advanced the watermark a
        // pending view waits for.
        let advanced = !finished.is_empty();
        for p in finished {
            let Some(ack) = p.ack else { continue };
            match self.upserts.get_mut(&p.projection.session) {
                // Its session's row is still to be written (it did not fit in this transaction, or is held for a projection
                // of the session still queued): the projection is answered with the transaction that writes it, and fails
                // with it, so whoever waits on its answer (a list's fence, a header's `indexed`) finds the row it made.
                Some(entry) if result.is_ok() => entry.2.push(ack),
                _ => acks.push(ack),
            }
        }
        if result.is_ok() {
            self.waiting.extend(waiting);
            self.views |= advanced;
            // Durable: the sink may read the rows back.
            if let Some(sink) = self.sink.get() {
                for edge in edges {
                    sink.written(edge);
                }
            }
        }
        self.answers.extend(acks.into_iter().map(|ack| (ack, result.clone().map_err(DbError::Write))));
    }

    /// One refold step: placeholder titles take the current labels' folds.
    pub(super) fn maintenance_step(&mut self) {
        let labels = self.labels.clone();
        let result = (|| -> rusqlite::Result<bool> {
            let tx = self.conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let mut budget = STEP_ROWS;
            for kind in [TitleKind::Image, TitleKind::Video, TitleKind::File] {
                let folded = fold(labels.label(kind));
                let changed = tx
                    .prepare_cached(
                        "UPDATE sessions SET title_fold = ?1 WHERE sid IN (SELECT sid FROM sessions
                         WHERE title_kind = ?2 AND title_fold <> ?1 LIMIT ?3)",
                    )?
                    .execute(params![folded, kind.as_str(), budget as i64])?;
                budget -= changed;
                if budget == 0 {
                    tx.commit()?;
                    return Ok(false);
                }
            }
            tx.execute("DELETE FROM meta WHERE key = ?1", [REFOLD_JOB])?;
            tx.commit()?;
            Ok(true)
        })();
        // A failed step is retried at the next turn of the loop.
        if let Ok(true) = result {
            self.refold = false;
        }
    }
}
