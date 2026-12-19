use super::common::*;
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Content,
    Files,
    Count,
}

#[derive(Clone)]
pub(super) struct Hit {
    pub(super) path: AbsPath,
    pub(super) line: u64,
    pub(super) text: String,
    /// What the line adds to its file's count ([`SearchMatch::count`]).
    pub(super) count: u64,
}

/// grep-pattern-fanout.mjs `candidateMatchTexts`: the text after every `:<digits>:` of an output line, each a
/// possible split of `path:line:text`; the whole line when there is none.
fn candidate_match_texts(line: &str) -> Vec<&str> {
    static SPLIT: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r":([0-9]+):").expect("a fixed pattern"));
    let mut out = Vec::new();
    let mut at = 0;
    // `re.lastIndex = hit.index + 1`: overlapping splits are all tried.
    while let Some(hit) = SPLIT.find_at(line, at) {
        out.push(&line[hit.end()..]);
        at = hit.start() + 1;
    }
    if out.is_empty() {
        out.push(line);
    }
    out
}

/// grep-pattern-fanout.mjs `attributeCombinedLines`: each output line goes to every pattern whose JavaScript regex
/// matches its text; a line none matches (the regex dialects differ, or the 500-column clip cut the match off) is
/// residual. `None` when the line's possible splits disagree on a pattern (`ambiguous`).
pub(super) fn attribute_combined(lines: &[String], regexes: &[easyhub_js::JsRegex]) -> Option<(Vec<Vec<usize>>, Vec<usize>)> {
    let mut by_pattern = vec![Vec::new(); regexes.len()];
    let mut residual = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let texts = candidate_match_texts(line);
        let mut hit_any = false;
        for (i, re) in regexes.iter().enumerate() {
            let matched = re.is_match(texts[0]);
            if texts[1..].iter().any(|t| re.is_match(t) != matched) {
                return None;
            }
            if matched {
                by_pattern[i].push(index);
                hit_any = true;
            }
        }
        if !hit_any {
            residual.push(index);
        }
    }
    Some((by_pattern, residual))
}

/// grep-request.mjs `resolveGrepRequest`: the non-empty patterns in NFC (`normalizeSearchPattern`), each once
/// (`uniqueStrings`), at most the first 10 (`capGrepPatterns`, `GREP_PATTERN_ARRAY_CAP`); past 10 the answer opens with
/// `[capped at 10 of N patterns]` (search-input-helpers.mjs `capPatternList`).
pub(super) fn pattern_list(requested: &[String]) -> (Vec<String>, String) {
    use unicode_normalization::UnicodeNormalization;
    const CAP: usize = 10;
    let mut list: Vec<String> = Vec::new();
    for p in requested.iter().filter(|p| !p.is_empty()).map(|p| p.nfc().collect::<String>()) {
        if !list.contains(&p) {
            list.push(p);
        }
    }
    let total = list.len();
    if total <= CAP {
        return (list, String::new());
    }
    list.truncate(CAP);
    (list, format!("[capped at {CAP} of {total} patterns]\n"))
}

/// ripgrep's `-e p1 -e p2 …`: one regex, a line kept when any pattern matches it.
pub(super) fn combined_regex(patterns: &[String]) -> String {
    patterns.iter().map(|p| format!("(?:{p})")).collect::<Vec<_>>().join("|")
}

