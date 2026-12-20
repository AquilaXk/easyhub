//! The prompts a thread can be rewound to and what a rewind to one removes, answered from the index: every live prompt
//! of the lineage whatever a window of it holds, a compaction's archived ones included (an occurrence is a target for
//! as long as no rewind superseded it).

use easyhub_rt::InLane;
use easyhub_rt::InteractiveIo;
use rusqlite::Connection;
use rusqlite::OptionalExtension;
use rusqlite::params;

use super::DbError;
use super::LineageLevel;
use super::SqliteStore;
use super::amend_bound;
use super::counted;
use super::history_rev_on;
use super::level_bounds;
use super::levels;
use crate::schema::checkpoint::FramePos;

// WHY: Bounds the number of abandoned branch rows scanned during opt-in rewind summary collection.
pub const MAX_ABANDONED_BRANCH_ROWS: usize = 512;

/// A prompt a rewind can name: its record's place in the lineage and the text the rewind hands back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RewindTarget {
    /// The lineage level whose log holds the record (0: the thread's own).
    pub level: usize,
    pub ordinal: u64,
    pub iid: String,
    pub text: String,
}

/// What a rewind to a target removes from the lineage: every live record from the target's on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RewindCut {
    /// The records that show rows.
    pub removed: u64,
    /// The records of the model's history.
    pub messages: u64,
}

/// One live model-history record on the branch being abandoned by a rewind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AbandonedBranchRow {
    pub level: usize,
    pub session: String,
    pub ordinal: u64,
    pub iid: String,
    pub pos: FramePos,
    pub frame_len: u64,
    /// Latest live amend frame replacing the item body, when present.
    pub amend: Option<(FramePos, u64)>,
}

const TARGET: &str = "SELECT p.ordinal, h.iid, p.text";
const LIVE: &str = "h.ordinal < ?2 AND h.visible = 1 AND (h.superseded_rev IS NULL OR h.superseded_rev >= ?3)";

fn bound(value: u64) -> i64 {
    value.min(i64::MAX as u64) as i64
}

fn target(level: usize) -> impl Fn(&rusqlite::Row<'_>) -> rusqlite::Result<RewindTarget> {
    move |row| Ok(RewindTarget { level, ordinal: row.get::<_, i64>(0)? as u64, iid: row.get(1)?, text: row.get(2)? })
}

/// The live prompts of the lineage older than `before`, newest first, at most `limit`.
fn targets_on(c: &Connection, lineage: &[LineageLevel], cut: Option<u64>, before: Option<u64>, limit: usize) -> Result<Vec<RewindTarget>, DbError> {
    let sql = format!(
        "{TARGET} FROM prompt_occurrences p CROSS JOIN history h ON h.session = p.session AND h.ordinal = p.ordinal
         WHERE p.session = ?1 AND p.ordinal < ?2 AND (p.superseded_rev IS NULL OR p.superseded_rev >= ?3) AND h.visible = 1
         ORDER BY p.ordinal DESC LIMIT ?4"
    );
    let mut found = Vec::new();
    // A level's ordinals are above its base's: the thread's own prompts are the newest.
    for level in 0..lineage.len() {
        if found.len() >= limit {
            break;
        }
        let (below, floor) = level_bounds(lineage, cut, level, before.unwrap_or(u64::MAX));
        let mut rows = c.prepare_cached(&sql)?;
        let rows = rows.query_map(params![lineage[level].session, bound(below), floor, (limit - found.len()) as i64], target(level))?;
        for row in rows {
            found.push(row?);
        }
    }
    Ok(found)
}

