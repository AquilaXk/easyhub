use super::*;
/// The `compacted` frame holding a replacement entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompactionEntry {
    pub ordinal: u64,
    pub cid: String,
}

/// Newest level first: a session's own compactions follow its bases'.
pub(super) fn compaction_entry_on(c: &Connection, lineage: &[LineageLevel], cut: Option<u64>, iid: &str) -> Result<Option<CompactionEntry>, DbError> {
    for (i, level) in lineage.iter().enumerate() {
        let asof = level.end.map_or(i64::MAX, |v| v.min(i64::MAX as u64) as i64);
        let bound = crate::archive_index::level_bound(lineage, cut, i);
        let found = c
            .prepare_cached(COMPACTION_ENTRY_SQL)?
            .query_row(params![level.session, iid, asof, bound], |r| Ok(CompactionEntry { ordinal: r.get::<_, i64>(0)? as u64, cid: r.get(1)? }))
            .optional()?;
        if found.is_some() {
            return Ok(found);
        }
    }
    Ok(None)
}

/// The newest `compacted` frame of session `?1` below `?4`, live as of `?3`, with a
/// replacement entry `?2`.
pub(crate) const COMPACTION_ENTRY_SQL: &str = "SELECT m.ordinal, c.cid FROM message_rows m
     JOIN compactions c ON c.session = m.session AND c.ordinal = m.ordinal
     WHERE m.session = ?1 AND m.iid = ?2 AND m.ver = m.ordinal AND m.ordinal < ?4
       AND (c.superseded_rev IS NULL OR c.superseded_rev >= ?3)
     ORDER BY m.ordinal DESC LIMIT 1";

/// One compaction divider of the display history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Divider {
    pub session: String,
    pub cid: String,
    /// The `compacted` frame.
    pub pos: FramePos,
    pub frame_len: u64,
    /// The divider precedes the first displayed row of `lineage[level]` with an ordinal at
    /// or above `boundary`.
    pub level: usize,
    pub boundary: u64,
    /// The compaction's `Date.now()` in milliseconds, when the record carries it.
    pub at: Option<i64>,
    /// The model-switch boundaries anchored on a replacement entry of this compaction (the
    /// 1.4.5 summary message's `meta.modelSwitches`, FORMAT.md §5.3): shown after the
    /// divider, by entry position, then oldest lineage level first, then record order.
    pub model_switches: Vec<ModelSwitchEntry>,
}

/// One occurrence of a transcript page: a history row, or the boundary of a compaction that lists a divider, at the
/// compaction's own record. Both have an ordinal of their log, so the occurrences of a lineage are in one order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnitRow {
    Item(HistoryRow),
    Boundary(Divider),
}

impl UnitRow {
    pub fn ordinal(&self) -> u64 {
        match self {
            UnitRow::Item(row) => row.ordinal,
            UnitRow::Boundary(divider) => divider.pos.ordinal,
        }
    }
}

pub(super) fn clamp_i64(v: u64) -> i64 {
    v.min(i64::MAX as u64) as i64
}

/// The model-switch boundaries anchored on a replacement entry of the compaction at `ordinal` of `lineage[home]`: the
/// compaction's own log and each later level's up to its fork point, ordered by entry position, level, record.
pub(super) fn entry_switches(c: &Connection, lineage: &[LineageLevel], home: usize, ordinal: i64) -> Result<Vec<ModelSwitchEntry>, DbError> {
    let mut found = Vec::new();
    for (rank, holder) in lineage[..=home].iter().rev().enumerate() {
        let end = holder.end.map_or(i64::MAX, clamp_i64);
        let mut stmt = c.prepare_cached(ENTRY_SWITCHES_SQL)?;
        let rows = stmt.query_map(params![holder.session, ordinal, lineage[home].session, end], |s| {
            Ok(((s.get::<_, i64>(0)?, rank, s.get::<_, i64>(1)?), ModelSwitchEntry { provider: s.get(2)?, model_id: s.get(3)?, at: s.get(4)? }))
        })?;
        for row in rows {
            found.push(row?);
        }
    }
    found.sort_by_key(|(key, _)| *key);
    Ok(found.into_iter().map(|(_, entry)| entry).collect())
}

pub(super) fn dividers_on(c: &Connection, lineage: &[LineageLevel], cut: Option<u64>, level: usize, from: u64, to: u64) -> Result<Vec<Divider>, DbError> {
    // A divider sits at its compaction's own record (`archive_index::divider_place`): those of `level` in `[from, to)`
    // are that level's compactions there, which the query bounds, so a window asks for no compaction outside it.
    let Some(home) = lineage.get(level) else { return Ok(Vec::new()) };
    let asof = home.end.map_or(i64::MAX, clamp_i64);
    let to = clamp_i64(to).min(crate::archive_index::level_bound(lineage, cut, level));
    boundaries_on(c, lineage, level, (clamp_i64(from), to), asof, -1, false)
}

