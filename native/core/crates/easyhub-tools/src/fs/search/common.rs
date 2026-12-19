use super::*;

pub(super) type GrepIo<'a> = (&'a ToolContext, &'a mut SourceCache);
pub(super) const GLOB_SPEC: &str = include_str!("../specs/glob.json");
pub(super) const FIND_SPEC: &str = include_str!("../specs/find.json");
pub(super) const GREP_SPEC: &str = include_str!("../specs/grep.json");

pub(super) const GLOB_DEFAULT_LIMIT: usize = 100;
pub(super) const GLOB_MAX_PATTERNS: usize = 10;
pub(in crate::fs) const GLOB_ACCUM_CAP: usize = 50_000;
pub(super) const FIND_DEFAULT_LIMIT: usize = 25;
pub(super) const FIND_UNLIMITED_CAP: usize = 1_000;
pub(super) const GREP_DEFAULT_LIMIT: usize = 250;
/// `GREP_CTX_HEAD_LIMIT_MAX`: the match blocks one content-mode page may hold.
pub(super) const GREP_CONTEXT_LIMIT_MAX: usize = 40;
/// The content matches one path's scan keeps at most.
pub(super) const CONTENT_MATCH_CAP: usize = 200_000;
/// `PUBLIC_PATH_BATCH_LIMIT`: the scopes one grep `path` array may name.
pub(super) const GREP_PATH_BATCH_LIMIT: usize = 10;
/// Node's search server refusing a request its full queue cannot take (serve_search/server.rs:370-383), which its client
/// throws (`NATIVE_SEARCH_ERROR`, native-search-client.mjs:869-871) and the tools answer as their failure: grep's and
/// find's `Error: native search queue saturated` (search-grep-tool.mjs:679), glob's group failure
/// `rg failed for <root>: …` (search-glob-tool.mjs:287-298).
const SATURATED: &str = "native search queue saturated";

/// What Node's client throws for a request whose server it ended, twice, for a search that did not stop within the
/// cancel grace (`_teardown` and `processFailure`, native-search-client.mjs:86-100 and :204-226; the watchdog's error,
/// :501-520), which the tools answer as they answer a full queue (recorded: search-cancel-stalled).
const STALLED_PREFIX: &str = "native search server exited (cancellation grace expired; NATIVE_SEARCH_CANCEL_STALLED: ";

/// The reason a search was refused with, as Node's client words it; `None` for any other failure.
pub(super) fn refusal_reason(kind: &FsErrorKind) -> Option<String> {
    match kind {
        FsErrorKind::Saturated => Some(SATURATED.to_owned()),
        FsErrorKind::CancelStalled { search, grace_ms } => {
            Some(format!("{STALLED_PREFIX}native {search} search did not stop within {grace_ms}ms after cancellation)"))
        }
        _ => None,
    }
}

/// A refused search as the tools answer it: `Error: <reason>`, a failure.
pub(super) fn refusal(reason: String) -> ToolError {
    let text = format!("Error: {reason}");
    fail(ToolErrorCode::Failed { reason }, text)
}

/// Broad-search refusal prefixes: admission expiry names the wait; expiry after admission names the remaining
/// budget, which also covers producer waiting. The tools answer both as they answer a full queue ([`broad_search`]).
pub(super) const BROAD_REFUSALS: [&str; 4] =
    ["broad search not started: ", "native file inventory search exceeded its ", "native fuzzy search exceeded its ", "native content search exceeded its "];

/// The reason of a refusal ([`refusal`]).
pub(super) fn refused_with(error: &ToolError) -> Option<&str> {
    match &error.code {
        ToolErrorCode::Failed { reason }
            if reason == SATURATED || reason.starts_with(STALLED_PREFIX) || BROAD_REFUSALS.iter().any(|p| reason.starts_with(p)) =>
        {
            Some(reason)
        }
        _ => None,
    }
}

