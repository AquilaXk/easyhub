//! Deterministic run postmortem analyzer over bounded trace evidence.
//!
//! Design reference: DeerFlow `deerflow_extension_run_postmortem/postmortem.py` (MIT; see `NOTICE.md`).
//! Clean-room Rust implementation producing bounded timelines (`SUMMARY_CAP = 240`), tool-failure
//! tallies, subagent start/end mismatch detection, structured [`Anomaly`] findings, a deterministic
//! [`Postmortem::verdict`], JSON projections, and shareable Markdown reports.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

// WHY: Bounds each printable timeline line to 240 Unicode scalar values so reports stay compact.
pub const SUMMARY_CAP: usize = 240;

// WHY: Bounds inline error and guardrail detail excerpts inside anomaly records.
pub const ERROR_DETAIL_CAP: usize = 160;

// WHY: Hard event ceiling prevents unbounded memory allocation on pathological trace inputs.
pub const MAX_POSTMORTEM_EVENTS: usize = 10_000;

// WHY: Bounds per-event JSON payload size before DOM deserialization against multi-megabyte trace entries.
pub const MAX_EVENT_CONTENT_BYTES: usize = 256 * 1024;

/// Sealed-run metadata snapshot supplied to [`build_postmortem`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RunSnapshot {
    pub thread_id: String,
    pub run_id: String,
    pub owner_id: String,
    pub agent_id: Option<String>,
    pub origin: String,
    pub status: String,
    pub stop_reason: Option<String>,
    pub seal_state: String,
    pub seal_error: Option<String>,
    pub event_count: usize,
    pub coverage_limits: Vec<String>,
    pub expires_at: Option<String>,
    pub snapshot_ref: String,
    pub evidence_revision: String,
}

/// One persisted run event handed to the postmortem builder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunTraceEvent {
    pub seq: u64,
    pub event_type: String,
    pub category: String,
    pub content_json: String,
    pub truncated: bool,
}

/// One bounded printable line derived from a run event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimelineEntry {
    pub seq: u64,
    pub event_type: String,
    pub category: String,
    pub summary: String,
    pub truncated: bool,
}

/// Exhaustive set of deterministic postmortem anomaly classifications.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AnomalyCode {
    EvidencePartial,
    RunFailed,
    RunOrModelErrors,
    GuardrailTriggered,
    DeliveryIncomplete,
    ToolFailures,
    StoppedEarly,
    SubagentUnfinished,
    SubagentMismatch,
    EvidenceTruncated,
    EvidenceBounded,
    EvidenceIncomplete,
}

