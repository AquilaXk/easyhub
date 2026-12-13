//! Legacy `path` calls, glance modes (`head`, `tail`, `count`, `summary`, `hex`), and missing-file diagnostics for `read`.

use std::path::Path;

use easyhub_core_api::domain::common::AbsPath;
use easyhub_core_api::domain::fs::{EntryKind, FsErrorKind, ReadRange, WalkRequest};
use easyhub_core_api::domain::tool::{ToolContext, ToolError, ToolOutcome, ToolOutput};
use easyhub_protocol::JsonValue;

use super::super::common::{NOISE_DIRS, PullEnd, compare_names, display_path, fs_failure, fwd, guarded, invalid, output_max_bytes, pull_all};
use super::super::read_batch::{BEntry, is_incomplete};
use super::super::read_legacy;
use super::super::read_paths;
use super::super::read_state::{FileVersion, LineRange, SnapshotMeta, hash_text};
use super::args::{
    exists, guarded_target, js_tail, legacy_batch_entry, normalize_read_path, path_is_absent, read_display_path, read_failure, read_range, read_target,
    resolve_stat,
};
use super::window::{ReadText, decode_for_read, render_read_line, utf16_bom};
use super::{HUGE_CHUNK, MAX_FILE_BYTES, Observed, READ_STREAM_RANGE_MIN_BYTES, ReadTool, batch_parts, refused_partial, scope_of};

/// Fixed entry cap of the "same filename elsewhere" diagnostic scan.
const NEAR_SCAN_ENTRIES: usize = 1_000;
const FIND_NUDGE: &str = "Locate with find on the basename before retrying.";
const ENOENT_ABSENT: &str = " Nothing same-named elsewhere in the project scan — treat the path as absent (create it if the task requires).";

/// The calls that name the executor's own `path`: Node's `guardRead`, then `executeReadToolBody`.
impl ReadTool {
    pub(super) async fn call_legacy(&self, ctx: &ToolContext, args: JsonValue) -> ToolOutcome {
        let kind = read_legacy::describe_type(&args);
        let JsonValue::Object(mut map) = args else {
            let text = if kind == "null" {
                "Error: read requires arguments object (got null)".to_owned()
            } else {
                format!("Error: read arguments must be an object (got {kind})")
            };
            return Err(invalid("args", "type", text));
        };
        let injected = read_legacy::guard_read(&mut map).map_err(|text| invalid("path", "guard", text))?;
        if let Some(state) = &self.state {
            state.ensure_scope(&scope_of(ctx)).await;
        }
        match map.get("path").cloned() {
            Some(JsonValue::String(raw)) => {
                let be = BEntry {
                    path: raw,
                    mode: map.get("mode").and_then(JsonValue::as_str).map(str::to_owned),
                    n: map.get("n").filter(|v| !v.is_null()).cloned(),
                    offset: map.get("offset").and_then(JsonValue::as_f64),
                    limit: map.get("limit").and_then(JsonValue::as_f64),
                    full: map.get("full").and_then(JsonValue::as_bool),
                    tail: map.get("tail").and_then(js_tail),
                    injected,
                    pages: map.get("pages").cloned(),
                    ..BEntry::default()
                };
                self.run_top(ctx, be, 0).await
            }
            Some(JsonValue::Array(items)) => self.legacy_batch(ctx, &map, &items, injected).await,
            other => {
                let got = read_legacy::describe_type(&other.unwrap_or(JsonValue::Null));
                Err(invalid("path", "type", format!("Error: read arg \"path\" must be string, string[], or object[] (got {got})")))
            }
        }
    }

