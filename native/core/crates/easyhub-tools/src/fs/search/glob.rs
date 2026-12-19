use super::common::*;
use super::gate::*;
use super::glob_scope::*;
use super::walk::*;
use super::*;

// glob

pub struct GlobTool {
    spec: ToolSpec,
}

impl GlobTool {
    pub fn new() -> Self {
        Self { spec: spec_from_def(GLOB_SPEC, true, &[]) }
    }
}

impl Default for GlobTool {
    fn default() -> Self {
        Self::new()
    }
}

/// The footer for the `kept` leading lines: how many complete rows they hold and the offset after them.
fn locator_footer(kept: &[&str], target: &str, offset: usize) -> String {
    let visible = kept.iter().filter(|line| !line.is_empty() && !["#", "...", "[", "("].iter().any(|p| line.starts_with(p))).count();
    cap_marker(
        &format_cap_size(locator_max_bytes()),
        &format!("{visible} complete row(s) shown for path={}", serde_json::to_string(target).unwrap_or_default()),
        Some((offset + visible) as u64),
        "",
    )
}

/// Node's locator byte budget (`capLineOrientedToolOutput` with `_locatorBudgetFooter`): the most leading lines that
/// fit in 20 KB together with a footer naming the complete rows they hold and the offset after them.
fn locator_budget(text: String, target: &str, offset: usize) -> String {
    if text.len() <= locator_max_bytes() {
        return text;
    }
    let lines: Vec<&str> = text.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).collect();
    let footer = |kept: &[&str]| locator_footer(kept, target, offset);
    let (mut lo, mut hi, mut best) = (0usize, lines.len(), String::new());
    while lo <= hi {
        let mid = (lo + hi) / 2;
        let kept = &lines[..mid];
        let candidate = format!("{}{}{}", kept.join("\n"), if kept.is_empty() { "" } else { "\n" }, footer(kept));
        if candidate.len() <= locator_max_bytes() {
            best = candidate;
            lo = mid + 1;
        } else if mid == 0 {
            break;
        } else {
            hi = mid - 1;
        }
    }
    if best.is_empty() { byte_prefix(&footer(&[]), locator_max_bytes()).to_owned() } else { best }
}
struct GlobWalk {
    globs: OrderedGlobs,
    include_noise: bool,
    cap: Option<usize>,
    budget: u64,
    unique: bool,
}

/// Visit files under `root` matching any pattern, in walk order.
async fn visit_glob(ctx: &ToolContext, root: &AbsPath, walk: GlobWalk, visit: impl FnMut(DirEntry) -> bool) -> Result<(bool, bool), ToolError> {
    let GlobWalk { globs, include_noise, cap, budget, unique } = walk;
    let root_path = root.as_path();
    let descent = Descent { max_depth: globs.max_depth, bare: if include_noise { Vec::new() } else { noise_bare() }, ..Descent::default() };
    let request = WalkRequest {
        root: root.clone(),
        recursive: true,
        include_hidden: true,
        respect_ignore: !include_noise,
        require_git: true,
        include_dirs: false,
        prune: root_scan_prunes(root, cfg!(not(windows))),
        descent,
        server: Some(SearchClass::Bulk),
    };
    let mut seen = HashSet::new();
    visit_walk(
        ctx,
        request,
        |entry| {
            let path = entry.path.as_path();
            if !include_noise && path_in_noise_dir(path, root_path) {
                return false;
            }
            let relative = fwd(path.strip_prefix(root_path).unwrap_or(path));
            globs.keeps(&relative) && (!unique || seen.insert(entry.path.clone()))
        },
        cap,
        budget,
        visit,
    )
    .await
}

