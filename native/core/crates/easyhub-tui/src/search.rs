//! Transcript in-view search (`Ctrl+F`): clean-room Rust port of `AltScreenSearchIndex` with
//! cached ANSI-stripped search corpus, single-span ASCII fast-path, bounded query/match/corpus
//! limits, `N/M` match jumping, and terminal grid highlighting.

use easyhub_term::frame::{Cell, Color, Grid, Rect, Rgb, Style};
use easyhub_term::paint::Painter;
use easyhub_termtext::{display_width, strip_ansi};
use unicode_segmentation::UnicodeSegmentation;

// WHY: bounds search query length against pathological needle scanning in interactive TUI input.
pub const MAX_SEARCH_QUERY_CHARS: usize = 256;
// WHY: bounds total stored match spans per query to prevent memory spikes on repetitive transcripts.
pub const MAX_SEARCH_MATCHES: usize = 20_000;
// WHY: bounds cached ANSI-stripped search corpus memory on very large transcripts.
pub const MAX_CORPUS_BYTES: usize = 16 * 1024 * 1024;

// Match highlight colours: muted amber for passive matches, vivid gold with dark ink for the active match.
const MATCH_BG: Rgb = Rgb::new(112, 86, 24);
const ACTIVE_MATCH_BG: Rgb = Rgb::new(224, 168, 36);
const ACTIVE_MATCH_FG: Rgb = Rgb::new(18, 18, 18);
const BAR_BG: Rgb = Rgb::new(34, 38, 46);
const BAR_FG: Rgb = Rgb::new(236, 240, 248);

/// Cache key identifying a rendered transcript corpus snapshot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct CorpusKey {
    pub revision: u64,
    pub columns: usize,
    pub line_count: usize,
    pub tool_output_expanded: bool,
    /// Fingerprint of the streaming tail (or last item) so in-place streaming updates within the
    /// same line count still invalidate the cached search corpus.
    pub tail_fingerprint: u64,
}

/// One grapheme cluster's folded byte range and terminal display column range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct GraphemeCell {
    folded_start: u32,
    folded_end: u32,
    plain_start: u32,
    plain_end: u32,
    col_start: u16,
    col_end: u16,
}

/// Mapping from match byte offsets back to terminal display columns.
#[derive(Clone, Debug, PartialEq, Eq)]
enum LineMapping {
    /// Fast path for printable ASCII-only lines (`0x20..=0x7e`): every byte maps 1:1 to a single
    /// display column with zero grapheme segmentation or cell-span allocation.
    AsciiSingleSpan { len: u32 },
    /// General Unicode path for wide CJK/emoji/combining/control lines.
    GraphemeCells(Vec<GraphemeCell>),
}

#[derive(Clone, Debug)]
struct IndexedLine {
    /// Plain (ANSI-stripped) text for case-sensitive search.
    plain: String,
    /// Lowercased text for case-insensitive search.
    folded: String,
    mapping: LineMapping,
}

impl IndexedLine {
    fn from_raw(raw: &str) -> Self {
        let stripped_owned;
        let plain: &str = if raw.contains('\x1b') || raw.contains('\u{9b}') {
            stripped_owned = strip_ansi(raw);
            &stripped_owned
        } else {
            raw
        };
        if is_ascii_single_span(plain) {
            let folded = plain.to_ascii_lowercase();
            let len = plain.len().min(u32::MAX as usize) as u32;
            return Self { plain: plain.to_owned(), folded, mapping: LineMapping::AsciiSingleSpan { len } };
        }
        let mut folded = String::with_capacity(plain.len());
        let mut cells = Vec::new();
        let mut col = 0u16;
        for (plain_start, grapheme) in plain.grapheme_indices(true) {
            let plain_end = plain_start + grapheme.len();
            let w = display_width(grapheme).min(usize::from(u16::MAX)) as u16;
            let folded_start = folded.len();
            folded.push_str(&grapheme.to_lowercase());
            let folded_end = folded.len();
            let next_col = col.saturating_add(w);
            cells.push(GraphemeCell {
                folded_start: folded_start.min(u32::MAX as usize) as u32,
                folded_end: folded_end.min(u32::MAX as usize) as u32,
                plain_start: plain_start.min(u32::MAX as usize) as u32,
                plain_end: plain_end.min(u32::MAX as usize) as u32,
                col_start: col,
                col_end: next_col,
            });
            col = next_col;
        }
        Self { plain: plain.to_owned(), folded, mapping: LineMapping::GraphemeCells(cells) }
    }