    /// `executeBatchRead` over a `path` array. Region objects (`batchEntriesFromArgs` /
    /// `objectBatchEntry`) carry their own options and are merged and coalesced; a string, or an
    /// object met after a string, takes the call's.
    async fn legacy_batch(&self, ctx: &ToolContext, map: &read_legacy::Obj, items: &[JsonValue], injected: bool) -> ToolOutcome {
        let object = matches!(items.first(), Some(JsonValue::Object(_)));
        let mut entries = Vec::with_capacity(items.len());
        for item in items {
            entries.push(legacy_batch_entry(ctx, map, item, object, injected).await?);
        }
        let results = self.pipeline(ctx, entries, object, output_max_bytes(), true, 0).await?;
        if let Some(refused) = refused_partial(map.get("reject_partial"), &results) {
            return refused;
        }
        let meta = is_incomplete(&results).then(|| serde_json::json!({ "complete": false }));
        Ok(ToolOutput { parts: batch_parts(&results), meta, ..ToolOutput::default() })
    }

    /// `isWSL`, once: the environment, else the kernel's `/proc/version`.
    pub(super) async fn settle_wsl(&self, ctx: &ToolContext) {
        if read_paths::wsl_known() {
            return;
        }
        let version = if cfg!(target_os = "linux") {
            match AbsPath::new("/proc/version") {
                Some(path) => match ctx.files.read(ctx.io.interactive, path, ReadRange::default()).await {
                    Ok(b) => Some(String::from_utf8_lossy(&b.bytes).into_owned()),
                    Err(_) => None,
                },
                None => None,
            }
        } else {
            None
        };
        read_paths::set_wsl(version.as_deref());
    }

    async fn pieces_inside_cwd(ctx: &ToolContext, pieces: &[String]) -> bool {
        let real = |path: std::path::PathBuf| async move {
            easyhub_workspace::lanes::run_in(ctx.io.interactive, &ctx.cancel, move |lane| easyhub_workspace::pathguard::canonical(lane, &path).ok())
                .await
                .ok()
                .flatten()
        };
        let root = real(ctx.cwd.as_path().to_path_buf()).await;
        let mut inside = true;
        for piece in pieces {
            let piece = normalize_read_path(piece);
            let target = match (&root, piece.as_str()) {
                (_, "." | "..") | (None, _) => None,
                (Some(_), _) => match guarded_target(ctx, &piece).await {
                    Ok(Ok(abs)) => real(abs.as_path().to_path_buf()).await,
                    _ => None,
                },
            };
            inside &= match (&root, target) {
                (Some(root), Some(target)) => target != *root && easyhub_workspace::pathguard::is_within(root, &target),
                _ => false,
            };
        }
        inside
    }

    pub(super) async fn split_joined_path_scopes(&self, ctx: &ToolContext, map: &mut read_legacy::Obj) -> Result<(), ToolError> {
        const LIMIT: usize = 10;
        let refuse = |text: String| invalid("path", "joined", text);
        for key in ["path", "file_path"] {
            let Some(JsonValue::String(value)) = map.get(key) else { continue };
            let value = value.clone();
            let named = normalize_read_path(&value);
            if !value.trim().contains(|c: char| c == ',' || easyhub_js::is_js_space(c)) || !path_is_absent(ctx, &named).await? {
                continue;
            }
            let pieces: Vec<String> = value.split(|c: char| c == ',' || easyhub_js::is_js_space(c)).filter(|p| !p.is_empty()).map(str::to_owned).collect();
            if pieces.len() < 2 {
                continue;
            }
            let mut all_exist = true;
            for piece in &pieces {
                all_exist &= exists(ctx, &normalize_read_path(piece)).await?;
            }
            if !all_exist {
                continue;
            }
            if !Self::pieces_inside_cwd(ctx, &pieces).await {
                return Err(refuse(format!(
                    "Error: read arg \"{key}\" joins several paths in one string, and one is \".\", \"..\", a parent of the working directory or outside it, so it is not split automatically. To pass several paths, send an array (path[]), not a comma- or space-joined string."
                )));
            }
            if pieces.len() > LIMIT {
                return Err(refuse(format!(
                    "Error: read arg \"{key}\" joins {} paths in one string ({} given, max {LIMIT}); split or pass the parent directory.",
                    pieces.len(),
                    pieces.len()
                )));
            }
            map.insert(key.to_owned(), JsonValue::Array(pieces.into_iter().map(JsonValue::String).collect()));
        }
        Ok(())
    }

