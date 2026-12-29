//! Picture intake, model-time/draft tracking, tool-launch tasks, and permission/token helpers for [`super::run`].

use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use easyhub_agent::agent_tool::board::{JobOwner, NewJob};
use easyhub_agent::handed::{Handed, HandedCalls};
use easyhub_core_api::domain::common::AbsPath;
use easyhub_core_api::domain::provider::{ToolCall, UsdTicks};
use easyhub_core_session::session::ItemCommit;
use easyhub_core_session::session::run::new_item_id;
use easyhub_protocol::{ApprovalRemember, ApprovalResolution, ItemId};
use easyhub_rt::TaskClass;
use easyhub_tools::orch::agent::TaskResult;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::mcp::{Handover, ToolAsk};
use crate::rows::{self, Picture};
use crate::session::AgentSession;
use crate::surface::CallMark;

/// Where the pictures an agent shows are kept, and what reads a file it names as one.
#[derive(Clone)]
pub struct Pictures {
    pub keep: Arc<dyn crate::runs::Attachments>,
    pub files: Arc<dyn crate::files::TextFiles>,
    /// The folders the agent writes what it makes in: a file it names there, or in the session's folder, is read.
    pub homes: Vec<AbsPath>,
}

/// The largest picture file of the agent's that is kept: the attachment intake's encoded image limit.
pub const PICTURE_MAX_BYTES: u64 = 48 * 1024 * 1024;

fn hex_val(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

pub(crate) fn local_file_path(raw: &str) -> String {
    let Some(rest) = raw.strip_prefix("file://").or_else(|| raw.strip_prefix("FILE://")) else {
        return raw.to_owned();
    };
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    let raw_bytes = rest.as_bytes();
    let mut decoded_bytes = Vec::with_capacity(raw_bytes.len());
    let mut i = 0;
    while i < raw_bytes.len() {
        if raw_bytes[i] == b'%'
            && i + 2 < raw_bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(raw_bytes[i + 1]), hex_val(raw_bytes[i + 2]))
        {
            decoded_bytes.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        decoded_bytes.push(raw_bytes[i]);
        i += 1;
    }
    let decoded = String::from_utf8_lossy(&decoded_bytes).into_owned();
    let bytes = decoded.as_bytes();
    if bytes.len() >= 3 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b':' { decoded[1..].to_owned() } else { decoded }
}

impl Pictures {
    /// The bytes and the type of `picture`: decoded, or read from the file it names where that file is in the session's
    /// folder `cwd` or the agent's homes and is a picture by its name.
    pub(super) async fn bytes(&self, picture: Picture, cwd: &AbsPath) -> Option<(Vec<u8>, String)> {
        match picture {
            Picture::Inline { data, mime } => {
                let bytes = base64::engine::general_purpose::STANDARD.decode(data.trim()).ok()?;
                (!bytes.is_empty() && bytes.len() as u64 <= PICTURE_MAX_BYTES).then_some((bytes, mime))
            }
            Picture::File(path) => {
                let path = local_file_path(&path);
                let extension = std::path::Path::new(&path).extension()?.to_str()?.to_ascii_lowercase();
                let mime = match extension.as_str() {
                    "png" => "image/png",
                    "jpg" | "jpeg" => "image/jpeg",
                    "webp" => "image/webp",
                    "gif" => "image/gif",
                    _ => return None,
                };
                let roots: Vec<AbsPath> = std::iter::once(cwd.clone()).chain(self.homes.iter().cloned()).collect();
                let place = crate::files::inside_file(self.files.as_ref(), &roots, &path).await?;
                let bytes = self.files.read_bytes(place, 0, PICTURE_MAX_BYTES + 1).await.ok()?;
                (!bytes.is_empty() && bytes.len() as u64 <= PICTURE_MAX_BYTES).then(|| (bytes, mime.to_owned()))
            }
        }
    }
}

/// Why the agent stopped short of an answer, by the stop reason it closed its prompt with; `None` for a turn it ended
/// itself.
pub fn cut_short(stop_reason: Option<&str>) -> Option<&'static str> {
    match stop_reason? {
        "refusal" => Some("it refused to go on"),
        "max_tokens" => Some("it reached its limit of output tokens"),
        "max_turn_requests" => Some("it reached its limit of model requests for one turn"),
        _ => None,
    }
}