impl AnomalyCode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::EvidencePartial => "evidence_partial",
            Self::RunFailed => "run_failed",
            Self::RunOrModelErrors => "run_or_model_errors",
            Self::GuardrailTriggered => "guardrail_triggered",
            Self::DeliveryIncomplete => "delivery_incomplete",
            Self::ToolFailures => "tool_failures",
            Self::StoppedEarly => "stopped_early",
            Self::SubagentUnfinished => "subagent_unfinished",
            Self::SubagentMismatch => "subagent_mismatch",
            Self::EvidenceTruncated => "evidence_truncated",
            Self::EvidenceBounded => "evidence_bounded",
            Self::EvidenceIncomplete => "evidence_incomplete",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Anomaly {
    pub code: AnomalyCode,
    pub detail: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeliverySummary {
    pub satisfied: Option<bool>,
    pub presented: Option<u64>,
    pub produced: Option<usize>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MessageCounts {
    pub user: usize,
    pub assistant: usize,
    pub tool_results: usize,
}

/// Complete deterministic postmortem report for a sealed run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Postmortem {
    pub thread_id: String,
    pub run_id: String,
    pub owner_id: String,
    pub agent_id: Option<String>,
    pub origin: String,
    pub status: String,
    pub stop_reason: Option<String>,
    pub seal_state: String,
    pub seal_error: Option<String>,
    pub events_read: usize,
    pub events_total: usize,
    pub counts_by_category: BTreeMap<String, usize>,
    pub counts_by_type: BTreeMap<String, usize>,
    pub message_counts: MessageCounts,
    pub tool_failures: usize,
    pub delivery: DeliverySummary,
    pub subagents_started: usize,
    pub subagents_ended: usize,
    pub timeline: Vec<TimelineEntry>,
    pub anomalies: Vec<Anomaly>,
    pub caveats: Vec<String>,
    pub snapshot_ref: String,
    pub evidence_revision: String,
}

impl Postmortem {
    /// Deterministic top-level verdict derived solely from status and anomaly list.
    pub fn verdict(&self) -> String {
        match self.status.as_str() {
            "success" => {
                if self.anomalies.is_empty() {
                    "Run completed successfully.".to_owned()
                } else {
                    "Run completed; review the anomalies below.".to_owned()
                }
            }
            "waiting_for_input" => "Run paused for human input.".to_owned(),
            "" => "Run status is not recorded in this evidence.".to_owned(),
            other => format!("Run ended with status {other}."),
        }
    }

    /// JSON-safe projection suitable for RPC/HTTP surfaces.
    pub fn to_json(&self) -> Value {
        json!({
            "thread_id": self.thread_id,
            "run_id": self.run_id,
            "agent_id": self.agent_id,
            "origin": self.origin,
            "status": self.status,
            "stop_reason": self.stop_reason,
            "seal_state": self.seal_state,
            "seal_error": self.seal_error,
            "verdict": self.verdict(),
            "events_read": self.events_read,
            "events_total": self.events_total,
            "counts_by_category": self.counts_by_category,
            "counts_by_type": self.counts_by_type,
            "message_counts": {
                "user": self.message_counts.user,
                "assistant": self.message_counts.assistant,
                "tool_results": self.message_counts.tool_results,
            },
            "tool_failures": self.tool_failures,
            "delivery": {
                "satisfied": self.delivery.satisfied,
                "presented": self.delivery.presented,
                "produced": self.delivery.produced,
            },
            "subagents": {
                "started": self.subagents_started,
                "ended": self.subagents_ended,
            },
            "anomalies": self.anomalies.iter().map(|a| json!({
                "code": a.code.as_str(),
                "detail": a.detail,
            })).collect::<Vec<_>>(),
            "caveats": self.caveats,
            "timeline": self.timeline.iter().map(|entry| json!({
                "seq": entry.seq,
                "event_type": entry.event_type,
                "category": entry.category,
                "summary": entry.summary,
                "truncated": entry.truncated,
            })).collect::<Vec<_>>(),
            "snapshot_ref": self.snapshot_ref,
            "evidence_revision": self.evidence_revision,
        })
    }

    /// Renders a shareable Markdown report with escaped table cells.
    pub fn render_markdown(&self) -> String {
        let mut lines = vec![
            format!("# Run postmortem — `{}`", escape_md_code(&self.run_id)),
            String::new(),
            collapse_and_cap(&self.verdict(), SUMMARY_CAP),
            String::new(),
            "## Overview".to_owned(),
            String::new(),
            "| Field | Value |".to_owned(),
            "| --- | --- |".to_owned(),
            format!("| Thread | `{}` |", escape_md_code(&self.thread_id)),
            format!("| Agent | `{}` |", escape_md_code(self.agent_id.as_deref().unwrap_or("-"))),
            format!("| Origin | {} |", escape_md_cell(if self.origin.is_empty() { "-" } else { &self.origin })),
            format!("| Status | {} |", escape_md_cell(if self.status.is_empty() { "-" } else { &self.status })),
            format!("| Stop reason | {} |", escape_md_cell(self.stop_reason.as_deref().unwrap_or("-"))),
            format!(
                "| Evidence | {} ({}/{} events) |",
                escape_md_cell(if self.seal_state.is_empty() { "-" } else { &self.seal_state }),
                self.events_read,
                self.events_total
            ),
            String::new(),
            "## Anomalies".to_owned(),
            String::new(),
        ];

        if self.anomalies.is_empty() {
            lines.push("None detected in the retained evidence.".to_owned());
        } else {
            for anomaly in &self.anomalies {
                lines.push(format!("- **{}** — {}", anomaly.code.as_str(), collapse_and_cap(&anomaly.detail, SUMMARY_CAP)));
            }
        }

        lines.extend([
            String::new(),
            "## Activity".to_owned(),
            String::new(),
            format!(
                "- Messages: {} user, {} assistant, {} tool results",
                self.message_counts.user, self.message_counts.assistant, self.message_counts.tool_results
            ),
            format!("- Tool failures: {}", self.tool_failures),
            format!("- Subagents: {} started, {} ended", self.subagents_started, self.subagents_ended),
        ]);

        if let Some(satisfied) = self.delivery.satisfied {
            let presented = self.delivery.presented.map_or_else(|| "none".to_owned(), |n| n.to_string());
            let produced = self.delivery.produced.map_or_else(|| "none".to_owned(), |n| n.to_string());
            lines.push(format!("- Delivery: satisfied={satisfied}, presented={presented}, produced={produced}"));
        }

        lines.extend([String::new(), "## Timeline".to_owned(), String::new(), "| # | Event | Summary |".to_owned(), "| --- | --- | --- |".to_owned()]);

        if self.timeline.is_empty() {
            lines.push("| - | - | No retained events |".to_owned());
        } else {
            for entry in &self.timeline {
                let summary = escape_md_cell(&entry.summary);
                let event_type = escape_md_code(&entry.event_type);
                let suffix = if entry.truncated { " _(truncated)_" } else { "" };
                lines.push(format!("| {} | `{event_type}` | {summary}{suffix} |", entry.seq));
            }
        }

        lines.extend([String::new(), "## Evidence caveats".to_owned(), String::new()]);
        for caveat in &self.caveats {
            lines.push(format!("- {}", collapse_and_cap(caveat, SUMMARY_CAP)));
        }
        lines.extend([
            String::new(),
            format!("_snapshot `{}` · revision `{}`_", escape_md_code(&self.snapshot_ref), escape_md_code(&self.evidence_revision)),
            String::new(),
        ]);
        lines.join("\n")
    }
}

/// Converts raw `easyhub-trace` JSONL row maps into bounded [`RunTraceEvent`] inputs.
pub fn events_from_trace_rows(rows: &[Map<String, Value>]) -> Vec<RunTraceEvent> {
    rows.iter()
        .take(MAX_POSTMORTEM_EVENTS)
        .enumerate()
        .map(|(idx, row)| {
            let event_type =
                row.get("event").or_else(|| row.get("event_type")).or_else(|| row.get("type")).and_then(Value::as_str).unwrap_or("trace.event").to_owned();
            let category = row.get("category").and_then(Value::as_str).unwrap_or("trace").to_owned();
            let truncated = row.get("truncated").and_then(Value::as_bool).unwrap_or(false);
            let content_json = serde_json::to_string(row).unwrap_or_default();
            RunTraceEvent { seq: (idx as u64) + 1, event_type, category, content_json, truncated }
        })
        .collect()
}

/// Derives a bounded, deterministic [`Postmortem`] from a run snapshot and trace events.
pub fn build_postmortem(snapshot: &RunSnapshot, events: &[RunTraceEvent], max_events: Option<usize>) -> Postmortem {
    let effective_limit = max_events.map_or(MAX_POSTMORTEM_EVENTS, |m| m.min(MAX_POSTMORTEM_EVENTS));
    let bounded_events = &events[..events.len().min(effective_limit)];

    let mut counts_by_category: BTreeMap<String, usize> = BTreeMap::new();
    let mut counts_by_type: BTreeMap<String, usize> = BTreeMap::new();
    let mut message_counts = MessageCounts::default();
    let mut tool_failures = 0usize;
    let mut delivery = DeliverySummary::default();
    let mut subagents_started = 0usize;
    let mut subagents_ended = 0usize;
    let mut timeline = Vec::with_capacity(bounded_events.len());
    let mut error_details: Vec<String> = Vec::new();
    let mut guardrail_hits: Vec<String> = Vec::new();

    for event in bounded_events {
        let oversized = event.content_json.len() > MAX_EVENT_CONTENT_BYTES;
        let parsed = if oversized {
            Value::String(collapse_and_cap(&event.content_json[..event.content_json.floor_char_boundary(SUMMARY_CAP * 4)], SUMMARY_CAP))
        } else {
            serde_json::from_str::<Value>(&event.content_json).unwrap_or_else(|_| Value::String(event.content_json.clone()))
        };
        let entry_truncated = event.truncated || oversized;
        *counts_by_category.entry(event.category.clone()).or_insert(0) += 1;
        *counts_by_type.entry(event.event_type.clone()).or_insert(0) += 1;

        match event.event_type.as_str() {
            "llm.human.input" => message_counts.user += 1,
            "llm.ai.response" => message_counts.assistant += 1,
            "llm.tool.result" | "tool" | "tool_failure" => {
                message_counts.tool_results += 1;
                if event.event_type == "tool_failure" || tool_failed(&parsed) {
                    tool_failures += 1;
                }
            }
            "run.delivery" => delivery = parse_delivery(&parsed),
            "subagent.start" => subagents_started += 1,
            "subagent.end" => subagents_ended += 1,
            _ => {}
        }

        if matches!(event.event_type.as_str(), "run.error" | "llm.error" | "stall_abort") {
            let detail = content_text(&parsed);
            let excerpt =
                if detail.is_empty() { collapse_and_cap(&value_text(&parsed), ERROR_DETAIL_CAP) } else { collapse_and_cap(&detail, ERROR_DETAIL_CAP) };
            error_details.push(excerpt);
        }

        if let Some(label) = guardrail_label(&event.event_type) {
            let detail = content_text(&parsed);
            let excerpt =
                if detail.is_empty() { collapse_and_cap(&value_text(&parsed), ERROR_DETAIL_CAP) } else { collapse_and_cap(&detail, ERROR_DETAIL_CAP) };
            guardrail_hits.push(format!("{label}: {excerpt}"));
        }

        timeline.push(TimelineEntry {
            seq: event.seq,
            event_type: event.event_type.clone(),
            category: event.category.clone(),
            summary: summarize_event(event, &parsed),
            truncated: entry_truncated,
        });
    }

    let mut anomalies = Vec::new();
    if snapshot.seal_state != "sealed" {
        let state_label = if snapshot.seal_state.is_empty() { "unknown" } else { &snapshot.seal_state };
        let mut detail = format!("seal state is {state_label}");
        if let Some(err) = snapshot.seal_error.as_deref().filter(|s| !s.is_empty()) {
            detail.push_str(": ");
            detail.push_str(&collapse_and_cap(err, ERROR_DETAIL_CAP));
        }
        anomalies.push(Anomaly { code: AnomalyCode::EvidencePartial, detail });
    }
    if snapshot.status == "error" {
        let first = error_details.first().map(String::as_str).unwrap_or("no error event retained");
        anomalies.push(Anomaly { code: AnomalyCode::RunFailed, detail: format!("run status is error ({first})") });
    }
    if !error_details.is_empty() {
        anomalies.push(Anomaly { code: AnomalyCode::RunOrModelErrors, detail: format!("{} error event(s); first: {}", error_details.len(), error_details[0]) });
    }
    if !guardrail_hits.is_empty() {
        anomalies.push(Anomaly {
            code: AnomalyCode::GuardrailTriggered,
            detail: format!("{} guardrail event(s); first: {}", guardrail_hits.len(), guardrail_hits[0]),
        });
    }
    if delivery.satisfied == Some(false) {
        let presented = delivery.presented.map_or_else(|| "none".to_owned(), |n| n.to_string());
        let produced = delivery.produced.map_or_else(|| "none".to_owned(), |n| n.to_string());
        anomalies.push(Anomaly { code: AnomalyCode::DeliveryIncomplete, detail: format!("delivery unsatisfied (presented={presented}, produced={produced})") });
    }
    if tool_failures > 0 {
        anomalies.push(Anomaly { code: AnomalyCode::ToolFailures, detail: format!("{tool_failures} tool result(s) report a failure") });
    }
    if let Some(stop) = snapshot.stop_reason.as_deref().filter(|s| !s.is_empty()) {
        anomalies.push(Anomaly { code: AnomalyCode::StoppedEarly, detail: format!("stop_reason={stop}") });
    }
    if subagents_started > subagents_ended {
        anomalies.push(Anomaly {
            code: AnomalyCode::SubagentUnfinished,
            detail: format!("{subagents_started} started, {subagents_ended} ended; background completion may be outside this evidence"),
        });
    } else if subagents_ended > subagents_started {
        anomalies.push(Anomaly {
            code: AnomalyCode::SubagentMismatch,
            detail: format!("{subagents_started} started, {subagents_ended} ended; start event(s) missing from retained evidence"),
        });
    }
    if timeline.iter().any(|entry| entry.truncated) {
        anomalies.push(Anomaly { code: AnomalyCode::EvidenceTruncated, detail: "some event payloads were truncated by the evidence reader".to_owned() });
    }

    let events_read = bounded_events.len();
    let total_expected = snapshot.event_count.max(events.len());
    if events_read < total_expected {
        if events_read >= effective_limit {
            anomalies.push(Anomaly {
                code: AnomalyCode::EvidenceBounded,
                detail: format!("read {events_read} of {total_expected} retained event(s); bounded by max_events={effective_limit}"),
            });
        } else {
            anomalies.push(Anomaly {
                code: AnomalyCode::EvidenceIncomplete,
                detail: format!("read {events_read} of {total_expected} retained event(s); the remainder is not available in this snapshot"),
            });
        }
    }

    let mut caveats = snapshot.coverage_limits.clone();
    if let Some(expires) = snapshot.expires_at.as_deref().filter(|s| !s.is_empty()) {
        caveats.push(format!("Evidence expires at {expires}."));
    }
    if bounded_events.is_empty() {
        caveats.push("No run events were retained for this snapshot.".to_owned());
    }
    if events_read >= effective_limit && events_read < total_expected {
        caveats.push(format!("Report bounded by max_events={effective_limit}; raise the bound for a longer timeline."));
    }

    Postmortem {
        thread_id: snapshot.thread_id.clone(),
        run_id: snapshot.run_id.clone(),
        owner_id: snapshot.owner_id.clone(),
        agent_id: snapshot.agent_id.clone(),
        origin: snapshot.origin.clone(),
        status: snapshot.status.clone(),
        stop_reason: snapshot.stop_reason.clone(),
        seal_state: snapshot.seal_state.clone(),
        seal_error: snapshot.seal_error.clone(),
        events_read,
        events_total: total_expected,
        counts_by_category,
        counts_by_type,
        message_counts,
        tool_failures,
        delivery,
        subagents_started,
        subagents_ended,
        timeline,
        anomalies,
        caveats,
        snapshot_ref: snapshot.snapshot_ref.clone(),
        evidence_revision: snapshot.evidence_revision.clone(),
    }
}

fn guardrail_label(event_type: &str) -> Option<&'static str> {
    match event_type {
        "middleware:guardrail" => Some("guardrail"),
        "middleware:loop_detection" => Some("loop_detection"),
        "middleware:safety_termination" => Some("safety termination"),
        _ => None,
    }
}