/// The boundaries of `lineage[level]`'s compactions that list a divider, with ordinals in `span` (`[from, to)`), live for
/// the reader at `asof`: at most `limit` of them (`-1`: all), oldest first or `newest_first`.
pub(super) fn boundaries_on(
    c: &Connection,
    lineage: &[LineageLevel],
    level: usize,
    span: (i64, i64),
    asof: i64,
    limit: i64,
    newest_first: bool,
) -> Result<Vec<Divider>, DbError> {
    let home = &lineage[level];
    let mut stmt = c.prepare_cached(if newest_first { BOUNDARIES_NEWEST_SQL } else { BOUNDARIES_SQL })?;
    let found = stmt
        .query_map(params![home.session, asof, span.0, span.1, limit], |r| {
            Ok((r.get::<_, i64>(0)?, (r.get::<_, u32>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?), r.get::<_, String>(4)?, r.get::<_, Option<i64>>(5)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut out = Vec::new();
    for (ordinal, (file_no, offset, len), cid, at) in found {
        let place = crate::archive_index::divider_place(level, ordinal as u64);
        out.push(Divider {
            session: home.session.clone(),
            cid,
            pos: FramePos { ordinal: ordinal as u64, file_no, offset: offset as u64 },
            frame_len: len as u64,
            level: place.0,
            boundary: place.1,
            at,
            model_switches: entry_switches(c, lineage, level, ordinal)?,
        });
    }
    Ok(out)
}

macro_rules! boundaries_sql {
    ($order:literal) => {
        concat!(
            "SELECT ordinal, file_no, frame_offset, frame_len, cid, at
     FROM compactions
     WHERE session = ?1 AND ordinal >= ?3 AND ordinal < ?4 AND silent = 0 AND (superseded_rev IS NULL OR superseded_rev >= ?2)
     ORDER BY ordinal ",
            $order,
            " LIMIT ?5"
        )
    };
}

/// The compactions of session `?1` in `[?3, ?4)` that list a divider, live for the reader at `?2`, oldest first, at most
/// `?5` (`-1`: all).
pub(crate) const BOUNDARIES_SQL: &str = boundaries_sql!("ASC");

/// [`BOUNDARIES_SQL`], newest first.
pub(crate) const BOUNDARIES_NEWEST_SQL: &str = boundaries_sql!("DESC");

/// The newest compaction `?2` of session `?1` below `?3` that lists a divider, live for the reader at `?4`.
pub(crate) const BOUNDARY_NAMED_SQL: &str = "SELECT ordinal FROM compactions INDEXED BY compactions_cid
     WHERE session = ?1 AND cid = ?2 AND ordinal < ?3 AND silent = 0 AND (superseded_rev IS NULL OR superseded_rev >= ?4)
     ORDER BY ordinal DESC LIMIT 1";

/// For each `(level, turn)`: whether a compaction took a model message of the turn out of the context, and whether one of
/// its messages is left, over every message of the turn the reader of `lineage` sees. A page shows a turn's end as the
/// whole history does, whichever of the turn's messages it holds itself.
///
/// The turn's messages are found by the turn (`history_turn`) in each level the reader sees, as the whole history keys
/// them: the lookup costs the turn's own messages, wherever in its log they lie and whatever ran before them. It ends
/// at the first message left: the answer is decided then.
pub(super) fn turn_messages_on(c: &Connection, lineage: &[LineageLevel], cut: Option<u64>, turns: &[String]) -> Result<Vec<(bool, bool)>, DbError> {
    let mut compactions = crate::archive_index::Compactions::new(c, lineage, cut);
    let mut out = Vec::with_capacity(turns.len());
    for turn in turns {
        let (mut gone, mut left) = (false, false);
        for (level, home) in lineage.iter().enumerate() {
            let (before, floor) = level_bounds(lineage, cut, level, u64::MAX);
            let mut stmt = c.prepare_cached(TURN_MESSAGES_SQL)?;
            let mut rows = stmt.query(params![home.session, clamp_i64(before), floor, turn])?;
            while let Some(r) = rows.next()? {
                let (ordinal, iid): (i64, String) = (r.get(0)?, r.get(1)?);
                let facets = r.get::<_, Option<String>>(3)?.and_then(|f| serde_json::from_str::<crate::message_facets::Facets>(&f).ok());
                let archived = match facets {
                    Some(facets) if r.get::<_, i64>(2)? != 1 => compactions.verdict(level, ordinal as u64, &iid, &facets)?.archived,
                    _ => false,
                };
                gone |= archived;
                left |= !archived;
                if left {
                    break;
                }
            }
            if left {
                break;
            }
        }
        out.push((gone, left));
    }
    Ok(out)
}

/// The lineage level whose visible range holds the history row at `ordinal`, and that row's turn.
pub(super) fn row_home(c: &Connection, lineage: &[LineageLevel], cut: Option<u64>, ordinal: u64) -> Result<Option<(usize, Option<String>)>, DbError> {
    for level in (0..lineage.len()).rev() {
        let (before, floor) = level_bounds(lineage, cut, level, u64::MAX);
        if ordinal >= before {
            continue;
        }
        let turn = c
            .prepare_cached("SELECT turn FROM history WHERE session = ?1 AND ordinal = ?2 AND (superseded_rev IS NULL OR superseded_rev >= ?3)")?
            .query_row(params![lineage[level].session, clamp_i64(ordinal), floor], |r| r.get::<_, Option<String>>(0))
            .optional()?;
        if let Some(turn) = turn {
            return Ok(Some((level, turn)));
        }
    }
    Ok(None)
}

pub(super) fn call_results_on(c: &Connection, lineage: &[LineageLevel], cut: Option<u64>, calls: &[(u64, String)]) -> Result<Vec<HistoryRow>, DbError> {
    // One walk per turn that holds asked calls, from the oldest record that shows one.
    let mut walks: Vec<(usize, Option<String>, u64, Vec<&str>)> = Vec::new();
    for (ordinal, call) in calls {
        let Some((level, turn)) = row_home(c, lineage, cut, *ordinal)? else { continue };
        match walks.iter_mut().find(|walk| walk.0 == level && walk.1 == turn) {
            Some(walk) => {
                walk.2 = walk.2.min(*ordinal);
                walk.3.push(call.as_str());
            }
            None => walks.push((level, turn, *ordinal, vec![call.as_str()])),
        }
    }
    let mut compactions = crate::archive_index::Compactions::new(c, lineage, cut);
    let mut found: Vec<(usize, HistoryRow)> = Vec::new();
    for (home, turn, after, mut left) in walks {
        // The call's own log first, then each later level's, which continues it.
        let mut home_done = false;
        for level in (0..=home).rev() {
            if left.is_empty() || home_done {
                break;
            }
            let (before, floor) = level_bounds(lineage, cut, level, u64::MAX);
            let from = if level == home { after + 1 } else { 0 };
            // Rows of no turn answer one another only within their run: it ends at the first row of a turn.
            let closed = match turn {
                Some(_) => None,
                None => c
                    .prepare_cached(TURNLESS_RUN_END_SQL)?
                    .query_row(params![lineage[level].session, clamp_i64(from), clamp_i64(before), floor], |r| r.get::<_, i64>(0))
                    .optional()?,
            };
            let before = closed.map_or(before, |end| end as u64);
            // A turn-less run that ended in this level does not continue in a later one.
            if closed.is_some() {
                home_done = true;
            }
            let mut stmt = c.prepare_cached(CALL_RESULTS_SQL)?;
            let mut rows = stmt.query(params![lineage[level].session, clamp_i64(before), floor, turn, clamp_i64(from), amend_bound(lineage, cut, level)])?;
            while let Some(r) = rows.next()? {
                let Some(facets) = r.get::<_, Option<String>>(12)?.and_then(|f| serde_json::from_str::<crate::message_facets::Facets>(&f).ok()) else {
                    continue;
                };
                if facets.role != "tool" {
                    continue;
                }
                let Some(at) = left.iter().position(|call| facets.calls.iter().any(|answered| answered.as_str() == *call)) else { continue };
                left.swap_remove(at);
                let (frame, _) = row_frame(r)?;
                found.push((
                    level,
                    history_row(c, HistoryRowScope { lineage, level, floor, bound: amend_bound(lineage, cut, level) }, &mut compactions, r, frame)?,
                ));
                if left.is_empty() {
                    break;
                }
            }
        }
    }
    // Oldest first: the deepest level, then each level's rows in their order.
    found.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.ordinal.cmp(&b.1.ordinal)));
    found.dedup_by(|a, b| a.0 == b.0 && a.1.ordinal == b.1.ordinal);
    Ok(found.into_iter().map(|(_, row)| row).collect())
}

/// [`PAGE_AFTER_SQL`] over the model rows of turn `?4` (`NULL`: the rows of no turn) from `?5` on. The index is named:
/// the walk costs the turn's own rows.
pub(crate) const CALL_RESULTS_SQL: &str = "SELECT h.ordinal, h.iid, h.turn, h.form, h.model, h.file_no, h.frame_offset, h.frame_len,
       a.ordinal, a.file_no, a.frame_offset, a.frame_len,
       h.facets, h.end_form
     FROM history h INDEXED BY history_turn LEFT JOIN amends a ON a.session = h.session AND a.ordinal = (SELECT max(x.ordinal) FROM amends x INDEXED BY amends_target WHERE x.session = h.session
       AND x.target_ordinal = h.ordinal AND x.ordinal < ?6 AND (x.superseded_rev IS NULL OR x.superseded_rev >= ?6))
     WHERE h.session = ?1 AND h.turn IS ?4 AND h.ordinal < ?2 AND h.ordinal >= ?5 AND h.model = 1 AND h.visible = 1
       AND (h.superseded_rev IS NULL OR h.superseded_rev >= ?3)
     ORDER BY h.ordinal ASC";

/// The first live row of a turn in `[?2, ?3)` of session `?1`, judged at fork point `?4`: where a run of turn-less rows
/// that starts at `?2` ends. A walk of the log's own order, which stops at that row.
pub(crate) const TURNLESS_RUN_END_SQL: &str = "SELECT ordinal FROM history
     WHERE session = ?1 AND ordinal >= ?2 AND ordinal < ?3 AND turn IS NOT NULL
       AND (superseded_rev IS NULL OR superseded_rev >= ?4)
     ORDER BY ordinal ASC LIMIT 1";

/// `read` with the steps of every statement it runs on `c` counted for the reader's session
/// ([`read_count::take_steps`](crate::read_count::take_steps)): what a read costs its index, whichever statements serve
/// it, as the connection itself reports them.
#[cfg(any(test, feature = "test-support"))]
pub(crate) fn counted<T>(c: &Connection, lineage: &[LineageLevel], read: impl FnOnce(&Connection) -> T) -> T {
    use std::sync::atomic::AtomicU64;
    use std::sync::atomic::Ordering::Relaxed;

    unsafe extern "C" fn step(steps: *mut std::ffi::c_void) -> std::ffi::c_int {
        // SAFETY: `steps` is the counter registered with this handler, which lives until the handler is removed.
        unsafe { &*steps.cast::<AtomicU64>() }.fetch_add(1, Relaxed);
        0
    }
    struct Removed<'a>(&'a Connection);
    impl Drop for Removed<'_> {
        fn drop(&mut self) {
            // SAFETY: the handle is this open connection's; a progress handler may be removed at any time.
            unsafe { rusqlite::ffi::sqlite3_progress_handler(self.0.handle(), 0, None, std::ptr::null_mut()) };
        }
    }
    let steps = AtomicU64::new(0);
    // SAFETY: the handle is this open connection's, used on this thread alone; SQLite calls `step` with the pointer given
    // here, once per step of a statement's program, only inside the statements `read` runs, and `removed` takes the
    // handler off before `steps` goes, on a panic too. No other progress handler is installed on a reader's connection.
    unsafe { rusqlite::ffi::sqlite3_progress_handler(c.handle(), 1, Some(step), std::ptr::from_ref(&steps).cast_mut().cast()) };
    let removed = Removed(c);
    let out = read(c);
    drop(removed);
    crate::read_count::add_steps(&lineage[0].session, steps.load(Relaxed));
    out
}

#[cfg(not(any(test, feature = "test-support")))]
pub(crate) fn counted<T>(c: &Connection, _lineage: &[LineageLevel], read: impl FnOnce(&Connection) -> T) -> T {
    read(c)
}

pub(super) type Page = (Vec<HistoryRow>, Option<PageCursor>);