/// The time the agent had a turn, which a provider's request time is on the loop's route: the sum of its spans. A span
/// runs from the turn's start, and from each point the agent has the turn back (the answer of the last of its open calls
/// sent to it, the end of a call of its own tool, or its output going on), to the receipt of its next call (a plan it
/// tells is none: it waits on no answer to it), a wait on the user, or the arrival of its answer to the prompt. A call's
/// execution, what the turn does before it sends a call's answer, and an approval wait are in no span; the wait for the
/// agent's output is, as a provider's wait for its first token is in its request time, so a step that streams nothing
/// before its call counts its time too.
#[derive(Debug)]
pub(super) struct ModelTime {
    /// When the span that is open began.
    open: Option<i64>,
    closed_ms: i64,
    /// A chunk has arrived in this turn.
    started: bool,
}

impl ModelTime {
    /// The time of a turn that started at `now`, the agent's from there.
    pub(super) fn starting(now: i64) -> Self {
        Self { open: Some(now), closed_ms: 0, started: false }
    }

    /// A chunk of the agent's output or thought arrived; whether it is the turn's first.
    pub(super) fn chunk(&mut self) -> bool {
        !std::mem::replace(&mut self.started, true)
    }

    /// At `now` the span ends as the agent turns to a call or waits on the user, and one begins as its output goes on.
    pub(super) fn mark(&mut self, mark: CallMark, now: i64) {
        match mark {
            CallMark::ToolCall | CallMark::ToolApproval => {
                if let Some(from) = self.open.take() {
                    self.closed_ms += (now - from).max(0);
                }
            }
            CallMark::Streaming => self.resume(now),
            CallMark::ToolPhaseCompleted | CallMark::TaskWait(_) => {}
        }
    }

    /// At `now` the agent has the turn back: it holds the answer of the last of its open calls.
    pub(super) fn resume(&mut self, now: i64) {
        self.open.get_or_insert(now);
    }

    /// The time the agent had the turn by `now`.
    pub(super) fn worked_ms(&self, now: i64) -> u64 {
        (self.closed_ms + self.open.map_or(0, |from| (now - from).max(0))) as u64
    }
}

/// `TURN_CHECKPOINT_THROTTLE_MS`: streamed text is recorded at most this often, as the loop's run records its own.
const DRAFT_THROTTLE: std::time::Duration = std::time::Duration::from_millis(150);

/// The turn's progress record as it streams: what no record and no row holds yet, and when the last record was written.
#[derive(Debug, Default)]
pub(super) struct Draft {
    pub(super) text: String,
    pub(super) reasoning: String,
    written_at: Option<tokio::time::Instant>,
}

impl Draft {
    /// When what is held is to be written: at once for the turn's first record, else a throttle after the last one;
    /// `None` while nothing is held.
    pub(super) fn due(&self) -> Option<tokio::time::Instant> {
        if self.text.is_empty() && self.reasoning.is_empty() {
            return None;
        }
        Some(self.written_at.map_or_else(tokio::time::Instant::now, |at| at + DRAFT_THROTTLE))
    }

    /// The record of what is held, taken.
    pub(super) fn take(&mut self) -> Option<Value> {
        let mut body = serde_json::Map::new();
        for (key, held) in [("text", &mut self.text), ("reasoning", &mut self.reasoning)] {
            if !held.is_empty() {
                body.insert(key.to_owned(), Value::String(std::mem::take(held)));
            }
        }
        (!body.is_empty()).then(|| {
            self.written_at = Some(tokio::time::Instant::now());
            Value::Object(body)
        })
    }

    /// An assistant row holds what the turn streamed: the record has nothing of it to keep.
    pub(super) fn message_committed(&mut self) {
        self.text.clear();
        self.reasoning.clear();
    }
}

/// Resolves at `due`, and never without one.
pub(super) async fn until(due: Option<tokio::time::Instant>) {
    match due {
        Some(at) => easyhub_rt::time::sleep(at.saturating_duration_since(tokio::time::Instant::now())).await,
        None => std::future::pending().await,
    }
}

/// A call of a EasyHub tool the agent made, as far as it got.
type Running = std::pin::Pin<Box<dyn std::future::Future<Output = Handed> + Send>>;