fn escape_md_cell(input: &str) -> String {
    collapse_and_cap(input, SUMMARY_CAP).replace('|', "\\|")
}

fn escape_md_code(input: &str) -> String {
    collapse_and_cap(input, SUMMARY_CAP).replace(['|', '`'], " ")
}

fn collapse_and_cap(input: &str, cap: usize) -> String {
    let collapsed = input.split_whitespace().collect::<Vec<_>>().join(" ");
    if cap == 0 {
        return String::new();
    }
    let count = collapsed.chars().count();
    if count <= cap {
        return collapsed;
    }
    if cap == 1 {
        return "…".to_owned();
    }
    let mut out: String = collapsed.chars().take(cap - 1).collect();
    out.push('…');
    out
}

fn value_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

fn content_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Array(items) => {
            let mut parts = Vec::new();
            for item in items {
                match item {
                    Value::String(s) => parts.push(s.clone()),
                    Value::Object(map) => {
                        if let Some(text) = map.get("text").and_then(Value::as_str) {
                            parts.push(text.to_owned());
                        } else if let Some(kind) = map.get("type").and_then(Value::as_str)
                            && kind != "text"
                        {
                            parts.push(format!("[{kind}]"));
                        }
                    }
                    _ => {}
                }
            }
            parts.join(" ")
        }
        Value::Object(map) => map.get("content").map(content_text).unwrap_or_default(),
        _ => String::new(),
    }
}

