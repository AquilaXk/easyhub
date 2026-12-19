use super::common::*;
use super::grep_format::*;
use super::*;

/// What one section's rendering delivered: its text, how many whole results, and where the next begins when the byte
/// cap or the result limit cut it (`None`: nothing was left behind). `oversize`: its first result alone passes the cap,
/// so none is shown; it is named, and `next` is the result after it.
pub(super) struct Paged {
    pub(super) text: String,
    pub(super) next: Option<usize>,
    pub(super) delivered: usize,
    pub(super) oversize: bool,
    /// The byte cap, not the result limit, left `next` behind.
    pub(super) by_cap: bool,
}

impl Paged {
    /// An answer with no results of its own (an error): nothing delivered, nothing left.
    pub(super) fn whole(text: String) -> Self {
        Self { text, next: None, delivered: 0, oversize: false, by_cap: false }
    }

    /// A page of `window` over `available` results after its offset, rendered as the window gave it: the results it
    /// delivered, and the offset of the first one the limit left behind.
    pub(super) fn of(text: String, window: &Window, available: usize) -> Self {
        let delivered = available.min(window.limit);
        let next = (available > window.limit).then(|| window.offset + window.limit);
        Self { text, next, delivered, oversize: false, by_cap: false }
    }
}

/// `path` and line of a rendered result's first line (`# path:line [lines a-b]` or `path:line:text`).
pub(super) fn unit_location(first: &str) -> Option<(String, u64)> {
    static LOCATION: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"^(?:# )?(.+?):([0-9]+)(?:[: ]|$)").expect("a fixed pattern"));
    let found = LOCATION.captures(first)?;
    Some((found[1].to_owned(), found[2].parse().ok()?))
}

/// What an [`oversize_notice`] says of the result, before the cap it passes.
pub(super) const OVERSIZE_MARK: &str = "alone is larger than the";

/// The answer when the first result after the offset is larger than the cap by itself: it is named, and read directly. A
/// section of a compound answer goes on after it with its cursor.
pub(in crate::fs) fn oversize_notice(cap: usize, offset: usize, first: &str, at: Option<(String, u64)>) -> String {
    let shown: String = first.chars().take(160).collect();
    let read = at
        .map(|(path, line)| format!(" Read it with read {}.", serde_json::json!({ "file_path": path, "offset": line.saturating_sub(3).max(1), "limit": 9 })))
        .unwrap_or_default();
    format!("[result {offset} {OVERSIZE_MARK} {} response limit, so none is shown here: {shown}…]{read}", format_cap_size(cap))
}

/// One call's page: `limit` (`usize::MAX` for none) and `offset` count matches, files or count rows; `context` is the
/// explicit radius (none is the automatic window, 0 bare match lines).
#[derive(Clone, Copy)]
pub(super) struct Window {
    pub(super) limit: usize,
    pub(super) offset: usize,
    pub(super) context: Option<u64>,
    /// `-i`: the anchors' branch ranking matches case-insensitively, as the scan did.
    pub(super) case_insensitive: bool,
    /// Explicit positive limit that was clamped to `GREP_CONTEXT_LIMIT_MAX` in context mode.
    pub(super) clamped_from: Option<usize>,
}

impl Window {
    pub(super) fn of(args: &JsonValue, mode: Mode) -> Self {
        let offset = arg_u64(args, "offset").unwrap_or(0) as usize;
        // `GREP_CONTEXT_MAX`.
        let context = arg_u64(args, "context").map(|c| c.min(200));
        let with_context = mode == Mode::Content && context != Some(0) && args.get(BARE_CONTENT).is_none();
        let (limit, clamped_from) = match arg_u64(args, "limit") {
            Some(0) => (usize::MAX, None),
            Some(n) if with_context && (n as usize) > GREP_CONTEXT_LIMIT_MAX => (GREP_CONTEXT_LIMIT_MAX, Some(n as usize)),
            Some(n) => (n as usize, None),
            None => (env_default_limit("EASYHUB_GREP_DEFAULT_HEAD_LIMIT", GREP_DEFAULT_LIMIT), None),
        };
        Self { limit, offset, context, case_insensitive: args.get("-i") == Some(&JsonValue::Bool(true)), clamped_from }
    }

    /// search-grep-tool.mjs:431 `anchorCap`: the matches the adaptive renderer is fed, `min(4000, max(200, offset +
    /// limit + 4))`, 4000 when unlimited.
    pub(super) fn anchor_cap(&self) -> usize {
        if self.limit == usize::MAX {
            return 4000;
        }
        self.offset.saturating_add(self.limit).saturating_add(4).clamp(200, 4000)
    }

