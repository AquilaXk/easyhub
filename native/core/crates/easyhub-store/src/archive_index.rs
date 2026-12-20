//! Which history rows a page shows as taken out of the model context (1.4.5 `archived`).
//!
//! One mechanism: the compactions that apply to a row are those of the reader's lineage
//! that came after it (the thread's own and its bases', and every compaction of a fork
//! applies to the rows the fork inherits), and each decides by its event
//! (`compaction_view`): `drop_mode` 0 takes every row before it that its replacement did
//! not keep, 1 none, 2 by the ids of `compaction_dropped`, run through `ArchivedRows` over
//! the row's facets. A row is archived when every part it stands for was taken out by some
//! compaction.
#![allow(clippy::disallowed_types, reason = "easyhub-store::archive_index reads the sqlite projection")]

use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, params};

use crate::compaction_view::{ArchiveRow, ArchivedRows, DropMode, Dropped, IdSets, Identities};
use crate::message_facets::Facets;
use crate::sqlite::LineageLevel;

#[derive(Clone, Copy)]
struct Compaction {
    session_level: usize,
    ordinal: u64,
    mode: DropMode,
}

/// What the compactions took out of one row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Verdict {
    /// Every part of the row left the context.
    pub archived: bool,
    /// Its text row left (it has one).
    pub text: bool,
    /// The calls of the row that left.
    pub calls: Vec<String>,
}

/// Borrowed view over [`IdSets`] so batched verdict evaluation avoids cloning per row/compaction.
struct BorrowedIdSets<'a>(&'a IdSets);

impl Identities for BorrowedIdSets<'_> {
    fn has_message(&self, id: &str) -> bool {
        self.0.has_message(id)
    }

    fn has_call(&self, id: &str) -> bool {
        self.0.has_call(id)
    }
}

/// Whether `iid` is an entry of the replacement of the compaction at `ordinal` of `session`: a row it kept.
const KEPT_ENTRY_SQL: &str = "SELECT EXISTS (SELECT 1 FROM message_rows WHERE session = ?1 AND ordinal = ?2 AND ver = ordinal AND iid = ?3)";

/// Batched form of [`KEPT_ENTRY_SQL`] for one compaction across all distinct page `iid`s.
/// Drives from `json_each` via `CROSS JOIN` so SQLite seeks `message_rows_iid(session, iid, ordinal)`
/// per page id without a temp B-tree (callers deduplicate `query_iids` and collect into a `HashSet`).
pub(crate) const KEPT_ENTRIES_BATCH_SQL: &str = "SELECT m.iid
     FROM json_each(?2) j
     CROSS JOIN message_rows m INDEXED BY message_rows_iid
       ON m.session = ?1 AND m.iid = j.value AND m.ordinal = ?3
     WHERE m.ver = ?3";

/// Batched `compaction_dropped` lookup driving from `json_each` into the primary key
/// `(session, kind, id, ordinal)`.
pub(crate) const COMPACTION_DROPPED_BATCH_SQL: &str = "SELECT d.id, d.ordinal
     FROM json_each(?3) j
     CROSS JOIN compaction_dropped d
       ON d.session = ?1 AND d.kind = ?2 AND d.id = j.value";

/// The ordinal bound of rows of lineage level `i` for a reader with `cut`.
pub(crate) fn level_bound(lineage: &[LineageLevel], cut: Option<u64>, i: usize) -> i64 {
    let clamp = |v: u64| v.min(i64::MAX as u64) as i64;
    if i > 0 { lineage[i].end.into_iter().chain(cut).min().map_or(i64::MAX, clamp) } else { i64::MAX }
}

/// Where the divider of the compaction at `ordinal` of lineage level `home` sits: at the
/// compaction's own record, `(level, ordinal)`.
pub(crate) fn divider_place(home: usize, ordinal: u64) -> (usize, u64) {
    (home, ordinal)
}

/// The live compactions of a lineage that take anything out, loaded per level as far back as a row asked about needs:
/// those after the row. The newest rows of a thread ask for the few compactions after them, not for every one it wrote.
pub(crate) struct Compactions<'a> {
    c: &'a Connection,
    lineage: &'a [LineageLevel],
    cut: Option<u64>,
    /// Per level: the ordinal its compactions are loaded above, and those, oldest first.
    levels: Vec<Option<(i64, Vec<Compaction>)>>,
}