    fn is_ascii_fast_path(&self) -> bool {
        matches!(self.mapping, LineMapping::AsciiSingleSpan { .. })
    }

    /// Maps a byte range `[start, end)` in either `self.plain` (`case_sensitive = true`) or
    /// `self.folded` (`case_sensitive = false`) to terminal display columns `[col_start, col_end)`.
    fn columns_for_byte_range(&self, start: usize, end: usize, case_sensitive: bool) -> (u16, u16) {
        match &self.mapping {
            LineMapping::AsciiSingleSpan { len } => {
                let cap = (*len as usize).min(usize::from(u16::MAX));
                let s = start.min(cap) as u16;
                let e = end.min(cap) as u16;
                (s, e.max(s))
            }
            LineMapping::GraphemeCells(cells) => {
                if cells.is_empty() || start >= end {
                    return (0, 0);
                }
                let s32 = start.min(u32::MAX as usize) as u32;
                let e32 = end.min(u32::MAX as usize) as u32;
                let first_idx = cells.partition_point(|c| {
                    let c_end = if case_sensitive { c.plain_end } else { c.folded_end };
                    c_end <= s32
                });
                let last_idx = cells.partition_point(|c| {
                    let c_start = if case_sensitive { c.plain_start } else { c.folded_start };
                    c_start < e32
                });
                if first_idx >= cells.len() || first_idx >= last_idx {
                    return (0, 0);
                }
                let col_start = cells[first_idx].col_start;
                let col_end = cells[last_idx - 1].col_end;
                (col_start, col_end.max(col_start))
            }
        }
    }
}

/// Printable ASCII-only line check (`0x20..=0x7e`): every byte is one 1-cell grapheme.
fn is_ascii_single_span(text: &str) -> bool {
    text.bytes().all(|b| (0x20..=0x7e).contains(&b))
}

/// One match span inside the indexed transcript corpus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SearchMatch {
    /// 0-based line index across the entire indexed transcript corpus.
    pub line: usize,
    /// Inclusive 0-based terminal display column.
    pub col_start: u16,
    /// Exclusive 0-based terminal display column.
    pub col_end: u16,
}

/// Output of one bounded query against [`AltScreenSearchIndex`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchResult {
    pub matches: Vec<SearchMatch>,
    /// True when matches were capped at [`MAX_SEARCH_MATCHES`].
    pub truncated: bool,
}

/// Cached ANSI-stripped transcript search corpus with ASCII single-span fast-path indexing.
#[derive(Clone, Debug, Default)]
pub struct AltScreenSearchIndex {
    key: Option<CorpusKey>,
    lines: Vec<IndexedLine>,
    corpus_bytes: usize,
    corpus_truncated: bool,
    ascii_fast_path_lines: usize,
    grapheme_lines: usize,
}