/// The prompt a client's id names: the oldest live one `alias` names (a row shows its submission id before another
/// row's item id), else the oldest whose record is one of `ids`.
fn target_on(c: &Connection, lineage: &[LineageLevel], cut: Option<u64>, ids: &[String], alias: &str) -> Result<Option<RewindTarget>, DbError> {
    let by_alias = format!(
        "{TARGET} FROM history_alias a CROSS JOIN history h ON h.session = a.session AND h.ordinal = a.ordinal
         CROSS JOIN prompt_occurrences p ON p.session = h.session AND p.ordinal = h.ordinal
         WHERE a.session = ?1 AND a.alias = ?4 AND {LIVE} ORDER BY h.ordinal LIMIT 1"
    );
    let by_iid = format!(
        "{TARGET} FROM history h INDEXED BY history_iid
         CROSS JOIN prompt_occurrences p ON p.session = h.session AND p.ordinal = h.ordinal
         WHERE h.session = ?1 AND h.iid = ?4 AND {LIVE} ORDER BY h.ordinal LIMIT 1"
    );
    let names: Vec<(&str, &str)> = Some((by_alias.as_str(), alias))
        .filter(|(_, alias)| !alias.is_empty())
        .into_iter()
        .chain(ids.iter().map(|id| (by_iid.as_str(), id.as_str())))
        .collect();
    for (sql, name) in names {
        // The deepest level is the oldest.
        for level in (0..lineage.len()).rev() {
            let (below, floor) = level_bounds(lineage, cut, level, u64::MAX);
            let found = c.prepare_cached(sql)?.query_row(params![lineage[level].session, bound(below), floor, name], target(level)).optional()?;
            if found.is_some() {
                return Ok(found);
            }
        }
    }
    Ok(None)
}

/// The live records of the lineage from `ordinal` on.
fn cut_on(c: &Connection, lineage: &[LineageLevel], cut: Option<u64>, ordinal: u64) -> Result<RewindCut, DbError> {
    let mut total = RewindCut { removed: 0, messages: 0 };
    for level in 0..lineage.len() {
        let (below, floor) = level_bounds(lineage, cut, level, u64::MAX);
        if below <= ordinal {
            continue;
        }
        let (removed, messages) = c
            .prepare_cached(
                "SELECT coalesce(sum(visible), 0), coalesce(sum(model), 0) FROM history
                 WHERE session = ?1 AND ordinal >= ?2 AND ordinal < ?3 AND (superseded_rev IS NULL OR superseded_rev >= ?4)",
            )?
            .query_row(params![lineage[level].session, bound(ordinal), bound(below), floor], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)))?;
        total.removed += removed as u64;
        total.messages += messages as u64;
    }
    Ok(total)
}

/// Live model-history rows of a session in `[?2, ?3)` with their latest live amend as of `?5`.
/// Names `amends_target` so the correlated `max(x.ordinal)` seeks by `target_ordinal` rather than
/// scanning every amend in the session.
pub(crate) const ABANDONED_ROWS_SQL: &str = "SELECT h.ordinal, h.iid, h.file_no, h.frame_offset, h.frame_len,
        a.ordinal, a.file_no, a.frame_offset, a.frame_len
 FROM history h
 LEFT JOIN amends a
   ON a.session = h.session
  AND a.ordinal = (
      SELECT max(x.ordinal) FROM amends x INDEXED BY amends_target
      WHERE x.session = h.session
        AND x.target_ordinal = h.ordinal
        AND x.ordinal < ?5
        AND (x.superseded_rev IS NULL OR x.superseded_rev >= ?5)
  )
 WHERE h.session = ?1 AND h.model = 1 AND h.ordinal >= ?2 AND h.ordinal < ?3
   AND (h.superseded_rev IS NULL OR h.superseded_rev >= ?4)
 ORDER BY h.ordinal DESC LIMIT ?6";

/// The live model-history rows of the lineage from `ordinal` on, newest first, up to `limit`
/// (hard-capped at [`MAX_ABANDONED_BRANCH_ROWS`]) for opt-in abandoned branch summarization.
fn abandoned_rows_on(c: &Connection, lineage: &[LineageLevel], cut: Option<u64>, ordinal: u64, limit: usize) -> Result<Vec<AbandonedBranchRow>, DbError> {
    let cap = limit.min(MAX_ABANDONED_BRANCH_ROWS);
    if cap == 0 {
        return Ok(Vec::new());
    }
    let mut found = Vec::new();
    for (level, entry) in lineage.iter().enumerate() {
        if found.len() >= cap {
            break;
        }
        let (below, floor) = level_bounds(lineage, cut, level, u64::MAX);
        if below <= ordinal {
            continue;
        }
        let amend_limit = amend_bound(lineage, cut, level);
        let remaining = (cap - found.len()) as i64;
        let mut stmt = c.prepare_cached(ABANDONED_ROWS_SQL)?;
        let rows = stmt.query_map(params![entry.session, bound(ordinal), bound(below), floor, amend_limit, remaining], |row| {
            let row_ordinal = row.get::<_, i64>(0)? as u64;
            let iid = row.get::<_, String>(1)?;
            let file_no = row.get::<_, i64>(2)? as u32;
            let offset = row.get::<_, i64>(3)? as u64;
            let frame_len = row.get::<_, i64>(4)? as u64;
            let amend = match row.get::<_, Option<i64>>(5)? {
                Some(amend_ord) => Some((
                    FramePos { file_no: row.get::<_, i64>(6)? as u32, offset: row.get::<_, i64>(7)? as u64, ordinal: amend_ord as u64 },
                    row.get::<_, i64>(8)? as u64,
                )),
                None => None,
            };
            Ok(AbandonedBranchRow {
                level,
                session: entry.session.clone(),
                ordinal: row_ordinal,
                iid,
                pos: FramePos { file_no, offset, ordinal: row_ordinal },
                frame_len,
                amend,
            })
        })?;
        for row in rows {
            found.push(row?);
        }
    }
    Ok(found)
}

