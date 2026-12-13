//! `read`: line windows, binary preview, images, office/PDF through the
//! extension pool, batches and glob surveys (T §3.1).

mod args;
mod glance;
mod media;
#[cfg(test)]
mod office_text_tests;
mod window;

pub(crate) use args::normalize_input_path;
pub(super) use args::{guarded_target, has_line_coordinate, read_target, read_target_cached};
pub use media::READ_PDF_MAX_PAGES_PER_CALL;
pub(super) use window::content_hash_of;

use std::sync::Arc;

use async_trait::async_trait;
use easyhub_core_api::domain::ext::{ExtPool, ImageResizer};
use easyhub_core_api::domain::fs::{EntryKind, FsErrorKind, ReadRange};
use easyhub_core_api::domain::tool::{Tool, ToolContext, ToolError, ToolErrorCode, ToolOutcome, ToolOutput, ToolPart, ToolSpec};
use easyhub_protocol::JsonValue;

use super::common::*;
use super::read_batch::*;
use super::read_legacy;
use super::read_state::*;
use super::search::glob_files;
use crate::orch::util::spec_from_def;
use args::{
    apply_public_coordinate, canonical_path_key, expand_glob, limit_arg, line_coordinate, normalize_read_path, parse_public, read_display_path, read_failure,
    read_range, resolve_stat, split_glob,
};
use media::{Document, document_kind, is_notebook};
use window::{ReadText, binary_preview, buffered_snapshot, buffered_window, decode_for_read, invalid_utf8_note, smart_stream_summary, streamed_window};

const READ_SPEC: &str = include_str!("specs/read.json");
const MAX_FILE_BYTES: u64 = 10 * 1024 * 1024;
const GUARD_DEFAULT_LIMIT: u64 = 500;
const MAX_WINDOW: i64 = 100_000;
/// The most lines a from-the-end read of a file past the in-memory cap serves (`TAIL_MODE_LINES_MAX`).
const TAIL_MODE_LINES_MAX: u64 = 2000;
const PUBLIC_BATCH_LIMIT: usize = 10;
/// A file over this many bytes is streamed, not buffered (`READ_STREAM_RANGE_MIN_BYTES`).
const READ_STREAM_RANGE_MIN_BYTES: u64 = 128 * 1024;
/// A glob survey shares this many output bytes.
const SURVEY_BUDGET: usize = 10 * 1024;
/// A past-the-cap file is read this many bytes at a time.
const HUGE_CHUNK: u64 = 1024 * 1024;
const GLOB_SURVEY_LINES: u64 = 25;
const GLOB_SURVEY_FILES: usize = 10;

pub struct ReadTool {
    spec: ToolSpec,
    ext: Option<Arc<dyn ExtPool>>,
    /// The image resizer; `None` reads as Node without `sharp`.
    images: Option<Arc<dyn ImageResizer>>,
    /// What the session remembers of its reads; `None` is a read with no memory.
    state: Option<Arc<ReadState>>,
}

impl ReadTool {
    /// The read state this tool shares with `edit` and `apply_patch`, keyed by the call's thread.
    #[must_use]
    pub fn with_state(mut self, state: Arc<ReadState>) -> Self {
        self.state = Some(state);
        self
    }

    pub fn new(ext: Option<Arc<dyn ExtPool>>, images: Option<Arc<dyn ImageResizer>>) -> Self {
        Self { spec: spec_from_def(READ_SPEC, true, &[]), ext, images, state: None }
    }
}

struct Entry {
    path: String,
    offset: u64,
    tail: Option<u64>,
    limit: u64,
    ranged: bool,
    /// The window is the guard's default, not one the caller named (`BEntry::injected`).
    injected: bool,
    full: bool,
    base: u64,
}

/// What a read saw of a file, for the session's read state: the identity it read and what that
/// read gives a later one to rely on.
#[derive(Clone, Debug)]
struct Observed {
    path: String,
    version: FileVersion,
    meta: SnapshotMeta,
}

/// One entry's result: text, or text plus media parts.
#[derive(Default)]
struct Body {
    parts: Vec<ToolPart>,
    /// An image read's result (Node's structured `{ content }`), which a batch keeps as blocks.
    rich: bool,
    /// An answer Node's caller takes for a failed call (the notebook extractor's `Error:` strings).
    error: bool,
    incomplete: bool,
    observed: Option<Observed>,
}

impl Body {
    fn text(s: impl Into<String>) -> Self {
        let text = s.into();
        Self { incomplete: text_incomplete(&text), parts: vec![ToolPart::Text(text)], ..Self::default() }
    }
    fn first_text(&self) -> &str {
        match self.parts.first() {
            Some(ToolPart::Text(t)) => t,
            _ => "",
        }
    }
    fn numbered(text: String, observed: Option<Observed>, mode: Mode) -> Self {
        let incomplete = super::read_batch::text_incomplete(&text);
        let out = if mode.raw() || matches!(mode, Mode::Child { .. }) { text } else { rows_for_model(&text) };
        Self { observed, incomplete, ..Self::text(out) }
    }
    fn failed(&self) -> bool {
        is_error_text(self.first_text())
    }
}

