use super::common::*;
use super::gate::*;
use super::glob_scope::*;
use super::grep_format::*;
use super::paging::*;
use super::*;

// grep

/// Waits until a search's hard deadline: a sleep on the runtime's clock, or a test's timer.
pub type SearchTimer = Arc<dyn Fn(std::time::Instant) -> std::pin::Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;
pub struct GrepTool {
    pub(super) spec: ToolSpec,
    pub(super) timer: SearchTimer,
}
impl GrepTool {
    pub fn new() -> Self {
        Self::with_timer(Arc::new(|at| Box::pin(easyhub_rt::time::sleep_until(at.into()))))
    }

    /// A grep whose searches' hard deadlines pass on `timer`.
    pub fn with_timer(timer: SearchTimer) -> Self {
        Self { spec: spec_from_def(GREP_SPEC, true, &[]), timer }
    }
}
impl Default for GrepTool {
    fn default() -> Self {
        Self::new()
    }
}
#[async_trait]
impl Tool for GrepTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    async fn call(&self, ctx: &ToolContext, args: JsonValue) -> ToolOutcome {
        with_broad_times(self.respond(ctx, args)).await
    }
}
impl GrepTool {
    /// The answer within Node's context budget (`GREP_OUTPUT_MAX_BYTES` characters), then capped as
    /// executeBuiltinTool caps it (builtin.mjs `_budgetBuiltinOutput`: `capLineOrientedToolOutput` at
    /// `GREP_OUTPUT_MAX_BYTES` bytes with `_grepBudgetFooter`).
    async fn respond(&self, ctx: &ToolContext, args: JsonValue) -> ToolOutcome {
        let mut args = promote_output_mode(promote_legacy_args(args, true))?;
        let mode = mode_of(&args);
        let is_context = mode == Mode::Content && arg_u64(&args, "context") != Some(0) && args.get(BARE_CONTENT).is_none();
        let cap = if is_context { super::super::grep_context::context_max_bytes() } else { grep_max_bytes() };
        let mut complete = true;
        let mut sources = SourceCache::default();
        let output = |text, complete| {
            let mut output = text_output(text);
            output.meta = Some(serde_json::json!({ "complete": complete }));
            output
        };
        // Every scope is admitted before the first stat of any of the scans below (fan-out, prefilter, combined pass).
        // The scopes are normalised first, as the call does; one the arg guard refuses is answered by that guard.
        let mut scoped = args.clone();
        if guard_scope_args(&mut scoped).is_ok() {
            args = scoped;
            let mut scopes = arg_strings(&args, "path");
            if scopes.is_empty() {
                scopes.push(".".to_owned());
            }
            for raw in &scopes {
                if let Err(refusal) = super::super::read::guarded_target(ctx, raw).await? {
                    return Ok(output(refusal, true));
                }
            }
        }
        // A resumed fan-out (`section`) goes straight to the sections it names.
        if args.get("section").is_some() {
            return match self.fanout_paged((ctx, &mut sources), &args, cap, &mut complete).await? {
                Some(text) => Ok(output(text, complete)),
                None => {
                    Err(invalid("section", "range", "Error: grep arg \"section\" continues a call over several paths or patterns; this call has one section."))
                }
            };
        }
        let text = self.answer((ctx, &mut sources), args.clone(), cap, Some(cap), &mut complete).await?;
        // One section is fitted to the cap where it is rendered. Sections assembled past it, or one that names a result too
        // large for the cap in place of showing it, are re-delivered as whole units from the first section onward, ending at
        // a (section, offset) cursor ([`Self::fanout_paged`]), so what follows a named result is not lost.
        if (text.len() > cap || text.contains(OVERSIZE_MARK))
            && let Some(paged) = self.fanout_paged((ctx, &mut sources), &args, cap, &mut complete).await?
        {
            return Ok(output(paged, complete));
        }
        Ok(output(text, complete))
    }
}

/// Parses a path argument passed as a JSON array serialized inside a string (e.g. `["a.txt", "b.txt"]`).
/// Returns `Ok(Some(items))` for a valid JSON array, `Err(msg)` for a malformed JSON string array, and `Ok(None)`
/// for plain paths (including bracketed directory names such as `[id]`).
fn parse_string_array_path(raw: &str) -> Result<Option<Vec<JsonValue>>, String> {
    let trimmed = easyhub_js::js_trim(raw);
    if !(trimmed.starts_with('[') && trimmed.ends_with(']')) {
        return Ok(None);
    }
    match serde_json::from_str::<JsonValue>(trimmed) {
        Ok(JsonValue::Array(items)) => Ok(Some(items)),
        Ok(_) => Ok(None),
        Err(err) => {
            let inner = easyhub_js::js_trim(&trimmed[1..trimmed.len() - 1]);
            if inner.starts_with('"') { Err(err.to_string()) } else { Ok(None) }
        }
    }
}