/// The rows of `lineage[level]` a reader sees below `before`: the exclusive ordinal bound (a child sees a base row unless a
/// rewind before the fork point superseded it) and the fork point its liveness is judged at.
pub(super) fn level_bounds(lineage: &[LineageLevel], cut: Option<u64>, level: usize, before: u64) -> (u64, i64) {
    let fork_end = lineage[level].end;
    let mut before = fork_end.map_or(before, |e| before.min(e));
    if level > 0
        && let Some(cut) = cut
    {
        before = before.min(cut);
    }
    (before, fork_end.map_or(i64::MAX, |e| e as i64))
}

/// The exclusive version bound of a level's amends: the fork point or cut a model context reads the level at ([`crate::context`]), none for the live level.
pub(super) fn amend_bound(lineage: &[LineageLevel], cut: Option<u64>, level: usize) -> i64 {
    clamp_i64(level_bounds(lineage, cut, level, u64::MAX).0)
}

/// Where the rows older than a row that a client's id names start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HistoryAnchor {
    /// A page from here starts with the oldest row named by `ids` or `alias`, then runs older.
    pub cursor: PageCursor,
    /// How many visible rows `ids` or `alias` name. With several, the one a client's id means depends on how each shows it
    /// (a row's submission id takes the id before another row's item id does), which only the rows themselves tell.
    pub named: u64,
}

/// Static single-id fast path for [`anchor_on`]: cached across calls without dynamic `IN (...)` formatting.
pub(crate) const ANCHOR_BY_IID_ONE_SQL: &str = "SELECT min(h.ordinal), count(*) FROM history h INDEXED BY history_iid
     WHERE h.session = ?1 AND h.iid = ?4 AND h.ordinal < ?2 AND h.visible = 1
     AND (h.superseded_rev IS NULL OR h.superseded_rev >= ?3)";

/// The oldest visible row of the lineage whose `iid` is one of `ids` or that `alias` names, found by the indexes of `iid` and
/// of aliases, not by a walk of the history; `None` when no row is.
pub(crate) fn anchor_on(c: &Connection, lineage: &[LineageLevel], cut: Option<u64>, ids: &[String], alias: &str) -> Result<Option<HistoryAnchor>, DbError> {
    if ids.is_empty() {
        return Ok(None);
    }
    let rev: i64 = c.prepare_cached("SELECT history_rev FROM sessions WHERE id = ?1")?.query_row([&lineage[0].session], |r| r.get(0)).optional()?.unwrap_or(0);
    // Both by the id: the index of `iid` is named and the alias table leads its join. Left to itself the planner walks
    // the level's primary key below `?2`, every row of the level, for each of the two.
    let by_alias = "SELECT min(h.ordinal), count(*) FROM history_alias a CROSS JOIN history h ON h.session = a.session AND h.ordinal = a.ordinal
         WHERE a.session = ?1 AND a.alias = ?4 AND h.ordinal < ?2 AND h.visible = 1
         AND (h.superseded_rev IS NULL OR h.superseded_rev >= ?3)";
    let mut multi_stmt = if ids.len() > 1 {
        let marks = (0..ids.len()).map(|i| format!("?{}", i + 4)).collect::<Vec<_>>().join(",");
        let by_iid = format!(
            "SELECT min(h.ordinal), count(*) FROM history h INDEXED BY history_iid
             WHERE h.session = ?1 AND h.iid IN ({marks}) AND h.ordinal < ?2 AND h.visible = 1
             AND (h.superseded_rev IS NULL OR h.superseded_rev >= ?3)"
        );
        Some(c.prepare(&by_iid)?)
    } else {
        None
    };
    let (mut found, mut named) = (None, 0u64);
    // The deepest level is the oldest: its first hit is the oldest row of all.
    for level in (0..lineage.len()).rev() {
        let (before, floor) = level_bounds(lineage, cut, level, u64::MAX);
        let before = before.min(i64::MAX as u64) as i64;
        let session = &lineage[level].session;
        let by_name =
            c.prepare_cached(by_alias)?.query_row(params![session, before, floor, alias], |r| Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, i64>(1)?)))?;
        let by_id = match multi_stmt.as_mut() {
            None => c
                .prepare_cached(ANCHOR_BY_IID_ONE_SQL)?
                .query_row(params![session, before, floor, &ids[0]], |r| Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, i64>(1)?)))?,
            Some(stmt) => {
                let mut args: Vec<&dyn rusqlite::ToSql> = vec![session, &before, &floor];
                args.extend(ids.iter().map(|id| id as &dyn rusqlite::ToSql));
                stmt.query_row(args.as_slice(), |r| Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, i64>(1)?)))?
            }
        };
        named += (by_name.1 + by_id.1) as u64;
        if found.is_none() {
            found = by_name.0.into_iter().chain(by_id.0).min().map(|ordinal| (level, ordinal as u64));
        }
    }
    Ok(found.map(|(level, ordinal)| HistoryAnchor { cursor: PageCursor { history_rev: rev as u64, level, before: ordinal + 1 }, named }))
}

/// [`anchor_on`] over the occurrences of a unit page: the row `ids` or `alias` name, as there; else, with `boundary`,
/// the boundary of the compaction with that `cid` (the newest the reader sees). A page from the cursor starts with the
/// occurrence named, then runs older.
pub(super) fn unit_anchor_on(
    c: &Connection,
    lineage: &[LineageLevel],
    cut: Option<u64>,
    ids: &[String],
    alias: &str,
    boundary: Option<&str>,
) -> Result<Option<HistoryAnchor>, DbError> {
    if let Some(row) = anchor_on(c, lineage, cut, ids, alias)? {
        return Ok(Some(row));
    }
    let Some(cid) = boundary else { return Ok(None) };
    let rev = history_rev_on(c, lineage)?;
    for level in 0..lineage.len() {
        let (before, floor) = level_bounds(lineage, cut, level, u64::MAX);
        let found: Option<i64> =
            c.prepare_cached(BOUNDARY_NAMED_SQL)?.query_row(params![lineage[level].session, cid, clamp_i64(before), floor], |r| r.get(0)).optional()?;
        if let Some(ordinal) = found {
            return Ok(Some(HistoryAnchor { cursor: PageCursor { history_rev: rev, level, before: ordinal as u64 + 1 }, named: 1 }));
        }
    }
    Ok(None)
}

pub(super) fn kept_copies(c: &Connection, session: &str, iid: &str, ordinal: u64, floor: i64) -> Result<Vec<KeptCopy>, DbError> {
    let mut copies = c.prepare_cached(KEPT_SQL)?;
    let found = copies.query_map(params![session, iid, ordinal as i64, floor], |k| {
        Ok(KeptCopy {
            compaction: FramePos { ordinal: k.get::<_, i64>(0)? as u64, file_no: k.get(1)?, offset: k.get::<_, i64>(2)? as u64 },
            frame_len: k.get::<_, i64>(3)? as u64,
            idx: k.get(4)?,
        })
    })?;
    let found = found.collect::<Result<_, _>>()?;
    Ok(found)
}

/// The model-switch boundaries anchored on the row: its own log's and each later level's up to its fork point, oldest level first.
pub(super) fn row_switches(c: &Connection, lineage: &[LineageLevel], level: usize, ordinal: u64, iid: &str) -> Result<Vec<ModelSwitchEntry>, DbError> {
    let mut model_switches = Vec::new();
    for holder in lineage[..=level].iter().rev() {
        let end = holder.end.map_or(i64::MAX, |e| e as i64);
        let mut stmt = c.prepare_cached(MODEL_SWITCHES_SQL)?;
        let found = stmt.query_map(params![holder.session, ordinal as i64, iid, end], |s| {
            Ok(ModelSwitchEntry { provider: s.get(0)?, model_id: s.get(1)?, at: s.get(2)? })
        })?;
        for entry in found {
            model_switches.push(entry?);
        }
    }
    Ok(model_switches)
}

/// Every live amend of row `?2` of session `?1` for a reader at the version bound `?3` (the bound the page's amend join
/// takes), oldest first.
pub(crate) const ROW_AMENDS_SQL: &str = "SELECT ordinal, file_no, frame_offset, frame_len FROM amends INDEXED BY amends_target
     WHERE session = ?1 AND target_ordinal = ?2 AND ordinal < ?3 AND (superseded_rev IS NULL OR superseded_rev >= ?3)
     ORDER BY ordinal ASC";

/// Batched form of [`ROW_AMENDS_SQL`] across multiple amended rows on one page.
/// Drives from `json_each` via `CROSS JOIN` so SQLite seeks `amends_target(session, target_ordinal, ordinal)`
/// per amended row instead of scanning all amends of the session.
pub(crate) const ROW_AMENDS_BATCH_SQL: &str = "SELECT a.target_ordinal, a.ordinal, a.file_no, a.frame_offset, a.frame_len
     FROM json_each(?2) j
     CROSS JOIN amends a INDEXED BY amends_target
       ON a.session = ?1 AND a.target_ordinal = j.value AND a.ordinal < ?3
     WHERE (a.superseded_rev IS NULL OR a.superseded_rev >= ?3)";