pub(super) struct LaunchedAnswer {
    pub(super) ask: ToolAsk,
    pub(super) answer: Value,
    pub(super) due: Due,
    pub(super) handed_off: bool,
    pub(super) aborted: bool,
}

/// Result of a finished launched call, handed back to the turn loop so its row is committed and (for MCP tool calls)
/// its answer is delivered with mid-turn steers once all concurrent calls finish.
pub(super) struct LaunchedResult {
    pub(super) row: ItemCommit,
    /// Loaded `<skill>` bodies returned by `Skill` / `skill_view` calls, committed as sourced `Source::Skill` rows.
    pub(super) skill_bodies: Vec<String>,
    /// Signaled once `row` is durably committed, so a detached background task amends it strictly after commit.
    pub(super) committed: Option<tokio::sync::oneshot::Sender<()>>,
    pub(super) reply: Option<LaunchedAnswer>,
}

fn is_skill_call(name: &str, arguments: &Value) -> bool {
    matches!(name, "Skill" | "skill_view") || (name == "call_tool" && matches!(arguments.get("name").and_then(Value::as_str), Some("Skill" | "skill_view")))
}

/// Pointer coordinate space declared for an ACP session's active model or route:
/// 1. The agent's live reported current model (`session.models().current`), when present.
/// 2. Else the route's configured model (`route_model`), when not `"default"`.
/// 3. Else the preset's declared `model_scope`, when it exclusively admits Gemini models.
pub(crate) fn computer_coordinate_space(session: &AgentSession, route_model: &str) -> easyhub_core_api::domain::computer::CoordinateSpace {
    coordinate_space_for(session.models().current.as_deref(), route_model, &session.preset.quirks.model_scope)
}

pub(super) fn coordinate_space_for(
    current_model: Option<&str>,
    route_model: &str,
    scope: &crate::preset::ModelScope,
) -> easyhub_core_api::domain::computer::CoordinateSpace {
    use easyhub_core_api::domain::computer::CoordinateSpace;
    if let Some(current) = current_model.filter(|model| !model.is_empty()) {
        return CoordinateSpace::for_model(current);
    }
    if !route_model.is_empty() && route_model != crate::agents::DEFAULT_MODEL {
        return CoordinateSpace::for_model(route_model);
    }
    match scope {
        crate::preset::ModelScope::OnlyPrefixes(prefixes)
            if !prefixes.is_empty() && prefixes.iter().all(|prefix| CoordinateSpace::for_model(prefix) == CoordinateSpace::Normalized1000) =>
        {
            CoordinateSpace::Normalized1000
        }
        _ => CoordinateSpace::FramePixels,
    }
}

/// A call the agent made of a EasyHub tool, run as a task of its own beside the turn's other work: the agent's other
/// calls, its reports and its questions are taken while it runs.
pub(super) struct Launch {
    pub(super) ask: ToolAsk,
    /// The call's id in the rows.
    pub(super) id: String,
    pub(super) handover: Handover,
    pub(super) calls: Arc<HandedCalls>,
    pub(super) session: Arc<AgentSession>,
    pub(super) coordinate_space: easyhub_core_api::domain::computer::CoordinateSpace,
    pub(super) attachments: Option<Arc<dyn crate::runs::Attachments>>,
    pub(super) cwd: String,
    /// The turn's stop: it ends the call where it is.
    pub(super) stop: CancellationToken,
    /// The turn ends without the call: it goes on as a background task.
    pub(super) release: CancellationToken,
    /// Takes the call's finished result back to the turn loop.
    pub(super) ended: tokio::sync::mpsc::UnboundedSender<LaunchedResult>,
    pub(super) fit: Arc<dyn easyhub_core_api::domain::ext::ToolImageFitter>,
}

pub(super) fn image_output_for<'a>(session: &AgentSession, fit: &'a dyn easyhub_core_api::domain::ext::ToolImageFitter) -> crate::mcp::ImageOutput<'a> {
    crate::mcp::ImageOutput {
        supports_images: session.images,
        max_raw_bytes: session.preset.quirks.mcp_max_output_bytes,
        max_inline_text_bytes: session.preset.quirks.max_inline_text_bytes,
        fit,
    }
}