/// arg-guard.mjs (grep): a null or blank `path`/`root` is absent (the cwd); an array is kept as the scopes and must hold
/// 1-10 non-empty strings; any other non-string is refused.
fn guard_scope_args(args: &mut JsonValue) -> Result<(), ToolError> {
    for key in ["path", "root"] {
        if let Some(JsonValue::String(s)) = args.get(key) {
            match parse_string_array_path(s) {
                Ok(Some(items)) => {
                    if let Some(object) = args.as_object_mut() {
                        object.insert(key.to_owned(), JsonValue::Array(items));
                    }
                }
                Ok(None) => {}
                Err(err) => {
                    return Err(invalid(
                        key,
                        "type",
                        format!(
                            "Error: grep arg \"{key}\" is not a valid JSON array ({err}); pass a path string or a JSON array of path strings, e.g. [\"a\", \"b\"]."
                        ),
                    ));
                }
            }
        }
        match args.get(key) {
            Some(JsonValue::Null) => {
                args.as_object_mut().map(|o| o.shift_remove(key));
            }
            Some(JsonValue::String(s)) if easyhub_js::js_trim(s).is_empty() => {
                args.as_object_mut().map(|o| o.shift_remove(key));
            }
            Some(JsonValue::Array(items)) => {
                let non_empty = |v: &JsonValue| v.as_str().is_some_and(|s| !easyhub_js::js_trim(s).is_empty());
                if items.is_empty() || items.len() > GREP_PATH_BATCH_LIMIT || !items.iter().all(non_empty) {
                    let text = format!(
                        "Error: grep arg \"{key}\" must contain 1-{GREP_PATH_BATCH_LIMIT} non-empty path strings ({} given, max {GREP_PATH_BATCH_LIMIT})",
                        items.len()
                    );
                    return Err(invalid(key, "type", text));
                }
            }
            Some(other) if !other.is_string() => {
                let got = super::super::read_legacy::describe_type(other);
                return Err(invalid(key, "type", format!("Error: grep arg \"{key}\" must be string or string[] (got {got})")));
            }
            _ => {}
        }
    }
    Ok(())
}

/// The distinct trimmed paths of an array `path`, in the order given.
fn path_list(args: &JsonValue) -> Vec<String> {
    let mut list: Vec<String> = Vec::new();
    if let Some(JsonValue::Array(items)) = args.get("path") {
        for item in items {
            let p = easyhub_js::js_trim(item.as_str().unwrap_or_default()).to_owned();
            if !p.is_empty() && !list.contains(&p) {
                list.push(p);
            }
        }
    }
    list
}

#[derive(Clone, Copy)]
struct PageBudget {
    mode: Mode,
    budget: usize,
    fit: Option<usize>,
}

#[derive(Clone, Copy)]
struct PageScope {
    fanout: bool,
    section: bool,
}

impl GrepTool {
    /// One grep call's text, its context renderings fitted to `budget` characters.
    async fn answer(&self, (ctx, sources): GrepIo<'_>, args: JsonValue, budget: usize, fit: Option<usize>, complete: &mut bool) -> Result<String, ToolError> {
        let patterns = arg_strings(&args, "pattern");
        if patterns.is_empty() || patterns.iter().all(|p| p.is_empty()) {
            return Err(invalid("pattern", "required", "Error: grep requires pattern."));
        }
        // arg-guard.mjs (grep): a null or blank `path`/`root` is absent (the cwd); an array is kept as the scopes and must
        // hold 1-10 non-empty strings; any other non-string is refused.
        let mut args = args;
        guard_scope_args(&mut args)?;
        // search-grep-tool.mjs: two or more distinct paths are independent greps, one `# grep <path>` section each
        // (lib/grep-path-fanout.mjs); one is that path. Each section's context budget is the call's divided by the
        // number of paths, at least 512 (grep-path-fanout.mjs:244 and :293, `Math.max(512, Math.floor(budget / n))`);
        // the assembled text is capped once, by `call`.
        if args.get("path").is_some_and(JsonValue::is_array) {
            let mut list = path_list(&args);
            if list.len() > 1 {
                let per_path = (budget / list.len()).max(512);
                if let Some(bodies) = self.combined_paths((ctx, sources), &args, &list, &patterns, per_path).await? {
                    return Ok(fanout_sections(Fanout::Path, &list, &bodies));
                }
                // `runGrepPathFanout`'s fallback: each path an independent grep, run concurrently.
                let results = futures::future::try_join_all(list.iter().map(|p| {
                    let mut one = args.clone();
                    one["path"] = JsonValue::String(p.clone());
                    let patterns = &patterns;
                    async move {
                        let mut local_sources = SourceCache::default();
                        let mut local_complete = true;
                        match self.answer_one((ctx, &mut local_sources), &one, patterns, per_path, None, &mut local_complete).await {
                            Ok(text) => Ok((text, local_complete)),
                            Err(e) if matches!(e.code, ToolErrorCode::Cancelled) => Err(e),
                            Err(e) => Ok((e.message_for_model, false)),
                        }
                    }
                }))
                .await?;
                let mut bodies = Vec::with_capacity(results.len());
                for (text, ok) in results {
                    *complete &= ok;
                    bodies.push(text);
                }
                return Ok(fanout_sections(Fanout::Path, &list, &bodies));
            }
            if let Some(one) = list.pop() {
                args["path"] = JsonValue::String(one);
            }
        }
        self.answer_one((ctx, sources), &args, &patterns, budget, fit, complete).await
    }