/// How a window is read: alone (`raw` keeps its numbered rows, as a nested read does), or as one
/// child of a batch under its share of the output budget.
#[derive(Clone, Copy)]
enum Mode {
    Single { max_output: usize, raw: bool },
    Child { max_output: usize },
}

impl Mode {
    fn max_output(self) -> usize {
        match self {
            Self::Single { max_output, .. } | Self::Child { max_output } => max_output,
        }
    }
    fn raw(self) -> bool {
        matches!(self, Self::Single { raw: true, .. })
    }
    fn force_stream(self) -> bool {
        matches!(self, Self::Child { .. })
    }
}

type Pipeline<'a> = std::pin::Pin<Box<dyn std::future::Future<Output = Result<Vec<Resolved>, ToolError>> + Send + 'a>>;

/// What a glob that names nothing real expands to.
#[allow(clippy::large_enum_variant, reason = "private survey retains its full BEntry by value; avoid a new per-read heap allocation solely for lint")]
enum Survey {
    /// Expanded files and any bounds on the selection.
    Many { results: Vec<Resolved>, capped: bool, partial: bool },
    /// One file: Node's one-element `path` array is a plain string, so it is read alone.
    One(BEntry),
}

/// What a read makes of its request before any file is opened (`executeReadToolBody` after the
/// batch and survey shapes).
enum Plan {
    /// An answer that needs no file.
    Text(String),
    /// A glance mode over `path`.
    Glance { path: String, mode: String, n: Option<JsonValue>, offset: Option<f64> },
    /// A line window.
    Window(Entry),
}

#[async_trait]
impl Tool for ReadTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    async fn call(&self, ctx: &ToolContext, args: JsonValue) -> ToolOutcome {
        super::search::with_broad_times(self.respond(ctx, args)).await
    }
}

impl ReadTool {
    async fn respond(&self, ctx: &ToolContext, args: JsonValue) -> ToolOutcome {
        self.settle_wsl(ctx).await;
        let mut args = args;
        if let JsonValue::Object(map) = &mut args {
            self.split_joined_path_scopes(ctx, map).await?;
            read_legacy::prepare(map);
        }
        if args.get("file_path").is_none() {
            return self.call_legacy(ctx, args).await;
        }
        let mut public = parse_public(&args, &ctx.cwd)?;
        for e in &mut public.entries {
            apply_public_coordinate(ctx, e).await?;
        }
        if let Some(state) = &self.state {
            state.ensure_scope(&scope_of(ctx)).await;
        }
        if public.single {
            let e = public.entries.remove(0);
            return self.run_top(ctx, e, 1).await;
        }
        let results = self.pipeline(ctx, public.entries, true, output_max_bytes(), true, 1).await?;
        let mut parts = batch_parts(&results);
        if !public.skipped.is_empty() {
            let note =
                format!("[skipped {} more file(s) over the per-call limit: {} — read them in another call]", public.skipped.len(), public.skipped.join(", "));
            if let [ToolPart::Text(text)] = parts.as_mut_slice() {
                text.push('\n');
                text.push_str(&note);
            } else {
                parts.push(ToolPart::Text(note));
            }
        }
        let complete = public.skipped.is_empty() && !is_incomplete(&results);
        Ok(ToolOutput { parts, meta: (!complete).then(|| serde_json::json!({ "complete": false })), ..ToolOutput::default() })
    }

    /// One top-level file read: the answer, and what it taught the session.
    async fn single(&self, ctx: &ToolContext, e: &Entry, pages: Option<&JsonValue>, mode: Mode) -> ToolOutcome {
        let body = self.read_one(ctx, e, pages, mode).await?;
        // An image read's empty, corrupt and over-cap answers are Node's `isError` results; in a
        // batch the same body marks only its own entry (`[error]`).
        if body.error || (body.rich && body.failed()) {
            let reason = body.first_text().to_owned();
            return Err(fail(ToolErrorCode::Failed { reason: reason.clone() }, reason));
        }
        self.record(ctx, body.observed.as_ref());
        let meta = body.incomplete.then(|| serde_json::json!({ "complete": false }));
        Ok(ToolOutput { parts: body.parts, meta, ..ToolOutput::default() })
    }

    fn record(&self, ctx: &ToolContext, seen: Option<&Observed>) {
        if let (Some(state), Some(seen)) = (&self.state, seen) {
            state.record(Some(&scope_of(ctx)), &seen.path, Some(seen.version), seen.meta.clone());
        }
    }

