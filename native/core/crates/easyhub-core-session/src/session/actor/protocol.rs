//! Input, queue and error protocol helpers.

use super::*;

/// The input row's `meta.transcript` as Node persists it (`persistedUserTranscriptMetadata`): its fields in that order, then
/// what the core adds (`clientSubmissionId`); `completionVerb` is the turn's (`beginTurn`) and is not persisted.
pub(super) fn persisted_user_order(meta: &mut serde_json::Map<String, Value>) {
    const ORDER: [&str; 18] = [
        "messageId",
        "attemptId",
        "at",
        "modelId",
        "model",
        "provider",
        "agent",
        "sender",
        "device",
        "fromAgent",
        "hop",
        "botChain",
        "roomRow",
        "checkpointId",
        "submissionIds",
        "consumedExecutionIds",
        "attachments",
        "routineTrigger",
    ];
    meta.shift_remove("completionVerb");
    let mut ordered = serde_json::Map::new();
    for key in ORDER {
        if let Some(value) = meta.shift_remove(key) {
            ordered.insert(key.into(), value);
        }
    }
    ordered.append(meta);
    *meta = ordered;
}

/// How a Stop with the `interrupt` reason ended a run ([`RunSlot::interrupt_end`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InterruptEnd {
    /// The user's Stop while a message waited in the queue.
    Stop,
    /// A queued message was sent now and took the turn over.
    Message,
}

/// The `cause` a turn end taken over by the user's message carries.
pub(crate) const MESSAGE_CAUSE: &str = "message";

pub(super) fn invalid(path: &str, expected: &str) -> CoreError {
    CoreError::InvalidParams { path: path.into(), expected: expected.into() }
}

pub(super) fn parse<T: DeserializeOwned>(params: &Value, expected: &str) -> Result<T, CoreError> {
    <T as serde::Deserialize>::deserialize(params).map_err(|_| invalid("params", expected))
}

pub(super) fn text<const N: usize>(value: &str, path: &str) -> Result<Text<N>, CoreError> {
    Text::try_from(value).map_err(|_| invalid(path, "a shorter id"))
}

pub(super) fn id(value: &str) -> Text<{ easyhub_store::schema::bounded::ID_MAX }> {
    Text::try_from(value).expect("core-made ids are short")
}

/// The code of a `turn/start` the core refuses without a turn or a queue entry (the empty prompt Node's `submitAsync` answers
/// `false`). A client reads it as "not accepted".
pub const SUBMIT_REFUSED: &str = "SUBMIT_REFUSED";

/// The code of a turn refused because the previous turn is not saved to disk (`TurnPersistenceError`,
/// `turn-durability.mjs:21`).
pub const TURN_NOT_DURABLE: &str = "ETURNNOTDURABLE";

/// The code of a start whose work a user Stop froze: a stopped start's waiter, and an owner's retry of a stopped submission.
pub const TURN_STOPPED: &str = "ETURNSTOPPED";

/// The code of a worker's wake with nothing to run: another turn of the session took its completions, or runs and takes
/// them; a completion it leaves is handed on again when it ends.
pub const WAKE_TAKEN: &str = "EWAKETAKEN";

/// The code of a Stop whose cancellation fired here but whose record could not be saved.
pub const STOP_NOT_SAVED: &str = "ESTOPNOTSAVED";

/// `promptDisplayText` (`queue-helpers.mjs:89`), trimmed: the display text the options give when it is not blank, else the
/// prompt's text parts.
pub(super) fn display_text(input: &TurnInput) -> String {
    let given = input.options.as_ref().and_then(|options| options.display_text.as_deref()).filter(|text| !easyhub_js::js_trim(text).is_empty());
    easyhub_js::js_trim(given.map_or_else(|| prompt_text(input), str::to_owned).as_str()).to_owned()
}

/// `promptDisplayText(..).trim()` is not blank (`submission.mjs:10`) as far as the prompt's texts go: it shows text
/// ([`display_text`]), or holds a text the intake moved into the store (a pasted text, `materializePromptSubmission`), which
/// Node's `promptContentText` reads back and the store never keeps empty (`saveBuffer`).
pub(super) fn shows_text(input: &TurnInput) -> bool {
    let stored = match &input.prompt {
        PromptContent::Parts(parts) => parts.iter().any(
            |part| matches!(part, PromptPart::Text { attachment_ref: Some(reference), .. } if super::super::prompt_submission::is_attachment_ref(reference)),
        ),
        PromptContent::Text(_) => false,
    };
    stored || !display_text(input).is_empty()
}