pub(super) fn is_user_input_tool(name: &str, arguments: &Value) -> bool {
    let target = if name == "call_tool" { arguments.get("name").and_then(Value::as_str).map_or(name, easyhub_js::js_trim) } else { name };
    matches!(target, "ask_user" | "handoff_user")
}

impl Launch {
    /// Runs the call until `due` where there is one, its tool's own hold ending by then, and hands the turn its result
    /// row and answer: its result; for a call not over by then, or one the turn ends without, the answer that it goes
    /// on as a background task, no longer the turn's; for one the session's loss or the turn's stop ended where it was
    /// (an approval it waits on included), that.
    pub(super) async fn run(self, due: Due) {
        let Self { ask, id, handover, calls, session, coordinate_space, attachments, cwd, stop, release, ended, fit } = self;
        let call = ToolCall { id: id.clone(), name: ask.name.clone(), arguments: ask.arguments.clone(), native_type: None };
        let held = calls.clone();
        let mut running: Running = Box::pin(async move { held.call_by_in_space(call, due.hold, coordinate_space).await });
        let over = tokio::select! {
            biased;
            outcome = &mut running => Ok(outcome),
            () = session.gone().cancelled() => Err(Some("The agent's session ended before this call did.")),
            () = stop.cancelled() => Err(Some("Cancelled")),
            () = until(due.answer) => Err(None),
            () = release.cancelled() => Err(None),
        };
        let image_output = image_output_for(&session, fit.as_ref());
        let artifacts = calls.artifacts();
        let (row, skill_bodies, committed, answer, handed_off, aborted) = match over {
            Ok(outcome) => {
                let skill_bodies = if is_skill_call(&ask.name, &ask.arguments) {
                    outcome.follow_ups.iter().filter(|text| text.trim_start().starts_with("<skill>")).cloned().collect()
                } else {
                    Vec::new()
                };
                let fallback = crate::runs::NoAttachments;
                let attachments: &dyn crate::runs::Attachments = attachments.as_deref().unwrap_or(&fallback);
                let answer = crate::mcp::rendered(&outcome, &ask.name, image_output, attachments, artifacts.as_deref()).await;
                (rows::tool_message(new_item_id(), &outcome.message), skill_bodies, None, answer, false, false)
            }
            Err(Some(text)) => {
                drop(running);
                (
                    rows::tool_result(new_item_id(), &id, text.to_owned(), true, None),
                    Vec::new(),
                    None,
                    crate::mcp::result_text(text.to_owned(), true),
                    false,
                    true,
                )
            }
            Err(None) => {
                calls.let_go(&id).await;
                let result_iid = new_item_id();
                let (committed_tx, pending) = if is_user_input_tool(&ask.name, &ask.arguments) {
                    let (tx, rx) = tokio::sync::oneshot::channel();
                    (Some(tx), Some((result_iid.clone(), rx)))
                } else {
                    (None, None)
                };
                let task = keep(
                    &handover,
                    &session,
                    &cwd,
                    &ask.name,
                    KeptCall { calls, id: id.clone(), pending, running },
                    KeptStores { image_output, fit: fit.clone(), attachments, artifacts },
                );
                session.keep_call(ask.name.clone(), ask.arguments.clone(), task.clone());
                let text = crate::mcp::kept(&ask.name, &task);
                let row = if committed_tx.is_some() {
                    rows::tool_result_pending(result_iid, &id, text.clone())
                } else {
                    rows::tool_result(result_iid, &id, text.clone(), false, None)
                };
                (row, Vec::new(), committed_tx, crate::mcp::result_text(text, false), true, false)
            }
        };
        let _ = ended.send(LaunchedResult { row, skill_bodies, committed, reply: Some(LaunchedAnswer { ask, answer, due, handed_off, aborted }) });
    }
}

/// The provisional result row of a call gone on in the background, and the signal that it is stored.
type PendingRow = (ItemId, tokio::sync::oneshot::Receiver<()>);

struct KeptCall {
    calls: Arc<HandedCalls>,
    id: String,
    pending: Option<PendingRow>,
    running: Running,
}

struct KeptStores<'a> {
    image_output: crate::mcp::ImageOutput<'a>,
    fit: Arc<dyn easyhub_core_api::domain::ext::ToolImageFitter>,
    attachments: Option<Arc<dyn crate::runs::Attachments>>,
    artifacts: Option<Arc<dyn easyhub_agent::offload::ArtifactStore>>,
}

