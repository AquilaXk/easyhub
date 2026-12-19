use super::common::*;
use super::glob_scope::*;
use super::grep_format::*;
use super::*;

impl GrepTool {
    pub(super) async fn run_one_root(
        &self,
        ctx: &ToolContext,
        (raw, args, pattern, globs): (&str, &JsonValue, &str, &[String]),
        mode: Mode,
        bound: Option<usize>,
        class: SearchClass,
        budget_ms: u64,
    ) -> Result<Scanned, ToolError> {
        let abs = match super::super::read::guarded_target(ctx, raw).await? {
            Ok(abs) => abs,
            Err(refusal) => {
                return Ok(Scanned {
                    hits: Vec::new(),
                    complete: true,
                    timed_out: false,
                    scan_errors: 0,
                    binary_skipped: 0,
                    binary_matched: None,
                    error: refusal,
                    single_file: false,
                    bad_pattern: false,
                });
            }
        };
        let stat = match guarded(ctx, "grep", ctx.files.stat(ctx.io.interactive, abs.clone())).await? {
            Ok(s) => s,
            Err(e) if super::super::not_found::missing_code(&e.kind).is_some() => {
                let code = super::super::not_found::missing_code(&e.kind).unwrap_or("ENOENT");
                let error = super::super::not_found::grep_missing(ctx, &abs, raw, code).await;
                return Ok(Scanned {
                    hits: Vec::new(),
                    complete: true,
                    timed_out: false,
                    scan_errors: 0,
                    binary_skipped: 0,
                    binary_matched: None,
                    error,
                    single_file: false,
                    bad_pattern: false,
                });
            }
            Err(e) => return Err(fs_failure(&e, raw)),
        };
        let single_file = stat.kind == EntryKind::File;
        let (request, deadlines) = scan_request(&abs, single_file, (args, pattern, globs), (mode, bound, class), budget_ms, ctx);
        let mut stream = if mode == Mode::Content {
            ctx.files.search_text(ctx.io.maintenance, request.clone())
        } else {
            ctx.files.search_summary(ctx.io.maintenance, request.clone())
        };
        let mut scanned = self.drain_scan(ctx, &mut *stream, (mode, bound), (pattern, request.multiline), deadlines, single_file).await?;
        if single_file && !arg_bool(args, "text") && scanned.binary_skipped > 0 {
            let probe_req = SearchRequest { binary_as_text: true, first_per_file: true, limit: None, ..request };
            let mut probe_stream = ctx.files.search_summary(ctx.io.maintenance, probe_req);
            if let Ok(probe) = self
                .drain_scan(ctx, &mut *probe_stream, (Mode::Files, Some(1)), (pattern, request.multiline), SearchDeadlines::within(ctx, budget_ms), true)
                .await
                && probe.hits.iter().any(|h| h.count > 0)
            {
                scanned.binary_matched = Some(display_path(abs.as_path(), &ctx.cwd));
                scanned.binary_skipped = scanned.binary_skipped.saturating_sub(1);
            }
        }
        Ok(scanned)
    }
}

/// The scan of one root as a server request, and the deadlines it runs under.
fn scan_request(
    abs: &AbsPath,
    single_file: bool,
    (args, pattern, globs): (&JsonValue, &str, &[String]),
    (mode, bound, class): (Mode, Option<usize>, SearchClass),
    budget_ms: u64,
    ctx: &ToolContext,
) -> (SearchRequest, SearchDeadlines) {
    let include_noise = arg_bool(args, "include_noise");
    let (root, mut include_globs) = if single_file {
        let parent = AbsPath::new(abs.as_path().parent().unwrap_or(abs.as_path()).to_path_buf()).unwrap_or_else(|| abs.clone());
        // Anchored to the parent: a bare name would match that name in every folder below it.
        let name = abs.as_path().file_name().map(|n| format!("/{}", escape_glob(&n.to_string_lossy())));
        (parent, name.into_iter().collect::<Vec<_>>())
    } else {
        (abs.clone(), Vec::new())
    };
    let mut exclude_globs = Vec::new();
    if single_file {
        // The file is its parent's own entry: no folder beside it is entered to find it.
        exclude_globs.push("/*/".to_owned());
    }
    // grep-request.mjs `resolveGrepScope`: a caller's glob with each Windows `\` a `/` (`canonicalizeGlobSlashes`).
    for g in globs.iter().map(|g| canonical_glob_slashes(g)) {
        match g.strip_prefix('!') {
            Some(neg) => exclude_globs.push(neg.to_owned()),
            // A file operand is its one candidate: an include glob, which only ever added files beside the name it
            // matched, neither widens nor narrows it (the file is searched whether the glob matches it or not).
            None if single_file => {}
            None => include_globs.push(g),
        }
    }
    if !include_noise {
        for n in NOISE_DIRS {
            // A noise directory the caller explicitly searches inside stays visible.
            let inside = abs.as_path().components().any(|c| c.as_os_str() == *n);
            if !inside {
                exclude_globs.push(format!("**/{n}/**"));
            }
        }
    }
    let deadlines = SearchDeadlines::within(ctx, budget_ms);
    let request = SearchRequest {
        root,
        pattern: pattern.to_owned(),
        regex: true,
        // `-i` (`caseInsensitive` of grep-request.mjs, ripgrep's `-i`).
        case_sensitive: args.get("-i") != Some(&JsonValue::Bool(true)),
        include_globs,
        exclude_globs,
        include_hidden: true,
        // A file named as the path is searched whatever the ignore rules say, as ripgrep does a file operand.
        respect_ignore: !include_noise && !single_file,
        // Explicit opt-in multiline (`-U --multiline-dotall`), PCRE2 (`-P`), and `text` (`--text`).
        multiline: multiline_mode(args),
        pcre2: UNSUPPORTED_REGEX.is_match(pattern),
        binary_as_text: arg_bool(args, "text"),
        // The scan itself ends at the window (a file list or counts read every match), as Node's server's
        // `collect_until` does; an unlimited listing at the 200,000-match content cap. The sink below takes one
        // hit before it checks a spent bound, so a bound of 0 still reads one.
        limit: (mode == Mode::Content).then(|| bound.map_or(CONTENT_MATCH_CAP, |n| n.max(1))),
        // A file list reads each file to its first match (`--files-with-matches`).
        first_per_file: mode == Mode::Files,
        deadline: Some(deadlines.soft.into_std()),
        class,
    };
    (request, deadlines)
}