    /// The URL refusal, the window-beats-mode rule, a `path:line` coordinate, and the glance modes.
    async fn plan(&self, ctx: &ToolContext, be: &BEntry) -> Result<Plan, ToolError> {
        if url_as_path(&be.path) {
            return Ok(Plan::Text(URL_AS_PATH.to_owned()));
        }
        let path = normalize_read_path(&be.path);
        if path.is_empty() {
            return Ok(Plan::Text("Error: path is required.".to_owned()));
        }
        let mut mode = be.mode.as_deref();
        // A window (or a path:line coordinate) beats a glance mode that would read from a file end.
        if (be.offset.is_some() || be.limit.is_some() || has_line_coordinate(&path)) && matches!(mode, Some("head" | "tail" | "summary")) {
            mode = None;
        }
        let coordinate = line_coordinate(ctx, &path).await?;
        let (mut offset, mut limit) = (be.offset, be.limit);
        if let Some((_, start, end)) = &coordinate
            && matches!(mode, None | Some("full"))
            && offset.is_none()
        {
            offset = Some((*start as f64 - 1.0).max(0.0));
            if limit.is_none() {
                limit = Some((end.unwrap_or(*start) as f64 - *start as f64 + 1.0).max(1.0));
            }
        }
        let injected = be.injected && coordinate.is_none();
        let path = coordinate.map_or(path, |c| c.0);
        if let Some(mode @ ("head" | "tail" | "count" | "summary" | "hex")) = mode {
            return Ok(Plan::Glance { path, mode: mode.to_owned(), n: be.n.clone(), offset });
        }
        let full = be.full == Some(true);
        Ok(Plan::Window(Entry {
            path,
            tail: be.tail,
            offset: match offset {
                Some(n) if n.is_finite() && n > 0.0 => n.trunc() as u64,
                _ => 0,
            },
            limit: limit_arg(limit, if full { u64::MAX } else { 2000 }),
            ranged: be.tail.is_some() || offset.is_some() || limit.is_some(),
            injected,
            full,
            base: 0,
        }))
    }

    /// One top-level read of `be`, or the survey of a glob that names no real file.
    async fn run_top(&self, ctx: &ToolContext, be: BEntry, base: u64) -> ToolOutcome {
        if expand_glob(ctx, &be.path).await? {
            match self.survey(ctx, &be, base, SURVEY_BUDGET, true).await? {
                Some(Survey::Many { results, capped, partial }) => {
                    let complete = !capped && !partial && !is_incomplete(&results);
                    return Ok(ToolOutput {
                        parts: survey_parts(&results, capped, partial),
                        meta: (!complete).then(|| serde_json::json!({ "complete": false })),
                        ..ToolOutput::default()
                    });
                }
                Some(Survey::One(one)) => {
                    let mode = Mode::Single { max_output: SURVEY_BUDGET, raw: false };
                    return self.run_plan(ctx, &one, base, mode).await;
                }
                None => {}
            }
        }
        let mode = Mode::Single { max_output: output_max_bytes(), raw: false };
        self.run_plan(ctx, &be, base, mode).await
    }

    async fn run_plan(&self, ctx: &ToolContext, be: &BEntry, base: u64, mode: Mode) -> ToolOutcome {
        match self.plan(ctx, be).await? {
            // A refused path (none, a URL) is an `Error:` answer, a failed call to Node's caller (classifyResultKind).
            Plan::Text(text) => Err(fail(ToolErrorCode::Failed { reason: text.clone() }, text)),
            Plan::Glance { path, mode, n, offset } => {
                let mut seen = None;
                let text = self.glance_text(ctx, &path, &mode, n.as_ref(), offset, &mut seen).await?;
                self.record(ctx, seen.as_ref());
                if text_incomplete(&text) { incomplete_text_output(rows_for_model(&text)) } else { text_output(rows_for_model(&text)) }
            }
            Plan::Window(mut e) => {
                e.base = base;
                self.single(ctx, &e, be.pages.as_ref(), mode).await
            }
        }
    }