/// RAII guard keeping `task_id` registered on `session` while a detached background tool runs so the
/// ACP host process stays alive until the detached tool finishes or is aborted.
struct DetachedToolGuard {
    session: Arc<AgentSession>,
    task_id: String,
}

impl Drop for DetachedToolGuard {
    fn drop(&mut self) {
        self.session.finish_detached_tool(&self.task_id);
    }
}

/// Lets `running`, a call of the EasyHub tool `tool` that the turn's `calls` let go of under its id, go on as a
/// background task of the session on its table of tool calls, which its `task` tool reads: the task ends with the call
/// and keeps its result whole, images included, its end is delivered to the session, and a cancel of the task stops
/// the call. However the call ends, what it still asks the person is closed. The task's id.
fn keep(handed: &Handover, session: &Arc<AgentSession>, cwd: &str, tool: &str, call: KeptCall, stores: KeptStores<'_>) -> String {
    let KeptCall { calls, id, pending, running } = call;
    let KeptStores { image_output, fit, attachments, artifacts } = stores;
    let (supports_images, max_raw_bytes, max_inline_text_bytes) =
        (image_output.supports_images, image_output.max_raw_bytes, image_output.max_inline_text_bytes);
    let call = easyhub_rt::spawn("acp.kept-call", TaskClass::Work, easyhub_rt::carry_task_locals(running));
    let stop = call.abort_handle();
    let render: Arc<dyn Fn(&Value) -> String + Send + Sync> = Arc::new(|result: &Value| result["content"].as_str().unwrap_or_default().to_owned());
    let tool_name = tool.to_owned();
    let detached_key = format!("detached-tool:{id}");
    session.track_detached_tool(detached_key.clone());
    let detached_guard = DetachedToolGuard { session: session.clone(), task_id: detached_key };
    let job = NewJob {
        operation: tool.to_owned(),
        owner: JobOwner { caller_session_id: Some(handed.thread.as_str().to_owned()), ..JobOwner::default() },
        cancel: Some(Arc::new(move || stop.abort())),
        cwd: Some(cwd.to_owned()),
        render: Some(render),
        ..NewJob::default()
    };
    let started = handed.tools.tasks().start(job, move |_| async move {
        let _keep_host_alive = detached_guard;
        let ended = call.await;
        if let Some((result_iid, committed_rx)) = pending
            && committed_rx.await.is_ok()
        {
            let body = match &ended {
                Ok(ended) => rows::tool_message(result_iid.clone(), &ended.message).body,
                Err(_) => rows::tool_result(result_iid.clone(), &id, "Cancelled".to_owned(), true, None).body,
            };
            calls.settle_detached_result(&id, result_iid.as_str(), body).await;
        }
        calls.released(&id).await;
        let image_output = crate::mcp::ImageOutput { supports_images, max_raw_bytes, max_inline_text_bytes, fit: fit.as_ref() };
        let fallback = crate::runs::NoAttachments;
        let attachments: &dyn crate::runs::Attachments = attachments.as_deref().unwrap_or(&fallback);
        match ended {
            Ok(ended) if !ended.failed => {
                let kept = crate::mcp::kept_result(&ended, &tool_name, image_output, attachments, artifacts.as_deref()).await;
                let text_only = kept["images"].as_array().is_none_or(Vec::is_empty);
                Ok(Some(if text_only { TaskResult::Content(kept["content"].as_str().unwrap_or_default().to_owned()) } else { TaskResult::Json(kept) }))
            }
            Ok(ended) => Err(crate::mcp::text_of(&ended, &tool_name, image_output, attachments, artifacts.as_deref()).await),
            Err(_) => Err("The call was stopped before it ended.".to_owned()),
        }
    });
    started.expect("the table gives a task that names no id a new one")
}

/// When a call of a EasyHub tool that reached the session's server at `received` is answered at the latest, for an agent
/// that gives such a call up after `deadline`: a tenth of the deadline before it, for the answer's way back. `None`
/// for an agent that waits until the call ends.
pub(super) fn answer_due(deadline: Option<Duration>, received: tokio::time::Instant) -> Option<tokio::time::Instant> {
    // The tenth covers the answer's way back: the call's row stored, the MCP reply sent and read by the agent's CLI.
    deadline.map(|deadline| received + deadline - deadline / 10)
}