pub(super) fn escape_glob(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if matches!(c, '*' | '?' | '[' | ']' | '{' | '}' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Path prefix for grep results: the search path as given (`./` for the cwd).
fn grep_display_root(raw: &str, root: &AbsPath, cwd: &AbsPath) -> String {
    let given = raw.trim().replace('\\', "/");
    let under_cwd = Path::new(raw.trim()).is_absolute().then(|| root.as_path().strip_prefix(cwd.as_path()).ok().map(fwd)).flatten();
    let shown = match under_cwd {
        Some(rel) if rel.is_empty() => ".".to_owned(),
        Some(rel) => rel,
        None => given,
    };
    shown.trim_end_matches('/').trim_start_matches("./").to_owned().pipe_dot()
}

trait PipeDot {
    fn pipe_dot(self) -> String;
}
impl PipeDot for String {
    fn pipe_dot(self) -> String {
        if self.is_empty() { ".".to_owned() } else { self }
    }
}

/// A combined scan's or a prefilter's failure declines it, as Node's callers catch it (`streamCombinedLines`,
/// `fanoutPrefilterCandidates`, `runCombinedPathFanout`); a cancel ends the call, and so does a refusal at admission: the
/// search never started, the budget is spent waiting, and another strategy would be a second search on no budget. (Node
/// swallowed it and ran the per-pattern greps; that is a decided departure, listed in `departures.json`.)
pub(super) fn declined_on_failure<T>(outcome: Result<T, ToolError>) -> Result<Option<T>, ToolError> {
    match outcome {
        Ok(value) => Ok(Some(value)),
        Err(e) if matches!(e.code, ToolErrorCode::Cancelled) || refused_with(&e).is_some_and(|reason| reason.starts_with(BROAD_REFUSALS[0])) => Err(e),
        Err(_) => Ok(None),
    }
}

pub(super) struct Scanned {
    pub(super) hits: Vec<Hit>,
    pub(super) complete: bool,
    pub(super) timed_out: bool,
    pub(super) scan_errors: usize,
    pub(super) binary_skipped: usize,
    pub(super) binary_matched: Option<String>,
    pub(super) error: String,
    pub(super) single_file: bool,
    pub(super) bad_pattern: bool,
}

/// The deadline can expire while waiting for a producer, not only while scanning.
const TIMEOUT_WARNING: &str = "\n[warning] search deadline reached; partial results shown.";

/// grep-output.mjs `grepPartialWarning` for an incomplete scan: a timed-out one, else one with files it could not read.
/// Their count reaches it as `rgStderr` only through a windowed stream (native-search-client.mjs:888-892,
/// `runRgWindowedLines`); `runRg`'s answer (an unlimited listing, a file list, counts) carries none
/// (native-search-runner.mjs:39-44). Node keeps the first 300 characters of `rgStderr`, which this count never reaches.
pub(super) fn partial_warning(timed_out: bool, scan_errors: usize, streamed: bool) -> String {
    if timed_out || scan_errors == 0 {
        return TIMEOUT_WARNING.to_owned();
    }
    if !streamed {
        return "\n[warning] rg exit 2 (partial results)".to_owned();
    }
    format!("\n[warning] rg exit 2 (partial results): {scan_errors} file(s) could not be read (permission or I/O error); matches from those files are missing")
}

static CONTEXT_HEADER: std::sync::LazyLock<regex::Regex> =
    std::sync::LazyLock::new(|| regex::Regex::new(r"^# ([^\n\r\u{2028}\u{2029}]+):([0-9]+) \[lines ([0-9]+)-([0-9]+)\]$").expect("a fixed pattern"));
static MATCH_PREFIX: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r":([0-9]+):|-([0-9]+)-").expect("a fixed pattern"));

/// Node `splitGrepLinePrefix` of a match line: its path and line number when the first
/// `:N:`/`-N-` marker (past a drive letter) is a match marker.
fn match_line_key(line: &str) -> Option<String> {
    let from = if line.len() >= 2 && line.as_bytes()[0].is_ascii_alphabetic() && line.as_bytes()[1] == b':' { 2 } else { 0 };
    let marker = MATCH_PREFIX.captures(&line[from..])?;
    let end = from + marker.get(0)?.start();
    // Only a `:N:` marker is a match line; `-N-` is a context line.
    let number = marker.get(1)?.as_str().parse::<u64>().ok()?;
    (end > 0).then(|| format!("{}\0{number}", &line[..end]))
}