    /// `readGlobSurvey`: a magic path that names nothing becomes the batch of its newest matches,
    /// each read as the call asked (its mode, `n`, `full` and offset; the limit tightened).
    /// `None` when it matches nothing, so the raw pattern gets the single-read answer.
    async fn survey(&self, ctx: &ToolContext, be: &BEntry, base: u64, cap: usize, record: bool) -> Result<Option<Survey>, ToolError> {
        let (root, pattern) = split_glob(&normalize_read_path(&be.path));
        let root = match read_target(ctx, &root).await? {
            Ok(root) => root,
            Err(text) => return Err(fail(ToolErrorCode::Failed { reason: text.clone() }, text)),
        };
        let (mut files, complete, inventory_capped, _, _) = glob_files(ctx, &root, &[pattern], false, None, true).await?;
        let partial = !complete || inventory_capped;
        if files.is_empty() {
            return Ok(partial.then(|| Survey::Many { results: Vec::new(), capped: false, partial }));
        }
        files.sort_by(|a, b| b.1.unwrap_or(0).cmp(&a.1.unwrap_or(0)).then_with(|| a.0.cmp(&b.0)));
        let capped = files.len() > GLOB_SURVEY_FILES;
        files.truncate(GLOB_SURVEY_FILES);
        let limit = match be.limit {
            Some(l) if l.is_finite() && l > 0.0 => l.trunc().min(GLOB_SURVEY_LINES as f64),
            _ => GLOB_SURVEY_LINES as f64,
        };
        let mut entries: Vec<BEntry> = files
            .into_iter()
            .map(|(p, _)| BEntry {
                path: fwd(p.as_path()),
                mode: be.mode.clone(),
                n: be.n.clone(),
                offset: be.offset,
                limit: Some(limit),
                full: be.full,
                tail: be.tail,
                pages: be.pages.clone(),
                // The survey's own limit is no window the caller named (B-1).
                injected: be.injected || (be.offset.is_none() && be.limit.is_none()),
                ..BEntry::default()
            })
            .collect();
        if entries.len() == 1 && !partial {
            return Ok(Some(Survey::One(entries.remove(0))));
        }
        let results = self.pipeline(ctx, entries, false, cap, record, base).await?;
        Ok(Some(Survey::Many { results, capped, partial }))
    }

    #[allow(clippy::too_many_arguments)]
    fn pipeline<'a>(&'a self, ctx: &'a ToolContext, entries: Vec<BEntry>, object: bool, cap: usize, record: bool, base: u64) -> Pipeline<'a> {
        Box::pin(async move {
            let key = |p: &str| canonical_path_key(&ctx.cwd, p);
            let shown = |p: &str| match resolve_path(&ctx.cwd, p) {
                Ok(abs) => read_display_path(abs.as_path(), &ctx.cwd),
                Err(_) => p.to_owned(),
            };
            let (slots, firsts, map): (Vec<BEntry>, Vec<usize>, Vec<usize>) = if object {
                let slots = coalesce_object(merge_overlapping(entries, &key), &key);
                let (firsts, map) = dedupe(&slots, &key);
                (slots, firsts, map)
            } else {
                let (firsts, map) = primary_reads(&entries, &key);
                (entries, firsts, map)
            };
            // The budget is split over all the disk reads first; they then run in path, then
            // window, order.
            let header_paths: Vec<&str> =
                if object { firsts.iter().map(|i| slots[*i].path.as_str()).collect() } else { slots.iter().map(|s| s.path.as_str()).collect() };
            let total = body_budget(&header_paths, cap);
            let window_offset = |s: &BEntry| if s.is_full_mode() { s.line_window().0 } else { 0 };
            let mut order: Vec<usize> = (0..firsts.len()).collect();
            order.sort_by(|a, b| {
                let (x, y) = (&slots[firsts[*a]], &slots[firsts[*b]]);
                x.path.cmp(&y.path).then(window_offset(x).cmp(&window_offset(y))).then(a.cmp(b))
            });
            let mut bodies: Vec<Option<(CBody, Option<Observed>)>> = vec![None; firsts.len()];
            let mut rendered = vec![0.0_f64; firsts.len()];
            let first_cap = output_max_bytes().min(total as usize).max(256);
            let mut caps = vec![first_cap; firsts.len()];
            // Nothing is recorded while the budgets are still being settled: a read's snapshot must come from the
            // rendering that is delivered, so a smaller second rendering never leaves the first one's claim behind.
            for &at in &order {
                let slot = &slots[firsts[at]];
                if slot.path.is_empty() {
                    bodies[at] = Some((CBody::Str("Error: path is required.".to_owned()), None));
                    continue;
                }
                // An object batch holds what its reads saw until the windows are cut back out.
                let (body, seen) = self.child(ctx, &slot.child(), base, first_cap, object, false).await?;
                rendered[at] = match &body {
                    CBody::Str(s) | CBody::Nested { text: s, .. } => s.len() as f64,
                    CBody::Rich { .. } => 0.0,
                };
                bodies[at] = Some((body, seen));
            }
            if rendered.iter().sum::<f64>() > total {
                let shares = allocate_budgets(&rendered, total);
                for &at in &order {
                    if rendered[at] <= shares[at] {
                        continue;
                    }
                    let slot = &slots[firsts[at]];
                    let share = (shares[at].max(256.0) as usize).min(first_cap);
                    caps[at] = share;
                    bodies[at] = Some(self.child(ctx, &slot.child(), base, share, object, false).await?);
                }
            }
            if !object && record {
                for &at in &order {
                    let slot = &slots[firsts[at]];
                    if slot.path.is_empty() {
                        continue;
                    }
                    if expand_glob(ctx, &slot.path).await? {
                        // A nested glob survey records the reads it delivers: render it once more at its final budget
                        // with recording on, so it is recorded once, from what is delivered.
                        bodies[at] = Some(self.child(ctx, &slot.child(), base, caps[at], false, true).await?);
                    } else if let Some((_, seen)) = &bodies[at] {
                        self.record(ctx, seen.as_ref());
                    }
                }
            }
            let resolved: Vec<Resolved> = slots
                .iter()
                .enumerate()
                .map(|(i, slot)| {
                    let producer = map[i];
                    let body = cut_caller_window(slot, bodies[producer].clone().expect("every read ran").0, object, base);
                    let source = if object { &slots[firsts[producer]] } else { slot };
                    let path = if source.path.is_empty() { "(missing-path)".to_owned() } else { shown(&source.path) };
                    let huge_tail = slot.tail.filter(|_| matches!(&body, CBody::Str(s) if s.starts_with("... [tail of ")));
                    Resolved {
                        path,
                        body,
                        producer,
                        mode: huge_tail.map_or_else(|| slot.mode.clone().unwrap_or_else(|| "full".to_owned()), |_| "tail".to_owned()),
                        n: huge_tail.map(|n| n.min(TAIL_MODE_LINES_MAX).to_string()).or_else(|| slot.n.as_ref().map(js_str)),
                    }
                })
                .collect();
            if object && record {
                self.publish_batch(ctx, &resolved, &bodies);
            }
            Ok(resolved)
        })
    }