    /// `executeHeadTool` / `executeTailTool` / `executeWcTool` / `executeSummaryTool` /
    /// `executeHexTool` over a file read whole: the numbered text a mode answers with.
    pub(super) async fn glance_text(
        &self,
        ctx: &ToolContext,
        path: &str,
        mode: &str,
        n: Option<&JsonValue>,
        offset: Option<f64>,
        seen: &mut Option<Observed>,
    ) -> Result<String, ToolError> {
        let (abs, stat) = match resolve_stat(ctx, path).await? {
            Ok(pair) => pair,
            Err(refusal) => return Ok(refusal),
        };
        let shown = read_display_path(abs.as_path(), &ctx.cwd);
        let named = path.replace('\\', "/");
        let stat = match stat {
            Ok(s) => s,
            Err(err) if err.kind == FsErrorKind::NotFound || err.kind == FsErrorKind::NotADirectory => {
                // The summary reader words the missing path relative to the working directory.
                return Ok(Self::glance_not_found(ctx, &abs, mode == "summary").await);
            }
            Err(err) => return Err(fs_failure(&err, &shown)),
        };
        match stat.kind {
            EntryKind::Dir => return Ok("Error: EISDIR: illegal operation on a directory, read".to_owned()),
            EntryKind::Special => {
                return Ok(format!("Error: cannot read special file (FIFO / character / block device / socket): {path}"));
            }
            _ => {}
        }
        let key_path = super::super::read_state::canonical_key(&fwd(abs.as_path()));
        let version = FileVersion::of(&stat);
        let mut observe = |meta: SnapshotMeta| {
            *seen = version.map(|v| Observed { path: key_path.clone(), version: v, meta });
        };
        if mode == "hex" {
            let count = read_legacy::mode_count(n, 256, 16, 8192) as u64;
            let from = offset.filter(|o| o.is_finite() && *o > 0.0).map_or(0, |o| o.trunc() as u64);
            let bytes = read_range(ctx, &abs, &shown, from, count).await?;
            observe(SnapshotMeta { ranges: Some(Vec::new()), ..SnapshotMeta::new("read_hex") });
            return Ok(read_legacy::hex_text(&named, &bytes, from, stat.len));
        }
        if stat.len > MAX_FILE_BYTES {
            return self.glance_large(ctx, (&abs, &shown, &named), mode, n, stat.len, &mut observe).await;
        }
        let bytes = match guarded(ctx, "read", ctx.files.read(ctx.io.interactive, abs.clone(), ReadRange::default())).await? {
            Ok(b) => b.bytes,
            Err(err) => return Err(read_failure(&err, &abs, &shown)),
        };
        let content = match glance_content(&bytes, stat.len, &named) {
            Ok(content) => content,
            Err(refusal) => return Ok(refusal),
        };
        let streamed = stat.len > READ_STREAM_RANGE_MIN_BYTES;
        let window = |rows: (String, Option<read_legacy::Seen>), source: &str, observe: &mut (dyn FnMut(SnapshotMeta) + Send)| {
            if let Some(s) = rows.1 {
                let ranges = if s.whole { vec![LineRange::WHOLE] } else { vec![LineRange { start: s.start, end: Some(s.end) }] };
                observe(SnapshotMeta {
                    ranges: Some(ranges),
                    content_hash: s.whole.then(|| hash_text(&content)),
                    file_line_count: Some(s.total),
                    ..SnapshotMeta::new(source)
                });
            }
            rows.0
        };
        Ok(match mode {
            "head" => window(
                read_legacy::head_rows(&content, read_legacy::mode_count(n, 20, 1, 2000) as usize),
                if streamed { "read_head_stream" } else { "read_head" },
                &mut observe,
            ),
            "tail" => window(
                read_legacy::tail_rows(&content, read_legacy::mode_count(n, 20, 1, 2000) as usize),
                if streamed { "read_tail_window" } else { "read_tail" },
                &mut observe,
            ),
            "count" => read_legacy::text_stats(&content, stat.len),
            _ => {
                observe(SnapshotMeta { ranges: Some(Vec::new()), ..SnapshotMeta::new("read_summary") });
                read_legacy::summary_text(&named, &content, stat.len, read_legacy::mode_count(n, 200, 1, 1000) as usize, &render_read_line)
            }
        })
    }