    /// What one path's scan keeps (the native server's `collect_until`, `limit + offset + 1`): the anchor stream past
    /// its cap, a limited bare listing past its page (`runRgWindowedLines`); an unlimited listing, a file list and
    /// counts read every hit (`runRg`).
    pub(super) fn stream_bound(&self, mode: Mode) -> Option<usize> {
        match mode {
            Mode::Content if self.context != Some(0) => Some(self.anchor_cap() + 1),
            Mode::Content if self.limit != usize::MAX => Some(self.offset.saturating_add(self.limit).saturating_add(1)),
            _ => None,
        }
    }
}

/// Whether a section's hits are a stream one path's scan cut at its window (the single-path grep), or every hit of a
/// combined scan that finished inside its cap (`runCombinedPathFanout`, whose bodies pass `totalKnown: true`).
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Totals {
    Streamed,
    Combined,
}

#[derive(Clone, Copy)]
pub(super) struct Shape {
    pub(super) mode: Mode,
    /// A file operand's bare lines carry no path (`filenameOmitted`).
    pub(super) single: bool,
    /// A section of a several-pattern answer: bare lines keep their path, ungrouped.
    pub(super) fanout: bool,
    /// The scan finished (no deadline).
    pub(super) complete: bool,
    pub(super) totals: Totals,
}

pub(super) struct PageRender<'a> {
    pub(super) all: &'a [(String, Hit)],
    pub(super) errors: &'a [String],
    pub(super) shape: Shape,
    pub(super) pattern: &'a str,
    pub(super) budget: usize,
    pub(super) partial: &'a str,
    pub(super) binary_matched: &'a [String],
    pub(super) binary_note: &'a str,
    /// A file list's rows in the order it shows them ([`file_rows`]), ordered once for every rendering of the page.
    pub(super) files: Option<Vec<&'a str>>,
}

impl PageRender<'_> {
    pub(super) async fn compose(&self, io: GrepIo<'_>, window: Window, prefix: bool) -> Result<(String, Option<usize>), ToolError> {
        let (mut text, trimmed_to) = if self.all.is_empty() && !self.binary_matched.is_empty() {
            (self.binary_matched.iter().map(|p| format!("{p}: binary file matches (text:true searches binary files)")).collect::<Vec<_>>().join("\n"), None)
        } else {
            let (mut rendered, trimmed_to) = match &self.files {
                Some(rows) => (files_body(rows, &window, self.shape), None),
                None => render(io, self.all, &window, self.shape, self.pattern, self.budget, prefix).await?,
            };
            for p in self.binary_matched {
                rendered.push_str(&format!("\n{p}: binary file matches (text:true searches binary files)"));
            }
            (rendered, trimmed_to)
        };
        for e in self.errors {
            text.push('\n');
            text.push_str(e);
        }
        text.push_str(self.partial);
        text.push_str(self.binary_note);
        Ok((text, trimmed_to))
    }
}

pub(super) async fn render(
    io: GrepIo<'_>,
    all: &[(String, Hit)],
    window: &Window,
    shape: Shape,
    pattern: &str,
    budget: usize,
    prefix: bool,
) -> Result<(String, Option<usize>), ToolError> {
    Ok(match shape.mode {
        Mode::Files => (files_body(&file_rows(io.0, all, shape).await?, window, shape), None),
        Mode::Count => (count_body(all, window, shape.complete), None),
        Mode::Content if window.context != Some(0) => adaptive_body(io, all, window, shape, pattern, budget, prefix).await?,
        Mode::Content => (bare_body(all, window, shape), None),
    })
}