impl AltScreenSearchIndex {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.key = None;
        self.lines.clear();
        self.corpus_bytes = 0;
        self.corpus_truncated = false;
        self.ascii_fast_path_lines = 0;
        self.grapheme_lines = 0;
    }

    pub fn cache_key(&self) -> Option<CorpusKey> {
        self.key
    }

    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    pub fn ascii_fast_path_lines(&self) -> usize {
        self.ascii_fast_path_lines
    }

    pub fn grapheme_lines(&self) -> usize {
        self.grapheme_lines
    }

    pub fn corpus_truncated(&self) -> bool {
        self.corpus_truncated
    }

    /// Rebuilds the cached corpus only when `key` changed. Returns `true` if rebuilt.
    pub fn update<'a>(&mut self, key: CorpusKey, raw_lines: impl IntoIterator<Item = &'a str>) -> bool {
        if self.key == Some(key) {
            return false;
        }
        self.lines.clear();
        self.corpus_bytes = 0;
        self.corpus_truncated = false;
        self.ascii_fast_path_lines = 0;
        self.grapheme_lines = 0;
        for raw in raw_lines {
            if self.corpus_bytes >= MAX_CORPUS_BYTES {
                self.corpus_truncated = true;
                break;
            }
            let indexed = IndexedLine::from_raw(raw);
            let approx = indexed.plain.len().saturating_add(indexed.folded.len());
            if self.corpus_bytes.saturating_add(approx) > MAX_CORPUS_BYTES && !self.lines.is_empty() {
                self.corpus_truncated = true;
                break;
            }
            if indexed.is_ascii_fast_path() {
                self.ascii_fast_path_lines += 1;
            } else {
                self.grapheme_lines += 1;
            }
            self.corpus_bytes = self.corpus_bytes.saturating_add(approx);
            self.lines.push(indexed);
        }
        self.key = Some(key);
        true
    }

    /// Runs a bounded substring search across all cached lines.
    /// Queries longer than [`MAX_SEARCH_QUERY_CHARS`] are truncated at a char boundary; matches
    /// stop at [`MAX_SEARCH_MATCHES`] with `truncated = true`.
    pub fn search(&self, query: &str, case_sensitive: bool) -> SearchResult {
        if query.is_empty() || self.lines.is_empty() {
            return SearchResult::default();
        }
        let bounded = truncate_chars(query, MAX_SEARCH_QUERY_CHARS);
        if bounded.is_empty() {
            return SearchResult::default();
        }
        let needle_owned;
        let needle: &str = if case_sensitive {
            bounded
        } else {
            needle_owned = bounded.to_lowercase();
            &needle_owned
        };
        if needle.is_empty() {
            return SearchResult::default();
        }

        let mut matches = Vec::new();
        let mut truncated = false;
        'lines: for (line_idx, indexed) in self.lines.iter().enumerate() {
            let haystack = if case_sensitive { indexed.plain.as_str() } else { indexed.folded.as_str() };
            if haystack.len() < needle.len() {
                continue;
            }
            for (byte_start, matched) in haystack.match_indices(needle) {
                if matches.len() >= MAX_SEARCH_MATCHES {
                    truncated = true;
                    break 'lines;
                }
                let (col_start, col_end) = indexed.columns_for_byte_range(byte_start, byte_start + matched.len(), case_sensitive);
                matches.push(SearchMatch { line: line_idx, col_start, col_end });
            }
        }
        SearchResult { matches, truncated }
    }
}

fn truncate_chars(s: &str, max_chars: usize) -> &str {
    match s.char_indices().nth(max_chars) {
        Some((idx, _)) => &s[..idx],
        None => s,
    }
}

/// Explicit FSM for transcript in-view search mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SearchMode {
    #[default]
    Closed,
    Open,
}

/// Interactive state machine for `Ctrl+F` transcript in-view search.
#[derive(Clone, Debug, Default)]
pub struct TranscriptSearch {
    mode: SearchMode,
    query: String,
    case_sensitive: bool,
    index: AltScreenSearchIndex,
    matches: Vec<SearchMatch>,
    truncated: bool,
    active_match: Option<usize>,
}

impl TranscriptSearch {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn mode(&self) -> SearchMode {
        self.mode
    }

    pub fn is_open(&self) -> bool {
        self.mode == SearchMode::Open
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn case_sensitive(&self) -> bool {
        self.case_sensitive
    }

    pub fn matches(&self) -> &[SearchMatch] {
        &self.matches
    }

    pub fn truncated(&self) -> bool {
        self.truncated
    }

    pub fn active_index(&self) -> Option<usize> {
        self.active_match
    }

    pub fn active_match(&self) -> Option<SearchMatch> {
        self.active_match.and_then(|idx| self.matches.get(idx).copied())
    }

    pub fn index(&self) -> &AltScreenSearchIndex {
        &self.index
    }

    pub fn open(&mut self) {
        self.mode = SearchMode::Open;
    }

    pub fn close(&mut self) {
        self.mode = SearchMode::Closed;
    }

    pub fn reset_session(&mut self) {
        self.mode = SearchMode::Closed;
        self.query.clear();
        self.matches.clear();
        self.truncated = false;
        self.active_match = None;
        self.index.clear();
    }

    /// Updates the search corpus if its key changed and re-runs the active query.
    pub fn sync_corpus<'a>(&mut self, key: CorpusKey, raw_lines: impl IntoIterator<Item = &'a str>) {
        if self.index.update(key, raw_lines) && !self.query.is_empty() {
            self.recompute_matches(true);
        }
    }

    /// Replaces the query (bounded by [`MAX_SEARCH_QUERY_CHARS`]) and recomputes matches.
    pub fn set_query(&mut self, query: &str) {
        let bounded = truncate_chars(query, MAX_SEARCH_QUERY_CHARS);
        if self.query == bounded {
            return;
        }
        self.query.clear();
        self.query.push_str(bounded);
        self.recompute_matches(false);
    }

