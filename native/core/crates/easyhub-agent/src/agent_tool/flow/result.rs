//! A worker turn's result value (Node `completionValueFor`): the worker's identity, the turn's
//! report, and the error an abnormal finish is promoted to.

use easyhub_js::js_trim;
use easyhub_tools::orch::acceptance::AcceptanceVerdict;
use easyhub_tools::orch::acceptance::MAX_ACCEPTANCE_CRITERIA;
use easyhub_tools::orch::acceptance::render_acceptance_segment;
use easyhub_tools::orch::agent::TaskResult;
use easyhub_tools::orch::receipts::ReceiptVerdict;
use easyhub_tools::orch::receipts::ToolReceipt;
use easyhub_tools::orch::receipts::render_citation_verdict;
use easyhub_tools::orch::receipts::verify_receipt_citations;
use serde_json::Map;
use serde_json::Value;

use super::seams::AssistantText;
use super::seams::RunningTask;
use super::seams::TurnResult;
use crate::response::Termination;

/// The value a worker's job reports: `{ …identity, content, handoffOnly?, error? }`.
#[derive(Clone, PartialEq, Debug)]
pub struct WorkerResult {
    pub value: Value,
    pub error: Option<String>,
}

impl WorkerResult {
    pub fn content(&self) -> &str {
        self.value.get("content").and_then(Value::as_str).unwrap_or_default()
    }

    pub fn task_result(&self) -> TaskResult {
        TaskResult::Json(self.value.clone())
    }
}

/// `abnormalEmptyFinishError`: an abnormal finish promoted to an explicit error, so the owner
/// receives a failure with its reason instead of a silent empty `completed`. `agent` reads into
/// the message as JavaScript would print it.
pub fn abnormal_empty_finish_error(result: &TurnResult, agent: &str) -> Option<String> {
    let stop = result.stop_reason.as_deref();
    let shape = format!("{} iterations, {} tool calls", result.iterations, result.tool_calls_total);
    match result.termination? {
        Termination::Truncated => {
            Some(format!("agent '{agent}' response was truncated (stopReason={}) before a final answer ({shape})", stop.unwrap_or("null")))
        }
        Termination::Empty => Some(format!("agent '{agent}' finished without a final answer (stopReason={}, {shape})", stop.unwrap_or("none"))),
        Termination::Refusal => Some(format!("agent '{agent}' response was refused by the safety classifier ({shape})")),
        Termination::TokenCapped => Some(format!("agent '{agent}' reached its token budget cap (stopReason=token_capped, {shape})")),
    }
}

/// `completionValueFor`: `canonical` surfaces hand the answer off without a header.
pub fn completion_value(identity: &Map<String, Value>, result: &TurnResult, canonical: bool, agent: &str) -> WorkerResult {
    let error = abnormal_empty_finish_error(result, agent);
    let mut value = identity.clone();
    value.insert("content".into(), Value::String(result.report_text().to_owned()));
    if canonical {
        value.insert("handoffOnly".into(), Value::Bool(true));
    }
    if let Some(error) = &error {
        value.insert("error".into(), Value::String(error.clone()));
    }
    WorkerResult { value: Value::Object(value), error }
}

/// Extracts up to [`MAX_ACCEPTANCE_CRITERIA`] non-empty deterministic criterion strings from `agent` tool args.
pub fn parse_acceptance_criteria(args: &Value) -> Vec<String> {
    let Some(items) = args.get("acceptance_criteria").and_then(Value::as_array) else {
        return Vec::new();
    };
    items.iter().filter_map(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).take(MAX_ACCEPTANCE_CRITERIA).map(str::to_owned).collect()
}

/// Extends [`completion_value`] with Layer-1 tool receipt citation verification (`[rN]`) and
/// optional Layer-2 deterministic acceptance-criteria verdicts. Uses neutral vocabulary
/// (`citation_resolved`, `checked`/`holds`, `UNVERIFIED`) with anti-automation-bias notes.
pub fn completion_value_with_verification(
    identity: &Map<String, Value>,
    result: &TurnResult,
    canonical: bool,
    agent: &str,
    receipts: &[ToolReceipt],
    acceptance: Option<&AcceptanceVerdict>,
) -> WorkerResult {
    let mut worker = completion_value(identity, result, canonical, agent);
    if let Value::Object(ref mut map) = worker.value {
        if !receipts.is_empty() {
            let verdict: ReceiptVerdict = verify_receipt_citations(result.report_text(), receipts);
            let summary = render_citation_verdict(&verdict);
            if let Ok(json_verdict) = serde_json::to_value(&verdict) {
                map.insert("receiptVerdict".into(), json_verdict);
            }
            map.insert("receiptSummary".into(), Value::String(summary));
            if let Ok(json_receipts) = serde_json::to_value(receipts) {
                map.insert("toolReceipts".into(), json_receipts);
            }
        }
        if let Some(acceptance_verdict) = acceptance {
            if let Ok(json_acceptance) = serde_json::to_value(acceptance_verdict) {
                map.insert("acceptanceVerdict".into(), json_acceptance);
            }
            let summary = render_acceptance_segment(acceptance_verdict);
            if !summary.is_empty() {
                map.insert("acceptanceSummary".into(), Value::String(summary));
            }
        }
    }
    worker
}

