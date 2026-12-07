//! The tool output a peer shows, cut where the frame leaves for it. A peer that announced `toolOutput` at initialize (a phone) is
//! written each notification frame with the outputs of its tool rows cut to the size it shows them at; the frame the feed encoded is
//! shared by every peer, so the cut belongs to the writer of the one connection. An answer (`thread/items/read`) is not cut: it is how
//! the peer reads an output whole.

use bytes::Bytes;
use serde_json::Map;
use serde_json::Value;
use serde_json::json;

/// The size a peer shows a tool output at: its first `lines` lines, at most `chars` characters (a shell tool's one line more).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Display {
    pub(crate) chars: usize,
    pub(crate) lines: usize,
}

/// Said on a row (`meta.ext`) whose output was cut: the length of its longest output, and per field where the text now ends.
const TRUNCATED: &str = "remoteOutputTruncated";
const NOTES: &str = "remoteOutputNotes";
/// Said beside them: the whole output is read when the person asks for it (`thread/items/read`), never ahead of that.
const ON_REQUEST: &str = "remoteOutputOnRequest";
const COMMAND_TOOLS: [&str; 4] = ["shell", "bash", "bash_session", "shell_command"];

// WHY: caps non-allowlisted, failed, and whole-output rows before outbound framing so hostile or giant outputs cannot exhaust memory.
const MAX_FALLBACK_OUTPUT_BYTES: usize = 32 * 1024;
// WHY: keeps both the leading error/header context and trailing exit markers/diagnostics within the fallback byte cap.
const FALLBACK_HEAD_BYTES: usize = 24 * 1024;
const FALLBACK_TAIL_BYTES: usize = MAX_FALLBACK_OUTPUT_BYTES - FALLBACK_HEAD_BYTES;
// WHY: caps inline RFC 2397 `data:` URLs in any tool output so base64 payloads never bloat remote notification frames.
const MAX_DATA_URL_BYTES: usize = 1024;
// WHY: caps UTF-8 bytes of a single preview field even when all characters are multi-byte Unicode scalars.
const MAX_PREVIEW_BYTES: usize = 8 * 1024;
// WHY: fail-closed recursion bound when walking untrusted JSON notification frames.
const MAX_WALK_DEPTH: usize = 64;

/// `frame` with the outputs of the tool rows it carries cut to `display`; `frame` itself when it is no notification, carries no tool
/// row or has nothing over the size.
pub(crate) fn cut_frame(frame: Bytes, display: &Display) -> Bytes {
    if frame.len() <= display.chars.min(MAX_DATA_URL_BYTES) || !contains(&frame, b"\"toolCall\"") {
        return frame;
    }
    let Ok(mut value) = serde_json::from_slice::<Value>(&frame) else { return frame };
    if !value.get("method").is_some_and(Value::is_string) {
        return frame;
    }
    let mut cut = false;
    walk(&mut value, display, &mut cut, 0);
    if !cut {
        return frame;
    }
    serde_json::to_vec(&value).map_or(frame, Bytes::from)
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|window| window == needle)
}

fn walk(value: &mut Value, display: &Display, cut: &mut bool, depth: usize) {
    if depth >= MAX_WALK_DEPTH {
        return;
    }
    match value {
        Value::Array(list) => list.iter_mut().for_each(|item| walk(item, display, cut, depth + 1)),
        Value::Object(object) if object.get("type").and_then(Value::as_str) == Some("toolCall") => {
            *cut |= cut_item(object, display);
        }
        Value::Object(object) => object.values_mut().for_each(|item| walk(item, display, cut, depth + 1)),
        _ => {}
    }
}

/// The tools whose cards read their summary from the output's line counts, its head and its exit markers alone, which the row
/// carries (`remoteOutputStats`) when its text is cut: the phone computes the card's facts from them as from the whole output.
/// Any other tool, failed row, or whole-output row is still bounded by the fallback pre-byte cap and `data:` URL redaction.
const READ_TOOLS: [&str; 1] = ["read"];
const LIST_TOOLS: [&str; 4] = ["glob", "find", "list", "ls"];
/// Said on a cut row beside its length: how many lines the whole output had (its trailing blank space, which the card does not count,
/// left out), and how many of them were not blank.
const STATS: &str = "remoteOutputStats";