    /// Appends printable text up to [`MAX_SEARCH_QUERY_CHARS`]. Returns `true` if query changed.
    pub fn push_str(&mut self, text: &str) -> bool {
        let mut count = self.query.chars().count();
        let before_len = self.query.len();
        for ch in text.chars() {
            if count >= MAX_SEARCH_QUERY_CHARS {
                break;
            }
            if ch.is_control() {
                continue;
            }
            self.query.push(ch);
            count += 1;
        }
        if self.query.len() != before_len {
            self.recompute_matches(false);
            true
        } else {
            false
        }
    }

    /// Removes the last character from the query. Returns `true` if query changed.
    pub fn backspace(&mut self) -> bool {
        if self.query.pop().is_some() {
            self.recompute_matches(false);
            true
        } else {
            false
        }
    }

    pub fn clear_query(&mut self) -> bool {
        if self.query.is_empty() {
            return false;
        }
        self.query.clear();
        self.matches.clear();
        self.truncated = false;
        self.active_match = None;
        true
    }

    pub fn toggle_case_sensitive(&mut self) {
        self.case_sensitive = !self.case_sensitive;
        self.recompute_matches(false);
    }

    /// Advances to the next match (wrapping around).
    pub fn next_match(&mut self) -> Option<SearchMatch> {
        if self.matches.is_empty() {
            self.active_match = None;
            return None;
        }
        let next = match self.active_match {
            Some(idx) => (idx + 1) % self.matches.len(),
            None => 0,
        };
        self.active_match = Some(next);
        self.matches.get(next).copied()
    }

    /// Moves to the previous match (wrapping around).
    pub fn prev_match(&mut self) -> Option<SearchMatch> {
        if self.matches.is_empty() {
            self.active_match = None;
            return None;
        }
        let prev = match self.active_match {
            Some(0) | None => self.matches.len() - 1,
            Some(idx) => idx - 1,
        };
        self.active_match = Some(prev);
        self.matches.get(prev).copied()
    }

    /// Formats the `N/M` match counter label (`""`, `"0/0"`, `"1/12"`, `"1/20000+"`).
    pub fn counter_label(&self) -> String {
        if self.query.is_empty() {
            return String::new();
        }
        if self.matches.is_empty() {
            return "0/0".to_owned();
        }
        let current = self.active_match.unwrap_or(0) + 1;
        let suffix = if self.truncated { "+" } else { "" };
        format!("{current}/{}{suffix}", self.matches.len())
    }

    /// Formats the single-line search bar string shown when search is open.
    pub fn bar_text(&self) -> String {
        let counter = self.counter_label();
        let mode_tag = if self.case_sensitive { " [Aa]" } else { "" };
        if counter.is_empty() {
            format!(" Find{mode_tag}: {}  (Enter next · Shift+Enter prev · Esc close)", self.query)
        } else {
            format!(" Find{mode_tag}: {}  [{counter}]  (Enter/Shift+Enter · Esc)", self.query)
        }
    }

    /// Computes the transcript scroll offset (rows above the bottom edge) that brings the active
    /// match's line near the vertical center of the transcript rows below the `vp_top` Find bar
    /// (reserving 1 row at `vp_top` when `view_rows > 1`).
    pub fn scroll_offset_for_active(&self, total_rows: usize, view_rows: usize) -> Option<usize> {
        let active = self.active_match()?;
        if total_rows <= view_rows || view_rows == 0 {
            return Some(0);
        }
        let max_scroll = total_rows - view_rows;
        let bar_rows = usize::from(view_rows > 1);
        let visible_rows = view_rows.saturating_sub(bar_rows).max(1);
        let target_top = active.line.saturating_sub(bar_rows + visible_rows / 2).min(max_scroll);
        Some(max_scroll.saturating_sub(target_top))
    }

