//! Deterministic tool-call receipts (`[r1]`..`[rN]`) and parent-side citation verification.
//!
//! Clean-room Rust implementation referencing DeerFlow's MIT `tool_receipt.py` and
//! `receipt_verification.py`. Uses neutral advisory vocabulary (`citation_resolved`) and
//! explicit anti-automation-bias notices so execution provenance is never conflated with
//! semantic correctness or hard-gate task acceptance.

use std::collections::HashMap;
use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;
use serde::Deserialize;
use serde::Serialize;
use serde_json::Value;
use sha2::Digest;
use sha2::Sha256;

// WHY: Single wire prefix shared between receipt assignment, prompt rendering, and citation parsing.
pub const RECEIPT_ID_PREFIX: &str = "r";
// WHY: Truncated 64-bit hex prefix of SHA-256 balances compactness in prompt ledgers with collision resistance.
pub const RECEIPT_HASH_LEN: usize = 16;
// WHY: Prevents huge numeric citation strings in untrusted model output from overflowing integer parsing.
pub const MAX_RECEIPT_ID_DIGITS: usize = 10;
// WHY: Bounds model-visible ledger text to protect context window budget.
pub const RENDER_CHAR_BUDGET: usize = 2000;

pub const VERDICT_SOURCE: &str = "receipt_citations";
pub const VERDICT_REQUIREMENT: &str = "cited_ids_in_execution_record";
pub const ANTI_AUTOMATION_BIAS_LEDGER_NOTE: &str =
    "Execution evidence only — receipts record that a call happened and its status; they do not validate claim correctness or task acceptance.";
pub const ANTI_AUTOMATION_BIAS_VERDICT_NOTE: &str = "execution evidence only, does not validate claim correctness";

static CITATION_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[r(\d+)(?:\s+([A-Za-z_][\w.-]*))?\]").expect("citation regex"));

/// Execution outcome of a single recorded tool invocation.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReceiptStatus {
    Success,
    Error,
    PartialSuccess,
}

impl ReceiptStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Error => "error",
            Self::PartialSuccess => "partial_success",
        }
    }
}

/// Immutable fact record stamped for one tool call/result pair.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct ToolReceipt {
    pub id: String,
    pub tool_call_id: String,
    pub tool_name: String,
    pub status: ReceiptStatus,
    pub args_sha256: String,
    pub output_sha256: String,
    pub output_bytes: usize,
    pub created_at_ms: u64,
}

/// A single citation that failed verification against the recorded execution ledger.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct CitationFailure {
    pub id: String,
    pub reason: String,
}

/// Parent-side advisory verdict over `[rN]` citations in a subagent report.
/// Uses neutral vocabulary (`citation_resolved`), never strong-positive gate terms.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct ReceiptVerdict {
    pub source: String,
    pub requirement: String,
    pub citation_resolved: bool,
    pub cited: Vec<String>,
    pub resolved: Vec<String>,
    pub failed: Vec<CitationFailure>,
    pub unknown: Vec<String>,
}

/// Formats a 1-based positional receipt display id (`r1`, `r2`, ...).
pub fn receipt_id(position: usize) -> String {
    format!("{RECEIPT_ID_PREFIX}{position}")
}

/// Canonical model-facing citation (`[r2]` or `[r2 write_file]`).
pub fn format_citation(id: &str, tool_name: Option<&str>) -> String {
    match tool_name {
        Some(name) if !name.is_empty() => format!("[{id} {name}]"),
        _ => format!("[{id}]"),
    }
}

/// Extracts `(receipt_id, optional_tool_anchor)` pairs from untrusted report prose, deduped first-seen.
pub fn parse_citations(text: &str) -> Vec<(String, Option<String>)> {
    let mut seen: HashSet<(String, Option<String>)> = HashSet::new();
    let mut citations = Vec::new();
    for cap in CITATION_RE.captures_iter(text) {
        let Some(digits) = cap.get(1).map(|m| m.as_str()) else { continue };
        if digits.len() > MAX_RECEIPT_ID_DIGITS {
            continue;
        }
        let Ok(num) = digits.parse::<usize>() else { continue };
        if num == 0 {
            continue;
        }
        let rid = receipt_id(num);
        let anchor = cap.get(2).map(|m| m.as_str().to_owned());
        let pair = (rid, anchor);
        if seen.insert(pair.clone()) {
            citations.push(pair);
        }
    }
    citations
}