/// The prompt's text parts, as the user row shows them.
pub(super) fn prompt_text(input: &TurnInput) -> String {
    match &input.prompt {
        PromptContent::Text(text) => text.clone(),
        PromptContent::Parts(parts) => parts
            .iter()
            .filter_map(|part| match part {
                PromptPart::Text { text: Some(text), attachment_ref: None, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect(),
    }
}

/// One queue entry taken back to the composer: what `restoreQueued` reads of it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::session) struct Taken {
    pub(super) id: String,
    /// The prompt's text (`entry.text`).
    pub(super) text: String,
    /// `entry.pastedImages` and `entry.pastedTexts` (the options' maps), as queued: references or inline.
    pub(super) pasted_images: Option<Value>,
    pub(super) pasted_texts: Option<Value>,
    /// The `file` parts of the prompt (`entry.content`), as queued.
    pub(super) files: Vec<Value>,
}

impl Taken {
    pub(in crate::session) fn of(queued: &Queued) -> Self {
        // `entry.text` is `promptDisplayText(content, options)` (`entry-shape.mjs:17`): the display text when it is not blank, so
        // a composer's chip tokens come back though the intake turned the pasted texts they name into stored parts
        // (`materializePromptSubmission`); else the prompt's text.
        let shown = queued.entry.pointer("/options/displayText").and_then(Value::as_str).filter(|text| !easyhub_js::js_trim(text).is_empty());
        let text = match shown {
            Some(shown) => shown.to_owned(),
            None => serde_json::from_value::<PromptContent>(queued.entry["message"].clone())
                .map(|prompt| prompt_text(&TurnInput { prompt, options: None }))
                .unwrap_or_default(),
        };
        let files = queued.entry["message"].as_array().map(|parts| parts.iter().filter(|part| part["type"] == "file").cloned().collect()).unwrap_or_default();
        Self {
            id: queued.qid.clone(),
            text,
            pasted_images: queued.entry.pointer("/options/pastedImages").cloned(),
            pasted_texts: queued.entry.pointer("/options/pastedTexts").cloned(),
            files,
        }
    }
}

/// The prompt a hand-back returns to its composer (`thread/promptRestore`), named by the submissions it answers: the id a
/// composer recognises as its own (`wasSubmittedHere`). Every hand-back (a stop's, a queued prompt's, a refused one's) is built here.
pub(super) fn prompt_restore(ids: Vec<String>, text: String, device: String, at: i64) -> PromptRestore {
    PromptRestore { id: format!("restore-{at}-{}", ids.join(",")), ids, text, device, at }
}

/// The submission each queue entry answers (`options.clientSubmissionId`, which the sender registered), else its queue id.
pub(super) fn submissions_of(queued: &[Queued]) -> Vec<String> {
    queued
        .iter()
        .map(|entry| entry.entry.pointer("/options/clientSubmissionId").and_then(Value::as_str).filter(|id| !id.is_empty()).unwrap_or(&entry.qid).to_owned())
        .collect()
}

/// The entries `restoreQueued(_, selectedId)` takes: the one named, or every one without a name.
pub(in crate::session) fn restore_taken(queue: &[Queued], selected: Option<&str>) -> Vec<Queued> {
    queue.iter().filter(|queued| selected.is_none_or(|id| queued_is(&queued.qid, &queued.entry, id))).cloned().collect()
}

/// Whether `selected` names the queue entry: its own queue id, or the submission it answers. Node names an entry by its submission
/// (`makeQueueEntry`), and the queue rows a client holds are named so (`queueOf`, protocol-client session-state.ts), so the id a
/// composer hands back is either one.
pub(in crate::session) fn queued_is(qid: &str, entry: &Value, selected: &str) -> bool {
    qid == selected || entry.pointer("/options/clientSubmissionId").and_then(Value::as_str) == Some(selected)
}

/// JavaScript truthiness of a queued value (`if (buffer)`).
pub(super) fn truthy(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) => false,
        Value::String(text) => !text.is_empty(),
        Value::Number(number) => number.as_f64().is_some_and(|n| n != 0.0),
        _ => true,
    }
}