/// Node `dedupeFanoutMatchLines`: drops a numbered match line or a whole context block (keyed by
/// its header's path and match line) an earlier pattern's section already showed. When every match
/// in a section was already shown above, keeps a summary line so the pattern does not vanish.
pub(super) fn dedupe_fanout_match_lines(body: &str, seen: &mut std::collections::HashSet<String>) -> String {
    if body.starts_with("Error:") {
        return body.to_owned();
    }
    let lines: Vec<&str> = body.split('\n').collect();
    let mut out = Vec::with_capacity(lines.len());
    let (mut kept, mut dropped) = (0usize, 0usize);
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let header = CONTEXT_HEADER.captures(line).and_then(|c| {
            let n = |k: usize| c.get(k)?.as_str().parse::<u64>().ok();
            let (at, start, end) = (n(2)?, n(3)?, n(4)?);
            (start >= 1 && end >= start && (start..=end).contains(&at)).then(|| (format!("{}\0{at}", &c[1]), end - start + 1))
        });
        if let Some((key, rows)) = header {
            let duplicate = !seen.insert(key);
            if duplicate {
                dropped += 1;
            } else {
                kept += 1;
                out.push(line);
            }
            for _ in 0..rows {
                if i + 1 >= lines.len() {
                    break;
                }
                i += 1;
                if !duplicate {
                    out.push(lines[i]);
                }
            }
            i += 1;
            continue;
        }
        if let Some(key) = match_line_key(line) {
            if !seen.insert(key) {
                dropped += 1;
                i += 1;
                continue;
            }
            kept += 1;
        }
        out.push(line);
        i += 1;
    }
    if kept == 0 && dropped > 0 {
        let mut summary = format!("({dropped} match{}, shown above)", if dropped == 1 { "" } else { "es" });
        for line in out {
            if line.starts_with('[') {
                summary.push('\n');
                summary.push_str(line);
            }
        }
        return summary;
    }
    out.join("\n")
}

/// The axis of a grep fan-out (Node `formatGrepFanoutSections`' `dimension`).
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Fanout {
    Pattern,
    Path,
}

/// Node `formatGrepFanoutSections`: `# grep pattern:"x"` (or `# grep <path>`) sections; the patterns or paths that
/// matched nothing named in one closing `(no matches) patterns=[…]` / `paths=[…]` line (bare when all missed); for
/// patterns, one missing path answered once.
pub(super) fn fanout_sections(dimension: Fanout, patterns: &[String], bodies: &[String]) -> String {
    const MISSING: &str = "Error: path does not exist:";
    let by_pattern = dimension == Fanout::Pattern;
    if by_pattern && bodies.len() > 1 && bodies[0].starts_with(MISSING) && bodies.iter().all(|b| *b == bodies[0]) {
        return bodies[0].clone();
    }
    let mut parts = Vec::new();
    let (mut missed, mut partial_missed) = (Vec::new(), Vec::new());
    let mut i = 0;
    while i < patterns.len() {
        let body = &bodies[i];
        let item = if by_pattern { patterns[i].clone() } else { super::super::patch_guard::normalize_output_path(&patterns[i]) };
        if by_pattern && body.starts_with(MISSING) {
            let mut grouped = vec![patterns[i].clone()];
            while i + 1 < patterns.len() && bodies[i + 1] == *body {
                i += 1;
                grouped.push(patterns[i].clone());
            }
            let label = if grouped.len() > 1 {
                format!("patterns:{}", serde_json::to_string(&grouped).unwrap_or_default())
            } else {
                format!("pattern:{}", serde_json::to_string(&grouped[0]).unwrap_or_default())
            };
            parts.push(format!("# grep {label}\n{body}"));
        } else if *body == no_matches(true) {
            missed.push(item);
        } else if *body == no_matches(false) {
            partial_missed.push(item);
        } else if !body.trim().is_empty() {
            let label = if by_pattern { format!("pattern:{}", serde_json::to_string(&item).unwrap_or_default()) } else { item };
            parts.push(format!("# grep {label}\n{body}"));
        }
        i += 1;
    }
    let plural = if by_pattern { "patterns" } else { "paths" };
    for (items, complete) in [(missed, true), (partial_missed, false)] {
        if items.is_empty() {
            continue;
        }
        let scope = if items.len() == patterns.len() { String::new() } else { format!(" {plural}={}", serde_json::to_string(&items).unwrap_or_default()) };
        parts.push(format!("{}{scope}", no_matches(complete)));
    }
    parts.join("\n\n")
}