    async fn answer_one(
        &self,
        io: GrepIo<'_>,
        args: &JsonValue,
        patterns: &[String],
        budget: usize,
        fit: Option<usize>,
        complete: &mut bool,
    ) -> Result<String, ToolError> {
        let (patterns, note) = pattern_list(patterns);
        let mode = mode_of(args);
        Ok(format!("{note}{}", self.answer_patterns(io, args, &patterns, PageBudget { mode, budget, fit }, complete).await?))
    }

    /// One path's answer to its (distinct, capped) patterns.
    async fn answer_patterns(
        &self,
        (ctx, sources): GrepIo<'_>,
        args: &JsonValue,
        patterns: &[String],
        page: PageBudget,
        complete: &mut bool,
    ) -> Result<String, ToolError> {
        let PageBudget { mode, budget, fit } = page;
        let args = args.clone();
        let patterns = patterns.to_vec();
        // Node `runGrepPatternFanout`: several content patterns are independent greps, one section
        // each; a match line or block an earlier pattern showed is not repeated.
        if patterns.len() > 1 && mode == Mode::Content {
            // `perPatternCharBudget` (grep-pattern-fanout.mjs).
            let per_pattern = (budget / patterns.len()).max(512);
            let (bodies, residual, partial) = match self.combined_patterns((ctx, sources), &args, &patterns, per_pattern).await? {
                Some(answer) => answer,
                // `runPerPatternFanout`: each pattern an independent grep, scanned concurrently.
                None => {
                    if self.no_candidate_files(ctx, &args, &patterns).await? {
                        return Ok(no_matches(true));
                    }
                    let window = Window::of(&args, mode);
                    let bound = window.stream_bound(mode);
                    let collected = futures::future::try_join_all(patterns.iter().map(|pattern| async {
                        match self.collect(ctx, &args, pattern, mode, bound, SearchClass::Interactive).await {
                            Ok(found) => Ok(Ok(found)),
                            Err(e) if matches!(e.code, ToolErrorCode::Cancelled) => Err(e),
                            Err(e) => Ok(Err(e)),
                        }
                    }))
                    .await?;
                    let mut bodies = Vec::with_capacity(patterns.len());
                    // A pattern's failure is its section's text (`runPattern`'s catch, grep-pattern-fanout.mjs:336-339).
                    for (pattern, found) in patterns.iter().zip(collected) {
                        bodies.push(match found {
                            Ok(found) => {
                                *complete &= found.complete && found.errors.is_empty();
                                match Self::page(
                                    (ctx, sources),
                                    found,
                                    window,
                                    pattern,
                                    PageScope { fanout: true, section: false },
                                    PageBudget { mode, budget: per_pattern, fit: None },
                                    Totals::Streamed,
                                )
                                .await
                                {
                                    Ok(paged) => paged.text,
                                    Err(e) if matches!(e.code, ToolErrorCode::Cancelled) => return Err(e),
                                    Err(e) => {
                                        *complete = false;
                                        e.message_for_model
                                    }
                                }
                            }
                            Err(e) => {
                                *complete = false;
                                e.message_for_model
                            }
                        });
                    }
                    (bodies, Vec::new(), None)
                }
            };
            let mut seen = std::collections::HashSet::new();
            let bodies: Vec<String> = bodies.iter().map(|body| dedupe_fanout_match_lines(body, &mut seen)).collect();
            let mut text = fanout_sections(Fanout::Pattern, &patterns, &bodies);
            if !residual.is_empty() {
                // `renderCombinedSections`: lines no pattern claimed are shown, at most 40, not dropped.
                text.push_str(&format!("\n\n# grep (unattributed matches)\n{}", residual[..residual.len().min(40)].join("\n")));
            }
            // The combined scan's one warning closes the answer.
            if let Some(warning) = partial {
                *complete = false;
                text.push_str(&warning);
            }
            return Ok(text);
        }
        let pattern = if patterns.len() == 1 { patterns[0].clone() } else { combined_regex(&patterns) };
        self.search((ctx, sources), &args, &pattern, false, PageBudget { mode, budget, fit }, complete).await
    }

    /// One grep of `pattern`, rendered. `fanout`: a section of a several-pattern answer, whose
    /// bare match lines carry their file (Node's combined pass, `disableContentGrouping`). `fit`: the byte cap the text must
    /// come within, by delivering fewer whole results ([`Paged`]).
    async fn search(&self, io: GrepIo<'_>, args: &JsonValue, pattern: &str, fanout: bool, page: PageBudget, complete: &mut bool) -> Result<String, ToolError> {
        let fit = page.fit;
        let paged = self.search_paged(io, args, pattern, PageScope { fanout, section: false }, page, complete).await?;
        *complete &= !paged.by_cap;
        match (paged.oversize, paged.next) {
            // A result named for being too large is not skipped: the call that goes on after it is given, as a section of a
            // compound answer gives its cursor.
            (true, Some(next)) => {
                Ok(format!("{}\n[the results after it start at offset {next}. Continue with same grep call + {{\"offset\":{next}}}]", paged.text))
            }
            // Rows were dropped to fit the byte cap: the renderer's notice only pages, so the cap is named here.
            (false, Some(next)) if paged.by_cap => {
                let cap = fit.map(format_cap_size).unwrap_or_default();
                Ok(format!("{}\n[response limit {cap} reached after {} result(s); the rest starts at offset {next}]", paged.text, paged.delivered))
            }
            _ => Ok(paged.text),
        }
    }