/// When a tool that holds its answer for work to end (`shell`'s foreground wait, `task` wait) ends its hold, for such a
/// call: a fifth of the deadline before it, so the tool answers as it does at its own limit before [`answer_due`].
pub(super) fn hold_due(deadline: Option<Duration>, received: tokio::time::Instant) -> Option<std::time::Instant> {
    // The tenth beyond `answer_due`'s covers what follows the hold: the tool's own answer (its output read, a command moved
    // to the background) and the pipeline after it (hooks, the result's offload).
    deadline.map(|deadline| (received + deadline - deadline / 5).into_std())
}

/// When the call is answered at the latest ([`answer_due`]) and when the tool's own hold ends ([`hold_due`]).
#[derive(Clone, Copy, Default)]
pub(super) struct Due {
    pub(super) answer: Option<tokio::time::Instant>,
    pub(super) hold: Option<std::time::Instant>,
}

impl Due {
    pub(super) fn of(deadline: Option<Duration>, received: tokio::time::Instant) -> Self {
        Self { answer: answer_due(deadline, received), hold: hold_due(deadline, received) }
    }
}

/// The option the agent is answered with for how the user's approval ended, by the options' kinds. The agent's
/// lasting option writes a rule into the agent's own settings, so it is the answer only to the user's own lasting
/// approval; every other approval is for this one call, and what the user wants remembered for the session EasyHub
/// remembers itself. `lasting_asked`: the agent offered no option for one call, and the user was asked for the
/// lasting one in so many words.
pub fn chosen_option(resolution: &ApprovalResolution, options: &[(String, String)], lasting_asked: bool) -> Option<String> {
    let of = |kind: &str| options.iter().find(|(_, k)| k == kind).map(|(id, _)| id.clone());
    match resolution {
        ApprovalResolution::Decided { decision, .. } if decision.approved => {
            let lasting = lasting_asked || decision.remember == Some(ApprovalRemember::Always);
            if lasting { of("allow_always").or_else(|| of("allow_once")) } else { of("allow_once") }
        }
        // A session with nobody to ask refuses, as it refuses EasyHub's own calls.
        ApprovalResolution::Decided { .. } | ApprovalResolution::Unavailable { .. } => rejection(options),
        _ => None,
    }
}

/// The agent's option that refuses a call: for this one call where it offers that, else the only refusal it offers.
pub(super) fn rejection(options: &[(String, String)]) -> Option<String> {
    let of = |kind: &str| options.iter().find(|(_, k)| k == kind).map(|(id, _)| id.clone());
    of("reject_once").or_else(|| of("reject_always"))
}

/// The options of a permission request: each one's id and kind.
pub(super) fn options_of(params: &Value) -> Vec<(String, String)> {
    params
        .get("options")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|option| Some((option.get("optionId")?.as_str()?.to_owned(), option.get("kind").and_then(Value::as_str).unwrap_or_default().to_owned())))
        .collect()
}

pub(super) fn outcome(option: Option<String>) -> Value {
    match option {
        Some(option) => json!({ "outcome": { "outcome": "selected", "optionId": option } }),
        None => json!({ "outcome": { "outcome": "cancelled" } }),
    }
}

/// What a tool answer adds to the agent's context: the session's token estimate of its text blocks, as a provider
/// session's pre-send pass prices what was appended since its last reading.
pub(super) fn answer_tokens(answer: &Value) -> u64 {
    let blocks = answer.get("content").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    blocks.iter().filter_map(|block| block.get("text").and_then(Value::as_str)).map(easyhub_js::token_estimate::estimate_tokens).sum()
}

/// The cost reported by a `usage_update` when given in USD.
pub(super) fn cost_of(update: &Value) -> Option<UsdTicks> {
    let cost = update.get("cost")?.as_object()?;
    if let Some(currency) = cost.get("currency").and_then(Value::as_str)
        && !currency.eq_ignore_ascii_case("usd")
    {
        return None;
    }
    UsdTicks::from_usd(cost.get("amount").and_then(Value::as_f64)?)
}