/// `runAdaptiveContextGrep`: the anchors after the stream's cap, whose total is known only when the stream ended inside
/// it; warns only when the requested page goes past the cap.
pub(super) async fn adaptive_body(
    io: GrepIo<'_>,
    all: &[(String, Hit)],
    window: &Window,
    shape: Shape,
    pattern: &str,
    budget: usize,
    prefix: bool,
) -> Result<(String, Option<usize>), ToolError> {
    let cap = match shape.totals {
        Totals::Streamed => window.anchor_cap(),
        Totals::Combined => usize::MAX,
    };
    let known = shape.complete && all.len() <= cap;
    let anchors = &all[..all.len().min(cap)];
    let matches = anchors.iter().map(|(label, h)| super::super::grep_context::Match { label, path: &h.path, line: h.line, text: h.text.clone() }).collect();
    let mut suffix = String::new();
    if let Some(requested) = window.clamped_from
        && window.limit == GREP_CONTEXT_LIMIT_MAX
        && (!known || all.len() > window.offset.saturating_add(window.limit))
    {
        suffix.push_str(&format!("\n[limit clamped from {requested} to {GREP_CONTEXT_LIMIT_MAX} in context mode]"));
    }
    if shape.complete && !known && (window.limit == usize::MAX || window.offset.saturating_add(window.limit) > cap) {
        suffix.push_str(&format!("\n[warning] anchor output capped at {cap} matches; results partial — narrow path/glob/pattern for the full match set."));
    }
    let expanded = super::super::grep_context::expand(
        io,
        matches,
        super::super::grep_context::ExpandSpec {
            pattern,
            case_insensitive: window.case_insensitive,
            offset: window.offset,
            limit: window.limit,
            known,
            requested: window.context.unwrap_or(0),
            char_budget: budget.saturating_sub(suffix.len()),
            prefix,
        },
    )
    .await?;
    let mut out = if expanded.text.is_empty() { no_matches(known) } else { expanded.text };
    out.push_str(&suffix);
    Ok((out, expanded.trimmed_to))
}

/// `formatGrepOutput`'s page: the rows after `offset`, at most `limit`, with the paging line when rows remain or the
/// total is unknown (`total` is `offset` plus the rows after it).
pub(super) fn page_rows<'a, T>(rows: &'a [T], window: &Window, known: bool) -> (&'a [T], String) {
    let after = rows.get(window.offset..).unwrap_or(&[]);
    let page = &after[..after.len().min(window.limit)];
    let remaining = after.len() - page.len();
    let notice = if remaining > 0 || !known {
        paging_notice(page.len(), window.offset + after.len(), known, window.offset, window.offset + page.len())
    } else {
        String::new()
    };
    (page, notice)
}

/// Bare match lines (`context: 0`): a streamed listing with a limit stopped one match past its page, so it knows its
/// total only when it ended inside the page.
pub(super) fn bare_body(all: &[(String, Hit)], window: &Window, shape: Shape) -> String {
    let after = all.get(window.offset..).unwrap_or(&[]);
    let known = shape.complete && (shape.totals == Totals::Combined || window.limit == usize::MAX || after.len() <= window.limit);
    let page = &after[..after.len().min(window.limit)];
    let mut out = if shape.fanout {
        page.iter().map(|(label, h)| format!("{label}:{}:{}", h.line, h.text)).collect::<Vec<_>>().join("\n")
    } else {
        bare_content(page, shape.single)
    };
    if after.len() > page.len() || !known {
        out.push_str(&paging_notice(page.len(), window.offset + after.len(), known, window.offset, window.offset + page.len()));
    }
    empty_page(out, known, shape.totals)
}

/// An empty page is a no-match answer on its own (`grepEmptyBody`); a combined scan's section body stays empty
/// (`combinedPathBody` / `combinedPatternBody` return `formatGrepOutput`'s text as it is), so the section is left out.
pub(super) fn empty_page(out: String, known: bool, totals: Totals) -> String {
    if out.is_empty() && totals == Totals::Streamed { no_matches(known) } else { out }
}

/// A file list's rows: one per file; on its own, newest first with the path breaking ties and files whose stat failed
/// last in path order (`orderFileListLines`); in a combined scan, in scan order. A file whose count comes to 0 is not
/// listed: grep-printer's summary printer (`PathWithMatch`) writes a path only when its first match counts (see
/// [`count_body`]). The mtimes are read [`STATS_AHEAD`] at a time, in the list's order.
pub(super) async fn file_rows<'a>(ctx: &ToolContext, all: &'a [(String, Hit)], shape: Shape) -> Result<Vec<&'a str>, ToolError> {
    use futures::StreamExt as _;
    let mut files: Vec<(&str, &AbsPath, u64)> = Vec::new();
    for (label, h) in all {
        match files.last_mut() {
            Some(f) if f.0 == label.as_str() => f.2 += h.count,
            _ => files.push((label, &h.path, h.count)),
        }
    }
    files.retain(|f| f.2 > 0);
    if shape.totals != Totals::Streamed || files.len() <= 1 {
        return Ok(files.into_iter().map(|(l, _, _)| l).collect());
    }
    let code_units = |a: &str, b: &str| a.encode_utf16().cmp(b.encode_utf16());
    let mut statted = Vec::new();
    let mut unstatted = Vec::new();
    let cache = super::super::common::FollowCache::new(&ctx.cwd);
    let stamps: Vec<_> = files
        .into_iter()
        .map(|(label, path, _)| {
            let cache = std::sync::Arc::clone(&cache);
            async move { (label, mtime_millis(ctx, &cache, path).await) }
        })
        .collect();
    let mut stamped = futures::stream::iter(stamps).buffered(STATS_AHEAD);
    while let Some((label, stamp)) = stamped.next().await {
        if ctx.cancel.is_cancelled() {
            return Err(cancelled());
        }
        match stamp {
            Some(ms) => statted.push((label, ms)),
            None => unstatted.push(label),
        }
    }
    statted.sort_by(|a, b| b.1.cmp(&a.1).then(code_units(a.0, b.0)));
    unstatted.sort_by(|a, b| code_units(a, b));
    Ok(statted.into_iter().map(|(l, _)| l).chain(unstatted).collect())
}