    /// [`Self::search`] with what the page delivered and where it continues, whether the cut came from the byte cap or
    /// from the result limit. The collected hits are rendered as often as the fit needs; nothing is scanned again. A page
    /// cut to fit is the first `n` results after the offset (a prefix of whole logical units: a match row, a context block
    /// with the matches it covers, a file row, a count row), and the renderer's own paging notice names the offset of the
    /// first one not delivered. `section`: the page is one section of a compound answer, whose cursor names that offset,
    /// so it is rendered as such a prefix whatever left results behind (the limit, the context budget or the byte cap).
    async fn search_paged(
        &self,
        io: GrepIo<'_>,
        args: &JsonValue,
        pattern: &str,
        scope: PageScope,
        page: PageBudget,
        complete: &mut bool,
    ) -> Result<Paged, ToolError> {
        let mode = page.mode;
        let window = Window::of(args, mode);
        // The native search window (serve_search/search.rs `collect_until`): the scan stops one hit past what the call
        // can show, so the length of a cut stream is unknown.
        let collected = self.collect(io.0, args, pattern, mode, window.stream_bound(mode), SearchClass::Interactive).await?;
        *complete &= collected.complete && collected.errors.is_empty();
        Self::page(io, collected, window, pattern, scope, page, Totals::Streamed).await
    }

    /// The page of hits already collected: rendered as `totals` says (a path's own scan is a stream cut at its window; a
    /// section of the combined scan knows its totals and keeps the scan's order), cut to fit `fit`, with what it delivered.
    async fn page(
        (ctx, sources): GrepIo<'_>,
        collected: Collected,
        window: Window,
        pattern: &str,
        scope: PageScope,
        page: PageBudget,
        totals: Totals,
    ) -> Result<Paged, ToolError> {
        let PageScope { fanout, section } = scope;
        let PageBudget { mode, budget, fit } = page;
        let Collected { all, complete, timed_out, scan_errors, binary_skipped, binary_matched, errors, single, all_bad } = collected;
        if all.is_empty() && !errors.is_empty() {
            // A pattern the parser refused is a failed call, as Node's caller takes it; a missing path is a miss.
            // In a several-pattern answer it fails only its own section.
            if all_bad && !fanout {
                let text = errors.join("\n");
                return Err(fail(ToolErrorCode::Failed { reason: text.clone() }, text));
            }
            return Ok(Paged::whole(errors.join("\n")));
        }
        let shape = Shape { mode, single: single && !fanout, fanout, complete, totals };
        let streamed = window.stream_bound(mode).is_some();
        let partial = if complete { String::new() } else { partial_warning(timed_out, scan_errors, streamed) };
        let binary_note = if binary_skipped > 0 { format!("\n[{binary_skipped} binary file(s) skipped; text:true searches them]") } else { String::new() };
        let files = if mode == Mode::Files { Some(file_rows(ctx, &all, shape).await?) } else { None };
        let render = PageRender {
            all: &all,
            errors: &errors,
            shape,
            pattern,
            budget,
            partial: &partial,
            binary_matched: &binary_matched,
            binary_note: &binary_note,
            files,
        };
        let units = if mode == Mode::Content { all.len() } else { all.iter().filter(|(_, hit)| hit.count > 0).count() };
        let available = units.saturating_sub(window.offset);
        // A section of a compound answer is always the first `limit` results after its offset, none dropped out of order by
        // the context budget or skipped: what the renderer cannot fit is cut by the page below, and the cursor names it.
        let (text, trimmed_to) = render.compose((ctx, sources), window, section).await?;
        let Some(cap) = fit.filter(|cap| text.len() > *cap) else {
            return Ok(match trimmed_to {
                Some(shown) => {
                    let delivered = shown.min(available);
                    let next = (delivered < available).then_some(window.offset + delivered);
                    Paged { text, next, delivered, oversize: false, by_cap: true }
                }
                None => Paged::of(text, &window, available),
            });
        };
        // The most results after the offset whose rendering fits.
        let upper = if window.limit == usize::MAX { available } else { window.limit.min(available) }.max(1);
        let (mut low, mut high, mut best) = (1usize, upper, None::<(usize, String)>);
        while low <= high {
            let mid = low + (high - low) / 2;
            let (page, _) = render.compose((ctx, sources), Window { limit: mid, ..window }, true).await?;
            if page.len() <= cap {
                best = Some((mid, page));
                low = mid + 1;
            } else if mid == 1 {
                break;
            } else {
                high = mid - 1;
            }
        }
        match best {
            Some((delivered, text)) => {
                let delivered = delivered.min(available);
                let next = (delivered < available).then_some(window.offset + delivered);
                Ok(Paged { text, next, delivered, oversize: false, by_cap: delivered < upper })
            }
            None => {
                let (one, _) = render.compose((ctx, sources), Window { limit: 1, ..window }, true).await?;
                let first = one.lines().next().unwrap_or_default();
                let at = if mode == Mode::Content && window.context == Some(0) {
                    all.get(window.offset).map(|(label, hit)| (label.clone(), hit.line))
                } else {
                    unit_location(first)
                };
                // It is named, not skipped; the page goes on after it.
                let next = (available > 1).then_some(window.offset + 1);
                Ok(Paged { text: oversize_notice(cap, window.offset, first, at), next, delivered: 0, oversize: true, by_cap: true })
            }
        }
    }