/// The report of a turn that ended while tasks the worker started still run: the answer, then those tasks by id, so it does
/// not read as all done. Each one's end wakes the worker with its completion, and that turn reports on its own.
pub fn naming_still_running(mut value: WorkerResult, running: &[RunningTask]) -> WorkerResult {
    if running.is_empty() {
        return value;
    }
    let mut lines = vec!["Still running (when one ends, this agent is woken with its completion and reports again):".to_owned()];
    lines.extend(running.iter().map(|task| format!("- {} ({}): {}", task.task_id, task.surface, task.label)));
    let note = lines.join("\n");
    let content = js_trim(value.content());
    let content = if content.is_empty() { note } else { format!("{}\n\n{note}", value.content()) };
    value.value["content"] = Value::String(content);
    value
}

/// `collectSessionAssistantHandoffText`: the assistant text a turn produced, row by row. A row
/// contributes its content, else its replay text; a bare `.` is no text.
fn assistant_handoff_text(rows: &[AssistantText]) -> String {
    rows.iter()
        .filter_map(|row| {
            let content = js_trim(&row.content);
            let text = if content.is_empty() { js_trim(&row.replay) } else { content };
            (!text.is_empty() && text != ".").then(|| text.to_owned())
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// `turnPartialHandoff`: what a stopped turn produced before it stopped. The error's own handoff
/// wins (even an empty one), else the assistant text the session gained.
pub fn turn_partial_handoff(error_handoff: Option<&str>, rows: &[AssistantText]) -> Option<String> {
    if let Some(handoff) = error_handoff {
        return Some(handoff.to_owned());
    }
    let text = assistant_handoff_text(rows);
    (!js_trim(&text).is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use easyhub_tools::orch::acceptance::AcceptanceFamily;
    use easyhub_tools::orch::acceptance::AcceptanceLeaf;
    use easyhub_tools::orch::receipts::ANTI_AUTOMATION_BIAS_VERDICT_NOTE;
    use easyhub_tools::orch::receipts::ReceiptLedger;
    use easyhub_tools::orch::receipts::ReceiptStatus;
    use serde_json::json;

    use super::*;

    #[test]
    fn completion_value_with_verification_attaches_neutral_receipt_and_acceptance_verdicts() {
        let mut ledger = ReceiptLedger::new();
        ledger.record("c1", "write", ReceiptStatus::Success, &json!({"path": "out.json"}), "written", 10);
        let turn = TurnResult { content: "Wrote deliverable [r1 write].".to_owned(), iterations: 1, tool_calls_total: 1, ..Default::default() };
        let acceptance = AcceptanceVerdict {
            source: "acceptance_checklist".to_owned(),
            requirement: "delegation_acceptance_criteria".to_owned(),
            leaves: vec![
                AcceptanceLeaf {
                    criterion: "file:out.json exists".to_owned(),
                    family: AcceptanceFamily::FileExists,
                    checked: true,
                    holds: true,
                    detail: "file exists (12 bytes)".to_owned(),
                },
                AcceptanceLeaf {
                    criterion: "prose quality check".to_owned(),
                    family: AcceptanceFamily::Undecidable,
                    checked: false,
                    holds: false,
                    detail: "UNVERIFIED: no deterministic check".to_owned(),
                },
            ],
            unchecked: vec!["prose quality check".to_owned()],
            all_hold: false,
        };
        let worker = completion_value_with_verification(&Map::new(), &turn, false, "worker", ledger.receipts(), Some(&acceptance));
        assert!(worker.error.is_none());
        assert_eq!(worker.value["receiptVerdict"]["citation_resolved"], json!(true));
        assert!(worker.value["receiptSummary"].as_str().unwrap().contains(ANTI_AUTOMATION_BIAS_VERDICT_NOTE));
        assert_eq!(worker.value["acceptanceVerdict"]["all_hold"], json!(false));
        assert!(worker.value["acceptanceSummary"].as_str().unwrap().contains("1 UNVERIFIED"));
    }
}