    /// The glance modes over a file past the buffered cap (`read-mode-tool.mjs`, `read-streaming.mjs`):
    /// head reads from the front, tail from a window at the end, count and summary by passes over the
    /// file; none holds the file. A UTF-16 file is refused.
    async fn glance_large(
        &self,
        ctx: &ToolContext,
        (abs, shown, named): (&AbsPath, &str, &str),
        mode: &str,
        n: Option<&JsonValue>,
        size: u64,
        observe: &mut (dyn FnMut(SnapshotMeta) + Send),
    ) -> Result<String, ToolError> {
        let head = read_range(ctx, abs, shown, 0, size.min(64 * 1024)).await?;
        if mode == "tail" {
            let requested = read_legacy::mode_count(n, 20, 1, i64::MAX) as u64;
            return self.large_tail(ctx, (abs, shown, named), size, requested, &head, output_max_bytes()).await;
        }
        let tail = if size > head.len() as u64 && size > 4096 { read_range(ctx, abs, shown, size - 4096, 4096).await? } else { Vec::new() };
        let utf16 = utf16_bom(&head).is_some();
        if !utf16 && (head.contains(&0) || tail.contains(&0)) {
            return Ok(format!("Error: file appears to be binary (contains null bytes): {named}"));
        }
        if utf16 {
            return Ok(format!("Error: UTF-16 file too large for this mode ({size} bytes exceeds {MAX_FILE_BYTES}-byte cap): {}", fwd(abs.as_path())));
        }
        match mode {
            "head" => Self::large_head(ctx, (abs, shown), size, read_legacy::mode_count(n, 20, 1, 2000) as usize, observe).await,
            "count" => Ok(format!("lines\t{}\twords\t-\tbytes\t{size}\t(words skipped: file > cap)", Self::count_file_lines(ctx, abs, shown, size).await?)),
            _ => {
                let limit = read_legacy::mode_count(n, 200, 1, 1000) as usize;
                let stats = format!("lines\t{}\twords\t-\tbytes\t{size}", Self::count_file_lines(ctx, abs, shown, size).await?);
                observe(SnapshotMeta { ranges: Some(Vec::new()), ..SnapshotMeta::new("read_summary") });
                let symbols = Self::file_symbols(ctx, (abs, shown), size, limit).await?;
                Ok(read_legacy::summary_render(named, &stats, symbols, limit))
            }
        }
    }

    async fn count_file_lines(ctx: &ToolContext, abs: &AbsPath, shown: &str, size: u64) -> Result<u64, ToolError> {
        let (mut pos, mut lines, mut last) = (0_u64, 0_u64, None);
        while pos < size {
            let chunk = read_range(ctx, abs, shown, pos, HUGE_CHUNK).await?;
            if chunk.is_empty() {
                break;
            }
            pos += chunk.len() as u64;
            lines += chunk.iter().filter(|b| **b == b'\n').count() as u64;
            last = chunk.last().copied();
        }
        Ok(lines + u64::from(last.is_some_and(|b| b != b'\n')))
    }