    /// A call over several paths and/or patterns whose assembled answer passes the byte cap, delivered as whole sections in a
    /// deterministic order (paths in the order given, each with the patterns in the order given), the last one cut to
    /// whole results if it alone passes what is left. What is not delivered is named by the compound cursor `section`
    /// (the index in that order) with `offset` (the first undelivered result of that section; later sections start at their
    /// first result): the footer gives the exact call that continues. `None` when the call has a single section.
    async fn fanout_paged(&self, (ctx, sources): GrepIo<'_>, args: &JsonValue, cap: usize, complete: &mut bool) -> Result<Option<String>, ToolError> {
        let (patterns, note) = pattern_list(&arg_strings(args, "pattern"));
        let mode = mode_of(args);
        let by_pattern = patterns.len() > 1 && mode == Mode::Content;
        let list = path_list(args);
        let by_path = list.len() > 1;
        if !by_pattern && !by_path {
            return Ok(None);
        }
        let pats: Vec<String> = if by_pattern || patterns.len() == 1 { patterns } else { vec![combined_regex(&patterns)] };
        // The paths the combined scan takes keep its order and totals, as in the answer they continue (a file list is in scan
        // order there, not newest first); the others are searched one by one.
        let combined = if by_path && !by_pattern { self.combined_collect(ctx, args, &list, &arg_strings(args, "pattern")).await? } else { None };
        let paths: Vec<Option<String>> = if by_path { list.into_iter().map(Some).collect() } else { vec![None] };
        let total = paths.len() * pats.len();
        let resumed = args.get("section").is_some();
        let (start, given) = (arg_u64(args, "section").unwrap_or(0) as usize, arg_u64(args, "offset").unwrap_or(0) as usize);
        if start >= total {
            return Err(invalid(
                "section",
                "range",
                format!("Error: grep arg \"section\" is {start}, but this call has {total} section(s) (0-{}).", total - 1),
            ));
        }
        let label_of = |i: usize, j: usize| match (&paths[i], by_pattern) {
            (Some(path), true) => {
                format!("{} pattern:{}", super::super::patch_guard::normalize_output_path(path), serde_json::to_string(&pats[j]).unwrap_or_default())
            }
            (Some(path), false) => super::super::patch_guard::normalize_output_path(path),
            (None, _) => format!("pattern:{}", serde_json::to_string(&pats[j]).unwrap_or_default()),
        };
        let (mut parts, mut missed, mut used) = (Vec::<String>::new(), Vec::<String>::new(), note.len());
        let (mut cursor, mut delivered_units) = (None::<(usize, usize)>, 0usize);
        // Whether the byte cap, not the result limit, ended the page: the footer names the one that did.
        let mut cut_by_cap = true;
        for section in start..total {
            let (i, j) = (section / pats.len(), section % pats.len());
            // `section` given: its offset is the first section's alone; none: Node's, every section's.
            let offset = if resumed { if section == start { given } else { 0 } } else { given };
            let mut one = args.clone();
            if let Some(object) = one.as_object_mut() {
                object.shift_remove("section");
                object.insert("offset".to_owned(), JsonValue::from(offset));
                object.insert("pattern".to_owned(), JsonValue::String(pats[j].clone()));
                if let Some(path) = &paths[i] {
                    object.insert("path".to_owned(), JsonValue::String(path.clone()));
                }
            }
            let label = label_of(i, j);
            let header = format!("# grep {label}\n");
            let reserve = 180 + label.len();
            let room = cap.saturating_sub(used + header.len() + reserve + 2);
            if room == 0 && !parts.is_empty() {
                cursor = Some((section, offset));
                break;
            }
            let outcome = match &combined {
                Some((pattern, sections)) => {
                    let (hits, is_file) = &sections[i];
                    if hits.is_empty() {
                        Ok(Paged::whole(no_matches(true)))
                    } else {
                        let collected = Collected {
                            all: hits.clone(),
                            complete: true,
                            timed_out: false,
                            scan_errors: 0,
                            binary_skipped: 0,
                            binary_matched: Vec::new(),
                            errors: Vec::new(),
                            single: *is_file,
                            all_bad: false,
                        };
                        Self::page(
                            (ctx, sources),
                            collected,
                            Window::of(&one, mode),
                            pattern,
                            PageScope { fanout: false, section: true },
                            PageBudget { mode, budget: room.max(512), fit: Some(room.max(1)) },
                            Totals::Combined,
                        )
                        .await
                    }
                }
                None => {
                    self.search_paged(
                        (ctx, sources),
                        &one,
                        &pats[j],
                        PageScope { fanout: by_pattern, section: true },
                        PageBudget { mode, budget: room.max(512), fit: Some(room.max(1)) },
                        complete,
                    )
                    .await
                }
            };
            let paged = match outcome {
                Ok(paged) => paged,
                Err(e) if matches!(e.code, ToolErrorCode::Cancelled) => return Err(e),
                Err(e) => {
                    *complete = false;
                    Paged::whole(e.message_for_model)
                }
            };
            if paged.oversize && !parts.is_empty() {
                // It starts the next call, which has the whole cap for it and names it.
                cursor = Some((section, offset));
                break;
            }
            // Node drops from a later pattern's section the lines an earlier one showed; a cursor cannot know what an earlier
            // response showed, so here each section is its own complete result and a line two patterns match is in both.
            let body = paged.text.clone();
            if body == no_matches(true) || body == no_matches(false) {
                missed.push(label_of(i, j));
                continue;
            }
            if body.trim().is_empty() {
                continue;
            }
            used += header.len() + body.len() + 2;
            parts.push(format!("{header}{body}"));
            delivered_units += paged.delivered;
            // The page ends where the section does not: whatever cut it (the byte cap, the result limit, or a result
            // named instead of shown), the cursor is the first result after what was delivered or named.
            if let Some(next) = paged.next {
                cursor = Some((section, next));
                cut_by_cap = paged.by_cap;
                break;
            }
        }
        if !missed.is_empty() {
            let kind = match (by_path, by_pattern) {
                (true, true) => "sections",
                (true, false) => "paths",
                _ => "patterns",
            };
            let all_missed = missed.len() == total && parts.is_empty();
            parts.push(if all_missed {
                no_matches(true)
            } else {
                format!("{} {kind}={}", no_matches(true), serde_json::to_string(&missed).unwrap_or_default())
            });
        }
        let mut text = format!("{note}{}", parts.join("\n\n"));
        if let Some((section, offset)) = cursor {
            *complete &= !cut_by_cap;
            let reached =
                if cut_by_cap { format!("response limit {}", format_cap_size(cap)) } else { format!("result limit {}", Window::of(args, mode).limit) };
            text.push_str(&format!(
                "\n[{reached} reached after {delivered_units} result(s); next is section {section} ({}) offset {offset}. Continue with same grep call + {{\"section\":{section},\"offset\":{offset}}}]",
                label_of(section / pats.len(), section % pats.len()),
            ));
        }
        Ok(Some(text))
    }