/// path-utils.mjs `normalizeCompactSurfaceArgs` and `promoteSharedSearchAliases`: the legacy spellings the compact
/// surface still receives. `head_limit` is the `limit` (and wins over it); with `path_aliases` a missing `path` is the
/// first present `root`/`directory`/`dir`.
pub(super) fn promote_legacy_args(mut args: JsonValue, path_aliases: bool) -> JsonValue {
    let Some(map) = args.as_object_mut() else { return args };
    if let Some(head) = map.shift_remove("head_limit").filter(|v| !v.is_null()) {
        map.insert("limit".to_owned(), head);
    }
    // arg-guard.mjs `coerceIntegerString`: a numeric string (`-?\d+(\.\d+)?`, integral) is its number.
    for key in ["limit", "offset"] {
        let coerced = map.get(key).and_then(JsonValue::as_str).and_then(|s| {
            let t = easyhub_js::js_trim(s);
            let unsigned = t.strip_prefix('-').unwrap_or(t);
            let (whole, fraction) = unsigned.split_once('.').map_or((unsigned, None), |(w, f)| (w, Some(f)));
            let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
            let number = (digits(whole) && fraction.is_none_or(digits)).then(|| t.parse::<f64>().ok()).flatten()?;
            (number.is_finite() && number.fract() == 0.0).then_some(number as i64)
        });
        if let Some(number) = coerced {
            map.insert(key.to_owned(), number.into());
        }
    }
    let blank = |v: Option<&JsonValue>| v.is_none_or(|v| v.is_null() || v.as_str() == Some(""));
    if path_aliases && blank(map.get("path")) {
        let alias = ["root", "directory", "dir"].iter().find_map(|key| map.get(*key).filter(|v| v.is_string() && !blank(Some(v))).cloned());
        if let Some(alias) = alias {
            map.insert("path".to_owned(), alias);
        }
    }
    args
}

/// Marks a request that named `output_mode:"content"` with no context flag (set by [`promote_output_mode`]).
pub(super) const BARE_CONTENT: &str = "_bareContent";

/// grep-request.mjs `resolveGrepWindow`: an explicit `output_mode` is the grep's mode (`content` is the bare listing,
/// `content_with_context` and no mode the one with the automatic window, which is this surface's `content`).
pub(super) fn promote_output_mode(mut args: JsonValue) -> Result<JsonValue, ToolError> {
    let Some(map) = args.as_object_mut() else { return Ok(args) };
    let Some(raw) = map.get("output_mode").and_then(JsonValue::as_str).map(|s| easyhub_js::js_trim(s).to_owned()).filter(|s| !s.is_empty()) else {
        return Ok(args);
    };
    let (mode, bare) = match raw.as_str() {
        "files_with_matches" => ("files", false),
        "count" => ("count", false),
        "content" => ("content", true),
        "content_with_context" => ("content", false),
        _ => {
            let shown = serde_json::to_string(&map["output_mode"]).unwrap_or_default();
            return Err(invalid(
                "output_mode",
                "enum",
                format!("Error: invalid output_mode {shown}; expected one of files_with_matches, content, content_with_context, count"),
            ));
        }
    };
    map.shift_remove("output_mode");
    map.insert("mode".to_owned(), mode.into());
    if bare && map.get("context").is_none_or(JsonValue::is_null) {
        map.insert("context".to_owned(), 0.into());
        // `clampGrepContextHeadLimit` leaves a bare `content` request without context flags unclamped.
        map.insert(BARE_CONTENT.to_owned(), true.into());
    }
    Ok(args)
}

/// Gitignore-style globs (`!` excludes) in the order given: the last glob that matches a path decides it, as rg's later
/// glob wins; a path no glob matches is kept only when there is no positive glob.
pub(super) async fn mtime_millis(ctx: &ToolContext, cache: &std::sync::Arc<super::super::common::FollowCache>, path: &AbsPath) -> Option<u128> {
    if !super::super::common::followable_cached(ctx, cache, path).await {
        return None;
    }
    let stat = ctx.files.stat(ctx.io.interactive, path.clone()).await.ok()?;
    Some(epoch_millis(stat.modified))
}

/// The mtime of an entry the walk found; the outer `None` is an entry the guard refuses to follow.
pub(super) async fn locator_mtime(ctx: &ToolContext, cache: &std::sync::Arc<super::super::common::FollowCache>, path: &AbsPath) -> Option<Option<u128>> {
    if !super::super::common::followable_cached(ctx, cache, path).await {
        return None;
    }
    let stat = ctx.files.stat_for_locator(ctx.io.interactive, path.clone()).await.ok();
    Some(stat.map(|stat| epoch_millis(stat.modified)))
}

fn epoch_millis(modified: Option<std::time::SystemTime>) -> u128 {
    modified.and_then(|m| m.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis())
}

/// Lower ranks are better; only the current worst retained rank can be displaced.
pub(super) struct Top<T: Ord> {
    pub(super) bound: usize,
    pub(super) ranks: BinaryHeap<T>,
}

impl<T: Ord> Top<T> {
    pub(super) fn new(bound: usize) -> Self {
        Self { bound, ranks: BinaryHeap::new() }
    }