/// A file list's page of `rows` ([`file_rows`]).
pub(super) fn files_body(rows: &[&str], window: &Window, shape: Shape) -> String {
    let (page, notice) = page_rows(rows, window, shape.complete);
    empty_page(format!("{}{notice}", page.join("\n")), shape.complete, shape.totals)
}

/// `path:count` rows in path order (code units), each file's count its lines' ([`Hit::count`]), the summary counting
/// all matched rows; with no row the summary alone. A file whose count comes to 0 has no row, as grep-printer's summary
/// printer leaves it out (serve_search/matching.rs `exclude_zero(true)`): a multi-line match whose recount, at most
/// 128 bytes past it, finds nothing.
pub(super) fn count_body(all: &[(String, Hit)], window: &Window, complete: bool) -> String {
    let mut rows: Vec<(&str, u64)> = all.iter().filter(|(_, h)| h.count > 0).map(|(label, h)| (label.as_str(), h.count)).collect();
    rows.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
    let (page, notice) = page_rows(&rows, window, complete);
    let total: u64 = rows.iter().map(|(_, n)| n).sum();
    let files = rows.len();
    format!(
        "{}{notice}\n[total {total} match{} across {files} file{}]",
        page.iter().map(|(p, n)| format!("{p}:{n}")).collect::<Vec<_>>().join("\n"),
        if total == 1 { "" } else { "es" },
        if files == 1 { "" } else { "s" }
    )
}

pub(super) fn bare_content(page: &[(String, Hit)], single: bool) -> String {
    if single {
        return page.iter().map(|(_, h)| format!("{}:{}", h.line, h.text)).collect::<Vec<_>>().join("\n");
    }
    let mut groups: Vec<(&str, Vec<&Hit>)> = Vec::new();
    for (label, h) in page {
        match groups.last_mut() {
            Some((l, v)) if *l == label.as_str() => v.push(h),
            _ => groups.push((label.as_str(), vec![h])),
        }
    }
    let mut out = Vec::new();
    for (label, hits) in groups {
        out.push(if hits.len() == 1 { label.to_owned() } else { format!("{label} ({} hits)", hits.len()) });
        for h in hits {
            out.push(format!("  {}: {}", h.line, h.text));
        }
    }
    out.join("\n")
}

#[cfg(test)]
mod count_rows {
    use super::*;

    /// A file whose lines count 0 in all (multi-line matches whose recount found nothing) has no row, as grep-printer's
    /// summary printer leaves it out (`exclude_zero(true)`); the summary counts the rows shown.
    #[test]
    pub(super) fn a_file_counting_zero_has_no_row() {
        let path = AbsPath::new(if cfg!(windows) { "C:\\a" } else { "/a" }).expect("an absolute path");
        let hit = |count| Hit { path: path.clone(), line: 1, text: String::new(), count };
        let all = vec![("./a.ts".to_owned(), hit(2)), ("./b.ts".to_owned(), hit(0))];
        let window = Window { limit: usize::MAX, offset: 0, context: None, case_insensitive: false, clamped_from: None };
        assert_eq!(count_body(&all, &window, true), "./a.ts:2\n[total 2 matches across 1 file]");
    }

    #[test]
    pub(super) fn count_rows_keep_distinct_files_with_the_same_display_label() {
        let root = AbsPath::new(if cfg!(windows) { "C:\\a" } else { "/a" }).expect("an absolute path");
        let row = |file, count| ("./same.ts".to_owned(), Hit { path: root.join(file), line: 0, text: String::new(), count });
        let mut all = vec![row("b.ts", 3), row("a.ts", 2), row("a.ts", 2)];
        sort_hits(&mut all, Mode::Count);
        let window = Window { limit: usize::MAX, offset: 0, context: None, case_insensitive: false, clamped_from: None };
        assert_eq!(count_body(&all, &window, true), "./same.ts:2\n./same.ts:3\n[total 5 matches across 2 files]");
    }
}