/// Replaces inline RFC 2397 `data:` URLs exceeding [`MAX_DATA_URL_BYTES`] with a compact, idempotent placeholder.
/// Returns `Some((rewritten, original_char_len))` only when at least one oversized `data:` URL was replaced.
fn redact_oversized_data_urls(text: &str) -> Option<(String, usize)> {
    let bytes = text.as_bytes();
    if bytes.len() <= MAX_DATA_URL_BYTES {
        return None;
    }
    let mut out: Option<String> = None;
    let mut cursor = 0usize;
    let mut i = 0usize;
    while i + 5 <= bytes.len() {
        let is_prefix = bytes[i..i + 5].eq_ignore_ascii_case(b"data:");
        let boundary_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
        if is_prefix && boundary_ok {
            let mut end = i + 5;
            while end < bytes.len() && !is_data_url_delimiter(bytes[end]) {
                end += 1;
            }
            let candidate = &text[i..end];
            if candidate.len() > MAX_DATA_URL_BYTES
                && let Some(comma) = candidate.find(',')
            {
                let header = &candidate[5..comma];
                let raw_mime = header.split(';').next().unwrap_or_default().trim();
                let mime: String = raw_mime.chars().take(64).filter(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '+' | '-')).collect();
                let mime_label = if mime.is_empty() { "unknown" } else { mime.as_str() };
                let buf = out.get_or_insert_with(|| String::with_capacity(text.len().min(MAX_FALLBACK_OUTPUT_BYTES)));
                buf.push_str(&text[cursor..i]);
                buf.push_str(&format!("[data-url omitted: {mime_label}, {} bytes]", candidate.len()));
                cursor = end;
                i = end;
                continue;
            }
        }
        i += 1;
    }
    let mut buf = out?;
    buf.push_str(&text[cursor..]);
    Some((buf, text.chars().count()))
}

fn is_data_url_delimiter(byte: u8) -> bool {
    byte.is_ascii_whitespace() || matches!(byte, b'"' | b'\'' | b')' | b'>' | b'<' | b'\\' | b']' | b'}')
}

/// Hard-caps `text` to at most `max_bytes` UTF-8 bytes by keeping a head prefix and tail suffix at valid char boundaries.
/// Idempotent: strings already `<= max_bytes` return `None`.
fn hard_cap_utf8(text: &str, max_bytes: usize, head_bytes: usize, tail_bytes: usize) -> Option<(String, usize, Value)> {
    if text.len() <= max_bytes {
        return None;
    }
    let head_end = text.floor_char_boundary(head_bytes.min(max_bytes));
    let tail_budget = tail_bytes.min(max_bytes.saturating_sub(head_end));
    let raw_tail_start = text.len().saturating_sub(tail_budget);
    let tail_start = text.ceil_char_boundary(raw_tail_start).max(head_end);
    if tail_start <= head_end {
        return None;
    }
    let total_chars = text.chars().count();
    let head_chars = text[..head_end].chars().count();
    let omitted_chars = text[head_end..tail_start].chars().count();
    if omitted_chars == 0 {
        return None;
    }
    let mut kept = String::with_capacity(head_end + (text.len() - tail_start));
    kept.push_str(&text[..head_end]);
    kept.push_str(&text[tail_start..]);
    Some((kept, total_chars, json!({ "kind": "omitted", "at": head_chars, "omitted": omitted_chars })))
}