    /// grep-pattern-fanout.mjs `runCombinedFanout`: one scan carrying every pattern over a folder, its lines attributed
    /// to each pattern they match, when every pattern compiles as a JavaScript regex. It keeps `min(4000, max(400,
    /// (offset + limit + 4) × patterns))` lines (300 per pattern when unlimited); past that, or over a file, a missing
    /// path or a pattern the scan refuses, it declines (`None`). Its sections know their totals.
    async fn combined_patterns(
        &self,
        (ctx, sources): GrepIo<'_>,
        args: &JsonValue,
        patterns: &[String],
        budget: usize,
    ) -> Result<Option<(Vec<String>, Vec<String>, Option<String>)>, ToolError> {
        // `new RegExp(p, request.caseInsensitive ? 'i' : '')`, `caseInsensitive` being `args['-i'] === true`.
        let flags = if args.get("-i") == Some(&JsonValue::Bool(true)) { "i" } else { "" };
        let Ok(regexes) = patterns.iter().map(|p| easyhub_js::JsRegex::new(p, flags)).collect::<Result<Vec<_>, _>>() else {
            return Ok(None);
        };
        let window = Window::of(args, Mode::Content);
        if multiline_mode(args) {
            return Ok(None);
        }
        let per_window = if window.limit == usize::MAX { 300 } else { window.offset.saturating_add(window.limit).saturating_add(4) };
        let cap = per_window.saturating_mul(patterns.len()).clamp(400, 4000);
        // `combinedBulkHint`: sent as a bulk search unless a glob or a type narrows it (grep-pattern-fanout.mjs:249).
        let class = if arg_strings(args, "glob").is_empty() && arg_str(args, "type").is_none() { SearchClass::Bulk } else { SearchClass::Interactive };
        let Some(mut found) = declined_on_failure(self.collect(ctx, args, &combined_regex(patterns), Mode::Content, Some(cap + 1), class).await)? else {
            return Ok(None);
        };
        if !found.errors.is_empty() || found.single || found.binary_skipped > 0 || !found.binary_matched.is_empty() {
            return Ok(None);
        }
        // `runCombinedFanout`: a partial scan (its deadline cut it, or a file could not be read) keeps the lines it found
        // (the server's window, at most the cap) and declines only when it found none; one that ran past its cap
        // declines.
        let partial = found.timed_out || found.scan_errors > 0;
        if partial {
            if found.all.is_empty() {
                return Ok(None);
            }
            found.all.truncate(cap);
        } else if !found.complete || found.all.len() > cap {
            return Ok(None);
        }
        // The stream's lines as ripgrep printed them: `path:line:text`, the path with the platform's separator, the text
        // clipped at 500 columns.
        let lines: Vec<String> =
            found.all.iter().map(|(label, h)| format!("{}:{}:{}", label.replace('/', std::path::MAIN_SEPARATOR_STR), h.line, h.text)).collect();
        let Some((by_pattern, residual)) = attribute_combined(&lines, &regexes) else { return Ok(None) };
        let mut bodies = Vec::with_capacity(patterns.len());
        for (pattern, indices) in patterns.iter().zip(&by_pattern) {
            bodies.push(if indices.is_empty() {
                no_matches(!partial)
            } else {
                let all: Vec<(String, Hit)> = indices.iter().map(|&i| found.all[i].clone()).collect();
                let shape = Shape { mode: Mode::Content, single: false, fanout: true, complete: !partial, totals: Totals::Combined };
                render((ctx, sources), &all, &window, shape, pattern, budget, false).await?.0
            });
        }
        let residual = residual.into_iter().map(|i| lines[i].clone()).collect();
        Ok(Some((bodies, residual, partial.then(|| partial_warning(found.timed_out, found.scan_errors, true)))))
    }