    /// Highlights all visible matches in `grid` for transcript lines whose corpus line index
    /// `line_idx` maps to screen row `y = transcript_top + (line_idx - first_corpus_line)` (less
    /// any `live_trimmed` prefix rows sliced out at `live_corpus_start` when a non-first mounted
    /// streaming item uses a live window). Uses binary search on the line-sorted match list so
    /// per-frame work is O(log M + visible_matches).
    pub fn apply_highlights(
        &self,
        grid: &mut Grid,
        transcript_top: i32,
        first_corpus_line: usize,
        viewport_top: u16,
        viewport_bottom: u16,
        live_window_skip: Option<(usize, usize)>,
    ) {
        if !self.is_open() || self.matches.is_empty() || grid.width == 0 || grid.height == 0 {
            return;
        }
        let vp_top = i32::from(viewport_top);
        let vp_bottom = i32::from(viewport_bottom.min(grid.height));
        if vp_bottom <= vp_top {
            return;
        }
        let min_rel = vp_top.saturating_sub(transcript_top).max(0) as usize;
        let max_rel_excl = vp_bottom.saturating_sub(transcript_top).max(0) as usize;
        if max_rel_excl == 0 {
            return;
        }
        let live_extra = live_window_skip.map_or(0, |(_, trimmed)| trimmed);
        let min_line = first_corpus_line.saturating_add(min_rel);
        let max_line_excl = first_corpus_line.saturating_add(max_rel_excl).saturating_add(live_extra);

        let start_idx = self.matches.partition_point(|m| m.line < min_line);
        for (idx, m) in self.matches.iter().enumerate().skip(start_idx) {
            if m.line >= max_line_excl {
                break;
            }
            let Some(mut rel_line) = m.line.checked_sub(first_corpus_line) else { continue };
            if let Some((live_start, live_trimmed)) = live_window_skip
                && live_trimmed > 0
                && m.line >= live_start
            {
                let live_end = live_start.saturating_add(live_trimmed);
                if m.line < live_end {
                    continue;
                }
                rel_line = rel_line.saturating_sub(live_trimmed);
            }
            let y = transcript_top.saturating_add(rel_line as i32);
            if y < vp_top || y >= vp_bottom {
                continue;
            }
            let row = grid.row_mut(y as u16);
            let start = usize::from(m.col_start).min(row.len());
            let end = usize::from(m.col_end).min(row.len());
            if start >= end {
                continue;
            }
            let is_active = self.active_match == Some(idx);
            let bg = Color::Literal(if is_active { ACTIVE_MATCH_BG } else { MATCH_BG });
            for cell in &mut row[start..end] {
                cell.style.bg = bg;
                cell.style.inverse = false;
                if is_active {
                    cell.style.fg = Color::Literal(ACTIVE_MATCH_FG);
                }
            }
        }
    }

    /// Paints a single-row search bar across columns `0..width` on row `y` of `grid` when search is open.
    pub fn paint_bar(&self, grid: &mut Grid, y: u16, width: u16) {
        if !self.is_open() || y >= grid.height || width == 0 {
            return;
        }
        let style = Style { fg: Color::Literal(BAR_FG), bg: Color::Literal(BAR_BG), ..Style::default() };
        let clamped_width = width.min(grid.width);
        let row = grid.row_mut(y);
        for cell in &mut row[..usize::from(clamped_width)] {
            *cell = Cell { style, ..Cell::blank() };
        }
        let text = self.bar_text();
        let mut painter = Painter::clipped(grid, Rect::new(0, y, clamped_width, 1));
        painter.line(0, i32::from(y), &text, style);
    }