/// Applies oversized `data:` URL redaction followed by the fallback head+tail byte cap.
/// Idempotent on any already-bounded string.
fn bound_fallback_text(value: &Value) -> Option<(String, usize, Value)> {
    let text = value.as_str()?;
    let orig_chars = text.chars().count();
    let (working, redacted) = match redact_oversized_data_urls(text) {
        Some((rewritten, _)) => (std::borrow::Cow::Owned(rewritten), true),
        None => (std::borrow::Cow::Borrowed(text), false),
    };
    if let Some((kept, _, mut note)) = hard_cap_utf8(working.as_ref(), MAX_FALLBACK_OUTPUT_BYTES, FALLBACK_HEAD_BYTES, FALLBACK_TAIL_BYTES) {
        if redacted {
            let kept_chars = kept.chars().count();
            if let Some(obj) = note.as_object_mut() {
                obj.insert("omitted".to_owned(), json!(orig_chars.saturating_sub(kept_chars)));
            }
        }
        return Some((kept, orig_chars, note));
    }
    if redacted {
        let kept = working.into_owned();
        let kept_chars = kept.chars().count();
        return Some((kept, orig_chars, json!({ "kind": "omitted", "at": 0, "omitted": orig_chars.saturating_sub(kept_chars) })));
    }
    None
}

/// Applies oversized `data:` URL redaction and display preview (capped at [`MAX_PREVIEW_BYTES`]).
fn bound_preview_text(value: &Value, chars: usize, lines: usize) -> Option<(String, usize, Value)> {
    let text = value.as_str()?;
    let orig_chars = text.chars().count();
    let (working, redacted) = match redact_oversized_data_urls(text) {
        Some((rewritten, _)) => (std::borrow::Cow::Owned(rewritten), true),
        None => (std::borrow::Cow::Borrowed(text), false),
    };
    if let Some((kept, _, mut note)) = preview_str(working.as_ref(), chars, lines) {
        if redacted {
            let kept_chars = kept.chars().count();
            if let Some(obj) = note.as_object_mut() {
                obj.insert("omitted".to_owned(), json!(orig_chars.saturating_sub(kept_chars)));
            }
        }
        return Some((kept, orig_chars, note));
    }
    if redacted {
        let kept = working.into_owned();
        let kept_chars = kept.chars().count();
        return Some((kept, orig_chars, json!({ "kind": "omitted", "at": 0, "omitted": orig_chars.saturating_sub(kept_chars) })));
    }
    None
}