    /// grep-pattern-fanout.mjs `fanoutPrefilterCandidates`: before the per-pattern greps, one files-with-matches scan of
    /// every pattern over a folder; when it completes with no file the call is one no-match answer. A file, a missing
    /// path or a scan error leaves the per-pattern greps to answer.
    async fn no_candidate_files(&self, ctx: &ToolContext, args: &JsonValue, patterns: &[String]) -> Result<bool, ToolError> {
        // Sent as a bulk search (grep-pattern-fanout.mjs:76).
        let Some(found) = declined_on_failure(self.collect(ctx, args, &combined_regex(patterns), Mode::Files, Some(1), SearchClass::Bulk).await)? else {
            return Ok(false);
        };
        Ok(found.complete && found.errors.is_empty() && !found.single && found.all.is_empty() && found.binary_skipped == 0 && found.binary_matched.is_empty())
    }

    /// Whether `raw` names an existing file (a missing path or a stat failure is left to the scan to answer).
    async fn names_a_file(&self, ctx: &ToolContext, raw: &str) -> bool {
        let Ok(Ok(abs)) = super::super::read::guarded_target(ctx, raw).await else { return false };
        matches!(guarded(ctx, "grep", ctx.files.stat(ctx.io.interactive, abs)).await, Ok(Ok(stat)) if stat.kind == EntryKind::File)
    }

    /// Every root's hits (at most `bound` in all, in scan order), labelled and sorted.
    async fn collect(
        &self,
        ctx: &ToolContext,
        args: &JsonValue,
        pattern: &str,
        mode: Mode,
        bound: Option<usize>,
        class: SearchClass,
    ) -> Result<Collected, ToolError> {
        let mut roots = arg_strings(args, "path");
        if roots.is_empty() {
            roots.push(".".to_owned());
        }
        let globs = arg_strings(args, "glob");
        let mut all: Vec<(String, Hit)> = Vec::new();
        let mut complete = true;
        let mut errors: Vec<String> = Vec::new();
        let mut single = false;
        let mut all_bad = true;
        let mut timed_out = false;
        let mut scan_errors = 0;
        let mut binary_skipped = 0usize;
        let mut binary_matched = Vec::new();
        for raw in &roots {
            let left = bound.map(|n| n.saturating_sub(all.len()));
            // A bulk scan (a fan-out's prefilter or combined pass, `bulkHint`) takes its turn on the broad-search gate as
            // Node's client makes it (search-admission.mjs `isBroadSearchRequest`); the others pass it.
            // Node's fan-out stats the path first and declines a path that is not a folder before any scan is sent
            // (`fanoutPrefilterCandidates`, `streamCombinedLines`: `if (!preStat.isDirectory()) return null`), so a bulk pass over
            // one file never takes a turn on the gate: it is answered as the decline it is (`single`).
            if class == SearchClass::Bulk && roots.len() == 1 && self.names_a_file(ctx, raw).await {
                single = true;
                continue;
            }
            let scanned = if class == SearchClass::Bulk {
                broad_search(ctx, BROAD_REFUSALS[3], |budget| self.run_one_root(ctx, (raw, args, pattern, &globs), mode, left, class, budget)).await?
            } else {
                self.run_one_root(ctx, (raw, args, pattern, &globs), mode, left, class, u64::MAX).await?
            };
            complete &= scanned.complete;
            timed_out |= scanned.timed_out;
            scan_errors += scanned.scan_errors;
            binary_skipped += scanned.binary_skipped;
            if let Some(matched) = scanned.binary_matched {
                binary_matched.push(matched);
            }
            single = scanned.single_file && roots.len() == 1;
            if !scanned.error.is_empty() {
                all_bad &= scanned.bad_pattern;
                errors.push(scanned.error);
                continue;
            }
            all.extend(label_hits(ctx, raw, scanned.single_file, scanned.hits)?);
        }
        sort_hits(&mut all, mode);
        Ok(Collected { all, complete, timed_out, scan_errors, binary_skipped, binary_matched, errors, single, all_bad })
    }