impl SqliteStore {
    /// The lineage's live prompts older than `before` (an ordinal; `None`: from the newest), newest first, with the
    /// history revision they were read at. Inside a job already on the read lane.
    pub fn rewind_targets_on_lane(
        &self,
        _lane: &InLane<InteractiveIo>,
        lineage: &[LineageLevel],
        cut: Option<u64>,
        before: Option<u64>,
        limit: usize,
    ) -> Result<(u64, Vec<RewindTarget>), DbError> {
        self.with_of(&levels(lineage), |c| counted(c, lineage, |c| Ok((history_rev_on(c, lineage)?, targets_on(c, lineage, cut, before, limit)?))))
    }

    /// The prompt `alias` or one of `ids` names, with what a rewind to it removes and the history revision both were
    /// read at; `None` when no live prompt is named.
    pub fn rewind_target_on_lane(
        &self,
        _lane: &InLane<InteractiveIo>,
        lineage: &[LineageLevel],
        cut: Option<u64>,
        ids: &[String],
        alias: &str,
    ) -> Result<Option<(u64, RewindTarget, RewindCut)>, DbError> {
        self.with_of(&levels(lineage), |c| {
            counted(c, lineage, |c| {
                let Some(target) = target_on(c, lineage, cut, ids, alias)? else { return Ok(None) };
                let removed = cut_on(c, lineage, cut, target.ordinal)?;
                Ok(Some((history_rev_on(c, lineage)?, target, removed)))
            })
        })
    }

    /// Live model-history rows that a rewind to `target_ordinal` would abandon, ordered newest-first
    /// and bounded by `limit.min(MAX_ABANDONED_BRANCH_ROWS)` for opt-in branch summarization.
    pub fn rewind_abandoned_rows_on_lane(
        &self,
        _lane: &InLane<InteractiveIo>,
        lineage: &[LineageLevel],
        cut: Option<u64>,
        target_ordinal: u64,
        limit: usize,
    ) -> Result<(u64, Vec<AbandonedBranchRow>), DbError> {
        self.with_of(&levels(lineage), |c| {
            counted(c, lineage, |c| Ok((history_rev_on(c, lineage)?, abandoned_rows_on(c, lineage, cut, target_ordinal, limit)?)))
        })
    }
}

#[cfg(test)]
mod abandoned_branch_tests {
    use super::*;
    use crate::schema::sql::INDEX_DDL;

    fn open_index() -> Connection {
        let conn = Connection::open_in_memory().expect("in-memory sqlite");
        conn.execute_batch(INDEX_DDL).expect("index ddl");
        conn
    }

    fn insert_history(conn: &Connection, session: &str, ordinal: i64, iid: &str, model: i64, superseded: Option<i64>, amend: Option<i64>) {
        conn.execute(
            "INSERT INTO history (session, ordinal, iid, turn, form, model, visible, file_no, frame_offset, frame_len, amend_ordinal, superseded_rev)
             VALUES (?1, ?2, ?3, NULL, 0, ?4, 1, 0, ?5, 100, ?6, ?7)",
            params![session, ordinal, iid, model, ordinal * 100, amend, superseded],
        )
        .expect("insert history");
    }