/// One tool row's outputs: the text its card is drawn from (`output`, else `run.result`) and the raw result, of a tool the card facts
/// of a cut output can be carried for, and the responses a sub-agent card extends with (`meta.ext.agentResponseEntries`, no page of
/// the phone reads a body from them: they are cut whatever they hold). Non-allowlisted, failed, and whole-output rows are still
/// protected by [`MAX_FALLBACK_OUTPUT_BYTES`] and oversized `data:` URL redaction.
fn cut_item(item: &mut Map<String, Value>, display: &Display) -> bool {
    let entries_cut = cut_entries(item, display);
    let name = item.get("name").and_then(Value::as_str).unwrap_or_default();
    let command = COMMAND_TOOLS.contains(&name);
    let carried = command || READ_TOOLS.contains(&name) || LIST_TOOLS.contains(&name);
    let preview_eligible = carried && !failed(item) && !shown_whole_row(item);
    let lines = display.lines + usize::from(command);
    let stats = preview_eligible
        .then(|| {
            item.get("output").filter(|output| output.is_string()).or_else(|| item.get("run").and_then(|run| run.get("result"))).and_then(Value::as_str).map(
            |text| json!({ "lines": text.trim_end().split('\n').count(), "nonBlankLines": text.split('\n').filter(|line| !line.trim().is_empty()).count() }),
        )
        })
        .flatten();
    let already_noted = |field: &str| {
        item.get("meta").and_then(|meta| meta.get("ext")).and_then(|ext| ext.get(NOTES)).and_then(Value::as_object).is_some_and(|map| map.contains_key(field))
    };
    let result_already_noted = already_noted("result");
    let raw_already_noted = already_noted("rawResult");
    let mut longest = 0;
    let mut notes = Map::new();
    let mut note = |field: &str, text: &mut Value, field_already_noted: bool, longest: &mut usize| {
        let cut_result = if preview_eligible && !field_already_noted { bound_preview_text(text, display.chars, lines) } else { bound_fallback_text(text) };
        if let Some((kept, length, note)) = cut_result {
            *text = Value::String(kept);
            *longest = (*longest).max(length);
            notes.insert(field.to_owned(), note);
        }
    };
    if let Some(output) = item.get_mut("output") {
        note("result", output, result_already_noted, &mut longest);
    }
    if let Some(run) = item.get_mut("run").and_then(Value::as_object_mut) {
        if let Some(result) = run.get_mut("result") {
            note("result", result, result_already_noted, &mut longest);
        }
        if let Some(raw) = run.get_mut("rawResult") {
            note("rawResult", raw, raw_already_noted, &mut longest);
        }
    }
    if notes.is_empty() {
        return entries_cut;
    }
    if let Some(ext) = item.get_mut("meta").and_then(Value::as_object_mut).map(|meta| meta.entry("ext").or_insert_with(|| json!({})))
        && let Some(ext) = ext.as_object_mut()
    {
        let prior = ext.get(TRUNCATED).and_then(Value::as_u64).unwrap_or(0) as usize;
        ext.insert(TRUNCATED.to_owned(), json!(prior.max(longest)));
        if notes.contains_key("result")
            && let Some(stats) = stats
        {
            ext.insert(STATS.to_owned(), stats);
        }
        let existing_notes = ext.entry(NOTES.to_owned()).or_insert_with(|| json!({}));
        if let Some(existing_map) = existing_notes.as_object_mut() {
            for (k, v) in notes {
                existing_map.insert(k, v);
            }
        } else {
            *existing_notes = Value::Object(notes);
        }
        ext.insert(ON_REQUEST.to_owned(), Value::Bool(true));
    }
    true
}

/// A row that failed, was stopped, or says it is an error: the card reads its cause from the output.
fn failed(item: &Map<String, Value>) -> bool {
    let status = item.get("meta").and_then(|meta| meta.get("status")).and_then(Value::as_str);
    let flagged = |flag: Option<&Value>| flag == Some(&Value::Bool(true));
    matches!(status, Some("failed" | "interrupted"))
        || flagged(item.get("run").and_then(|run| run.get("isError")))
        || flagged(item.get("meta").and_then(|meta| meta.get("ext")).and_then(|ext| ext.get("isError")))
}

/// Whether the card reads any of the row's texts whole: decided for the row, so its texts are all cut or none is.
fn shown_whole_row(item: &Map<String, Value>) -> bool {
    let run = item.get("run");
    [item.get("output"), run.and_then(|run| run.get("result")), run.and_then(|run| run.get("rawResult"))]
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .any(shown_whole)
}

fn cut_entries(item: &mut Map<String, Value>, display: &Display) -> bool {
    let entries = item.get_mut("meta").and_then(|meta| meta.get_mut("ext")).and_then(|ext| ext.get_mut("agentResponseEntries")).and_then(Value::as_array_mut);
    let mut cut = false;
    for entry in entries.into_iter().flatten().filter_map(Value::as_object_mut) {
        for field in ["raw", "result"] {
            if let Some(text) = entry.get_mut(field)
                && let Some((kept, ..)) = bound_preview_text(text, display.chars, display.lines)
            {
                *text = Value::String(kept);
                cut = true;
            }
        }
    }
    cut
}