/// `mergePastedField`: the entries' maps in one, an entry's falsy value skipped; `null` when empty.
pub(super) fn merged_pasted(taken: &[Taken], field: impl Fn(&Taken) -> Option<&Value>) -> Value {
    let mut out = serde_json::Map::new();
    for entry in taken {
        if let Some(Value::Object(map)) = field(entry) {
            for (key, buffer) in map {
                if truthy(buffer) {
                    out.insert(key.clone(), buffer.clone());
                }
            }
        }
    }
    if out.is_empty() { Value::Null } else { Value::Object(out) }
}

pub(in crate::session) fn restored_reply(taken: &[Taken], current_text: Option<&str>) -> Value {
    let present = |text: &&str| !easyhub_js::js_trim(text).is_empty();
    let queued_text = taken.iter().map(|entry| entry.text.as_str()).filter(present).collect::<Vec<_>>().join("\n");
    let combined = [queued_text.as_str(), current_text.unwrap_or("")].into_iter().filter(present).collect::<Vec<_>>().join("\n");
    let mut reply = json!({
        "count": taken.len(),
        "ids": taken.iter().map(|entry| entry.id.as_str()).filter(|id| !id.is_empty()).collect::<Vec<_>>(),
        "text": combined,
        "pastedImages": merged_pasted(taken, |entry| entry.pasted_images.as_ref()),
        "pastedTexts": merged_pasted(taken, |entry| entry.pasted_texts.as_ref()),
    });
    let files: Vec<Value> = taken.iter().flat_map(|entry| entry.files.iter().cloned()).collect();
    if !files.is_empty() {
        reply["content"] = Value::Array(files);
    }
    reply
}

// `fixtures/desktop/queue/restore-queued-twin.json`: Node's `restoreQueued` (`take-entries.mjs`), recorded by
// `record-restore-queued.mjs` over a queue, the blobs on disk and the composer's text. Each case is the
// queue as a Node entry; here it is the queue entry the core keeps (`message`, `options.pasted*`).

/// What a mutation appends.
pub(super) struct Plan {
    pub(super) kind: PlanKind,
    pub(super) value: Value,
    /// Recompute the prompt session part after release (`Some(publish)`).
    pub(super) after: Option<bool>,
    /// A user-submitted prompt for the persisted history.
    pub(super) prompt: Option<String>,
}

pub(super) enum PlanKind {
    /// The input as the message is built from it, how many of its images went without their original, the op, and whether a
    /// person typed it.
    StartRun(Box<TurnInput>, u32, Option<OpRef>, bool),
    /// A worker's wake: the queued completions its turn takes as its input, the op, and the wake's submission.
    StartWake(Vec<super::super::state::Queued>, Option<OpRef>, String),
    /// Records with their class, display and accept-time notes, then view-only changes.
    Records(Vec<(Record, Class, Display, Vec<Note>)>, Vec<Change>),
}

/// The device and the composer's claim travel with a queue entry until it becomes a turn (`start_next_queued`).
pub(super) fn with_submitter(entry: &mut Value, submitter: &Submitter) {
    if !submitter.device.is_empty() {
        entry["transcriptMeta"]["device"] = json!(submitter.device);
    }
    entry["restorable"] = json!(submitter.restorable);
}

/// `queue{dequeue, delivered}`.
pub(super) fn dequeue(qid: &str) -> Record {
    Record::Queue(QueueRecord { qid: id(qid), action: QueueAction::Dequeue, reason: Some(DequeueReason::Delivered), op: None, entry: None })
}

pub(super) fn turn_of(run: &RunRecord) -> Option<Turn> {
    let status = match run.phase {
        RunPhase::Started => TurnStatus::InProgress,
        RunPhase::Completed => TurnStatus::Completed,
        RunPhase::Failed => TurnStatus::Failed,
        RunPhase::Interrupted => TurnStatus::Interrupted,
        RunPhase::Attempt => return None,
    };
    let error = match &run.detail {
        Some(Slot::Inline(detail)) => serde_json::from_value::<TurnError>(detail.clone()).ok(),
        _ => None,
    };
    let started = run.phase == RunPhase::Started;
    Some(Turn {
        id: TurnId::from(run.rid.as_str()),
        status,
        started_at: run.at.filter(|_| started),
        completed_at: run.at.filter(|_| !started),
        error,
        stop_reason: None,
        termination_reason: None,
        start_position: None,
        end_position: None,
        items: None,
    })
}

pub(super) fn goal_lane_status(goal: &Goal) -> &str {
    goal.get("status").and_then(Value::as_str).unwrap_or_default()
}