/// Whether `session` has any live compaction in `(min_ordinal, floor)` that could hold kept copies.
pub(crate) const HAS_COMPACTION_AFTER_SQL: &str = "SELECT EXISTS (
     SELECT 1 FROM compactions
     WHERE session = ?1 AND ordinal > ?2 AND ordinal < ?3
       AND (superseded_rev IS NULL OR superseded_rev >= ?3))";

/// Batched form of [`KEPT_SQL`] across all distinct model-message `iid`s on one page.
/// Drives from `json_each` via `CROSS JOIN` so SQLite seeks `message_rows_iid(session, iid, ordinal)`
/// per page `iid` without a temp B-tree; callers sort each iid's copies by compaction ordinal in Rust.
pub(crate) const KEPT_BATCH_SQL: &str = "SELECT m.iid, c.ordinal, c.file_no, c.frame_offset, c.frame_len, m.idx
     FROM json_each(?2) j
     CROSS JOIN message_rows m INDEXED BY message_rows_iid
       ON m.session = ?1 AND m.iid = j.value AND m.ordinal > ?3 AND m.ordinal < ?4
     JOIN compactions c ON c.session = m.session AND c.ordinal = m.ordinal
     WHERE m.ver = m.ordinal
       AND (m.superseded_rev IS NULL OR m.superseded_rev >= ?4)
       AND (c.superseded_rev IS NULL OR c.superseded_rev >= ?4)";

/// Range form of [`MODEL_SWITCHES_SQL`] across all anchors in `[min_ordinal, max_ordinal]` of one page.
pub(crate) const MODEL_SWITCHES_RANGE_SQL: &str = "SELECT anchor_ordinal, anchor_iid, provider, model_id, at
     FROM model_switches INDEXED BY model_switches_anchor
     WHERE session = ?1 AND anchor_ordinal >= ?2 AND anchor_ordinal <= ?3 AND ordinal < ?4
     ORDER BY anchor_ordinal, ordinal";

struct RawPageRow {
    ordinal: u64,
    iid: String,
    turn: Option<String>,
    form: Form,
    model: bool,
    pos: FramePos,
    frame_len: u64,
    amend: Option<(FramePos, u64)>,
    facets: Option<crate::message_facets::Facets>,
    end: Option<TurnEndForm>,
}

enum PendingUnit {
    Boundary(Divider),
    Item(usize),
}

fn raw_page_row(r: &rusqlite::Row<'_>, frame: RowFrame) -> rusqlite::Result<RawPageRow> {
    let (frame_len, amend) = frame;
    let ordinal = r.get::<_, i64>(0)? as u64;
    let form = if r.get::<_, i64>(3)? == 1 { Form::Display } else { Form::Message };
    let model: bool = r.get(4)?;
    let facets = if model && form == Form::Message {
        r.get::<_, Option<String>>(12)?.and_then(|f| serde_json::from_str::<crate::message_facets::Facets>(&f).ok())
    } else {
        None
    };
    Ok(RawPageRow {
        ordinal,
        iid: r.get(1)?,
        turn: r.get(2)?,
        form,
        model,
        pos: FramePos { ordinal, file_no: r.get(5)?, offset: r.get::<_, i64>(6)? as u64 },
        frame_len,
        amend,
        facets,
        end: (r.get::<_, i64>(13)? == 1).then_some(TurnEndForm::Display),
    })
}

fn kept_copies_batch(c: &Connection, session: &str, rows: &[RawPageRow], floor: i64) -> Result<HashMap<String, Vec<KeptCopy>>, DbError> {
    let mut seen = HashSet::new();
    let mut iids = Vec::new();
    let mut min_model_ordinal = u64::MAX;
    for row in rows {
        if row.model && row.form == Form::Message {
            min_model_ordinal = min_model_ordinal.min(row.ordinal);
            if seen.insert(row.iid.as_str()) {
                iids.push(row.iid.as_str());
            }
        }
    }
    if iids.is_empty() {
        return Ok(HashMap::new());
    }
    let has_compaction: bool = c.prepare_cached(HAS_COMPACTION_AFTER_SQL)?.query_row(params![session, clamp_i64(min_model_ordinal), floor], |r| r.get(0))?;
    if !has_compaction {
        return Ok(HashMap::new());
    }
    let iid_json = serde_json::to_string(&iids).expect("strings serialize");
    let mut stmt = c.prepare_cached(KEPT_BATCH_SQL)?;
    let mut by_iid: HashMap<String, Vec<KeptCopy>> = HashMap::new();
    let mut found = stmt.query(params![session, iid_json, clamp_i64(min_model_ordinal), floor])?;
    while let Some(k) = found.next()? {
        let iid: String = k.get(0)?;
        by_iid.entry(iid).or_default().push(KeptCopy {
            compaction: FramePos { ordinal: k.get::<_, i64>(1)? as u64, file_no: k.get(2)?, offset: k.get::<_, i64>(3)? as u64 },
            frame_len: k.get::<_, i64>(4)? as u64,
            idx: k.get(5)?,
        });
    }
    for copies in by_iid.values_mut() {
        copies.sort_by_key(|copy| copy.compaction.ordinal);
    }
    Ok(by_iid)
}

fn row_switches_batch(
    c: &Connection,
    lineage: &[LineageLevel],
    level: usize,
    min_ordinal: u64,
    max_ordinal: u64,
) -> Result<HashMap<(u64, String), Vec<ModelSwitchEntry>>, DbError> {
    let mut by_anchor: HashMap<(u64, String), Vec<ModelSwitchEntry>> = HashMap::new();
    for holder in lineage[..=level].iter().rev() {
        let end = holder.end.map_or(i64::MAX, clamp_i64);
        let mut stmt = c.prepare_cached(MODEL_SWITCHES_RANGE_SQL)?;
        let mut found = stmt.query(params![holder.session, clamp_i64(min_ordinal), clamp_i64(max_ordinal), end])?;
        while let Some(s) = found.next()? {
            let anchor_ordinal = s.get::<_, i64>(0)? as u64;
            let anchor_iid: String = s.get(1)?;
            by_anchor.entry((anchor_ordinal, anchor_iid)).or_default().push(ModelSwitchEntry { provider: s.get(2)?, model_id: s.get(3)?, at: s.get(4)? });
        }
    }
    Ok(by_anchor)
}

fn row_amends_batch(c: &Connection, session: &str, rows: &[RawPageRow], bound: i64) -> Result<HashMap<u64, Vec<(FramePos, u64)>>, DbError> {
    let amended: Vec<i64> = rows.iter().filter(|r| r.amend.is_some()).map(|r| clamp_i64(r.ordinal)).collect();
    if amended.is_empty() {
        return Ok(HashMap::new());
    }
    let mut by_target: HashMap<u64, Vec<(FramePos, u64)>> = HashMap::new();
    if amended.len() == 1 {
        let target = amended[0];
        let mut stmt = c.prepare_cached(ROW_AMENDS_SQL)?;
        let mut found = stmt.query(params![session, target, bound])?;
        let mut list = Vec::new();
        while let Some(a) = found.next()? {
            list.push((FramePos { ordinal: a.get::<_, i64>(0)? as u64, file_no: a.get(1)?, offset: a.get::<_, i64>(2)? as u64 }, a.get::<_, i64>(3)? as u64));
        }
        by_target.insert(target as u64, list);
        return Ok(by_target);
    }
    let target_json = serde_json::to_string(&amended).expect("ints serialize");
    let mut stmt = c.prepare_cached(ROW_AMENDS_BATCH_SQL)?;
    let mut found = stmt.query(params![session, target_json, bound])?;
    while let Some(a) = found.next()? {
        let target = a.get::<_, i64>(0)? as u64;
        by_target
            .entry(target)
            .or_default()
            .push((FramePos { ordinal: a.get::<_, i64>(1)? as u64, file_no: a.get(2)?, offset: a.get::<_, i64>(3)? as u64 }, a.get::<_, i64>(4)? as u64));
    }
    for list in by_target.values_mut() {
        list.sort_by_key(|(pos, _)| pos.ordinal);
    }
    Ok(by_target)
}