    pub(super) fn push(&mut self, rank: T) {
        if self.ranks.len() < self.bound {
            self.ranks.push(rank);
        } else if let Some(mut worst) = self.ranks.peek_mut()
            && rank < *worst
        {
            *worst = rank;
        }
    }

    pub(super) fn sorted(self) -> Vec<T> {
        self.ranks.into_sorted_vec()
    }

    pub(super) fn into_page(self, offset: usize) -> impl Iterator<Item = T> {
        let mut ranks = self.ranks.into_vec();
        let offset = offset.min(ranks.len());
        if offset > 0 && offset < ranks.len() {
            ranks.select_nth_unstable(offset);
        }
        ranks[offset..].sort_unstable();
        ranks.into_iter().skip(offset)
    }
}
pub(super) async fn require_dir(ctx: &ToolContext, raw: &str, abs: &AbsPath) -> Result<Option<String>, ToolError> {
    match guarded(ctx, "search", ctx.files.stat(ctx.io.interactive, abs.clone())).await? {
        Ok(_) => Ok(None),
        // Several paths joined in one string (and one of them there): glob's own repair, not a suggestion built from the joined text.
        Err(e) if super::super::not_found::missing_code(&e.kind).is_some() && super::super::not_found::joined_list(raw) => {
            let code = super::super::not_found::missing_code(&e.kind).unwrap_or("ENOENT");
            if let Some(text) = super::super::not_found::joined_path_answer(ctx, abs, raw, code, super::super::not_found::PathTool::Glob).await {
                return Ok(Some(text));
            }
            // No part of it exists: nothing says it is a list, so no list is claimed.
            Ok(Some(super::super::not_found::missing_with_tool(ctx, abs, raw, code, super::super::not_found::PathTool::Glob).await))
        }
        Err(e) if matches!(e.kind, FsErrorKind::NotFound | FsErrorKind::NotADirectory) => {
            let hint = ReadTool::not_found(ctx, raw, abs).await;
            let hint = hint.trim_start_matches("[path absent] ENOENT: no such file or directory, stat ");
            Ok(Some(format!("Error: path does not exist: {} (ENOENT) {hint}", fwd(abs.as_path()))))
        }
        Err(e) => Err(fs_failure(&e, raw)),
    }
}
/// native-search-client.mjs: a search's hard deadline is the caller's timeout, at most `REQUEST_TIMEOUT_MS` (17.5 s),
/// past which the call fails; the server's soft deadline (`softDeadlineMs`) is that less a margin of 7.5 %, between
/// 250 ms and 2 s, past which the server answers what it found, marked timed out.
pub(super) struct SearchDeadlines {
    pub(super) soft: easyhub_rt::time::Instant,
    pub(super) hard: easyhub_rt::time::Instant,
    pub(super) hard_ms: u64,
}
impl SearchDeadlines {
    pub(super) fn of(ctx: &ToolContext) -> Self {
        Self::within(ctx, u64::MAX)
    }

    /// The deadlines of a search that has `left_ms` of its budget left: one admitted after a wait (`requestNativeWithRestart`
    /// sets the server's soft deadline from the budget that remains).
    pub(super) fn within(ctx: &ToolContext, left_ms: u64) -> Self {
        const REQUEST_TIMEOUT_MS: u64 = 17_500;
        // On the runtime's clock, as the sleeps that wait for these deadlines: a test moves it by an explicit advance.
        let now = easyhub_rt::time::Instant::now();
        let caller =
            ctx.deadline.map(|at| u64::try_from(easyhub_rt::time::Instant::from_std(at).saturating_duration_since(now).as_millis()).unwrap_or(u64::MAX));
        // The search ends this much before the call's own deadline, so its typed stage ("not started: waiting for
        // admission", "exceeded its budget while scanning") is what the call reports, not the generic outer timeout.
        const OUTER_MARGIN_MS: u64 = 250;
        let hard_ms = caller.filter(|ms| *ms > 0).map_or(REQUEST_TIMEOUT_MS, |ms| ms.saturating_sub(OUTER_MARGIN_MS).clamp(1, REQUEST_TIMEOUT_MS)).min(left_ms);
        let margin = (hard_ms * 75 / 1000).clamp(250, 2000);
        let ms = std::time::Duration::from_millis;
        Self { soft: now + ms(hard_ms.saturating_sub(margin).max(1)), hard: now + ms(hard_ms), hard_ms }
    }
}