    async fn large_head(
        ctx: &ToolContext,
        (abs, shown): (&AbsPath, &str),
        size: u64,
        limit: usize,
        observe: &mut (dyn FnMut(SnapshotMeta) + Send),
    ) -> Result<String, ToolError> {
        let (mut reader, mut lines, mut pos) = (read_legacy::LineReader::default(), Vec::new(), 0_u64);
        while pos < size && lines.len() < limit {
            let chunk = read_range(ctx, abs, shown, pos, HUGE_CHUNK).await?;
            if chunk.is_empty() {
                break;
            }
            pos += chunk.len() as u64;
            reader.feed(&chunk, &mut lines, limit);
        }
        if lines.len() < limit {
            reader.finish(&mut lines);
        }
        let rendered = lines
            .iter()
            .enumerate()
            .map(|(i, l)| render_read_line(i as u64 + 1, if i == 0 { l.strip_prefix('\u{feff}').unwrap_or(l) } else { l }))
            .collect::<Vec<_>>()
            .join("\n");
        let out = read_legacy::cap_shell_output(&rendered);
        if out == rendered && !lines.is_empty() {
            observe(SnapshotMeta { ranges: Some(vec![LineRange { start: 1, end: Some(lines.len() as u64) }]), ..SnapshotMeta::new("read_head_stream") });
        }
        Ok(out)
    }