fn canonical_json_bytes(value: &Value) -> Vec<u8> {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<(&String, &Value)> = map.iter().collect();
            entries.sort_by(|a, b| a.0.cmp(b.0));
            let mut out = Vec::new();
            out.push(b'{');
            for (idx, (k, v)) in entries.into_iter().enumerate() {
                if idx > 0 {
                    out.push(b',');
                }
                if let Ok(kb) = serde_json::to_vec(k) {
                    out.extend_from_slice(&kb);
                }
                out.push(b':');
                out.extend_from_slice(&canonical_json_bytes(v));
            }
            out.push(b'}');
            out
        }
        Value::Array(items) => {
            let mut out = Vec::new();
            out.push(b'[');
            for (idx, item) in items.iter().enumerate() {
                if idx > 0 {
                    out.push(b',');
                }
                out.extend_from_slice(&canonical_json_bytes(item));
            }
            out.push(b']');
            out
        }
        other => serde_json::to_vec(other).unwrap_or_default(),
    }
}

pub fn short_sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(RECEIPT_HASH_LEN);
    for byte in digest.iter().take(RECEIPT_HASH_LEN / 2) {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

/// Append-only per-run collector of deterministic tool execution receipts.
#[derive(Clone, Default, Debug)]
pub struct ReceiptLedger {
    receipts: Vec<ToolReceipt>,
}

impl ReceiptLedger {
    pub fn new() -> Self {
        Self { receipts: Vec::new() }
    }

    pub fn record(
        &mut self,
        tool_call_id: impl Into<String>,
        tool_name: impl Into<String>,
        status: ReceiptStatus,
        args: &Value,
        raw_output: &str,
        created_at_ms: u64,
    ) -> ToolReceipt {
        let position = self.receipts.len() + 1;
        let args_bytes = canonical_json_bytes(args);
        let output_bytes = raw_output.len();
        let receipt = ToolReceipt {
            id: receipt_id(position),
            tool_call_id: tool_call_id.into(),
            tool_name: tool_name.into(),
            status,
            args_sha256: short_sha256(&args_bytes),
            output_sha256: short_sha256(raw_output.as_bytes()),
            output_bytes,
            created_at_ms,
        };
        self.receipts.push(receipt.clone());
        receipt
    }

    pub fn receipts(&self) -> &[ToolReceipt] {
        &self.receipts
    }

    pub fn into_vec(self) -> Vec<ToolReceipt> {
        self.receipts
    }
}

/// Renders a receipt ledger within `max_chars` and returns the exact subset visible in the rendered text.
pub fn render_tool_receipts_with_snapshot(receipts: &[ToolReceipt], max_chars: usize) -> (String, Vec<ToolReceipt>) {
    if receipts.is_empty() {
        return (String::new(), Vec::new());
    }
    let header = vec![
        "## Tool receipts (execution record)".to_owned(),
        format!("Cite receipt ids (e.g. {}) in your final report for every claim about an action you took.", format_citation(&receipt_id(1), Some("write"))),
        ANTI_AUTOMATION_BIAS_LEDGER_NOTE.to_owned(),
    ];
    let receipt_lines: Vec<String> = receipts
        .iter()
        .map(|r| {
            format!(
                "- [{}] {} status={} args_sha256={} output_sha256={} bytes={}",
                r.id,
                r.tool_name,
                r.status.as_str(),
                r.args_sha256,
                r.output_sha256,
                r.output_bytes
            )
        })
        .collect();

    let mut lines = header.clone();
    lines.extend(receipt_lines.iter().cloned());
    let full = lines.join("\n");
    if full.chars().count() <= max_chars {
        return (full, receipts.to_vec());
    }

    let omission = "- ... older receipts omitted (context budget)".to_owned();
    let mut retained_lines: Vec<String> = Vec::new();
    let mut retained_count = 0usize;
    for line in receipt_lines.iter().rev() {
        let mut candidate = header.clone();
        candidate.push(omission.clone());
        candidate.push(line.clone());
        candidate.extend(retained_lines.iter().cloned());
        if candidate.join("\n").chars().count() > max_chars {
            break;
        }
        retained_lines.insert(0, line.clone());
        retained_count += 1;
    }
    let mut out_lines = header;
    out_lines.push(omission);
    out_lines.extend(retained_lines);
    let rendered = out_lines.join("\n");
    if rendered.chars().count() <= max_chars {
        let start = receipts.len().saturating_sub(retained_count);
        (rendered, receipts[start..].to_vec())
    } else if max_chars <= 4 {
        (rendered.chars().take(max_chars).collect(), Vec::new())
    } else {
        let keep = max_chars - 4;
        let truncated: String = rendered.chars().take(keep).collect();
        (format!("{truncated}\n..."), Vec::new())
    }
}

/// Cross-checks every `[rN]` citation in `report_text` against `receipts`.
pub fn verify_receipt_citations(report_text: &str, receipts: &[ToolReceipt]) -> ReceiptVerdict {
    let by_id: HashMap<&str, &ToolReceipt> = receipts.iter().map(|r| (r.id.as_str(), r)).collect();
    let mut cited = Vec::new();
    let mut resolved = Vec::new();
    let mut failed = Vec::new();
    let mut unknown = Vec::new();

    for (rid, anchor) in parse_citations(report_text) {
        cited.push(rid.clone());
        let Some(receipt) = by_id.get(rid.as_str()) else {
            unknown.push(rid);
            continue;
        };
        if receipt.status != ReceiptStatus::Success {
            failed.push(CitationFailure { id: rid, reason: format!("receipt status={}", receipt.status.as_str()) });
            continue;
        }
        if let Some(anchor_name) = anchor
            && anchor_name != receipt.tool_name
        {
            failed
                .push(CitationFailure { id: rid.clone(), reason: format!("anchor mismatch: cited as {anchor_name}, receipt {rid} is {}", receipt.tool_name) });
            continue;
        }
        resolved.push(rid);
    }

    let citation_resolved = !cited.is_empty() && failed.is_empty() && unknown.is_empty();
    ReceiptVerdict { source: VERDICT_SOURCE.to_owned(), requirement: VERDICT_REQUIREMENT.to_owned(), citation_resolved, cited, resolved, failed, unknown }
}

/// Renders the verdict as a compact delegation-ledger segment with the anti-automation-bias boundary.
pub fn render_citation_verdict(verdict: &ReceiptVerdict) -> String {
    if verdict.cited.is_empty() {
        return "citations: UNVERIFIED — no receipt citations".to_owned();
    }
    let mut parts = vec![format!("{} resolved", verdict.resolved.len())];
    if !verdict.failed.is_empty() {
        parts.push(format!("{} failed", verdict.failed.len()));
    }
    if !verdict.unknown.is_empty() {
        parts.push(format!("{} unknown", verdict.unknown.len()));
    }
    format!("citations: {} — {ANTI_AUTOMATION_BIAS_VERDICT_NOTE}", parts.join(", "))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn ledger_records_canonical_hashes_and_verifies_citations() {
        let mut ledger = ReceiptLedger::new();
        let r1 = ledger.record("tc-1", "write", ReceiptStatus::Success, &json!({"b": 2, "a": 1}), "ok", 100);
        let r2 = ledger.record("tc-2", "shell", ReceiptStatus::Error, &json!({"cmd": "cargo test"}), "failed", 200);
        // Canonical JSON key ordering produces identical args_sha256 regardless of insertion order.
        let mut ledger_b = ReceiptLedger::new();
        let r1_b = ledger_b.record("tc-1", "write", ReceiptStatus::Success, &json!({"a": 1, "b": 2}), "ok", 100);
        assert_eq!(r1.args_sha256, r1_b.args_sha256);
        assert_eq!(r1.id, "r1");
        assert_eq!(r2.id, "r2");
        assert_eq!(r1.output_bytes, 2);

        let good = verify_receipt_citations("Updated file [r1 write].", ledger.receipts());
        assert!(good.citation_resolved);
        assert_eq!(good.resolved, vec!["r1"]);
        assert!(render_citation_verdict(&good).contains(ANTI_AUTOMATION_BIAS_VERDICT_NOTE));

        let bad = verify_receipt_citations("Claimed [r1 shell] and [r2] and [r99] and [r99999999999999999999].", ledger.receipts());
        assert!(!bad.citation_resolved);
        assert_eq!(bad.failed.len(), 2);
        assert_eq!(bad.unknown, vec!["r99"]);

        let empty = verify_receipt_citations("No citations here.", ledger.receipts());
        assert!(!empty.citation_resolved);
        assert_eq!(render_citation_verdict(&empty), "citations: UNVERIFIED — no receipt citations");
    }

    #[test]
    fn ledger_rendering_respects_char_budget_and_keeps_newest_receipts() {
        let mut ledger = ReceiptLedger::new();
        for i in 0..30 {
            ledger.record(format!("tc-{i}"), "read", ReceiptStatus::Success, &json!({"i": i}), "content", i as u64);
        }
        let (rendered, snapshot) = render_tool_receipts_with_snapshot(ledger.receipts(), 600);
        assert!(rendered.chars().count() <= 600);
        assert!(rendered.contains(ANTI_AUTOMATION_BIAS_LEDGER_NOTE));
        assert!(rendered.contains("older receipts omitted"));
        assert!(!snapshot.is_empty());
        assert_eq!(snapshot.last().unwrap().id, "r30");

        let (tiny, tiny_snapshot) = render_tool_receipts_with_snapshot(ledger.receipts(), 3);
        assert!(tiny.chars().count() <= 3);
        assert!(tiny_snapshot.is_empty());
    }
}