    #[test]
    fn collects_live_model_rows_newest_first_with_amends_and_bounds() {
        let conn = open_index();
        insert_history(&conn, "s1", 1, "i1", 1, None, None);
        insert_history(&conn, "s1", 2, "i2", 1, None, Some(20));
        insert_history(&conn, "s1", 3, "i3", 0, None, None); // display-only, not model
        insert_history(&conn, "s1", 4, "i4", 1, Some(1), None); // superseded below floor
        insert_history(&conn, "s1", 5, "i5", 1, None, None);
        conn.execute(
            "INSERT INTO amends (session, ordinal, target_ordinal, file_no, frame_offset, frame_len, superseded_rev)
             VALUES ('s1', 20, 2, 1, 420, 55, NULL)",
            [],
        )
        .expect("insert amend");

        let lineage = [LineageLevel { session: "s1".into(), end: None }];
        let rows = abandoned_rows_on(&conn, &lineage, None, 2, 10).expect("query");
        let iids: Vec<&str> = rows.iter().map(|r| r.iid.as_str()).collect();
        assert_eq!(iids, vec!["i5", "i2"], "newest first, excluding < target, non-model, and superseded");
        assert_eq!(rows[0].amend, None);
        assert_eq!(rows[1].amend, Some((FramePos { file_no: 1, offset: 420, ordinal: 20 }, 55)));

        let capped = abandoned_rows_on(&conn, &lineage, None, 1, 1).expect("capped");
        assert_eq!(capped.len(), 1);
        assert_eq!(capped[0].iid, "i5");

        let zero = abandoned_rows_on(&conn, &lineage, None, 1, 0).expect("zero");
        assert!(zero.is_empty());
    }

    #[test]
    fn forked_session_excludes_parent_amends_written_after_fork_point() {
        let conn = open_index();
        // Parent rows before fork point (ordinal < 10):
        // - i1 (ord 2): has a pre-fork amend (ord 6) AND a post-fork amend (ord 15) recorded on h.amend_ordinal.
        // - i2 (ord 4): has ONLY a post-fork amend (ord 16) recorded on h.amend_ordinal.
        // - i3 (ord 5): has a pre-fork amend (ord 7) superseded BEFORE the fork (rev 8 < 10),
        //               and a pre-fork amend (ord 8) superseded AFTER the fork (rev 12 >= 10).
        insert_history(&conn, "parent", 2, "i1", 1, None, Some(15));
        insert_history(&conn, "parent", 4, "i2", 1, None, Some(16));
        insert_history(&conn, "parent", 5, "i3", 1, None, Some(8));
        insert_history(&conn, "parent", 11, "p_after_fork", 1, None, None);
        insert_history(&conn, "child", 12, "c1", 1, None, None);

        for (ord, target, offset, len, superseded) in
            [(6_i64, 2_i64, 600_i64, 60_i64, None), (15, 2, 1500, 150, None), (16, 4, 1600, 160, None), (7, 5, 700, 70, Some(8_i64)), (8, 5, 800, 80, Some(12))]
        {
            conn.execute(
                "INSERT INTO amends (session, ordinal, target_ordinal, file_no, frame_offset, frame_len, superseded_rev)
                 VALUES ('parent', ?1, ?2, 1, ?3, ?4, ?5)",
                params![ord, target, offset, len, superseded],
            )
            .expect("insert amend");
        }

        let lineage = [LineageLevel { session: "child".into(), end: None }, LineageLevel { session: "parent".into(), end: Some(10) }];
        let rows = abandoned_rows_on(&conn, &lineage, None, 2, 10).expect("query");
        let by_iid: std::collections::HashMap<&str, &AbandonedBranchRow> = rows.iter().map(|r| (r.iid.as_str(), r)).collect();

        assert!(by_iid.contains_key("c1"));
        assert!(!by_iid.contains_key("p_after_fork"), "parent rows at/after fork point must not appear");
        assert_eq!(
            by_iid["i1"].amend,
            Some((FramePos { file_no: 1, offset: 600, ordinal: 6 }, 60)),
            "must select the latest pre-fork amend (ord 6), not the post-fork amend (ord 15)"
        );
        assert_eq!(by_iid["i2"].amend, None, "post-fork-only parent amend (ord 16) must not leak into forked session");
        assert_eq!(
            by_iid["i3"].amend,
            Some((FramePos { file_no: 1, offset: 800, ordinal: 8 }, 80)),
            "amend superseded after fork (rev 12 >= 10) remains live at fork point, while rev 8 < 10 is excluded"
        );
    }
}