    /// `runBatchReadSnapshotPublication`: an object batch records, per file, the lines its callers
    /// were actually given; a read that gave no lines records what it saw by itself.
    fn publish_batch(&self, ctx: &ToolContext, resolved: &[Resolved], bodies: &[Option<(CBody, Option<Observed>)>]) {
        let mut corrections: Vec<(String, Vec<LineRange>)> = Vec::new();
        for r in resolved {
            let CBody::Str(text) = &r.body else { continue };
            if r.mode != "full" || is_error_text(text) {
                continue;
            }
            let Some((_, Some(seen))) = &bodies[r.producer] else { continue };
            let complete = seen.meta.ranges.clone().unwrap_or_else(|| vec![LineRange::WHOLE]);
            let given = intersect_ranges(&rendered_ranges(text), &complete);
            if given.is_empty() {
                continue;
            }
            match corrections.iter_mut().find(|(p, _)| *p == seen.path) {
                Some((_, ranges)) => ranges.extend(given),
                None => corrections.push((seen.path.clone(), given)),
            }
        }
        for (path, ranges) in &corrections {
            let producers: Vec<&Observed> = bodies
                .iter()
                .flatten()
                .filter_map(|(b, seen)| seen.as_ref().filter(|s| s.path == *path && matches!(b, CBody::Str(t) if !rendered_ranges(t).is_empty())))
                .collect();
            let Some(first) = producers.first() else { continue };
            if producers.iter().all(|s| same_version(&s.version, &first.version)) {
                let meta = SnapshotMeta { ranges: Some(merge_ranges(ranges)), replace_existing: true, ..SnapshotMeta::new("read_batch_sliced") };
                if let Some(state) = &self.state {
                    state.record(Some(&scope_of(ctx)), path, Some(first.version), meta);
                }
            }
        }
        for (body, seen) in bodies.iter().flatten() {
            let rows = matches!(body, CBody::Str(t) if !rendered_ranges(t).is_empty());
            let error = matches!(body, CBody::Str(t) if is_error_text(t)) || matches!(body, CBody::Rich { failed: true, .. });
            if rows || error {
                continue;
            }
            if let Some(seen) = seen.as_ref().filter(|s| corrections.iter().all(|(p, _)| *p != s.path)) {
                self.record(ctx, Some(seen));
            }
        }
    }