/// The text `text` shows at `chars` characters, `lines` lines, and [`MAX_PREVIEW_BYTES`] UTF-8 bytes, its length and what was left
/// out; `None` when it fits.
fn preview_str(text: &str, chars: usize, lines: usize) -> Option<(String, usize, Value)> {
    let mut total_chars = 0usize;
    let mut kept_chars = 0usize;
    let mut kept_byte_end = 0usize;
    let mut newlines = 0usize;
    let mut capturing = lines > 0 && chars > 0;
    for (byte_idx, ch) in text.char_indices() {
        total_chars += 1;
        if !capturing {
            continue;
        }
        let next_byte_end = byte_idx + ch.len_utf8();
        if ch == '\n' {
            newlines += 1;
            if newlines >= lines {
                capturing = false;
                continue;
            }
        }
        if kept_chars >= chars || next_byte_end > MAX_PREVIEW_BYTES {
            capturing = false;
            continue;
        }
        kept_chars += 1;
        kept_byte_end = next_byte_end;
    }
    if kept_chars >= total_chars {
        return None;
    }
    let kept = text[..kept_byte_end].to_owned();
    Some((kept, total_chars, json!({ "kind": "omitted", "at": kept_chars, "omitted": total_chars - kept_chars })))
}

/// The outputs a card reads whole: structured text, and the task and answer notices (the phone's `HISTORY_WHOLE_OUTPUT`).
fn shown_whole(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let start = lower.trim_start();
    if lower.contains("task-notification>") || start.starts_with('{') || start.starts_with("agent task:") {
        return true;
    }
    if start.starts_with("background task") || start.starts_with("user has answered") || start.starts_with("user replied in chat") {
        return true;
    }
    // A command's exit, status and job lines, and an image, are what its card reads its summary from, wherever they stand: after
    // leading spaces, and after the `Error:` and `[shell-run-failed]` a failed run opens with.
    if lower.lines().any(|line| {
        let line = line.trim_start();
        let line = line.strip_prefix("error:").unwrap_or(line).trim_start();
        let line = line.strip_prefix("[shell-run-failed]").unwrap_or(line).trim_start();
        ["[exit", "[status:", "[task_id:", "[job:", "[image:"].iter().any(|marker| line.starts_with(marker))
    }) {
        return true;
    }
    let Some(array) = start.strip_prefix('[') else { return false };
    let array = array.trim_start();
    array.starts_with(['[', '{', '"', ']', '-'])
        || array.starts_with(|c: char| c.is_ascii_digit())
        || ["true", "false", "null"].iter().any(|word| array.starts_with(word))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(method: Option<&str>, item: Value) -> Bytes {
        let mut frame = json!({ "params": { "added": [{ "units": [{ "items": [item] }] }] } });
        if let Some(method) = method {
            frame["method"] = json!(method);
        }
        Bytes::from(serde_json::to_vec(&frame).unwrap())
    }

    fn tool(output: &str) -> Value {
        json!({ "type": "toolCall", "id": "i1", "name": "read", "input": {"path": "a"}, "output": output,
                "run": { "result": output, "rawResult": output }, "meta": { "ext": { "historyPosition": "p1" } } })
    }

    fn first_item(frame: &Bytes) -> Value {
        serde_json::from_slice::<Value>(frame).unwrap()["params"]["added"][0]["units"][0]["items"][0].clone()
    }

    const SHOWN: Display = Display { chars: 600, lines: 5 };

    #[test]
    fn an_output_over_the_size_is_cut_everywhere_it_stands_and_its_length_is_said() {
        let text = "line of output\n".repeat(400);
        let cut = cut_frame(frame(Some("thread/window/changed"), tool(&text)), &SHOWN);
        let item = first_item(&cut);
        let kept = "line of output\n".repeat(4) + "line of output";
        assert_eq!(item["output"], kept);
        assert_eq!(item["run"]["result"], kept);
        assert_eq!(item["meta"]["ext"]["remoteOutputTruncated"], text.chars().count());
        assert_eq!(item["meta"]["ext"]["remoteOutputOnRequest"], true);
        assert_eq!(item["meta"]["ext"]["remoteOutputNotes"]["result"], json!({ "kind": "omitted", "at": kept.len(), "omitted": text.len() - kept.len() }));
        assert_eq!(item["meta"]["ext"]["historyPosition"], "p1", "what the row carried stays");
        assert_eq!(item["run"]["rawResult"], kept);
        assert_eq!(
            item["meta"]["ext"]["remoteOutputStats"],
            json!({ "lines": 400, "nonBlankLines": 400 }),
            "the whole output's line counts, which the card's facts read, are said beside its length"
        );
    }

    #[test]
    fn only_the_outputs_whose_card_facts_are_carried_are_cut_and_never_past_an_exit_marker_or_a_failure() {
        let text = "line of output\n".repeat(400);
        let named = |name: &str, output: &str| {
            let mut item = tool(output);
            item["name"] = json!(name);
            let cut = first_item(&cut_frame(frame(Some("thread/snapshot"), item.clone()), &SHOWN));
            (item, cut)
        };
        for tool_name in ["agent", "git", "grep", "edit", "memory"] {
            let (item, cut) = named(tool_name, &text);
            assert_eq!(cut, item, "{tool_name}: its facts are not carried, so its output is sent whole");
        }
        for tool_name in ["read", "bash", "glob", "ls"] {
            let (_, cut) = named(tool_name, &text);
            assert!(cut["output"].as_str().unwrap().len() < text.len(), "{tool_name} is cut");
        }
        let with_exit = format!("{text}[exit code: 1]");
        let (item, cut) = named("bash", &with_exit);
        assert_eq!(cut, item, "a command's exit line is what its summary reads");
        let mut failed = tool(&text);
        failed["run"]["isError"] = json!(true);
        let cut = first_item(&cut_frame(frame(Some("thread/snapshot"), failed.clone()), &SHOWN));
        assert_eq!(cut, failed, "a failure's cause is read from the output");
    }

    #[test]
    fn a_frame_that_is_no_notification_or_fits_or_holds_a_whole_output_is_unchanged() {
        let text = "x".repeat(5_000);
        let answer = frame(None, tool(&text));
        assert_eq!(cut_frame(answer.clone(), &SHOWN), answer, "an answer is how the whole output is read");
        let small = frame(Some("thread/snapshot"), tool("short"));
        assert_eq!(cut_frame(small.clone(), &SHOWN), small);
        let structured = frame(Some("thread/snapshot"), tool(&format!("{{\"k\": \"{text}\"}}")));
        assert_eq!(cut_frame(structured.clone(), &SHOWN), structured);
    }

    #[test]
    fn a_sub_agent_card_s_response_entries_are_cut_whatever_they_hold_while_the_result_that_is_a_notice_stays_whole() {
        let notice = format!("<task-notification>\n<result>{}</result>\n</task-notification>", "y".repeat(4_000));
        let mut item = tool("short");
        item["run"] = json!({ "result": notice, "rawResult": notice });
        item["meta"]["ext"]["agentResponseEntries"] = json!([{ "key": "k", "raw": notice, "result": notice, "hasBody": true }]);
        let cut = first_item(&cut_frame(frame(Some("thread/snapshot"), item), &SHOWN));
        assert_eq!(cut["run"]["result"], notice, "a card reads a task notice whole");
        let entry = &cut["meta"]["ext"]["agentResponseEntries"][0];
        assert!(entry["raw"].as_str().unwrap().len() <= 600 && entry["result"].as_str().unwrap().len() <= 600);
        assert_eq!(entry["hasBody"], true, "the entry's other facts stay");
        assert!(cut["meta"]["ext"].get("remoteOutputTruncated").is_none(), "no output of the card itself was cut");
    }

    #[test]
    fn a_row_is_cut_whole_or_not_at_all_by_what_any_of_its_texts_holds() {
        let text = "line of output\n".repeat(400);
        let mut item = tool(&text);
        item["name"] = json!("bash");
        item["run"]["rawResult"] = json!(format!("{text}[exit code: 0]"));
        let cut = first_item(&cut_frame(frame(Some("thread/snapshot"), item.clone()), &SHOWN));
        assert_eq!(cut, item, "the exit line is in the raw result: neither text is cut, the card reads both");
    }

    #[test]
    fn the_exit_lines_the_phone_reads_are_found_after_spaces_and_a_failed_run_s_prefixes() {
        let text = "line of output\n".repeat(400);
        for marker in [
            "  [exit code: 0]",
            "Error: [shell-run-failed] [exit code: 2]",
            "[shell-run-failed] [exit code: 2]",
            "[session: s1]\n[exit code: 1]",
            "[status: running]",
        ] {
            let mut item = tool(&format!("{marker}\n{text}"));
            item["name"] = json!("shell");
            let cut = first_item(&cut_frame(frame(Some("thread/snapshot"), item.clone()), &SHOWN));
            assert_eq!(cut, item, "{marker:?} is kept whole");
        }
    }

    #[test]
    fn a_row_that_failed_was_stopped_or_says_it_is_an_error_is_sent_whole() {
        type FailureMarker = (&'static str, fn(&mut Value));
        let text = "line of output\n".repeat(400);
        let marks: [FailureMarker; 4] = [
            ("status failed", |item| item["meta"]["status"] = json!("failed")),
            ("status interrupted", |item| item["meta"]["status"] = json!("interrupted")),
            ("ext isError", |item| item["meta"]["ext"]["isError"] = json!(true)),
            ("run isError", |item| item["run"]["isError"] = json!(true)),
        ];
        for (path, mark) in marks {
            let mut item = tool(&text);
            mark(&mut item);
            let cut = first_item(&cut_frame(frame(Some("thread/snapshot"), item.clone()), &SHOWN));
            assert_eq!(cut, item, "{path} marks a failure");
        }
    }

    #[test]
    fn non_allowlisted_and_failed_giant_outputs_hit_the_pre_byte_cap_and_cut_idempotently() {
        let head = "HEADER_ERROR: start of diagnostics\n";
        let tail = "\nTAIL_MARKER [exit code: 137]";
        let giant = format!("{head}{}{tail}", "A".repeat(200 * 1024));

        for (tool_name, mark_failed) in [("agent", false), ("git", false), ("grep", false), ("mcp__custom", false), ("bash", true), ("read", true)] {
            let mut item = tool(&giant);
            item["name"] = json!(tool_name);
            if mark_failed {
                item["meta"]["status"] = json!("failed");
                item["run"]["isError"] = json!(true);
            }
            let input_frame = frame(Some("thread/window/changed"), item);
            let once = cut_frame(input_frame, &SHOWN);
            let parsed = first_item(&once);
            let output = parsed["output"].as_str().unwrap();
            let result = parsed["run"]["result"].as_str().unwrap();
            let raw = parsed["run"]["rawResult"].as_str().unwrap();
            assert!(output.len() <= MAX_FALLBACK_OUTPUT_BYTES, "{tool_name}: output len {}", output.len());
            assert!(result.len() <= MAX_FALLBACK_OUTPUT_BYTES, "{tool_name}: result len {}", result.len());
            assert!(raw.len() <= MAX_FALLBACK_OUTPUT_BYTES, "{tool_name}: raw len {}", raw.len());
            assert!(output.starts_with(head), "{tool_name}: preserves leading context");
            assert!(output.ends_with(tail), "{tool_name}: preserves trailing marker");
            assert_eq!(parsed["meta"]["ext"]["remoteOutputTruncated"], giant.chars().count());
            assert_eq!(parsed["meta"]["ext"]["remoteOutputOnRequest"], true);
            assert_eq!(parsed["meta"]["ext"]["remoteOutputNotes"]["result"]["kind"], "omitted");

            // Strictly idempotent when cut a second time.
            let twice = cut_frame(once.clone(), &SHOWN);
            assert_eq!(twice, once, "{tool_name} (failed={mark_failed}): cut_frame must be idempotent");
        }
    }

    #[test]
    fn oversized_data_urls_are_redacted_idempotently_while_small_and_non_urls_stay_intact() {
        let payload = "A".repeat(4096);
        let data_url = format!("data:image/png;base64,{payload}");
        let small_data_url = "data:text/plain;base64,SGVsbG8=";
        let text = format!("prefix metadata:fake,{} ![shot]({data_url}) keep {small_data_url} suffix", "x".repeat(1200));

        let mut item = tool(&text);
        item["name"] = json!("browser");
        let once = cut_frame(frame(Some("thread/snapshot"), item), &SHOWN);
        let parsed = first_item(&once);
        let out = parsed["output"].as_str().unwrap();
        assert!(out.contains("[data-url omitted: image/png, "));
        assert!(!out.contains(&payload));
        assert!(out.contains("metadata:fake,"), "non-URL identifier ending in data: must not be altered");
        assert!(out.contains(small_data_url), "small data URLs under cap stay intact");
        assert_eq!(parsed["meta"]["ext"]["remoteOutputOnRequest"], true);

        let twice = cut_frame(once.clone(), &SHOWN);
        assert_eq!(twice, once, "data URL redaction must be idempotent");
    }

    #[test]
    fn multibyte_utf8_giant_outputs_respect_char_boundaries_and_byte_caps() {
        let emoji_flood = "🚀한".repeat(30_000); // 7 bytes per pair -> ~210 KiB
        let mut item = tool(&emoji_flood);
        item["name"] = json!("agent");
        let once = cut_frame(frame(Some("thread/snapshot"), item), &SHOWN);
        let parsed = first_item(&once);
        let out = parsed["output"].as_str().unwrap();
        assert!(out.len() <= MAX_FALLBACK_OUTPUT_BYTES);
        assert_eq!(cut_frame(once.clone(), &SHOWN), once);

        // Preview byte cap with large Display::chars and 4-byte scalars.
        let wide_display = Display { chars: 10_000, lines: 5 };
        let mut read_item = tool(&"😀".repeat(5_000));
        read_item["name"] = json!("read");
        let preview_once = cut_frame(frame(Some("thread/snapshot"), read_item), &wide_display);
        let preview_parsed = first_item(&preview_once);
        assert!(preview_parsed["output"].as_str().unwrap().len() <= MAX_PREVIEW_BYTES);
        assert_eq!(cut_frame(preview_once.clone(), &wide_display), preview_once);
    }

    #[test]
    fn deeply_nested_frames_beyond_walk_depth_do_not_overflow_stack() {
        let mut nested = json!({ "type": "toolCall", "name": "agent", "output": "x".repeat(64 * 1024) });
        for _ in 0..80 {
            nested = json!({ "wrap": nested });
        }
        let f = Bytes::from(serde_json::to_vec(&json!({ "method": "thread/snapshot", "params": nested })).unwrap());
        let out = cut_frame(f.clone(), &SHOWN);
        assert_eq!(out, f, "frames deeper than MAX_WALK_DEPTH stop walking safely");
    }

    #[test]
    fn shown_whole_command_with_exit_marker_in_omitted_middle_is_still_idempotent() {
        let giant_middle_marker = format!("{}\n[exit code: 1]\n{}", "H".repeat(40 * 1024), "T".repeat(40 * 1024));
        let mut item = tool(&giant_middle_marker);
        item["name"] = json!("bash");
        let once = cut_frame(frame(Some("thread/snapshot"), item), &SHOWN);
        let parsed = first_item(&once);
        assert_eq!(parsed["output"].as_str().unwrap().len(), MAX_FALLBACK_OUTPUT_BYTES);
        let twice = cut_frame(once.clone(), &SHOWN);
        assert_eq!(twice, once, "second pass must not re-cut fallback-bounded row to preview size");
    }

    #[test]
    fn preview_str_handles_zero_lines_without_underflow() {
        let (kept, len, note) = preview_str("hello\nworld", 600, 0).expect("truncated");
        assert_eq!(kept, "");
        assert_eq!(len, 11);
        assert_eq!(note, json!({ "kind": "omitted", "at": 0, "omitted": 11 }));
        assert_eq!(preview_str("", 600, 0), None);
    }
}