impl GrepTool {
    async fn drain_scan(
        &self,
        ctx: &ToolContext,
        stream: &mut dyn easyhub_core_api::domain::common::EventSource<Result<SearchMatch, FsError>>,
        (mode, bound): (Mode, Option<usize>),
        (pattern, multiline): (&str, bool),
        deadlines: SearchDeadlines,
        single_file: bool,
    ) -> Result<Scanned, ToolError> {
        let mut hits = Vec::new();
        let mut summaries = std::collections::HashMap::<AbsPath, u64>::new();
        let mut binary_skipped = std::collections::HashSet::<AbsPath>::new();
        let mut errors = 0usize;
        let mut bad_pattern = None;
        let mut timed_out = false;
        let mut refused = None;
        // The stream is read to its end, past the bound: the scan stops itself at its limit, and the deadline it may
        // report after its last match belongs to the answer (Node's server checks it once more after its scan).
        let end = pull_until(ctx, stream, (self.timer)(deadlines.hard.into_std()), |item| {
            match item {
                Ok(SearchMatch { path, line: 0, column: 0, count: 0, .. }) => {
                    binary_skipped.insert(path);
                }
                Ok(SearchMatch { path, line, text, count, .. }) => {
                    if mode == Mode::Content {
                        if hits.len() >= CONTENT_MATCH_CAP {
                            return false;
                        }
                        if !bound.is_some_and(|n| hits.len() >= n.max(1)) {
                            hits.push(Hit { path, line, text, count });
                        }
                    } else if mode == Mode::Count {
                        *summaries.entry(path).or_default() += count;
                    } else if !bound.is_some_and(|n| summaries.len() >= n.max(1)) {
                        summaries.entry(path).or_insert(count);
                    }
                }
                Err(FsError { kind: FsErrorKind::TimedOut, path, .. }) => {
                    timed_out = true;
                    // A file the deadline cut is not answered in part.
                    if let Some(cut) = path {
                        hits.retain(|h| h.path != cut);
                        summaries.remove(&cut);
                        binary_skipped.remove(&cut);
                    }
                }
                Err(e) => match e.kind {
                    FsErrorKind::InvalidPattern { message } => bad_pattern = Some(message),
                    ref kind @ (FsErrorKind::Saturated | FsErrorKind::CancelStalled { .. }) => refused = refusal_reason(kind),
                    _ => {
                        errors += 1;
                        // A file whose search failed is not answered in part (Node's server drops its printed lines).
                        if let Some(failed) = e.path {
                            hits.retain(|h| h.path != failed);
                            summaries.remove(&failed);
                            binary_skipped.remove(&failed);
                        }
                    }
                },
            }
            true
        })
        .await;
        let complete = match end {
            PullEnd::Cancelled => return Err(cancelled()),
            PullEnd::Deadline => false,
            // A file the scan could not read leaves the answer incomplete (serve_search/search.rs `response_window`).
            PullEnd::Exhausted => !timed_out && errors == 0,
            // The search's hard deadline: the server never answered (`requestNative`'s timer, `timeoutError`); the search
            // was stopped as Node's client cancels and then ends its server.
            PullEnd::Timer => {
                let text = format!("Error: native content search exceeded its {}ms total deadline.", deadlines.hard_ms);
                return Err(fail(ToolErrorCode::Failed { reason: text.clone() }, text));
            }
        };
        if let Some(reason) = refused {
            return Err(refusal(reason));
        }
        // Clean parser text without doubled "regex parse error:" prefix or grep-regex's internal `(?:…)` wrapper.
        if let Some(message) = bad_pattern {
            let (clean, needs_multiline) = if UNSUPPORTED_REGEX.is_match(pattern) {
                (message, false)
            } else {
                match regex::Regex::new(pattern).err() {
                    Some(err) => (err.to_string(), false),
                    None => {
                        let needs = !multiline && (has_regex_newline(pattern) || message.contains("'\\n'") || message.contains("line terminator"));
                        (message, needs)
                    }
                }
            };
            let hint = if needs_multiline { "; set multiline:true to match across lines" } else { "" };
            let error =
                if clean.starts_with("regex parse error") { format!("Error: {clean}{hint}") } else { format!("Error: regex parse error: {clean}{hint}") };
            return Ok(Scanned {
                hits: Vec::new(),
                complete: true,
                timed_out: false,
                scan_errors: 0,
                binary_skipped: 0,
                binary_matched: None,
                error,
                single_file,
                bad_pattern: true,
            });
        }
        if mode != Mode::Content {
            // Summaries have no line number; counts are identified by path rather than this sentinel.
            hits = summaries.into_iter().map(|(path, count)| Hit { path, line: 0, text: String::new(), count }).collect();
        }
        Ok(Scanned {
            hits,
            complete,
            timed_out,
            scan_errors: errors,
            binary_skipped: binary_skipped.len(),
            binary_matched: None,
            error: String::new(),
            single_file,
            bad_pattern: false,
        })
    }
}