    /// One batch entry through the child `read`: a failure is pasted into the aggregate as that
    /// entry's text, never aborting the batch. `defer` is an object batch, which records later.
    async fn child(
        &self,
        ctx: &ToolContext,
        be: &BEntry,
        base: u64,
        max_output: usize,
        defer: bool,
        record: bool,
    ) -> Result<(CBody, Option<Observed>), ToolError> {
        if expand_glob(ctx, &be.path).await? {
            // What a nested glob's reads saw is dropped by an object batch, as Node's is.
            match self.survey(ctx, be, base, max_output.min(SURVEY_BUDGET), record && !defer).await? {
                Some(Survey::Many { results, capped, partial }) => {
                    let incomplete = capped || partial || is_incomplete(&results);
                    if results.iter().any(|r| matches!(r.body, CBody::Rich { .. })) {
                        return Ok((CBody::Rich { parts: survey_parts(&results, capped, partial), failed: false, incomplete }, None));
                    }
                    let mut text = render_text(&results);
                    for note in survey_notes(capped, partial) {
                        text.push('\n');
                        text.push_str(note);
                    }
                    return Ok((CBody::Nested { text, incomplete }, None));
                }
                Some(Survey::One(one)) => {
                    let mode = Mode::Single { max_output: max_output.min(SURVEY_BUDGET), raw: true };
                    let (body, seen) = self.child_plan(ctx, &one, base, mode).await?;
                    if record && !defer {
                        self.record(ctx, seen.as_ref());
                    }
                    return Ok((body, None));
                }
                None => {}
            }
        }
        self.child_plan(ctx, be, base, Mode::Child { max_output }).await
    }

    async fn child_plan(&self, ctx: &ToolContext, be: &BEntry, base: u64, mode: Mode) -> Result<(CBody, Option<Observed>), ToolError> {
        let pasted = |err: ToolError| match err.code {
            ToolErrorCode::Cancelled | ToolErrorCode::DeadlineExceeded { .. } => Err(err),
            _ => Ok((CBody::Str(err.message_for_model), None)),
        };
        let planned = match self.plan(ctx, be).await {
            Ok(planned) => planned,
            Err(err) => return pasted(err),
        };
        match planned {
            Plan::Text(text) => Ok((CBody::Str(text), None)),
            Plan::Glance { path, mode: glance, n, offset } => {
                // A glance mode records what it showed itself, in a batch as alone.
                let mut seen = None;
                let outcome = self.glance_text(ctx, &path, &glance, n.as_ref(), offset, &mut seen).await;
                self.record(ctx, seen.as_ref());
                match outcome {
                    Ok(text) => Ok((CBody::Str(text), None)),
                    Err(err) => pasted(err),
                }
            }
            Plan::Window(mut e) => {
                e.base = base;
                self.child_read(ctx, &e, be.pages.as_ref(), mode).await
            }
        }
    }

    async fn child_read(&self, ctx: &ToolContext, e: &Entry, pages: Option<&JsonValue>, mode: Mode) -> Result<(CBody, Option<Observed>), ToolError> {
        match self.read_one(ctx, e, pages, mode).await {
            Ok(body) => {
                let plain = body.parts.len() == 1 && matches!(body.parts[0], ToolPart::Text(_));
                let seen = body.observed.clone();
                if body.rich || !plain {
                    let failed = body.failed();
                    Ok((CBody::Rich { parts: body.parts, failed, incomplete: false }, seen))
                } else {
                    Ok((CBody::Str(body.first_text().to_owned()), seen))
                }
            }
            Err(err) if matches!(err.code, ToolErrorCode::Cancelled | ToolErrorCode::DeadlineExceeded { .. }) => Err(err),
            Err(err) => Ok((CBody::Str(err.message_for_model), None)),
        }
    }