/// Detects tool failures only through explicit structured markers or `"Error:"` prefix
/// (never matching ordinary prose starting with `"Error "` such as `"Error handling ..."`).
fn tool_failed(content: &Value) -> bool {
    let Some(obj) = content.as_object() else {
        return false;
    };
    if let Some(status) = obj.get("status").and_then(Value::as_str)
        && matches!(status.to_ascii_lowercase().as_str(), "error" | "failed" | "failure")
    {
        return true;
    }
    if obj.get("is_error").and_then(Value::as_bool) == Some(true)
        || obj.get("isError").and_then(Value::as_bool) == Some(true)
        || obj.get("error").is_some_and(|v| matches!(v, Value::Bool(true) | Value::Object(_)) || v.as_str().is_some_and(|s| !s.trim().is_empty()))
    {
        return true;
    }
    content_text(content).trim_start().starts_with("Error:")
}

fn parse_delivery(content: &Value) -> DeliverySummary {
    let Some(obj) = content.as_object() else {
        return DeliverySummary::default();
    };
    DeliverySummary {
        satisfied: obj.get("satisfied").and_then(Value::as_bool),
        presented: obj.get("presented").and_then(Value::as_u64),
        produced: obj.get("produced_paths").and_then(Value::as_array).map(Vec::len),
    }
}