    fn recompute_matches(&mut self, preserve_active: bool) {
        let prev = if preserve_active { self.active_match() } else { None };
        let res = self.index.search(&self.query, self.case_sensitive);
        self.matches = res.matches;
        self.truncated = res.truncated;
        if self.matches.is_empty() {
            self.active_match = None;
        } else if let Some(prev_match) = prev {
            self.active_match = self.matches.iter().position(|m| *m == prev_match).or(Some(0));
        } else {
            self.active_match = Some(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(rev: u64, n: usize) -> CorpusKey {
        CorpusKey { revision: rev, columns: 80, line_count: n, tool_output_expanded: false, tail_fingerprint: 0 }
    }

    #[test]
    fn ansi_stripped_and_ascii_single_span_fast_path_are_cached() {
        let mut index = AltScreenSearchIndex::new();
        let lines = vec!["\x1b[32mhello\x1b[0m world", "plain ascii line with HELLO", "한글 hello 🌍"];
        assert!(index.update(key(1, lines.len()), lines.iter().copied()));
        // Re-updating with the same cache key is a no-op.
        assert!(!index.update(key(1, lines.len()), lines.iter().copied()));
        assert_eq!(index.ascii_fast_path_lines(), 2, "ANSI-stripped ASCII lines use single-span fast path");
        assert_eq!(index.grapheme_lines(), 1, "Unicode CJK/emoji line uses grapheme cell mapping");

        let res = index.search("hello", false);
        assert!(!res.truncated);
        assert_eq!(
            res.matches,
            vec![
                SearchMatch { line: 0, col_start: 0, col_end: 5 },
                SearchMatch { line: 1, col_start: 22, col_end: 27 },
                // "한글 " occupies 2 + 2 + 1 = 5 display columns!
                SearchMatch { line: 2, col_start: 5, col_end: 10 },
            ]
        );

        let cs = index.search("HELLO", true);
        assert_eq!(cs.matches, vec![SearchMatch { line: 1, col_start: 22, col_end: 27 }]);
    }

    #[test]
    fn query_length_and_match_count_caps_are_enforced() {
        let mut index = AltScreenSearchIndex::new();
        let long_needle = "a".repeat(MAX_SEARCH_QUERY_CHARS + 50);
        let line = "a".repeat(MAX_SEARCH_QUERY_CHARS + 50);
        index.update(key(1, 1), std::iter::once(line.as_str()));
        let res = index.search(&long_needle, false);
        assert_eq!(res.matches.len(), 1);
        assert_eq!(res.matches[0].col_end as usize, MAX_SEARCH_QUERY_CHARS);

        // Many repeated matches hit MAX_SEARCH_MATCHES and mark truncated = true.
        let dense = "x ".repeat(1000);
        let many: Vec<&str> = (0..30).map(|_| dense.as_str()).collect();
        index.update(key(2, many.len()), many);
        let capped = index.search("x", false);
        assert_eq!(capped.matches.len(), MAX_SEARCH_MATCHES);
        assert!(capped.truncated);
    }

    #[test]
    fn search_fsm_jumps_n_of_m_wraps_and_highlights_grid() {
        let mut search = TranscriptSearch::new();
        assert!(!search.is_open());
        search.open();
        assert!(search.is_open());

        let lines = ["alpha beta", "gamma alpha", "alpha"];
        search.sync_corpus(key(1, lines.len()), lines);
        assert!(search.push_str("alpha"));
        assert_eq!(search.counter_label(), "1/3");
        assert_eq!(search.active_match(), Some(SearchMatch { line: 0, col_start: 0, col_end: 5 }));

        assert_eq!(search.next_match(), Some(SearchMatch { line: 1, col_start: 6, col_end: 11 }));
        assert_eq!(search.counter_label(), "2/3");
        assert_eq!(search.next_match(), Some(SearchMatch { line: 2, col_start: 0, col_end: 5 }));
        assert_eq!(search.counter_label(), "3/3");
        // Wrap forward -> 1/3
        assert_eq!(search.next_match(), Some(SearchMatch { line: 0, col_start: 0, col_end: 5 }));
        assert_eq!(search.counter_label(), "1/3");
        // Wrap backward -> 3/3
        assert_eq!(search.prev_match(), Some(SearchMatch { line: 2, col_start: 0, col_end: 5 }));
        assert_eq!(search.counter_label(), "3/3");

        // Grid highlighting distinguishes active match from passive matches.
        let mut grid = Grid::new(20, 5);
        {
            let mut painter = Painter::new(&mut grid);
            for (row, text) in lines.iter().enumerate() {
                painter.line(0, row as i32, text, Style::default());
            }
        }
        search.apply_highlights(&mut grid, 0, 0, 0, 4, None);
        assert_eq!(grid.row(0)[0].style.bg, Color::Literal(MATCH_BG));
        assert_eq!(grid.row(2)[0].style.bg, Color::Literal(ACTIVE_MATCH_BG));
        assert_eq!(grid.row(2)[0].style.fg, Color::Literal(ACTIVE_MATCH_FG));

        // Verify live_window_skip hides sliced lines and shifts lines after the slice up cleanly.
        let mut live_grid = Grid::new(20, 5);
        let mut live_search = TranscriptSearch::new();
        live_search.open();
        let live_lines = ["head match", "trimmed match", "trimmed 2", "visible tail match"];
        live_search.sync_corpus(key(2, live_lines.len()), live_lines);
        live_search.set_query("match");
        // Item 0 = line 0 (row 0); Item 1 starts at corpus line 1 with 2 lines trimmed -> line 3 renders at row 1.
        live_search.apply_highlights(&mut live_grid, 0, 0, 0, 4, Some((1, 2)));
        assert_eq!(live_grid.row(0)[5].style.bg, Color::Literal(ACTIVE_MATCH_BG));
        assert_eq!(live_grid.row(1)[13].style.bg, Color::Literal(MATCH_BG));
        assert_eq!(live_grid.row(3)[13].style.bg, Color::Default);

        search.paint_bar(&mut grid, 4, 20);
        assert!(grid.row_text(4).contains("Find: alpha"));

        search.close();
        assert!(!search.is_open());
    }

    #[test]
    fn ctrl_f_opens_search_highlights_transcript_and_jumps_matches() {
        use crate::app::{AppOptions, AppState, clock::Clock, store::AppStore};
        use easyhub_term::KeyFlags;
        use serde_json::{Value, json};
        use std::sync::Arc;

        struct FakeStore(Arc<Value>);
        impl AppStore for FakeStore {
            fn call(&mut self, _: &str, _: &[Value]) -> Result<Value, String> {
                Ok(Value::Null)
            }
            fn has_method(&self, _: &str) -> bool {
                false
            }
            fn state(&self) -> Arc<Value> {
                Arc::clone(&self.0)
            }
            fn tick(&mut self) -> bool {
                false
            }
            fn push_notice(&mut self, _: &str, _: &str) {}
            fn submit(&mut self, _: &Value, _: &Value) -> Result<bool, String> {
                Ok(false)
            }
            fn abort(&mut self, _: &Value) -> Result<Value, String> {
                Ok(Value::Null)
            }
            fn restore_queued(&mut self, _: &str) -> Result<Value, String> {
                Ok(Value::Null)
            }
            fn resolve_tool_approval(&mut self, _: &str, _: &Value) -> Result<bool, String> {
                Ok(false)
            }
            fn onboarding_completed(&mut self) -> bool {
                true
            }
            fn dispose(&mut self, _: &str) -> bool {
                true
            }
        }

        let state = json!({
            "sessionId": "sess-search",
            "structureRevision": 1,
            "items": [
                { "id": "m1", "kind": "user", "text": "find needle alpha" },
                { "id": "m2", "kind": "assistant", "text": "second needle beta\nthird needle gamma" }
            ]
        });
        let mut app =
            AppState::new(Box::new(FakeStore(Arc::new(state))), Clock::new(1000), AppOptions { onboarding_completed: Some(true), ..AppOptions::default() });
        let _ = app.render_frame(80, 24);
        assert!(!app.transcript_search().is_open());

        // Ctrl+F opens in-view search.
        app.on_key("f", &KeyFlags::CTRL);
        assert!(app.transcript_search().is_open());

        // Typing "needle" matches all 3 occurrences in the transcript.
        app.on_key("needle", &KeyFlags::default());
        assert_eq!(app.transcript_search().query(), "needle");
        assert_eq!(app.transcript_search().matches().len(), 3);
        assert_eq!(app.transcript_search().counter_label(), "1/3");

        // Enter jumps forward to 2/3; Shift+Enter jumps back to 1/3.
        app.on_key("", &KeyFlags::RETURN_KEY);
        assert_eq!(app.transcript_search().counter_label(), "2/3");
        app.on_key("", &(KeyFlags::RETURN_KEY | KeyFlags::SHIFT));
        assert_eq!(app.transcript_search().counter_label(), "1/3");

        // Frame renders search bar and highlights match cells on the grid without polluting rendered_grid.
        let (grid, _) = app.render_frame(80, 24);
        let any_bar = (0..grid.height).any(|y| grid.row_text(y).contains("Find: needle  [1/3]"));
        assert!(any_bar, "expected Find bar on rendered grid");
        let any_active_bg = (0..grid.height).any(|y| grid.row(y).iter().any(|c| c.style.bg == Color::Literal(ACTIVE_MATCH_BG)));
        assert!(any_active_bg, "expected active match highlight on rendered grid");
        let snapshot = app.rendered_grid.as_ref().expect("rendered_grid published");
        let snapshot_has_bar = (0..snapshot.height).any(|y| snapshot.row_text(y).contains("Find: needle"));
        assert!(!snapshot_has_bar, "selection snapshot grid must not be polluted by Find bar overlay");

        // Escape closes search.
        app.on_key("", &KeyFlags::ESCAPE);
        assert!(!app.transcript_search().is_open());
    }

    #[test]
    fn streaming_tail_update_on_same_line_invalidates_search_corpus() {
        use crate::app::{AppOptions, AppState, clock::Clock, store::AppStore};
        use easyhub_term::KeyFlags;
        use serde_json::{Value, json};
        use std::sync::{Arc, Mutex};

        struct MutableStore(Arc<Mutex<Arc<Value>>>);
        impl AppStore for MutableStore {
            fn call(&mut self, _: &str, _: &[Value]) -> Result<Value, String> {
                Ok(Value::Null)
            }
            fn has_method(&self, _: &str) -> bool {
                false
            }
            fn state(&self) -> Arc<Value> {
                Arc::clone(&self.0.lock().unwrap())
            }
            fn tick(&mut self) -> bool {
                false
            }
            fn push_notice(&mut self, _: &str, _: &str) {}
            fn submit(&mut self, _: &Value, _: &Value) -> Result<bool, String> {
                Ok(false)
            }
            fn abort(&mut self, _: &Value) -> Result<Value, String> {
                Ok(Value::Null)
            }
            fn restore_queued(&mut self, _: &str) -> Result<Value, String> {
                Ok(Value::Null)
            }
            fn resolve_tool_approval(&mut self, _: &str, _: &Value) -> Result<bool, String> {
                Ok(false)
            }
            fn onboarding_completed(&mut self) -> bool {
                true
            }
            fn dispose(&mut self, _: &str) -> bool {
                true
            }
        }

        let shared = Arc::new(Mutex::new(Arc::new(json!({
            "sessionId": "sess-stream",
            "structureRevision": 1,
            "items": [{ "id": "m1", "kind": "user", "text": "hello" }],
            "streamingTail": { "id": "s1", "kind": "assistant", "streaming": true, "text": "working" }
        }))));
        let mut app = AppState::new(
            Box::new(MutableStore(Arc::clone(&shared))),
            Clock::new(1000),
            AppOptions { onboarding_completed: Some(true), ..AppOptions::default() },
        );
        let _ = app.render_frame(80, 24);
        app.on_key("f", &KeyFlags::CTRL);
        app.on_key("foundme", &KeyFlags::default());
        assert_eq!(app.transcript_search().matches().len(), 0);

        // Append text to the SAME streaming tail line (structureRevision and line_count stay identical!).
        *shared.lock().unwrap() = Arc::new(json!({
            "sessionId": "sess-stream",
            "structureRevision": 1,
            "items": [{ "id": "m1", "kind": "user", "text": "hello" }],
            "streamingTail": { "id": "s1", "kind": "assistant", "streaming": true, "text": "working foundme" }
        }));
        let (grid, _) = app.render_frame(80, 24);
        assert_eq!(app.transcript_search().matches().len(), 1, "same-line streaming tail append must refresh search corpus");
        assert_eq!(app.transcript_search().counter_label(), "1/1");
        let any_active_bg = (0..grid.height).any(|y| grid.row(y).iter().any(|c| c.style.bg == Color::Literal(ACTIVE_MATCH_BG)));
        assert!(any_active_bg, "newly streamed match must highlight immediately");
    }

    #[test]
    fn paint_bar_clips_to_width_and_scroll_offset_accounts_for_vp_top_bar() {
        let mut search = TranscriptSearch::new();
        search.open();
        let lines: Vec<String> = (0..20).map(|i| if i == 5 { "target match line".to_owned() } else { format!("line {i}") }).collect();
        search.sync_corpus(key(1, lines.len()), lines.iter().map(String::as_str));
        search.set_query("target");

        // Paint bar with width smaller than grid.width so rightmost scrollbar column is preserved.
        let mut grid = Grid::new(24, 3);
        let scrollbar_style = Style { fg: Color::Literal(Rgb::new(100, 110, 120)), ..Style::default() };
        Painter::new(&mut grid).line(23, 0, "┃", scrollbar_style);
        search.paint_bar(&mut grid, 0, 23);
        assert_eq!(grid.row(0)[23].symbol.as_str(), "┃", "paint_bar must not overwrite columns >= width");
        assert_eq!(grid.row(0)[23].style, scrollbar_style);

        // With view_rows == 2, row 0 (vp_top) is the Find bar and row 1 is the only visible row;
        // active match at line 5 must land at top == 4 (scroll_offset == 18 - 4 == 14) so line 5 sits on row 1.
        assert_eq!(search.scroll_offset_for_active(20, 2), Some(14));
    }
}