    async fn file_symbols(ctx: &ToolContext, (abs, shown): (&AbsPath, &str), size: u64, limit: usize) -> Result<Vec<String>, ToolError> {
        let (mut reader, mut symbols, mut pos, mut line_no) = (read_legacy::LineReader::default(), Vec::new(), 0_u64, 0_u64);
        'file: while pos < size {
            let chunk = read_range(ctx, abs, shown, pos, HUGE_CHUNK).await?;
            if chunk.is_empty() {
                break;
            }
            pos += chunk.len() as u64;
            let mut lines = Vec::new();
            reader.feed(&chunk, &mut lines, usize::MAX);
            for line in lines {
                line_no += 1;
                let line = if line_no == 1 { line.strip_prefix('\u{feff}').unwrap_or(&line).to_owned() } else { line };
                if let Some(row) = read_legacy::symbol_row(line_no, &line, &render_read_line) {
                    symbols.push(row);
                    if symbols.len() >= limit {
                        break 'file;
                    }
                }
            }
        }
        if symbols.len() < limit {
            let mut last = Vec::new();
            reader.finish(&mut last);
            for line in last {
                if let Some(row) = read_legacy::symbol_row(line_no + 1, &line, &render_read_line) {
                    symbols.push(row);
                }
            }
        }
        Ok(symbols)
    }

    /// `openTextPathForReadMeta`'s missing-file message: the stat error, a near name, the siblings.
    async fn glance_not_found(ctx: &ToolContext, abs: &AbsPath, relative: bool) -> String {
        let cwd = fwd(ctx.cwd.as_path());
        // The summary reader normalizes the message a second time, against the working directory.
        let first = read_paths::redact(&fwd(abs.as_path()), None);
        let named = |p: &str| if relative { read_paths::redact(p, Some(&cwd)) } else { p.to_owned() };
        let at = if relative && (first.starts_with('/') || first.as_bytes().get(1) == Some(&b':')) { read_paths::redact(&first, Some(&cwd)) } else { first };
        let hint = match Self::similar_sibling(ctx, abs).await {
            Some(similar) => format!(" Did you mean \"{}\"?", named(&fwd(similar.as_path()))),
            None => String::new(),
        };
        let parent = match abs.as_path().parent() {
            Some(parent) => read_target(ctx, &fwd(parent)).await.ok().and_then(Result::ok),
            None => None,
        };
        let mut siblings: Vec<String> = match parent {
            Some(parent) => match ctx.files.list_dir(ctx.io.interactive, parent).await {
                Ok(entries) => entries
                    .iter()
                    .filter_map(|e| e.path.as_path().file_name().map(|n| n.to_string_lossy().into_owned()))
                    .filter(|n| !n.starts_with('.'))
                    .collect(),
                Err(_) => Vec::new(),
            },
            None => Vec::new(),
        };
        siblings.sort_by_key(|n| read_paths::dir_order_key(n));
        siblings.truncate(12);
        format!("Error: ENOENT: no such file or directory, stat '{at}'{hint} Siblings: [{}].", siblings.join(", "))
    }

    pub(super) async fn directory_error(&self, ctx: &ToolContext, abs: &AbsPath, raw: &str) -> String {
        let mut names: Vec<String> = match ctx.files.list_dir(ctx.io.interactive, abs.clone()).await {
            Ok(entries) => entries
                .iter()
                .map(|e| {
                    let n = e.path.as_path().file_name().map(|n| n.to_string_lossy().into_owned());
                    let n = n.unwrap_or_default();
                    if e.kind == EntryKind::Dir { format!("{n}/") } else { n }
                })
                .collect(),
            Err(_) => Vec::new(),
        };
        names.sort_by(|a, b| compare_names(a, b));
        names.truncate(20);
        let preview =
            if names.is_empty() { String::new() } else { format!("\nentries:\n{}", names.iter().map(|n| format!("- {n}")).collect::<Vec<_>>().join("\n")) };
        format!("Error: Directory: {raw}. Use list/glob to inspect directories; read expects a file.{preview}")
    }

    /// The `[path absent]` answer: a typed not-found rendered with sibling and
    /// same-name hints computed from directory listings.
    pub(crate) async fn not_found(ctx: &ToolContext, raw: &str, abs: &AbsPath) -> String {
        let answer = Self::not_found_hint(ctx, abs).await;
        // A path that looks like several joined ones is not a basename to locate: the array hint wins
        // (`finalizeReadFamilyEnoentTail`).
        if !super::super::not_found::joined_list(raw) {
            return answer;
        }
        let bare = answer.strip_suffix(&format!(" {FIND_NUDGE}")).unwrap_or(&answer);
        format!("{bare}{}", super::super::not_found::MULTI_PATH)
    }

    async fn not_found_hint(ctx: &ToolContext, abs: &AbsPath) -> String {
        let cwd_note = format!(" (relative paths resolve from {})", fwd(ctx.cwd.as_path()));
        let message = format!("ENOENT: no such file or directory, stat '{}'", abs.as_path().to_string_lossy());
        let head = format!("[path absent] {}", read_paths::normalize_error_message(&message, Some(&fwd(ctx.cwd.as_path()))));
        if let Some(similar) = Self::similar_sibling(ctx, abs).await {
            // `readNotFoundResponse`: the near name is the absolute path, not cwd-relative.
            let shown = super::super::patch_guard::normalize_output_path(&similar.as_path().to_string_lossy());
            return format!("{head} Did you mean \"{shown}\"?{cwd_note} {FIND_NUDGE}");
        }
        let target = abs.as_path().file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
        let (hits, exhaustive) = Self::same_name_elsewhere(ctx, &target, abs).await;
        if !hits.is_empty() {
            let list = hits.iter().map(|p| format!("\"{}\"", display_path(p.as_path(), &ctx.cwd))).collect::<Vec<_>>().join(", ");
            return format!("{head} Not found at this path; the same filename exists at: {list}. Read that path directly.{cwd_note} {FIND_NUDGE}");
        }
        if exhaustive {
            return format!("{head}{ENOENT_ABSENT}{cwd_note}");
        }
        format!("{head}{cwd_note} {FIND_NUDGE}")
    }

    async fn similar_sibling(ctx: &ToolContext, abs: &AbsPath) -> Option<AbsPath> {
        let parent = AbsPath::new(abs.as_path().parent()?.to_path_buf())?;
        let parent = read_target(ctx, &fwd(parent.as_path())).await.ok()?.ok()?;
        let entries = ctx.files.list_dir(ctx.io.interactive, parent).await.ok()?;
        let base = abs.as_path().file_name()?.to_string_lossy().into_owned();
        let stem = abs.as_path().file_stem()?.to_string_lossy().into_owned();
        let mut names: Vec<(String, AbsPath)> = entries
            .into_iter()
            .filter_map(|e| Some((e.path.as_path().file_name()?.to_string_lossy().into_owned(), e.path)))
            .filter(|(n, _)| *n != base)
            .collect();
        names.sort_by_key(|(n, _)| read_paths::dir_order_key(n));
        let same_stem = names.iter().find(|(n, _)| Path::new(n).file_stem().map(|s| s.to_string_lossy() == stem).unwrap_or(false));
        let case = names.iter().find(|(n, _)| n.to_lowercase() == base.to_lowercase());
        same_stem.or(case).map(|(_, p)| p.clone())
    }

    /// Up to three files with the same name under the cwd; `exhaustive` when
    /// the whole tree was scanned within the fixed entry cap.
    async fn same_name_elsewhere(ctx: &ToolContext, target: &str, missing: &AbsPath) -> (Vec<AbsPath>, bool) {
        if target.is_empty() {
            return (Vec::new(), false);
        }
        let Ok(Ok(root)) = read_target(ctx, &fwd(ctx.cwd.as_path())).await else { return (Vec::new(), false) };
        let prune: Vec<AbsPath> = NOISE_DIRS.iter().filter_map(|dir| AbsPath::new(root.as_path().join(dir))).collect();
        let mut walk = ctx.files.walk(
            ctx.io.maintenance,
            WalkRequest {
                root,
                recursive: true,
                include_hidden: false,
                respect_ignore: true,
                require_git: true,
                include_dirs: false,
                prune,
                descent: Default::default(),
                server: None,
            },
        );
        let mut hits = Vec::new();
        let mut scanned = 0usize;
        let mut exhausted = true;
        let end = pull_all(ctx, walk.as_mut(), |item| {
            let Ok(entry) = item else { return true };
            scanned += 1;
            if scanned > NEAR_SCAN_ENTRIES {
                exhausted = false;
                return false;
            }
            let name = entry.path.as_path().file_name().map(|n| n.to_string_lossy().to_lowercase());
            if name.as_deref() == Some(target) && entry.path.as_path() != missing.as_path() && !in_noise_dir(entry.path.as_path(), ctx.cwd.as_path()) {
                hits.push(entry.path);
            }
            hits.len() < 3
        })
        .await;
        let done = matches!(end, PullEnd::Exhausted) && exhausted && hits.len() < 3;
        hits.sort();
        (hits, done)
    }
}