pub(super) fn paging_notice(shown: usize, total: usize, complete: bool, offset: usize, next: usize) -> String {
    if shown == 0 {
        return if complete {
            format!("[0 of {total} shown; offset:{offset} past end]")
        } else {
            format!("[0 shown, results partial; offset:{offset} beyond streamed window; narrow path/glob/pattern]")
        };
    }
    let count = if complete { format!("{shown} of {total} shown") } else { format!("{shown} shown, more exist") };
    format!("\n[{count}; offset:{next} for the rest]")
}

pub(super) fn no_matches(complete: bool) -> String {
    format!("(no matches{})", if complete { "" } else { " in partial results" })
}

pub(super) fn mode_of(args: &JsonValue) -> Mode {
    match arg_str(args, "mode") {
        Some("files") => Mode::Files,
        Some("count") => Mode::Count,
        _ => Mode::Content,
    }
}

/// arg-guard.mjs `hasUnsupportedRipgrepRegex`: a lookaround or a backreference.
pub(super) static UNSUPPORTED_REGEX: std::sync::LazyLock<regex::Regex> =
    std::sync::LazyLock::new(|| regex::Regex::new(r"\(\?(?:[=!]|<[=!])|\\[1-9]").expect("a fixed pattern"));

/// Explicit opt-in multiline mode (`multiline: true`).
pub(super) fn multiline_mode(args: &JsonValue) -> bool {
    arg_bool(args, "multiline")
}

/// Whether `pattern` contains a literal newline or an unescaped `\n` escape.
pub(super) fn has_regex_newline(pattern: &str) -> bool {
    let bytes = pattern.as_bytes();
    bytes.contains(&b'\n') || bytes.iter().enumerate().any(|(at, &b)| b == b'n' && bytes[..at].iter().rev().take_while(|&&c| c == b'\\').count() % 2 == 1)
}

/// A root's hits under the names grep shows: a file's path from the cwd, a folder's hits under the folder as given.
pub(super) fn label_hits(ctx: &ToolContext, raw: &str, is_file: bool, hits: Vec<Hit>) -> Result<Vec<(String, Hit)>, ToolError> {
    let abs = resolve_path(&ctx.cwd, raw)?;
    let prefix = grep_display_root(raw, &abs, &ctx.cwd);
    Ok(hits
        .into_iter()
        .map(|h| {
            let label = if is_file { display_path(h.path.as_path(), &ctx.cwd) } else { format!("{prefix}/{}", display_under(h.path.as_path(), abs.as_path())) };
            (label, h)
        })
        .collect())
}

/// One grep's hits over its roots: whether the scan finished, the roots' errors (`all_bad`: every one a refused
/// pattern), and whether the one root is a file.
pub(super) struct Collected {
    pub(super) all: Vec<(String, Hit)>,
    pub(super) complete: bool,
    /// A root's scan reached its soft deadline.
    pub(super) timed_out: bool,
    /// Files the roots' scans could not read.
    pub(super) scan_errors: usize,
    pub(super) binary_skipped: usize,
    pub(super) binary_matched: Vec<String>,
    pub(super) errors: Vec<String>,
    pub(super) single: bool,
    pub(super) all_bad: bool,
}

pub(super) fn sort_hits(all: &mut Vec<(String, Hit)>, mode: Mode) {
    if mode == Mode::Count {
        // Display paths can be lossy (including Unix backslashes). The absolute path still identifies the file.
        all.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.path.as_path().cmp(b.1.path.as_path())));
        all.dedup_by(|a, b| a.0 == b.0 && a.1.path == b.1.path);
    } else {
        all.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.line.cmp(&b.1.line)));
        all.dedup_by(|a, b| a.0 == b.0 && a.1.line == b.1.line);
    }
}