/// Enriches all page rows from one lineage level with batched compaction verdicts, kept copies,
/// model switches, and amend chains.
fn enrich_level_rows(
    c: &Connection,
    scope: HistoryRowScope<'_>,
    compactions: &mut crate::archive_index::Compactions<'_>,
    raw_rows: Vec<RawPageRow>,
) -> Result<Vec<HistoryRow>, DbError> {
    if raw_rows.is_empty() {
        return Ok(Vec::new());
    }
    let HistoryRowScope { lineage, level, floor, bound } = scope;
    let session = &lineage[level].session;
    let (min_ordinal, max_ordinal) = raw_rows.iter().fold((u64::MAX, 0u64), |(lo, hi), r| (lo.min(r.ordinal), hi.max(r.ordinal)));

    let verdict_inputs: Vec<(usize, (u64, &str, &crate::message_facets::Facets))> =
        raw_rows.iter().enumerate().filter_map(|(idx, r)| r.facets.as_ref().map(|f| (idx, (r.ordinal, r.iid.as_str(), f)))).collect();
    let mut verdicts: Vec<Option<crate::archive_index::Verdict>> = vec![None; raw_rows.len()];
    if !verdict_inputs.is_empty() {
        let items: Vec<(u64, &str, &crate::message_facets::Facets)> = verdict_inputs.iter().map(|(_, item)| *item).collect();
        let computed = compactions.verdicts_for_level(level, &items)?;
        for ((idx, _), verdict) in verdict_inputs.into_iter().zip(computed) {
            verdicts[idx] = Some(verdict);
        }
    }

    let kept_map = kept_copies_batch(c, session, &raw_rows, floor)?;
    let mut switches_map = row_switches_batch(c, lineage, level, min_ordinal, max_ordinal)?;
    let mut amends_map = row_amends_batch(c, session, &raw_rows, bound)?;

    let mut out = Vec::with_capacity(raw_rows.len());
    for (idx, raw) in raw_rows.into_iter().enumerate() {
        let verdict = verdicts[idx].take().unwrap_or_default();
        let kept = if raw.model && raw.form == Form::Message {
            kept_map.get(&raw.iid).map(|copies| copies.iter().filter(|copy| copy.compaction.ordinal > raw.ordinal).cloned().collect()).unwrap_or_default()
        } else {
            Vec::new()
        };
        let model_switches = switches_map.remove(&(raw.ordinal, raw.iid.clone())).unwrap_or_default();
        let amends = if raw.amend.is_some() { amends_map.remove(&raw.ordinal).unwrap_or_default() } else { Vec::new() };
        out.push(HistoryRow {
            session: session.clone(),
            ordinal: raw.ordinal,
            iid: raw.iid,
            turn: raw.turn,
            form: raw.form,
            model: raw.model,
            pos: raw.pos,
            frame_len: raw.frame_len,
            amend: raw.amend,
            amends,
            archived: verdict.archived,
            dropped_text: verdict.text,
            dropped_calls: verdict.calls,
            kept,
            model_switches,
            end: raw.end,
        });
    }
    Ok(out)
}

pub(super) struct HistoryRowScope<'a> {
    pub(super) lineage: &'a [LineageLevel],
    pub(super) level: usize,
    pub(super) floor: i64,
    pub(super) bound: i64,
}

/// The history row of a `PAGE_SQL` row of `lineage[level]`; `frame` is its frame's length and live amend as read, at the
/// amend version bound `bound`.
pub(super) fn history_row(
    c: &Connection,
    scope: HistoryRowScope<'_>,
    compactions: &mut crate::archive_index::Compactions<'_>,
    r: &rusqlite::Row<'_>,
    frame: (u64, Option<(FramePos, u64)>),
) -> Result<HistoryRow, DbError> {
    let HistoryRowScope { lineage, level, floor, bound } = scope;
    let (frame_len, amend) = frame;
    let ordinal = r.get::<_, i64>(0)? as u64;
    let iid: String = r.get(1)?;
    let form = if r.get::<_, i64>(3)? == 1 { Form::Display } else { Form::Message };
    let model: bool = r.get(4)?;
    let facets: Option<String> = r.get(12)?;
    let mut verdict = crate::archive_index::Verdict::default();
    if model
        && form == Form::Message
        && let Some(facets) = facets.and_then(|f| serde_json::from_str::<crate::message_facets::Facets>(&f).ok())
    {
        verdict = compactions.verdict(level, ordinal, &iid, &facets)?;
    }
    let session = &lineage[level].session;
    let kept = if model && form == Form::Message { kept_copies(c, session, &iid, ordinal, floor)? } else { Vec::new() };
    let model_switches = row_switches(c, lineage, level, ordinal, &iid)?;
    let mut amends = Vec::new();
    if amend.is_some() {
        let mut stmt = c.prepare_cached(ROW_AMENDS_SQL)?;
        let mut rows = stmt.query(params![session, clamp_i64(ordinal), bound])?;
        while let Some(a) = rows.next()? {
            amends.push((FramePos { ordinal: a.get::<_, i64>(0)? as u64, file_no: a.get(1)?, offset: a.get::<_, i64>(2)? as u64 }, a.get::<_, i64>(3)? as u64));
        }
    }
    Ok(HistoryRow {
        session: session.clone(),
        ordinal,
        iid,
        turn: r.get(2)?,
        form,
        model,
        pos: FramePos { ordinal, file_no: r.get(5)?, offset: r.get::<_, i64>(6)? as u64 },
        frame_len,
        amend,
        amends,
        archived: verdict.archived,
        dropped_text: verdict.text,
        dropped_calls: verdict.calls,
        kept,
        model_switches,
        end: (r.get::<_, i64>(13)? == 1).then_some(TurnEndForm::Display),
    })
}

/// The history rows of a page read without boundaries.
pub(super) fn items_of(units: Vec<UnitRow>) -> Vec<HistoryRow> {
    units
        .into_iter()
        .filter_map(|unit| match unit {
            UnitRow::Item(row) => Some(row),
            UnitRow::Boundary(_) => None,
        })
        .collect()
}

pub(crate) fn page_on(c: &Connection, lineage: &[LineageLevel], cut: Option<u64>, cursor: Option<PageCursor>, limit: usize) -> Result<Page, DbError> {
    let (units, next) = unit_page_on(c, lineage, cut, cursor, limit, false)?;
    Ok((items_of(units), next))
}

/// A row's frame length and live amend.
pub(super) type RowFrame = (u64, Option<(FramePos, u64)>);

/// The frame length and live amend of a `PAGE_SQL` row, and what the two cost a page's byte budget.
pub(super) fn row_frame(r: &rusqlite::Row<'_>) -> rusqlite::Result<(RowFrame, u64)> {
    let frame_len = r.get::<_, i64>(7)? as u64;
    let amend = match r.get::<_, Option<i64>>(8)? {
        Some(o) => Some((FramePos { ordinal: o as u64, file_no: r.get(9)?, offset: r.get::<_, i64>(10)? as u64 }, r.get::<_, i64>(11)? as u64)),
        None => None,
    };
    Ok(((frame_len, amend), frame_len + amend.map_or(0, |(_, l)| l)))
}