/// The read tool's inventory, with its own path guard and subsequent ranking.
pub(crate) async fn glob_files(
    ctx: &ToolContext,
    root: &AbsPath,
    patterns: &[String],
    include_noise: bool,
    cap: Option<usize>,
    guard_read_targets: bool,
) -> Result<(Vec<(AbsPath, Option<u128>)>, bool, bool, bool, Turn), ToolError> {
    let globs = compile_globs(patterns)?;
    let work = |budget: u64| async move {
        let mut entries = Vec::new();
        let (complete, capped) = visit_glob(ctx, root, GlobWalk { globs, include_noise, cap, budget, unique: false }, |entry| {
            entries.push(entry);
            true
        })
        .await?;
        // The mtimes are read `STATS_AHEAD` at a time, in the walk's order (as `find` reads its stats).
        use futures::StreamExt as _;
        let mut out = Vec::with_capacity(entries.len());
        let followed_link = entries.iter().any(|e| e.kind == EntryKind::Symlink);
        let cache = super::super::common::FollowCache::new(&ctx.cwd);
        let mut stamped = futures::stream::iter(entries.into_iter().map(|e| {
            let cache = std::sync::Arc::clone(&cache);
            async move {
                let allowed = !guard_read_targets || super::super::read::read_target_cached(ctx, &cache, &fwd(e.path.as_path())).await?.is_ok();
                let m = if allowed { mtime_millis(ctx, &cache, &e.path).await } else { None };
                Ok::<_, ToolError>((e.path, m))
            }
        }))
        .buffered(STATS_AHEAD);
        while let Some(row) = stamped.next().await {
            if ctx.cancel.is_cancelled() {
                return Err(cancelled());
            }
            out.push(row?);
        }
        Ok::<_, ToolError>((out, complete, capped, followed_link))
    };
    let ((found, complete, capped, followed_link), turn) = broad_search_turn(ctx, BROAD_REFUSALS[1], work).await?;
    Ok((found, complete, capped, followed_link, turn))
}

#[derive(Eq, Ord, PartialEq, PartialOrd)]
enum GlobOrder {
    Natural,
    Stamped(Reverse<u128>, String),
    Unstamped,
}

#[derive(Eq, PartialEq)]
struct GlobRank {
    path: AbsPath,
    order: GlobOrder,
    ordinal: usize,
}

impl Ord for GlobRank {
    fn cmp(&self, other: &Self) -> Ordering {
        self.order
            .cmp(&other.order)
            .then_with(|| {
                if matches!(&self.order, GlobOrder::Natural) { self.path.cmp(&other.path) } else { Ordering::Equal }
                // Keep failed stats in walk order, and retain the order of case-folded ties on Windows.
            })
            .then_with(|| self.ordinal.cmp(&other.ordinal))
            .then_with(|| self.path.cmp(&other.path))
    }
}

impl PartialOrd for GlobRank {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

struct GlobRanking {
    top: Top<GlobRank>,
    natural: bool,
    cap: Option<usize>,
    total: usize,
    missing_stat: bool,
}

impl GlobRanking {
    fn rank(&self, number: usize, path: AbsPath, mtime: Option<u128>) -> GlobRank {
        let order = if self.natural {
            GlobOrder::Natural
        } else if let Some(mtime) = mtime {
            let key = fwd(path.as_path());
            GlobOrder::Stamped(Reverse(mtime), if cfg!(windows) { key.to_lowercase() } else { key })
        } else {
            GlobOrder::Unstamped
        };
        GlobRank { path, order, ordinal: self.total + number }
    }
}

struct GlobBatch {
    top: Top<GlobRank>,
    added: Option<HashSet<AbsPath>>,
    total: usize,
    missing_stat: bool,
    followed_link: bool,
    complete: bool,
    capped: bool,
}

fn new_glob_path(path: &AbsPath, seen: Option<&HashSet<AbsPath>>, added: Option<&mut HashSet<AbsPath>>) -> bool {
    match (seen, added) {
        (Some(seen), Some(added)) => !seen.contains(path) && added.insert(path.clone()),
        _ => true,
    }
}

/// Rank a group transactionally: a refusal must not leak its paths or affect a later group's deduplication.
async fn rank_glob_group(
    ctx: &ToolContext,
    root: &AbsPath,
    patterns: &[String],
    include_noise: bool,
    ranking: &GlobRanking,
    seen: Option<&HashSet<AbsPath>>,
) -> Result<(GlobBatch, Turn), ToolError> {
    let globs = compile_globs(patterns)?;
    broad_search_turn(ctx, BROAD_REFUSALS[1], |budget| async move {
        use futures::StreamExt as _;
        let mut added = seen.map(|_| HashSet::new());
        let mut top = Top::new(ranking.top.bound);
        let mut total = 0;
        // The unbounded variant caps the combined inventory in walk order, before ranking.
        let remaining = ranking.cap.map_or(usize::MAX, |cap| cap.saturating_sub(ranking.total));
        if ranking.natural {
            let mut merged_cap = false;
            let (complete, walk_cap) = visit_glob(ctx, root, GlobWalk { globs, include_noise, cap: ranking.cap, budget, unique: true }, |entry| {
                if !new_glob_path(&entry.path, seen, added.as_mut()) {
                    return true;
                }
                if total == remaining {
                    merged_cap = true;
                    return false;
                }
                top.push(ranking.rank(total, entry.path, None));
                total += 1;
                true
            })
            .await?;
            return Ok(GlobBatch { top, added, total, missing_stat: false, followed_link: false, complete, capped: walk_cap || merged_cap });
        }

        // Keep the enumeration's soft deadline separate from the metadata budget.
        let mut entries = Vec::new();
        let mut followed_link = false;
        let mut merged_cap = false;
        let (complete, walk_cap) = visit_glob(ctx, root, GlobWalk { globs, include_noise, cap: ranking.cap, budget, unique: true }, |entry| {
            followed_link |= entry.kind == EntryKind::Symlink;
            if !new_glob_path(&entry.path, seen, added.as_mut()) {
                return true;
            }
            if entries.len() >= remaining {
                merged_cap = true;
                return false;
            }
            entries.push(entry.path);
            true
        })
        .await?;
        let capped = walk_cap || merged_cap;
        let mut missing_stat = false;
        {
            let cache = super::super::common::FollowCache::new(&ctx.cwd);
            let mut stamped = futures::stream::iter(entries.into_iter().enumerate().map(|(number, path)| {
                let cache = std::sync::Arc::clone(&cache);
                async move {
                    let mtime = locator_mtime(ctx, &cache, &path).await;
                    (number, path, mtime)
                }
            }))
            .buffer_unordered(STATS_AHEAD);
            while let Some((number, path, mtime)) = stamped.next().await {
                if ctx.cancel.is_cancelled() {
                    return Err(cancelled());
                }
                let Some(mtime) = mtime else { continue };
                total += 1;
                missing_stat |= mtime.is_none();
                top.push(ranking.rank(number, path, mtime));
            }
        }
        Ok(GlobBatch { top, added, total, missing_stat, followed_link, complete, capped })
    })
    .await
}
#[async_trait]
impl Tool for GlobTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    async fn call(&self, ctx: &ToolContext, args: JsonValue) -> ToolOutcome {
        with_broad_times(self.respond(ctx, args)).await
    }
}
/// arg-guard.mjs (glob): `sort` is natural or mtime (after a trim) and nothing else.
fn glob_sort_is_natural(args: &JsonValue) -> Result<bool, ToolError> {
    match args.get("sort") {
        None => Ok(false),
        Some(JsonValue::String(sort)) => match easyhub_js::js_trim(sort) {
            "natural" => Ok(true),
            "mtime" => Ok(false),
            _ => {
                let got = JsonValue::String(easyhub_js::js_trim(sort).to_owned());
                Err(invalid("sort", "type", format!("Error: glob arg \"sort\" must be one of natural|mtime (got {got})")))
            }
        },
        Some(other) => Err(invalid(
            "sort",
            "type",
            format!("Error: glob arg \"sort\" must be one of natural|mtime (got {})", super::super::read_legacy::describe_type(other)),
        )),
    }
}