impl<'a> Compactions<'a> {
    pub fn new(c: &'a Connection, lineage: &'a [LineageLevel], cut: Option<u64>) -> Compactions<'a> {
        Compactions { c, lineage, cut, levels: (0..lineage.len()).map(|_| None).collect() }
    }

    /// The compactions of level `j` after ordinal `above` (`-1`: all) a reader sees: below its range end and the cut, live
    /// as of the fork point (the same bounds as its rows). Those that take nothing out (`drop_mode` 1) decide no row.
    fn level(&mut self, j: usize, above: i64) -> rusqlite::Result<&[Compaction]> {
        let loaded = self.levels[j].as_ref().map(|(from, _)| *from);
        if loaded.is_none_or(|from| above < from) {
            let clamp = |v: u64| v.min(i64::MAX as u64) as i64;
            let level = &self.lineage[j];
            let asof = level.end.map_or(i64::MAX, clamp);
            let bound = if j > 0 { level.end.into_iter().chain(self.cut).min().map_or(i64::MAX, clamp) } else { i64::MAX };
            // Up to where the level is loaded already: the rows of a page are asked about in turn, each a little further back.
            let upto = loaded.map_or(bound, |from| bound.min(from.saturating_add(1)));
            let mut stmt = self.c.prepare_cached(
                "SELECT ordinal, drop_mode FROM compactions WHERE session = ?1 AND ordinal > ?3 AND ordinal < ?4 AND drop_mode <> 1
                 AND (superseded_rev IS NULL OR superseded_rev >= ?2) ORDER BY ordinal",
            )?;
            let rows = stmt.query_map(params![level.session, asof, above, upto], |r| {
                Ok(Compaction { session_level: j, ordinal: r.get::<_, i64>(0)? as u64, mode: DropMode::from_db(r.get(1)?).unwrap_or(DropMode::All) })
            })?;
            let mut found: Vec<Compaction> = rows.collect::<Result<_, _>>()?;
            if let Some((_, newer)) = self.levels[j].take() {
                found.extend(newer);
            }
            self.levels[j] = Some((above, found));
        }
        Ok(self.levels[j].as_ref().map(|(_, loaded)| loaded.as_slice()).unwrap_or_default())
    }

    /// The compactions that apply to a row at `ordinal` of `level`, split by how they decide: `(drop_mode All, drop_mode Ids)`.
    fn later_than(&mut self, level: usize, ordinal: u64) -> rusqlite::Result<(Vec<Compaction>, Vec<Compaction>)> {
        let (mut all, mut ids) = (Vec::new(), Vec::new());
        for j in 0..=level {
            // Every compaction of a level the row's own log was forked into applies; of its own log, those after it.
            let above = if j == level { ordinal.min(i64::MAX as u64) as i64 } else { -1 };
            for comp in self.level(j, above)? {
                if j == level && comp.ordinal <= ordinal {
                    continue;
                }
                match comp.mode {
                    DropMode::Nothing => {}
                    DropMode::All => all.push(*comp),
                    DropMode::Ids => ids.push(*comp),
                }
            }
        }
        Ok((all, ids))
    }

    /// Per `(lineage level, compaction ordinal)` of `ids`: the message and call ids of the row `iid` that compaction dropped.
    fn dropped_by_ids(&self, ids: &[Compaction], iid: &str, facets: &Facets, has_text: bool) -> rusqlite::Result<HashMap<(usize, u64), IdSets>> {
        let iid = facets.id_of(iid);
        let call_ids: Vec<&str> = facets.calls.iter().map(String::as_str).collect();
        let call_json = serde_json::to_string(&call_ids).expect("strings serialize");
        let mut hits: HashMap<(usize, u64), IdSets> = HashMap::new();
        let sessions: HashSet<usize> = ids.iter().map(|c| c.session_level).collect();
        for j in sessions {
            let session = &self.lineage[j].session;
            if has_text {
                let mut stmt = self.c.prepare_cached("SELECT ordinal FROM compaction_dropped WHERE session = ?1 AND kind = 0 AND id = ?2")?;
                for o in stmt.query_map(params![session, iid], |r| r.get::<_, i64>(0))? {
                    hits.entry((j, o? as u64)).or_default().messages.insert(iid.to_owned());
                }
            }
            if !call_ids.is_empty() {
                let mut stmt = self.c.prepare_cached(
                    "SELECT id, ordinal FROM compaction_dropped WHERE session = ?1 AND kind = 1
                     AND id IN (SELECT value FROM json_each(?2))",
                )?;
                for hit in stmt.query_map(params![session, call_json], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))? {
                    let (id, o) = hit?;
                    hits.entry((j, o as u64)).or_default().calls.insert(id);
                }
            }
        }
        Ok(hits)
    }

    /// The verdict for the model message row `iid` at `ordinal` of lineage level `level`.
    pub fn verdict(&mut self, level: usize, ordinal: u64, iid: &str, facets: &Facets) -> rusqlite::Result<Verdict> {
        let parts = facets.rows(iid);
        let mut text = false;
        let mut calls = vec![false; parts.calls.len()];
        let mut everything = false;
        let (all, ids) = self.later_than(level, ordinal)?;
        for comp in all {
            let clamp = |v: u64| v.min(i64::MAX as u64) as i64;
            let kept: bool =
                self.c.prepare_cached(KEPT_ENTRY_SQL)?.query_row(params![self.lineage[comp.session_level].session, clamp(comp.ordinal), iid], |r| r.get(0))?;
            // The first compaction that did not keep the row took all of it out: no later one is asked.
            if !kept {
                everything = true;
                break;
            }
        }
        if everything {
            text = parts.text.is_some();
            calls.iter_mut().for_each(|d| *d = true);
        } else if !ids.is_empty() {
            let hits = self.dropped_by_ids(&ids, iid, facets, parts.text.is_some())?;
            for comp in &ids {
                let Some(sets) = hits.get(&(comp.session_level, comp.ordinal)) else { continue };
                let rows = |row: &ArchiveRow| ArchivedRows::new(Dropped::Ids(sets.clone())).archived(row);
                if let Some(row) = &parts.text {
                    text |= rows(row);
                }
                for (done, row) in calls.iter_mut().zip(&parts.calls) {
                    *done |= rows(row);
                }
            }
        }
        let archived = (parts.text.is_none() || text) && calls.iter().all(|d| *d);
        let dropped_calls = facets.calls.iter().zip(&calls).filter(|(_, d)| **d).map(|(id, _)| id.clone()).collect();
        Ok(Verdict { archived, text, calls: dropped_calls })
    }

    /// Batched [`Self::verdict`] across all model-message rows on a page of lineage level `level`.
    /// Pre-loads each lineage level's compactions once down to the page's oldest ordinal, skipping
    /// all per-row queries when no compactions apply and batching `DropMode::All` / `DropMode::Ids`
    /// lookups across the page when compactions do apply.
    pub fn verdicts_for_level(&mut self, level: usize, items: &[(u64, &str, &Facets)]) -> rusqlite::Result<Vec<Verdict>> {
        if items.is_empty() {
            return Ok(Vec::new());
        }
        let clamp = |v: u64| v.min(i64::MAX as u64) as i64;
        let min_ordinal = items.iter().map(|(o, _, _)| *o).min().unwrap_or(0);
        let mut all_comps = Vec::new();
        let mut ids_comps = Vec::new();
        for j in 0..=level {
            let above = if j == level { clamp(min_ordinal) } else { -1 };
            for comp in self.level(j, above)? {
                if j == level && comp.ordinal <= min_ordinal {
                    continue;
                }
                match comp.mode {
                    DropMode::Nothing => {}
                    DropMode::All => all_comps.push(*comp),
                    DropMode::Ids => ids_comps.push(*comp),
                }
            }
        }
        let parts: Vec<_> = items.iter().map(|(_, iid, facets)| facets.rows(iid)).collect();
        if all_comps.is_empty() && ids_comps.is_empty() {
            return Ok(parts.iter().map(|p| Verdict { archived: p.text.is_none() && p.calls.is_empty(), text: false, calls: Vec::new() }).collect());
        }
        let mut everything = vec![false; items.len()];
        let mut text = vec![false; items.len()];
        let mut calls: Vec<Vec<bool>> = parts.iter().map(|p| vec![false; p.calls.len()]).collect();
        for comp in &all_comps {
            let mut active = Vec::new();
            let mut seen_iids = HashSet::new();
            let mut query_iids = Vec::new();
            for (idx, (ordinal, iid, _)) in items.iter().enumerate() {
                if !everything[idx] && (comp.session_level < level || comp.ordinal > *ordinal) {
                    active.push(idx);
                    if seen_iids.insert(*iid) {
                        query_iids.push(*iid);
                    }
                }
            }
            if active.is_empty() {
                continue;
            }
            let iid_json = serde_json::to_string(&query_iids).expect("strings serialize");
            let mut stmt = self.c.prepare_cached(KEPT_ENTRIES_BATCH_SQL)?;
            let kept: HashSet<String> = stmt
                .query_map(params![self.lineage[comp.session_level].session, iid_json, clamp(comp.ordinal)], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            for idx in active {
                if !kept.contains(items[idx].1) {
                    everything[idx] = true;
                }
            }
        }
        for idx in 0..items.len() {
            if everything[idx] {
                text[idx] = parts[idx].text.is_some();
                calls[idx].fill(true);
            }
        }
        if !ids_comps.is_empty() {
            let rem: Vec<usize> =
                (0..items.len()).filter(|&idx| !everything[idx] && ids_comps.iter().any(|c| c.session_level < level || c.ordinal > items[idx].0)).collect();
            if !rem.is_empty() {
                let mut hits: HashMap<(usize, u64), IdSets> = HashMap::new();
                let sessions: HashSet<usize> = ids_comps.iter().map(|c| c.session_level).collect();
                for j in sessions {
                    let mut text_seen = HashSet::new();
                    let mut text_ids = Vec::new();
                    let mut call_seen = HashSet::new();
                    let mut call_ids = Vec::new();
                    for &idx in &rem {
                        let (ordinal, iid, facets) = items[idx];
                        if !ids_comps.iter().any(|c| c.session_level == j && (j < level || c.ordinal > ordinal)) {
                            continue;
                        }
                        if parts[idx].text.is_some() {
                            let id = facets.id_of(iid);
                            if text_seen.insert(id) {
                                text_ids.push(id);
                            }
                        }
                        for call in &facets.calls {
                            if call_seen.insert(call.as_str()) {
                                call_ids.push(call.as_str());
                            }
                        }
                    }
                    let session = &self.lineage[j].session;
                    if !text_ids.is_empty() {
                        let text_json = serde_json::to_string(&text_ids).expect("strings serialize");
                        let mut stmt = self.c.prepare_cached(COMPACTION_DROPPED_BATCH_SQL)?;
                        for hit in stmt.query_map(params![session, 0_i64, text_json], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))? {
                            let (id, o) = hit?;
                            hits.entry((j, o as u64)).or_default().messages.insert(id);
                        }
                    }
                    if !call_ids.is_empty() {
                        let call_json = serde_json::to_string(&call_ids).expect("strings serialize");
                        let mut stmt = self.c.prepare_cached(COMPACTION_DROPPED_BATCH_SQL)?;
                        for hit in stmt.query_map(params![session, 1_i64, call_json], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))? {
                            let (id, o) = hit?;
                            hits.entry((j, o as u64)).or_default().calls.insert(id);
                        }
                    }
                }
                for &idx in &rem {
                    let ordinal = items[idx].0;
                    for comp in &ids_comps {
                        if comp.session_level == level && comp.ordinal <= ordinal {
                            continue;
                        }
                        let Some(sets) = hits.get(&(comp.session_level, comp.ordinal)) else { continue };
                        let rows = |row: &ArchiveRow| ArchivedRows::new(Dropped::Ids(BorrowedIdSets(sets))).archived(row);
                        if let Some(row) = &parts[idx].text {
                            text[idx] |= rows(row);
                        }
                        for (done, row) in calls[idx].iter_mut().zip(&parts[idx].calls) {
                            *done |= rows(row);
                        }
                    }
                }
            }
        }
        Ok(items
            .iter()
            .enumerate()
            .map(|(idx, (_, _, facets))| {
                let archived = (parts[idx].text.is_none() || text[idx]) && calls[idx].iter().all(|d| *d);
                let dropped_calls = facets.calls.iter().zip(&calls[idx]).filter(|(_, d)| **d).map(|(id, _)| id.clone()).collect();
                Verdict { archived, text: text[idx], calls: dropped_calls }
            })
            .collect())
    }
}