/// The text a glance mode works over, or the refusal it answers with. A file of streaming size is decoded with U+FFFD
/// for its invalid bytes, as Node's streaming decoder does, and is not refused.
fn glance_content(bytes: &[u8], len: u64, named: &str) -> Result<String, String> {
    match decode_for_read(bytes) {
        ReadText::Binary => Err(format!("Error: file appears to be binary (contains null bytes): {named}")),
        ReadText::Text { text, utf16: true, .. } => Ok(text),
        ReadText::Text { utf16: false, .. } => {
            let body = bytes.strip_prefix(&[0xef, 0xbb, 0xbf][..]).unwrap_or(bytes);
            match std::str::from_utf8(body) {
                Ok(text) => Ok(text.to_owned()),
                Err(_) if len > READ_STREAM_RANGE_MIN_BYTES => Ok(String::from_utf8_lossy(body).into_owned()),
                Err(_) => Err("Error: invalid UTF-8 in text file: The encoded data was not valid for encoding utf-8".to_owned()),
            }
        }
    }
}

fn in_noise_dir(path: &Path, root: &Path) -> bool {
    let rel = path.strip_prefix(root).unwrap_or(path);
    rel.components().any(|c| NOISE_DIRS.contains(&c.as_os_str().to_string_lossy().as_ref()))
}