/// The answer's `local_search` telemetry: the walk is one bulk request of `walk_ms`; `admitted` reports the broad admission.
fn glob_local_search(walk_ms: u64, admitted: bool) -> JsonValue {
    let mut local_search = serde_json::Map::new();
    if admitted {
        local_search.insert("broad_admissions".to_owned(), 1.into());
        local_search.insert("broad_admission_wait_ms".to_owned(), 0.into());
    }
    for (key, value) in
        [("native_bulk_requests", 1), ("native_bulk_queue_ms", 0), ("native_bulk_handler_ms", walk_ms), ("native_hits", 1), ("native_ms", walk_ms)]
    {
        local_search.insert(key.to_owned(), value.into());
    }
    JsonValue::Object(local_search)
}
impl GlobTool {
    async fn respond(&self, ctx: &ToolContext, args: JsonValue) -> ToolOutcome {
        let args = promote_legacy_args(args, true);
        // arg-guard.mjs (glob): a `path` or `root` that is not a string, an array included, is refused; a null or
        // blank one is absent and the search runs from the cwd.
        let path = super::super::common::optional_path_arg(&args, "path", |got| format!("Error: glob arg \"path\" must be string (got {got})"))?;
        super::super::common::optional_path_arg(&args, "root", |got| format!("Error: glob arg \"root\" must be string (got {got})"))?;
        if let Some(items) = args.get("pattern").and_then(JsonValue::as_array)
            && items.len() > GLOB_MAX_PATTERNS
        {
            return Err(invalid(
                "pattern",
                "maxItems",
                format!("Error: glob arg \"pattern\" must have at most {GLOB_MAX_PATTERNS} items (got {})", items.len()),
            ));
        }
        let budget_target = path.map(str::trim).filter(|s| !s.is_empty()).unwrap_or(".");
        let (mut raw, mut patterns) = glob_scope(path, glob_patterns(&args));
        // `globBaseEntry`: a `path` that names a set of directories walks from its static base, its wildcard part
        // folded into each relative pattern.
        // A UNC or device spelling (`\\?\…`) is refused whole below, never read as a glob.
        let refuse = |text: String| fail(ToolErrorCode::Failed { reason: text.clone() }, text);
        if let Some(text) = glob_unc_refusal(ctx, &raw, &patterns) {
            return Err(refuse(text));
        }
        if let Err(text) = super::super::read::guarded_target(ctx, &raw).await? {
            return Err(refuse(text));
        }
        let (scoped, prefix) = wildcard_scope(ctx, &raw).await;
        raw = scoped;
        if !prefix.is_empty() {
            for pattern in patterns.iter_mut().filter(|p| !is_absolute_pattern(p.trim_start_matches('!'))) {
                *pattern = match pattern.strip_prefix('!') {
                    Some(rest) => format!("!{prefix}/{}", strip_dot_slash(rest.trim()).trim_start_matches('/')),
                    None => format!("{prefix}/{}", strip_dot_slash(pattern.trim()).trim_start_matches('/')),
                };
            }
        }
        let raw = raw.as_str();
        let natural = glob_sort_is_natural(&args)?;
        let limit = match arg_u64(&args, "limit") {
            Some(0) => usize::MAX,
            Some(n) => n as usize,
            None => env_default_limit("EASYHUB_GLOB_DEFAULT_HEAD_LIMIT", GLOB_DEFAULT_LIMIT),
        };
        let offset = arg_u64(&args, "offset").unwrap_or(0) as usize;
        if let Some(text) = glob_unc_refusal(ctx, raw, &patterns) {
            return Err(refuse(text));
        }
        let root = match super::super::read::guarded_target(ctx, raw).await? {
            Ok(root) => root,
            Err(text) => return Err(refuse(text)),
        };
        let include_noise = arg_bool(&args, "include_noise");
        let groups = match glob_groups(ctx, raw, &root, &patterns, include_noise).await? {
            Ok(groups) => groups,
            Err(missing) => return Ok(text_output(missing)),
        };
        let direct_expansion = patterns.iter().any(|p| is_absolute_pattern(p));
        // A bounded page is ranked over every match, as Node's windowed top-K pass counts them all;
        // an unbounded listing keeps at most GLOB_ACCUM_CAP matches and says so (Node's full rg listing).
        let cap = (limit == usize::MAX).then_some(GLOB_ACCUM_CAP);
        let mut bound = offset.saturating_add(limit);
        if cap.is_some() || !natural {
            bound = bound.min(GLOB_ACCUM_CAP);
        }
        let mut ranking = GlobRanking { top: Top::new(bound), natural, cap, total: 0, missing_stat: false };
        let (mut complete, mut capped) = (true, false);
        let mut followed_link = false;
        let mut errors = Vec::new();
        // Each walk deduplicates its own paths. Only overlapping roots need cross-group deduplication.
        let mut seen = groups
            .iter()
            .enumerate()
            .any(|(index, (root, _, _))| {
                groups[..index].iter().any(|(other, _, _)| root.as_path().starts_with(other.as_path()) || other.as_path().starts_with(root.as_path()))
            })
            .then(HashSet::new);
        let (mut walk_ms, mut admitted_directly, mut queued_behind_others) = (0u64, 0usize, false);
        for (group_root, rels, label) in &groups {
            if capped {
                break;
            }
            if let Some(missing) = require_dir(ctx, &fwd(group_root.as_path()), group_root).await? {
                errors.push(missing.trim_start_matches("Error: ").to_owned());
                continue;
            }
            let (batch, turn) = match rank_glob_group(ctx, group_root, rels, include_noise, &ranking, seen.as_ref()).await {
                Err(e) if refused_with(&e).is_some() => {
                    errors.push(format!("rg failed for {label}: {}", refused_with(&e).unwrap_or_default()));
                    continue;
                }
                found => found?,
            };
            walk_ms += turn.ran_ms;
            admitted_directly += usize::from(!turn.queued);
            queued_behind_others |= turn.queued;
            complete &= batch.complete;
            capped |= batch.capped;
            followed_link |= batch.followed_link;
            ranking.missing_stat |= batch.missing_stat;
            ranking.total += batch.total;
            if let Some(added) = batch.added {
                seen.as_mut().expect("deduplicated walk").extend(added);
            }
            if ranking.top.ranks.is_empty() {
                ranking.top = batch.top;
            } else {
                for rank in batch.top.ranks {
                    ranking.top.push(rank);
                }
            }
        }
        // Node's glob is one `--files` request to the search server: admitted as a broad search, served as a bulk
        // one (`search-admission.mjs`, `native-search-runner.mjs`, `local-search-telemetry.mjs`). The walk here is
        // that request: its handler time the walk's, from its admission on. A search that waited for its turn
        // (`broad_search`) reports no admission of its own: Node's gate tells it to whichever call handed the turn over
        // (`onAdmit` runs where the dispatch was scheduled), so the waiter's telemetry has neither `broad_admissions` nor
        // `broad_admission_wait_ms` (recorded: search-admission-waiter-telemetry).
        let local_search = glob_local_search(walk_ms, admitted_directly > 0 || !queued_behind_others);
        let text_output = |text: String, complete: bool, cache_safe: bool| {
            let mut output = text_output(text);
            output.meta = Some(serde_json::json!({
                "complete": complete,
                "cacheSafe": cache_safe,
                LOCAL_SEARCH_META: local_search,
            }));
            output
        };
        // `scanGlobGroups`' `Error: …` answer, a failure as Node's result classifier reads that text.
        if ranking.total == 0 && !errors.is_empty() {
            let text = format!("Error: {}", errors.join(" | "));
            return Err(fail(ToolErrorCode::Failed { reason: text.clone() }, text));
        }
        let total = ranking.total;
        // Node's bounded newest-first page is a top-(offset+limit+1) window of the whole set, counted in full, that
        // then passes the same GLOB_ACCUM_CAP fold as every listing (`mergeGlobRuns`).
        if !natural && limit != usize::MAX && offset.saturating_add(limit).saturating_add(1).min(total) > GLOB_ACCUM_CAP {
            capped = true;
        }
        let missing_stat = ranking.missing_stat;
        let page = ranking.top.into_page(offset).take(limit);
        // Node's `relativeSearchResultPath` strips `<cwd>/`; a filesystem root as the cwd already ends in its separator, so
        // no path starts with `<cwd>//` and every one stays absolute.
        let root_cwd = ctx.cwd.as_path().parent().is_none();
        let lines: Vec<String> = page.map(|row| if root_cwd { fwd(row.path.as_path()) } else { display_path(row.path.as_path(), &ctx.cwd) }).collect();
        let remaining = total.saturating_sub(offset + lines.len());
        let mut direct_fallback = false;
        let mut text = lines.join("\n");
        if remaining > 0 {
            text.push_str(&format!(
                "\n{}",
                window_marker("entries", offset as u64 + 1, (offset + lines.len()) as u64, Some(total as u64), Some((offset + lines.len()) as u64), None)
            ));
        }
        if lines.is_empty() {
            let shown_patterns = if patterns.len() == 1 { serde_json::to_string(&patterns[0]) } else { serde_json::to_string(&patterns) }.unwrap_or_default();
            let base_label = fwd(Path::new(raw));
            if total > 0 && offset >= total {
                text = format!("(no entries after offset={offset}; total={total}) pattern={shown_patterns} path={base_label}");
            } else {
                // The walk never follows a directory link; an absolute pattern that found nothing is
                // expanded straight off the filesystem before the miss is declared (Node `directAbsoluteMatches`).
                if errors.is_empty() {
                    direct_fallback = direct_expansion;
                    let want = if limit == usize::MAX { 50 } else { offset.saturating_add(limit) };
                    let direct = expand_absolute_globs(ctx, &patterns, want).await;
                    let shown: Vec<String> = direct.into_iter().skip(offset).take(limit).collect();
                    if !shown.is_empty() {
                        // The direct fallback can cross links outside the scanned roots.
                        return Ok(text_output(shown.join("\n"), false, false));
                    }
                }
                let base = match ctx.files.stat(ctx.io.interactive, root.clone()).await {
                    Ok(s) if s.kind == EntryKind::Dir => "path exists (dir)",
                    Ok(_) => "path exists (file)",
                    Err(_) => "path does not exist (ENOENT)",
                };
                let empty = if complete { "(no files found)" } else { "(no files found yet)" };
                text = format!("{empty} pattern={shown_patterns} path={base_label}; {base_label}: {base}");
            }
        }
        if !errors.is_empty() {
            text.push_str(&format!("\n... [warning] {}", errors.join(" | ")));
        }
        if capped {
            text.push_str(&format!("\n{}", cap_marker(&format!("{GLOB_ACCUM_CAP} matches"), "results incomplete", None, "narrow the pattern or path")));
        }
        if !complete {
            text.push_str("\n[warning] search deadline reached; partial results shown.");
        }
        let whole = complete && !capped && errors.is_empty() && !direct_fallback && text.len() <= locator_max_bytes() && !missing_stat;
        Ok(text_output(locator_budget(text, budget_target, offset), whole, natural || !followed_link))
    }
}