    async fn read_one(&self, ctx: &ToolContext, e: &Entry, pages: Option<&JsonValue>, mode: Mode) -> Result<Body, ToolError> {
        let raw = e.path.trim();
        let (abs, stat) = match resolve_stat(ctx, raw).await? {
            Ok(pair) => pair,
            Err(refusal) => return Ok(Body::text(refusal)),
        };
        let shown = read_display_path(abs.as_path(), &ctx.cwd);
        let stat = match stat {
            Ok(s) => s,
            Err(err) if err.kind == FsErrorKind::NotFound || err.kind == FsErrorKind::NotADirectory => {
                return Ok(Body::text(Self::not_found(ctx, raw, &abs).await));
            }
            // Windows refuses a wildcard in a name as an invalid name, where Node's stat says ENOENT.
            Err(err) if has_glob_magic(raw) && matches!(err.kind, FsErrorKind::Io { .. }) => {
                return Ok(Body::text(Self::not_found(ctx, raw, &abs).await));
            }
            Err(err) => return Err(fs_failure(&err, &shown)),
        };
        match stat.kind {
            // Not a navigation miss to Node's caller (classifyResultKind): a failed call; in a batch its own `[error]`.
            EntryKind::Dir => return Ok(Body { error: true, ..Body::text(self.directory_error(ctx, &abs, raw).await) }),
            EntryKind::Special => {
                return Ok(Body::text(format!("Error: cannot read special file (FIFO / character / block device / socket): {shown}")));
            }
            _ => {}
        }
        // A notebook goes to Node's extractor ahead of every cache (`readMediaFile`).
        if is_notebook(&stat, raw) {
            return self.notebook(ctx, e, &abs, stat.len, matches!(mode, Mode::Child { .. })).await;
        }
        let key_path = super::read_state::canonical_key(&fwd(abs.as_path()));
        let version = FileVersion::of(&stat);
        let cacheable = stat.len <= CACHEABLE_BYTES;
        // An extensionless attachment may be a document or image. Reuse the same signature read.
        let (signature, image) = self.image_or_signature(ctx, &abs, &stat, raw, &shown).await?;
        if let Some(image) = image {
            return Ok(image);
        }
        if let Some(document) = document_kind(&signature, raw) {
            let prefix = if signature.is_empty() {
                // Check the open via the same file service as a normal read, without fetching the document body.
                read_range(ctx, &abs, &shown, 0, if matches!(document, Document::Pdf) { 5 } else { 1 }).await?
            } else {
                signature
            };
            return self.document(ctx, &abs, &stat, document, &prefix, pages, mode).await;
        }
        if stat.len > MAX_FILE_BYTES {
            // A document goes to its extractor whatever its size (`readMediaFile` comes before the size cap); the head of a
            // file with no extension tells whether it is a PDF.
            let head = read_range(ctx, &abs, &shown, 0, stat.len.min(64 * 1024)).await?;
            return match document_kind(&head, raw) {
                Some(document) => self.document(ctx, &abs, &stat, document, &head, pages, mode).await,
                None if e.tail.is_some() => {
                    let tail = e.tail.expect("tail branch");
                    self.large_tail(ctx, (&abs, &shown, raw), stat.len, tail, &head, mode.max_output()).await.map(Body::text)
                }
                None => self.read_huge(ctx, e, &abs, &shown, &stat, version, mode, head).await,
            };
        }
        let cache_key = version.filter(|_| e.tail.is_none()).map(|v| read_cache_key(&key_path, &v, e, mode));
        let bytes = match guarded(ctx, "read", ctx.files.read(ctx.io.interactive, abs.clone(), ReadRange::default())).await? {
            Ok(b) => b.bytes,
            Err(err) => return Err(read_failure(&err, &abs, &shown)),
        };
        // A cached answer is reused only while the bytes still hash as they did.
        if let (Some(state), Some(key), Some(v), true) = (&self.state, &cache_key, version, cacheable)
            && let Some(hit) = state.cache_get(key)
        {
            if hit.prefix_hash == hash_bytes(&bytes) {
                let meta = hit.meta.clone().unwrap_or_else(|| SnapshotMeta::new("read_cached"));
                let seen = Observed { path: key_path.clone(), version: v, meta };
                return Ok(Body::numbered(hit.value, Some(seen), mode));
            }
            state.invalidate(&[key_path.as_str()]);
        }
        if let Some(document) = document_kind(&bytes, raw) {
            return self.document(ctx, &abs, &stat, document, &bytes, pages, mode).await;
        }
        let observe = |meta: SnapshotMeta| version.map(|v| Observed { path: key_path.clone(), version: v, meta });
        let cache = |out: &str, meta: &SnapshotMeta| {
            if let (Some(state), Some(key), true) = (&self.state, &cache_key, cacheable) {
                state.cache_set(key, out.to_owned(), &[key_path.as_str()], Some(meta.clone()), hash_bytes(&bytes));
            }
        };
        let (text, utf16, invalid_bytes) = match decode_for_read(&bytes) {
            ReadText::Binary => {
                let start = (e.offset as usize).min(bytes.len());
                let out = binary_preview(&shown, &bytes[start..], e.offset, bytes.len() as u64);
                let meta = SnapshotMeta { ranges: Some(Vec::new()), ..SnapshotMeta::new("read_hex") };
                cache(&out, &meta);
                return Ok(Body { observed: observe(meta), ..Body::text(out) });
            }
            ReadText::Text { text, utf16, invalid_bytes } => (text, utf16, invalid_bytes),
        };
        let with_encoding_note = |body: String| {
            if invalid_bytes > 0 { format!("{}\n{body}", invalid_utf8_note(invalid_bytes)) } else { body }
        };
        // Count the same decoded rows we render, using the very same read. An I/O failure cannot become a head window.
        let tail_window = e.tail.map(|tail| Entry {
            path: String::new(),
            tail: None,
            offset: (text.lines().count() as u64).saturating_sub(tail),
            limit: tail,
            ranged: true,
            injected: e.injected,
            full: e.full,
            base: e.base,
        });
        let e = tail_window.as_ref().unwrap_or(e);
        // A call with no window over the output cap is answered by the smart elision of the file's head and tail.
        if !utf16
            && !e.ranged
            && !e.full
            && stat.len >= output_max_bytes() as u64
            && let Some((out, ranges, total)) = smart_stream_summary(&text, stat.len)
        {
            let out = with_encoding_note(out);
            let meta = SnapshotMeta { ranges: Some(ranges), file_line_count: Some(total), ..SnapshotMeta::new("read_smart_stream") };
            cache(&out, &meta);
            return Ok(Body::numbered(out, observe(meta), mode));
        }
        // A batch child streams its window, as does any file over 128 KiB; a UTF-16 body is always
        // decoded whole and read buffered, with its total in the footer.
        let stream = !utf16 && e.ranged && !e.full && (mode.force_stream() || stat.len > READ_STREAM_RANGE_MIN_BYTES);
        let (numbered, meta) = if stream {
            streamed_window(&text, e, stat.len, mode)
        } else {
            let (out, facts) = buffered_window(&text, e, &shown, stat.len, mode.max_output());
            let meta = buffered_snapshot(&text, e, &facts);
            (out, meta)
        };
        let numbered = with_encoding_note(numbered);
        cache(&numbered, &meta);
        Ok(Body::numbered(numbered, observe(meta), mode))
    }
}