fn summarize_event(event: &RunTraceEvent, content: &Value) -> String {
    let et = event.event_type.as_str();
    match et {
        "llm.human.input" => collapse_and_cap(&format!("user: {}", content_text(content)), SUMMARY_CAP),
        "llm.ai.response" => {
            if let Some(calls) = content.get("tool_calls").and_then(Value::as_array).filter(|c| !c.is_empty()) {
                let names: Vec<String> = calls
                    .iter()
                    .map(|call| call.get("name").or_else(|| call.get("function").and_then(|f| f.get("name"))).and_then(Value::as_str).unwrap_or("?").to_owned())
                    .collect();
                return collapse_and_cap(&format!("assistant → {}", names.join(", ")), SUMMARY_CAP);
            }
            let body = content_text(content);
            collapse_and_cap(&format!("assistant: {}", if body.is_empty() { "(empty)" } else { &body }), SUMMARY_CAP)
        }
        "llm.tool.result" | "tool" | "tool_failure" => {
            let name = content.get("name").or_else(|| content.get("tool")).and_then(Value::as_str).unwrap_or("?");
            let body = content_text(content);
            collapse_and_cap(&format!("tool {name}: {}", if body.is_empty() { "(empty)" } else { &body }), SUMMARY_CAP)
        }
        "run.delivery" => {
            let d = parse_delivery(content);
            match d.satisfied {
                None => collapse_and_cap("delivery receipt recorded", SUMMARY_CAP),
                Some(sat) => collapse_and_cap(
                    &format!(
                        "delivery: satisfied={sat} presented={} produced={}",
                        d.presented.map_or_else(|| "none".to_owned(), |n| n.to_string()),
                        d.produced.map_or_else(|| "none".to_owned(), |n| n.to_string())
                    ),
                    SUMMARY_CAP,
                ),
            }
        }
        _ if et.starts_with("subagent.") => {
            let name = content.get("name").or_else(|| content.get("subagent")).or_else(|| content.get("agent")).and_then(Value::as_str).unwrap_or("?");
            let action = et.rsplit('.').next().unwrap_or(et);
            collapse_and_cap(&format!("subagent {action}: {name}"), SUMMARY_CAP)
        }
        _ if et.starts_with("middleware:") => {
            let tag = et.split_once(':').map_or(et, |(_, rest)| rest);
            let detail = content_text(content);
            let body = if detail.is_empty() { value_text(content) } else { detail };
            collapse_and_cap(&format!("{tag}: {body}"), SUMMARY_CAP)
        }
        "run.error" | "llm.error" | "stall_abort" => {
            let detail = content_text(content);
            let body = if detail.is_empty() { value_text(content) } else { detail };
            collapse_and_cap(&format!("{et}: {body}"), SUMMARY_CAP)
        }
        _ => {
            let body = content_text(content);
            let fallback = if body.is_empty() { value_text(content) } else { body };
            collapse_and_cap(&fallback, SUMMARY_CAP)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_snapshot(status: &str, event_count: usize) -> RunSnapshot {
        RunSnapshot {
            thread_id: "thread-1".into(),
            run_id: "run-42".into(),
            owner_id: "owner-1".into(),
            agent_id: Some("lead".into()),
            origin: "desktop".into(),
            status: status.into(),
            stop_reason: None,
            seal_state: "sealed".into(),
            seal_error: None,
            event_count,
            coverage_limits: Vec::new(),
            expires_at: None,
            snapshot_ref: "snap-1".into(),
            evidence_revision: "rev-1".into(),
        }
    }

    #[test]
    fn clean_run_produces_success_verdict_and_no_anomalies() {
        let events = vec![
            RunTraceEvent {
                seq: 1,
                event_type: "llm.human.input".into(),
                category: "llm".into(),
                content_json: r#"{"content":"check build"}"#.into(),
                truncated: false,
            },
            RunTraceEvent {
                seq: 2,
                event_type: "llm.tool.result".into(),
                category: "tool".into(),
                // Bare "Error " prose must NOT trigger a false-positive tool failure.
                content_json: r#"{"name":"read","content":"Error handling guide for Rust"}"#.into(),
                truncated: false,
            },
            RunTraceEvent {
                seq: 3,
                event_type: "subagent.start".into(),
                category: "subagent".into(),
                content_json: r#"{"name":"worker-1"}"#.into(),
                truncated: false,
            },
            RunTraceEvent {
                seq: 4,
                event_type: "subagent.end".into(),
                category: "subagent".into(),
                content_json: r#"{"name":"worker-1"}"#.into(),
                truncated: false,
            },
        ];
        let report = build_postmortem(&base_snapshot("success", events.len()), &events, None);
        assert_eq!(report.verdict(), "Run completed successfully.");
        assert!(report.anomalies.is_empty());
        assert_eq!(report.tool_failures, 0);
        assert_eq!(report.subagents_started, 1);
        assert_eq!(report.subagents_ended, 1);
    }

    #[test]
    fn detects_tool_failures_subagent_mismatch_guardrails_and_caps_timeline_at_240() {
        let long_msg = "가".repeat(400);
        let events = vec![
            RunTraceEvent {
                seq: 1,
                event_type: "llm.human.input".into(),
                category: "llm".into(),
                content_json: serde_json::to_string(&json!({"content": long_msg})).unwrap(),
                truncated: false,
            },
            RunTraceEvent {
                seq: 2,
                event_type: "llm.tool.result".into(),
                category: "tool".into(),
                content_json: r#"{"name":"shell","status":"failed","content":"exit 1"}"#.into(),
                truncated: false,
            },
            RunTraceEvent {
                seq: 3,
                event_type: "llm.tool.result".into(),
                category: "tool".into(),
                content_json: r#"{"name":"patch","content":"Error: hunk mismatch"}"#.into(),
                truncated: true,
            },
            RunTraceEvent {
                seq: 4,
                event_type: "subagent.start".into(),
                category: "subagent".into(),
                content_json: r#"{"name":"explorer"}"#.into(),
                truncated: false,
            },
            RunTraceEvent {
                seq: 5,
                event_type: "middleware:loop_detection".into(),
                category: "middleware".into(),
                content_json: r#"{"content":"repeated tool cycle"}"#.into(),
                truncated: false,
            },
        ];
        let mut snap = base_snapshot("success", 10);
        snap.seal_state = "unsealed".into();
        let report = build_postmortem(&snap, &events, Some(5));

        assert_eq!(report.verdict(), "Run completed; review the anomalies below.");
        assert_eq!(report.tool_failures, 2);
        assert_eq!(report.timeline[0].summary.chars().count(), SUMMARY_CAP);
        assert!(report.timeline[0].summary.ends_with('…'));

        let codes: Vec<AnomalyCode> = report.anomalies.iter().map(|a| a.code).collect();
        assert!(codes.contains(&AnomalyCode::EvidencePartial));
        assert!(codes.contains(&AnomalyCode::ToolFailures));
        assert!(codes.contains(&AnomalyCode::SubagentUnfinished));
        assert!(codes.contains(&AnomalyCode::GuardrailTriggered));
        assert!(codes.contains(&AnomalyCode::EvidenceTruncated));
        assert!(codes.contains(&AnomalyCode::EvidenceBounded));

        let md = report.render_markdown();
        assert!(md.contains("# Run postmortem — `run-42`"));
        assert!(md.contains("**subagent_unfinished**"));
        let projected = report.to_json();
        assert_eq!(projected["tool_failures"], 2);
        assert_eq!(projected["subagents"]["started"], 1);
        assert_eq!(projected["subagents"]["ended"], 0);
    }

    #[test]
    fn handles_oversized_event_structured_error_ended_mismatch_and_md_injection() {
        let oversized_payload = "x".repeat(MAX_EVENT_CONTENT_BYTES + 1024);
        let events = vec![
            RunTraceEvent {
                seq: 1,
                event_type: "llm.tool.result".into(),
                category: "tool".into(),
                content_json: r#"{"name":"fs","error":"permission denied"}"#.into(),
                truncated: false,
            },
            RunTraceEvent {
                seq: 2,
                event_type: "subagent.end".into(),
                category: "subagent".into(),
                content_json: r#"{"name":"orphan"}"#.into(),
                truncated: false,
            },
            RunTraceEvent {
                seq: 3,
                event_type: "custom|event`break\ninject".into(),
                category: "trace".into(),
                content_json: oversized_payload,
                truncated: false,
            },
        ];
        let mut snap = base_snapshot("success", events.len());
        snap.stop_reason = Some("bad | reason\n## injected".into());
        let report = build_postmortem(&snap, &events, None);
        assert_eq!(report.tool_failures, 1);
        assert!(report.timeline[2].truncated);
        let codes: Vec<AnomalyCode> = report.anomalies.iter().map(|a| a.code).collect();
        assert!(codes.contains(&AnomalyCode::SubagentMismatch));
        assert!(codes.contains(&AnomalyCode::EvidenceTruncated));

        let md = report.render_markdown();
        assert!(!md.contains("\n## injected"));
        assert!(md.contains("bad \\| reason ## injected"));

        // Oversized whitespace-padded payload must NOT fall back to scanning raw event.content_json.
        let whitespace_bomb = format!("{}TAIL_SHOULD_NOT_BE_SCANNED", " ".repeat(MAX_EVENT_CONTENT_BYTES + 1024));
        let ws_events =
            vec![RunTraceEvent { seq: 1, event_type: "custom.whitespace".into(), category: "trace".into(), content_json: whitespace_bomb, truncated: false }];
        let ws_report = build_postmortem(&base_snapshot("success", 1), &ws_events, None);
        assert!(ws_report.timeline[0].truncated);
        assert!(ws_report.timeline[0].summary.is_empty());
        assert!(!ws_report.timeline[0].summary.contains("TAIL_SHOULD_NOT_BE_SCANNED"));
    }
}