/// One page of occurrences, newest first: the history rows of [`history_page`](SqliteStore::history_page) and, with
/// `boundaries`, the boundary of each compaction that lists a divider, each at its own ordinal among them. A boundary
/// counts for `limit` as a row does and costs the byte budget nothing (its frame is not read). The cursor is the
/// ordinal the next older occurrence lies below, a row's or a boundary's alike.
pub(super) fn unit_page_on(
    c: &Connection,
    lineage: &[LineageLevel],
    cut: Option<u64>,
    cursor: Option<PageCursor>,
    limit: usize,
    boundaries: bool,
) -> Result<(Vec<UnitRow>, Option<PageCursor>), DbError> {
    let rev = history_rev_on(c, lineage)?;
    let mut cur = match cursor {
        Some(c) if c.history_rev != rev => return Err(DbError::CursorStale),
        Some(c) => c,
        None => PageCursor { history_rev: rev, level: 0, before: u64::MAX },
    };
    let mut out = Vec::new();
    let mut bytes = 0u64;
    let mut compactions = crate::archive_index::Compactions::new(c, lineage, cut);
    while cur.level < lineage.len() && out.len() < limit {
        let level = &lineage[cur.level];
        let (before, floor) = level_bounds(lineage, cut, cur.level, cur.before);
        let bound = amend_bound(lineage, cut, cur.level);
        let want = (limit - out.len()) as i64;
        let marks = if boundaries { boundaries_on(c, lineage, cur.level, (0, clamp_i64(before)), floor, want, true)? } else { Vec::new() };
        let marks_full = marks.len() as i64 == want;
        let mut marks = marks.into_iter().peekable();
        let live = floor == i64::MAX && bound == i64::MAX;
        let mut stmt = c.prepare_cached(if live { PAGE_LIVE_SQL } else { PAGE_SQL })?;
        let mut rows = if live {
            stmt.query(params![level.session, clamp_i64(before), want])?
        } else {
            stmt.query(params![level.session, clamp_i64(before), floor, want, bound])?
        };
        let mut got = 0;
        let mut stopped = false;
        let mut pending = Vec::new();
        let mut raw_rows = Vec::new();
        while let Some(r) = rows.next()? {
            got += 1;
            #[cfg(any(test, feature = "test-support"))]
            crate::read_count::add(&lineage[0].session, 1);
            let ordinal = r.get::<_, i64>(0)? as u64;
            // The boundaries newer than the row come before it.
            while out.len() + pending.len() < limit
                && let Some(mark) = marks.next_if(|mark| mark.pos.ordinal > ordinal)
            {
                cur.before = mark.pos.ordinal;
                pending.push(PendingUnit::Boundary(mark));
            }
            let (frame, cost) = row_frame(r)?;
            if out.len() + pending.len() >= limit || (!(out.is_empty() && pending.is_empty()) && bytes + cost > PAGE_MAX_BYTES) {
                stopped = true;
                break;
            }
            bytes += cost;
            let raw = raw_page_row(r, frame)?;
            cur.before = raw.ordinal;
            let idx = raw_rows.len();
            raw_rows.push(raw);
            pending.push(PendingUnit::Item(idx));
        }
        drop(rows);
        let mut enriched: Vec<Option<HistoryRow>> =
            enrich_level_rows(c, HistoryRowScope { lineage, level: cur.level, floor, bound }, &mut compactions, raw_rows)?.into_iter().map(Some).collect();
        for unit in pending {
            match unit {
                PendingUnit::Boundary(mark) => out.push(UnitRow::Boundary(mark)),
                PendingUnit::Item(idx) => out.push(UnitRow::Item(enriched[idx].take().expect("one item per slot"))),
            }
        }
        if stopped {
            break;
        }
        if (got as i64) < want {
            // No row of the level is left: the boundaries left are older than every row of it.
            while out.len() < limit
                && let Some(mark) = marks.next()
            {
                cur.before = mark.pos.ordinal;
                out.push(UnitRow::Boundary(mark));
            }
            if marks.peek().is_none() && !marks_full {
                cur.level += 1;
                cur.before = u64::MAX;
            }
        }
    }
    let next = (cur.level < lineage.len()).then_some(cur);
    Ok((out, next))
}

pub(super) fn history_rev_on(c: &Connection, lineage: &[LineageLevel]) -> rusqlite::Result<u64> {
    let rev: i64 = c.prepare_cached("SELECT history_rev FROM sessions WHERE id = ?1")?.query_row([&lineage[0].session], |r| r.get(0)).optional()?.unwrap_or(0);
    Ok(rev as u64)
}

/// [`page_on`] from the other end: the rows from `cursor` on, oldest first (the deepest level is the oldest), under the
/// same row and byte limits.
pub(crate) fn page_after_on(
    c: &Connection,
    lineage: &[LineageLevel],
    cut: Option<u64>,
    cursor: Option<AfterCursor>,
    limit: usize,
) -> Result<(Vec<HistoryRow>, Option<AfterCursor>), DbError> {
    let (units, next) = unit_page_after_on(c, lineage, cut, cursor, limit, false)?;
    Ok((items_of(units), next))
}

/// [`unit_page_on`] from the other end: the occurrences from `cursor` on, oldest first, under the same limits.
pub(super) fn unit_page_after_on(
    c: &Connection,
    lineage: &[LineageLevel],
    cut: Option<u64>,
    cursor: Option<AfterCursor>,
    limit: usize,
    boundaries: bool,
) -> Result<(Vec<UnitRow>, Option<AfterCursor>), DbError> {
    let rev = history_rev_on(c, lineage)?;
    let mut cur = match cursor {
        Some(c) if c.history_rev != rev => return Err(DbError::CursorStale),
        Some(c) => c,
        None => AfterCursor { history_rev: rev, level: lineage.len() - 1, from: 0 },
    };
    let mut out = Vec::new();
    let mut bytes = 0u64;
    let mut compactions = crate::archive_index::Compactions::new(c, lineage, cut);
    let mut left = true;
    while left && out.len() < limit {
        let level = &lineage[cur.level];
        let (before, floor) = level_bounds(lineage, cut, cur.level, u64::MAX);
        let bound = amend_bound(lineage, cut, cur.level);
        let want = (limit - out.len()) as i64;
        let marks = if boundaries { boundaries_on(c, lineage, cur.level, (clamp_i64(cur.from), clamp_i64(before)), floor, want, false)? } else { Vec::new() };
        let marks_full = marks.len() as i64 == want;
        let mut marks = marks.into_iter().peekable();
        let live = floor == i64::MAX && bound == i64::MAX;
        let mut stmt = c.prepare_cached(if live { PAGE_AFTER_LIVE_SQL } else { PAGE_AFTER_SQL })?;
        let mut rows = if live {
            stmt.query(params![level.session, clamp_i64(before), want, clamp_i64(cur.from)])?
        } else {
            stmt.query(params![level.session, clamp_i64(before), floor, want, clamp_i64(cur.from), bound])?
        };
        let mut got = 0;
        let mut stopped = false;
        let mut pending = Vec::new();
        let mut raw_rows = Vec::new();
        while let Some(r) = rows.next()? {
            got += 1;
            #[cfg(any(test, feature = "test-support"))]
            crate::read_count::add(&lineage[0].session, 1);
            let ordinal = r.get::<_, i64>(0)? as u64;
            // The boundaries older than the row come before it.
            while out.len() + pending.len() < limit
                && let Some(mark) = marks.next_if(|mark| mark.pos.ordinal < ordinal)
            {
                cur.from = mark.pos.ordinal + 1;
                pending.push(PendingUnit::Boundary(mark));
            }
            let (frame, cost) = row_frame(r)?;
            if out.len() + pending.len() >= limit || (!(out.is_empty() && pending.is_empty()) && bytes + cost > PAGE_MAX_BYTES) {
                stopped = true;
                break;
            }
            bytes += cost;
            let raw = raw_page_row(r, frame)?;
            cur.from = raw.ordinal + 1;
            let idx = raw_rows.len();
            raw_rows.push(raw);
            pending.push(PendingUnit::Item(idx));
        }
        drop(rows);
        let mut enriched: Vec<Option<HistoryRow>> =
            enrich_level_rows(c, HistoryRowScope { lineage, level: cur.level, floor, bound }, &mut compactions, raw_rows)?.into_iter().map(Some).collect();
        for unit in pending {
            match unit {
                PendingUnit::Boundary(mark) => out.push(UnitRow::Boundary(mark)),
                PendingUnit::Item(idx) => out.push(UnitRow::Item(enriched[idx].take().expect("one item per slot"))),
            }
        }
        if stopped {
            break;
        }
        if (got as i64) < want {
            // No row of the level is left: the boundaries left are newer than every row of it.
            while out.len() < limit
                && let Some(mark) = marks.next()
            {
                cur.from = mark.pos.ordinal + 1;
                out.push(UnitRow::Boundary(mark));
            }
            if marks.peek().is_none() && !marks_full {
                match cur.level.checked_sub(1) {
                    Some(newer) => (cur.level, cur.from) = (newer, 0),
                    None => left = false,
                }
            }
        }
    }
    Ok((out, left.then_some(cur)))
}

/// The live replacement copies (oldest compaction first) of message `?2` written after its
/// row at `?3`, as of `?4` (the fork point, else `i64::MAX`). The index is named: left to itself the planner walks the
/// primary key from `?3` to the session's end, every message row every later compaction kept, for each history row.
pub(crate) const KEPT_SQL: &str = "SELECT c.ordinal, c.file_no, c.frame_offset, c.frame_len, m.idx
     FROM message_rows m INDEXED BY message_rows_iid
     JOIN compactions c ON c.session = m.session AND c.ordinal = m.ordinal
     WHERE m.session = ?1 AND m.iid = ?2 AND m.ordinal > ?3 AND m.ordinal < ?4 AND m.ver = m.ordinal
       AND (m.superseded_rev IS NULL OR m.superseded_rev >= ?4)
       AND (c.superseded_rev IS NULL OR c.superseded_rev >= ?4) ORDER BY m.ordinal";

/// The model-switch boundaries in session `?1`'s log below `?4` anchored on row `?2` with
/// iid `?3`, in record order. The anchor's index is named, here and below: the planner otherwise walks every switch of
/// the session below `?4`, for each row asked about.
pub(crate) const MODEL_SWITCHES_SQL: &str = "SELECT provider, model_id, at FROM model_switches INDEXED BY model_switches_anchor
     WHERE session = ?1 AND anchor_ordinal = ?2 AND anchor_iid = ?3 AND ordinal < ?4 ORDER BY ordinal";