fn read_cache_key(key_path: &str, v: &FileVersion, e: &Entry, mode: Mode) -> String {
    let window_key = |n: u64| if e.ranged { n.to_string() } else { "d".to_owned() };
    format!(
        "read|{key_path}|{}|{}|{}|{}|{}|{}|base:{}|budget:{}",
        v.mtime_ms,
        v.ctime_ms.map_or_else(|| "-".to_owned(), |c| c.to_string()),
        v.size,
        window_key(e.offset),
        window_key(e.limit),
        if e.full { "f" } else { "s" },
        e.base,
        mode.max_output()
    )
}

fn cut_caller_window(slot: &BEntry, body: CBody, object: bool, base: u64) -> CBody {
    match &body {
        CBody::Str(s) if object && slot.is_full_mode() && slot.needs_slice => {
            let off = slot.orig_offset.map_or(0, |o| o.max(0.0) as u64);
            let lim = match slot.orig_limit {
                Some(0.0) => None,
                Some(l) => Some(l.max(0.0) as u64),
                None => Some(2000),
            };
            CBody::Str(slice_read_body(s, off, lim, base))
        }
        CBody::Str(s) if slot.tail.is_none() && slot.is_full_mode() && !slot.implicit() && slot.full != Some(true) => {
            let (off, end) = slot.line_window();
            match end.and_then(|end| cap_remaining(s, off, end - off, base)) {
                Some(note) => CBody::Str(format!("{s}\n{note}")),
                None => body,
            }
        }
        _ => body,
    }
}

fn batch_parts(results: &[Resolved]) -> Vec<ToolPart> {
    if results.iter().any(|r| matches!(r.body, CBody::Rich { .. })) {
        render_rich(results)
    } else {
        vec![ToolPart::Text(rows_for_model(&render_text(results)))]
    }
}

fn refused_partial(reject_partial: Option<&JsonValue>, results: &[Resolved]) -> Option<ToolOutcome> {
    (reject_partial == Some(&JsonValue::Bool(true)) && is_rejected(results)).then(|| incomplete_text_output(rejected(results)))
}

fn text_output(text: String) -> ToolOutcome {
    Ok(ToolOutput { parts: vec![ToolPart::Text(text)], ..ToolOutput::default() })
}

fn incomplete_text_output(text: String) -> ToolOutcome {
    Ok(ToolOutput { parts: vec![ToolPart::Text(text)], meta: Some(serde_json::json!({ "complete": false })), ..ToolOutput::default() })
}

/// A session's key in the read state: the call's thread id (Node's `sessionId`).
fn scope_of(ctx: &ToolContext) -> String {
    ctx.thread_id.to_string()
}

const GLOB_CAP_NOTE: &str = "[glob expansion capped at 10 files (newest first); narrow the pattern for the rest]";
const GLOB_PARTIAL_NOTE: &str = "[glob search incomplete; showing only the files found so far — narrow the pattern to finish]";

fn survey_notes(capped: bool, partial: bool) -> impl Iterator<Item = &'static str> {
    [partial.then_some(GLOB_PARTIAL_NOTE), capped.then_some(GLOB_CAP_NOTE)].into_iter().flatten()
}

/// The aggregate of a glob survey: the batch, then the cap note when more files matched.
fn survey_parts(results: &[Resolved], capped: bool, partial: bool) -> Vec<ToolPart> {
    if results.iter().any(|r| matches!(r.body, CBody::Rich { .. })) {
        let mut parts = render_rich(results);
        parts.extend(survey_notes(capped, partial).map(|note| ToolPart::Text(note.to_owned())));
        return parts;
    }
    let mut text = render_text(results);
    for note in survey_notes(capped, partial) {
        text.push('\n');
        text.push_str(note);
    }
    vec![ToolPart::Text(rows_for_model(&text))]
}