    /// grep-path-fanout.mjs `runCombinedPathFanout`: one scan over every path, attributed back to each path's section,
    /// when the call is one pattern outside `count` mode over existing, non-glob, non-share paths none of which lies in
    /// another and which share one filter set. The scan keeps `min(4000, max(400, (offset + limit + 4) × paths))` hits
    /// (300 per path when unlimited); past that, or when a path cannot be scanned, it declines (`None`) and every path is
    /// searched on its own. Its sections know their totals.
    async fn combined_paths(
        &self,
        (ctx, sources): GrepIo<'_>,
        args: &JsonValue,
        list: &[String],
        patterns: &[String],
        budget: usize,
    ) -> Result<Option<Vec<String>>, ToolError> {
        let Some((pattern, sections)) = self.combined_collect(ctx, args, list, patterns).await? else { return Ok(None) };
        let window = Window::of(args, mode_of(args));
        let mut bodies = Vec::with_capacity(sections.len());
        for (hits, is_file) in &sections {
            bodies.push(if hits.is_empty() {
                no_matches(true)
            } else {
                let shape = Shape { mode: mode_of(args), single: *is_file, fanout: false, complete: true, totals: Totals::Combined };
                render((ctx, sources), hits, &window, shape, &pattern, budget, false).await?.0
            });
        }
        Ok(Some(bodies))
    }

    /// The scan of [`Self::combined_paths`]: the single pattern and each path's hits (in scan order, with whether the path is
    /// a file), or `None` when the call is not one the combined scan takes.
    async fn combined_collect(
        &self,
        ctx: &ToolContext,
        args: &JsonValue,
        list: &[String],
        patterns: &[String],
    ) -> Result<Option<(String, Vec<(Vec<(String, Hit)>, bool)>)>, ToolError> {
        let mode = mode_of(args);
        let single: Vec<&String> = patterns.iter().filter(|p| !p.is_empty()).collect();
        // `combinedPathRequest`: no `multiline: true`, one pattern, nothing ripgrep's default engine
        // refuses (arg-guard.mjs `hasUnsupportedRipgrepRegex`).
        let [pattern] = single.as_slice() else { return Ok(None) };
        if mode == Mode::Count || multiline_mode(args) || UNSUPPORTED_REGEX.is_match(pattern) {
            return Ok(None);
        }
        let window = Window::of(args, mode);
        let globs = arg_strings(args, "glob");
        let include_noise = arg_bool(args, "include_noise");
        // `resolvePathRoots`, then `combinedPathRgArgs`' one-filter-set rule: a path inside a noise directory keeps
        // that directory, and a file operand drops the globs.
        let mut roots = Vec::with_capacity(list.len());
        for raw in list {
            if has_glob_magic(raw) || is_unc_or_smb(raw) {
                return Ok(None);
            }
            let Ok(abs) = super::super::read::guarded_target(ctx, raw).await? else {
                return Ok(None);
            };
            let Ok(stat) = guarded(ctx, "grep", ctx.files.stat(ctx.io.interactive, abs.clone())).await? else {
                return Ok(None);
            };
            let is_file = stat.kind == EntryKind::File;
            let kept: Vec<&str> = if include_noise {
                Vec::new()
            } else {
                NOISE_DIRS.iter().copied().filter(|n| abs.as_path().components().any(|c| c.as_os_str() == *n)).collect()
            };
            let rules = (kept, if is_file { Vec::new() } else { globs.clone() });
            roots.push((raw, abs, is_file, rules));
        }
        if roots.windows(2).any(|w| w[0].3 != w[1].3) {
            return Ok(None);
        }
        let key = |p: &AbsPath| {
            let s = fwd(p.as_path());
            let s = s.trim_end_matches('/').to_owned();
            if cfg!(windows) { s.to_lowercase() } else { s }
        };
        for (i, a) in roots.iter().enumerate() {
            for b in &roots[i + 1..] {
                let (l, r) = (key(&a.1), key(&b.1));
                if l == r || l.starts_with(&format!("{r}/")) || r.starts_with(&format!("{l}/")) {
                    return Ok(None);
                }
            }
        }
        let per_window = if window.limit == usize::MAX { 300 } else { window.offset.saturating_add(window.limit).saturating_add(4) };
        let cap = per_window.saturating_mul(roots.len()).clamp(400, 4000);
        enum CombinedAbort {
            Decline,
            Error(ToolError),
        }
        let scans = futures::future::try_join_all(roots.iter().map(|(raw, _, _, _)| async {
            let scanned = self.run_one_root(ctx, (raw, args, pattern, &globs), mode, Some(cap + 1), SearchClass::Interactive, u64::MAX).await;
            match declined_on_failure(scanned) {
                Ok(Some(s)) if s.complete && s.error.is_empty() && s.hits.len() <= cap && s.binary_skipped == 0 && s.binary_matched.is_none() => Ok(s),
                Ok(_) => Err(CombinedAbort::Decline),
                Err(e) => Err(CombinedAbort::Error(e)),
            }
        }))
        .await;
        let scans = match scans {
            Ok(scans) => scans,
            Err(CombinedAbort::Decline) => return Ok(None),
            Err(CombinedAbort::Error(e)) => return Err(e),
        };
        let mut sections = Vec::with_capacity(roots.len());
        let mut seen = 0usize;
        for ((raw, _, _, _), Scanned { hits, single_file: is_file, .. }) in roots.iter().zip(scans) {
            seen += hits.len();
            if seen > cap {
                return Ok(None);
            }
            let mut labelled = label_hits(ctx, raw, is_file, hits)?;
            sort_hits(&mut labelled, mode);
            sections.push((labelled, is_file));
        }
        Ok(Some((pattern.to_string(), sections)))
    }
}