/// The model-switch boundaries in session `?1`'s log below `?4` anchored on a replacement
/// entry of session `?3`'s `compacted` frame at `?2`, with the entry's position.
pub(crate) const ENTRY_SWITCHES_SQL: &str = "SELECT min(m.idx), s.ordinal, s.provider, s.model_id, s.at
     FROM model_switches s INDEXED BY model_switches_anchor JOIN message_rows m ON m.session = ?3 AND m.ordinal = s.anchor_ordinal
       AND m.iid = s.anchor_iid
     WHERE s.session = ?1 AND s.anchor_ordinal = ?2 AND s.ordinal < ?4 GROUP BY s.ordinal";

/// Live non-fork form of [`PAGE_SQL`]: reads `h.amend_ordinal` directly instead of running a
/// correlated `max(x.ordinal)` subquery per row.
pub(crate) const PAGE_LIVE_SQL: &str = "SELECT h.ordinal, h.iid, h.turn, h.form, h.model, h.file_no, h.frame_offset, h.frame_len,
       a.ordinal, a.file_no, a.frame_offset, a.frame_len,
       h.facets, h.end_form
     FROM history h LEFT JOIN amends a ON a.session = h.session AND a.ordinal = h.amend_ordinal AND a.superseded_rev IS NULL
     WHERE h.session = ?1 AND h.ordinal < ?2 AND h.visible = 1 AND h.superseded_rev IS NULL
     ORDER BY h.ordinal DESC LIMIT ?3";

/// One history page level: visible rows below `?2`, live for the reader at `?3`.
/// The amend subquery names `amends_target`: left to itself SQLite's min/max rewrite picks the
/// primary key `(session, ordinal)` and scans every amend in the session for every row on the page.
pub(crate) const PAGE_SQL: &str = "SELECT h.ordinal, h.iid, h.turn, h.form, h.model, h.file_no, h.frame_offset, h.frame_len,
       a.ordinal, a.file_no, a.frame_offset, a.frame_len,
       h.facets, h.end_form
     FROM history h LEFT JOIN amends a ON a.session = h.session AND a.ordinal = (SELECT max(x.ordinal) FROM amends x INDEXED BY amends_target WHERE x.session = h.session
       AND x.target_ordinal = h.ordinal AND x.ordinal < ?5 AND (x.superseded_rev IS NULL OR x.superseded_rev >= ?5))
     WHERE h.session = ?1 AND h.ordinal < ?2 AND h.visible = 1
       AND (h.superseded_rev IS NULL OR h.superseded_rev >= ?3)
     ORDER BY h.ordinal DESC LIMIT ?4";

/// The visible model rows of turn `?4` below `?2` of a level, live for the reader at `?3`. The index is named: it is the
/// one whose cost is the turn's rows, and a plan over the level's rows is the cost this statement must never have.
pub(crate) const TURN_MESSAGES_SQL: &str = "SELECT h.ordinal, h.iid, h.form, h.facets FROM history h INDEXED BY history_turn
     WHERE h.session = ?1 AND h.turn = ?4 AND h.ordinal < ?2 AND h.model = 1 AND h.visible = 1
       AND (h.superseded_rev IS NULL OR h.superseded_rev >= ?3)";

/// Live non-fork form of [`PAGE_AFTER_SQL`]: reads `h.amend_ordinal` directly.
pub(crate) const PAGE_AFTER_LIVE_SQL: &str = "SELECT h.ordinal, h.iid, h.turn, h.form, h.model, h.file_no, h.frame_offset, h.frame_len,
       a.ordinal, a.file_no, a.frame_offset, a.frame_len,
       h.facets, h.end_form
     FROM history h LEFT JOIN amends a ON a.session = h.session AND a.ordinal = h.amend_ordinal AND a.superseded_rev IS NULL
     WHERE h.session = ?1 AND h.ordinal < ?2 AND h.ordinal >= ?4 AND h.visible = 1 AND h.superseded_rev IS NULL
     ORDER BY h.ordinal ASC LIMIT ?3";

/// [`PAGE_SQL`] the other way: the level's visible rows from `?5` on, oldest first.
pub(crate) const PAGE_AFTER_SQL: &str = "SELECT h.ordinal, h.iid, h.turn, h.form, h.model, h.file_no, h.frame_offset, h.frame_len,
       a.ordinal, a.file_no, a.frame_offset, a.frame_len,
       h.facets, h.end_form
     FROM history h LEFT JOIN amends a ON a.session = h.session AND a.ordinal = (SELECT max(x.ordinal) FROM amends x INDEXED BY amends_target WHERE x.session = h.session
       AND x.target_ordinal = h.ordinal AND x.ordinal < ?6 AND (x.superseded_rev IS NULL OR x.superseded_rev >= ?6))
     WHERE h.session = ?1 AND h.ordinal < ?2 AND h.ordinal >= ?5 AND h.visible = 1
       AND (h.superseded_rev IS NULL OR h.superseded_rev >= ?3)
     ORDER BY h.ordinal ASC LIMIT ?4";

impl SqliteStore {
    /// One page of visible live history, newest first, across the fork lineage
    /// (`lineage[0]` is the session, then its bases). At most `limit` rows and
    /// `PAGE_MAX_BYTES` of frames (at least one row). `cut` is the session's
    /// `Fold::base_cut`: base rows at or above it are not part of its history.
    pub async fn history_page(
        &self,
        lineage: Vec<LineageLevel>,
        cut: Option<u64>,
        cursor: Option<PageCursor>,
        limit: usize,
    ) -> Result<(Vec<HistoryRow>, Option<PageCursor>), DbError> {
        self.read_lineage(lineage, move |c, lineage| page_on(c, lineage, cut, cursor, limit)).await
    }

    /// Step 1 of a model-context read (`crate::context`, FORMAT.md §6.4), inside a job on
    /// the read lane: the next page of the context of `lineage` (`lineage[0]` the thread,
    /// then its bases; `cut` its `Fold::base_cut`) from `cursor` (`None`: the start), at
    /// most `limit` rows and `PAGE_MAX_BYTES` of frames (at least one row), with its frames
    /// read from `sessions/<session>/` under `sessions`.
    pub fn context_page_on_lane(
        &self,
        lane: &InLane<InteractiveIo>,
        sessions: &Path,
        lineage: &[LineageLevel],
        cut: Option<u64>,
        cursor: Option<crate::context::ContextCursor>,
        limit: usize,
    ) -> Result<crate::context::ContextPage, crate::context::ContextError> {
        let (rows, next) = self.with_of(&levels(lineage), |c| crate::context::rows_on(c, lineage, cut, cursor, limit))?;
        crate::context::read_frames(lane, sessions, rows, next)
    }

    /// How many messages the model context of `lineage` holds: the rows of [`Self::context_page_on_lane`], counted
    /// from the index alone (no frame is read or parsed), so asking for the length of a context costs one index scan
    /// instead of the context's bytes. A history that changes under the scan starts it again.
    pub fn context_len_on_lane(
        &self,
        _lane: &InLane<InteractiveIo>,
        lineage: &[LineageLevel],
        cut: Option<u64>,
    ) -> Result<usize, crate::context::ContextError> {
        const PAGE_ROWS: usize = 4096;
        'restart: loop {
            let (mut cursor, mut len) = (None, 0);
            loop {
                match self.with_of(&levels(lineage), |c| crate::context::rows_on(c, lineage, cut, cursor, PAGE_ROWS)) {
                    Ok((rows, next)) => {
                        len += rows.len();
                        match next {
                            Some(next) => cursor = Some(next),
                            None => return Ok(len),
                        }
                    }
                    Err(DbError::CursorStale) => continue 'restart,
                    Err(e) => return Err(e.into()),
                }
            }
        }
    }

    /// The page [`Self::context_page_on_lane`] would return for the rows from the `skip`th on (`skip` counted as in
    /// [`Self::context_len_on_lane`]), as one page: the index is scanned for every row, but only those rows' frames are read.
    /// A history that changes under the scan starts it again.
    pub fn context_page_from_on_lane(
        &self,
        lane: &InLane<InteractiveIo>,
        sessions: &Path,
        lineage: &[LineageLevel],
        cut: Option<u64>,
        skip: usize,
    ) -> Result<crate::context::ContextPage, crate::context::ContextError> {
        const PAGE_ROWS: usize = 4096;
        let rows = 'restart: loop {
            let (mut cursor, mut seen, mut kept) = (None, 0usize, Vec::new());
            loop {
                match self.with_of(&levels(lineage), |c| crate::context::rows_on(c, lineage, cut, cursor, PAGE_ROWS)) {
                    Ok((rows, next)) => {
                        let before = seen;
                        seen += rows.len();
                        kept.extend(rows.into_iter().skip(skip.saturating_sub(before)));
                        match next {
                            Some(next) => cursor = Some(next),
                            None => break 'restart kept,
                        }
                    }
                    Err(DbError::CursorStale) => continue 'restart,
                    Err(e) => return Err(e.into()),
                }
            }
        };
        crate::context::read_frames(lane, sessions, rows, None)
    }

    /// `history_page` inside a job already on the read lane (the open's J2 window read).
    pub fn history_page_on_lane(
        &self,
        _lane: &InLane<InteractiveIo>,
        lineage: &[LineageLevel],
        cut: Option<u64>,
        cursor: Option<PageCursor>,
        limit: usize,
    ) -> Result<(Vec<HistoryRow>, Option<PageCursor>), DbError> {
        self.with_of(&levels(lineage), |c| counted(c, lineage, |c| page_on(c, lineage, cut, cursor, limit)))
    }

    /// [`Self::history_page_on_lane`] the other way: the rows from `cursor` on (the lineage's oldest row when none), oldest
    /// first, and where the next newer page starts (`None`: these reach the newest row).
    pub fn history_page_after_on_lane(
        &self,
        _lane: &InLane<InteractiveIo>,
        lineage: &[LineageLevel],
        cut: Option<u64>,
        cursor: Option<AfterCursor>,
        limit: usize,
    ) -> Result<(Vec<HistoryRow>, Option<AfterCursor>), DbError> {
        self.with_of(&levels(lineage), |c| counted(c, lineage, |c| page_after_on(c, lineage, cut, cursor, limit)))
    }

    /// One page of occurrences, newest first: the rows of [`Self::history_page_on_lane`] and, with `boundaries`, the
    /// boundary of each compaction that lists a divider, at the compaction's own ordinal among them (as first or last
    /// occurrence of the lineage, and one directly after another, alike). A boundary counts for `limit` as a row does.
    pub fn unit_page_on_lane(
        &self,
        _lane: &InLane<InteractiveIo>,
        lineage: &[LineageLevel],
        cut: Option<u64>,
        cursor: Option<PageCursor>,
        limit: usize,
        boundaries: bool,
    ) -> Result<(Vec<UnitRow>, Option<PageCursor>), DbError> {
        self.with_of(&levels(lineage), |c| counted(c, lineage, |c| unit_page_on(c, lineage, cut, cursor, limit, boundaries)))
    }

    /// [`Self::unit_page_on_lane`] the other way: the occurrences from `cursor` on (the lineage's oldest when none),
    /// oldest first, and where the next newer page starts (`None`: these reach the newest occurrence).
    pub fn unit_page_after_on_lane(
        &self,
        _lane: &InLane<InteractiveIo>,
        lineage: &[LineageLevel],
        cut: Option<u64>,
        cursor: Option<AfterCursor>,
        limit: usize,
        boundaries: bool,
    ) -> Result<(Vec<UnitRow>, Option<AfterCursor>), DbError> {
        self.with_of(&levels(lineage), |c| counted(c, lineage, |c| unit_page_after_on(c, lineage, cut, cursor, limit, boundaries)))
    }

    /// Where the occurrence a position names is: the row `ids` or `alias` name ([`Self::history_anchor_on_lane`]),
    /// else the boundary of the compaction `boundary` (its `cid`). The cursor reads back from the occurrence, itself
    /// first; one level and `before - 1` is where a read on from it starts.
    pub fn unit_anchor_on_lane(
        &self,
        _lane: &InLane<InteractiveIo>,
        lineage: &[LineageLevel],
        cut: Option<u64>,
        ids: &[String],
        alias: &str,
        boundary: Option<&str>,
    ) -> Result<Option<HistoryAnchor>, DbError> {
        self.with_of(&levels(lineage), |c| counted(c, lineage, |c| unit_anchor_on(c, lineage, cut, ids, alias, boundary)))
    }

    /// [`Self::unit_page_on_lane`], as a job of the read pool.
    pub async fn unit_page(
        &self,
        lineage: Vec<LineageLevel>,
        cut: Option<u64>,
        cursor: Option<PageCursor>,
        limit: usize,
    ) -> Result<(Vec<UnitRow>, Option<PageCursor>), DbError> {
        self.read_lineage(lineage, move |c, lineage| unit_page_on(c, lineage, cut, cursor, limit, true)).await
    }

    /// [`Self::unit_page_after_on_lane`], as a job of the read pool.
    pub async fn unit_page_after(
        &self,
        lineage: Vec<LineageLevel>,
        cut: Option<u64>,
        cursor: Option<AfterCursor>,
        limit: usize,
    ) -> Result<(Vec<UnitRow>, Option<AfterCursor>), DbError> {
        self.read_lineage(lineage, move |c, lineage| unit_page_after_on(c, lineage, cut, cursor, limit, true)).await
    }

    /// [`Self::unit_anchor_on_lane`], as a job of the read pool.
    pub async fn unit_anchor(
        &self,
        lineage: Vec<LineageLevel>,
        cut: Option<u64>,
        ids: Vec<String>,
        boundary: Option<String>,
    ) -> Result<Option<HistoryAnchor>, DbError> {
        self.read_lineage(lineage, move |c, lineage| unit_anchor_on(c, lineage, cut, &ids, "", boundary.as_deref())).await
    }

    /// The stored result of each tool call of `calls` (`(ordinal of the record that shows the call, call id)`), oldest
    /// first: the first visible `tool` message after that record, in its turn, that answers the call, in the call's
    /// own log or a later level's. A call's result is a message of the call's turn, so the lookup walks that turn's
    /// model rows after the call by `history_turn`, however many records of other turns lie between; a call with no
    /// stored result has no row. A call of no turn is answered within its run of turn-less rows, which the first row
    /// of a turn after it ends.
    pub fn call_results_on_lane(
        &self,
        _lane: &InLane<InteractiveIo>,
        lineage: &[LineageLevel],
        cut: Option<u64>,
        calls: &[(u64, String)],
    ) -> Result<Vec<HistoryRow>, DbError> {
        self.with_of(&levels(lineage), |c| counted(c, lineage, |c| call_results_on(c, lineage, cut, calls)))
    }

    /// `turn_messages_on` inside a job already on the read lane.
    pub fn turn_messages_on_lane(
        &self,
        _lane: &InLane<InteractiveIo>,
        lineage: &[LineageLevel],
        cut: Option<u64>,
        turns: &[String],
    ) -> Result<Vec<(bool, bool)>, DbError> {
        self.with_of(&levels(lineage), |c| counted(c, lineage, |c| turn_messages_on(c, lineage, cut, turns)))
    }

    /// The history revision the index holds the rows of `lineage`'s thread at: the one its pages are of.
    pub fn history_rev_on_lane(&self, _lane: &InLane<InteractiveIo>, lineage: &[LineageLevel]) -> Result<u64, DbError> {
        self.with_of(&levels(lineage), |c| counted(c, lineage, |c| Ok(history_rev_on(c, lineage)?)))
    }

    /// `anchor_on`, as a job of the read pool.
    pub async fn history_anchor(
        &self,
        lineage: Vec<LineageLevel>,
        cut: Option<u64>,
        ids: Vec<String>,
        alias: String,
    ) -> Result<Option<HistoryAnchor>, DbError> {
        self.read_lineage(lineage, move |c, lineage| anchor_on(c, lineage, cut, &ids, &alias)).await
    }

    /// `anchor_on` inside a job already on the read lane.
    pub fn history_anchor_on_lane(
        &self,
        _lane: &InLane<InteractiveIo>,
        lineage: &[LineageLevel],
        cut: Option<u64>,
        ids: &[String],
        alias: &str,
    ) -> Result<Option<HistoryAnchor>, DbError> {
        self.with_of(&levels(lineage), |c| counted(c, lineage, |c| anchor_on(c, lineage, cut, ids, alias)))
    }

    /// The live `compacted` frame whose replacement holds the entry `iid` (such as the
    /// summary, which has no history row), as the reader of `lineage` with `cut` sees it:
    /// its `ordinal` is that of a `model_switch` anchor on the entry (FORMAT.md §5.3). The
    /// newest such frame when later replacements kept the entry; `None` when no live one
    /// holds it.
    pub async fn compaction_entry(&self, lineage: Vec<LineageLevel>, cut: Option<u64>, iid: String) -> Result<Option<CompactionEntry>, DbError> {
        self.read_lineage(lineage, move |c, lineage| compaction_entry_on(c, lineage, cut, &iid)).await
    }

    /// `compaction_entry` inside a job already on the read lane.
    pub fn compaction_entry_on_lane(
        &self,
        _lane: &InLane<InteractiveIo>,
        lineage: &[LineageLevel],
        cut: Option<u64>,
        iid: &str,
    ) -> Result<Option<CompactionEntry>, DbError> {
        self.with_of(&levels(lineage), |c| compaction_entry_on(c, lineage, cut, iid))
    }
}
