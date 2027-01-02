//! The assistant turn's replay blocks reduced to what the API accepts back (`lib/anthropic-replay-blocks.mjs`): an
//! empty text block is dropped (the API rejects it), and a thinking block that only became adjacent to the previous
//! kept thinking block through that removal is dropped too (two runs fused into one are rejected as modified).

use serde_json::Value;

/// What a reduction removed (`onDrop(kind, block)`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Dropped {
    /// `empty_text`.
    EmptyText,
    /// `merged_thinking`.
    MergedThinking,
}

impl Dropped {
    /// Node's kind string.
    pub fn kind(self) -> &'static str {
        match self {
            Self::EmptyText => "empty_text",
            Self::MergedThinking => "merged_thinking",
        }
    }
}

/// `isAnthropicThinkingBlock`.
pub fn is_thinking(block: &Value) -> bool {
    matches!(block.get("type").and_then(Value::as_str), Some("thinking" | "redacted_thinking"))
}

fn is_empty_text(block: &Value) -> bool {
    block.get("type").and_then(Value::as_str) == Some("text") && block.get("text").and_then(Value::as_str).is_none_or(str::is_empty)
}

/// `sanitizeAnthropicReplayBlocks(blocks, onDrop)`: the stream-ordered blocks reduced, each removal reported.
pub fn sanitize(blocks: &[Value], on_drop: &mut dyn FnMut(Dropped, &Value)) -> Vec<Value> {
    let mut out = Vec::new();
    let mut separator_removed = false;
    let mut last_kept_thinking = false;
    for block in blocks.iter().filter(|b| b.is_object()) {
        if is_empty_text(block) {
            separator_removed = true;
            on_drop(Dropped::EmptyText, block);
            continue;
        }
        if is_thinking(block) && last_kept_thinking && separator_removed {
            on_drop(Dropped::MergedThinking, block);
            continue;
        }
        out.push(block.clone());
        last_kept_thinking = is_thinking(block);
        separator_removed = false;
    }
    out
}

/// `sanitizeAnthropicReplayEntries(entries, onDrop)`: blocks keyed by their content-block index, ordered by it.
pub fn sanitize_entries(entries: &[(u64, Value)], on_drop: &mut dyn FnMut(Dropped, &Value)) -> Vec<Value> {
    let mut ordered: Vec<&(u64, Value)> = entries.iter().collect();
    ordered.sort_by_key(|(index, _)| *index);
    let blocks: Vec<Value> = ordered.into_iter().map(|(_, block)| block.clone()).collect();
    sanitize(&blocks, on_drop)
}

/// `sanitizeAnthropicThinkingRun(blocks, onDrop)`: the thinking blocks that survive the reduction.
pub fn thinking_run(blocks: &[Value], on_drop: &mut dyn FnMut(Dropped, &Value)) -> Vec<Value> {
    sanitize(blocks, on_drop).into_iter().filter(is_thinking).collect()
}

/// True when `block` is a cryptographically signed thinking block (`thinking` with a non-empty
/// `signature` or a `redacted_thinking` block).
pub fn is_signed_thinking(block: &Value) -> bool {
    match block.get("type").and_then(Value::as_str) {
        Some("redacted_thinking") => true,
        Some("thinking") => block.get("signature").and_then(Value::as_str).is_some_and(|sig| !sig.is_empty()),
        _ => false,
    }
}

/// Removes all signed `thinking` and `redacted_thinking` blocks from `blocks`.
pub fn strip_signed_thinking(blocks: &[Value]) -> Vec<Value> {
    blocks.iter().filter(|block| !is_signed_thinking(block)).cloned().collect()
}

/// Extracts the concatenated non-empty text blocks from a replay/assistant block list.
pub fn joined_text_blocks(blocks: &[Value]) -> String {
    blocks.iter().filter(|b| b.get("type").and_then(Value::as_str) == Some("text")).filter_map(|b| b.get("text").and_then(Value::as_str)).collect()
}

/// Invalidates signed thinking blocks on an assistant message after its text or tool content has
/// been edited: clears `thinking_blocks`, drops signed thinking blocks from `assistant_blocks`,
/// and clears provider replay envelopes so stale cryptographic signatures are never replayed.
pub fn invalidate_signed_thinking_after_edit(message: &mut easyhub_core_api::domain::provider::Message) -> bool {
    let mut invalidated = false;
    if let Some(thinking) = message.thinking_blocks.as_ref().and_then(Value::as_array)
        && thinking.iter().any(is_signed_thinking)
    {
        message.thinking_blocks = None;
        invalidated = true;
    }
    if let Some(Value::Array(blocks)) = message.assistant_blocks.as_mut()
        && blocks.iter().any(is_signed_thinking)
    {
        *blocks = strip_signed_thinking(blocks);
        invalidated = true;
    }
    if !message.provider_replay().is_empty() {
        let had_signed = message.provider_replay().iter().any(|env| match &env.items {
            Value::Array(items) => items.iter().any(is_signed_thinking),
            other => is_signed_thinking(other),
        });
        if had_signed {
            message.retain_replay(|env| match &env.items {
                Value::Array(items) => !items.iter().any(is_signed_thinking),
                other => !is_signed_thinking(other),
            });
            invalidated = true;
        }
    }
    invalidated
}

/// Detects whether a stored assistant block list (from `provider_replay` or `assistant_blocks`)
/// carries signed thinking blocks whose paired visible text was subsequently edited on `message`.
pub(crate) fn signed_blocks_stale_after_edit(blocks: &[Value], current_text: &str) -> bool {
    if !blocks.iter().any(is_signed_thinking) {
        return false;
    }
    if current_text.trim().is_empty() {
        return false;
    }
    let replay_text = joined_text_blocks(blocks);
    !replay_text.trim().is_empty() && replay_text != current_text
}

#[cfg(test)]
mod tests {
    use easyhub_core_api::domain::provider::{Content, Message, ProviderReplay, Role};
    use easyhub_protocol::ProviderId;
    use serde_json::json;

    use super::*;

    #[test]
    fn editing_an_assistant_message_invalidates_signed_thinking_blocks() {
        let signed = json!({ "type": "thinking", "thinking": "plan", "signature": "sig-abc" });
        let redacted = json!({ "type": "redacted_thinking", "data": "enc-xyz" });
        let text = json!({ "type": "text", "text": "original answer" });

        let mut msg = Message::new(Role::Assistant, Content::Text("edited answer".into()));
        msg.thinking_blocks = Some(json!([signed.clone(), redacted.clone()]));
        msg.assistant_blocks = Some(json!([signed.clone(), redacted.clone(), text.clone()]));
        msg.push_replay(ProviderReplay { owner: ProviderId::from("anthropic"), items: json!([signed, redacted, text]) });

        assert!(signed_blocks_stale_after_edit(msg.assistant_blocks.as_ref().unwrap().as_array().unwrap(), "edited answer"));
        assert!(!signed_blocks_stale_after_edit(msg.assistant_blocks.as_ref().unwrap().as_array().unwrap(), "original answer"));

        assert!(invalidate_signed_thinking_after_edit(&mut msg));
        assert!(msg.thinking_blocks.is_none());
        assert!(msg.provider_replay().is_empty());
        assert_eq!(msg.assistant_blocks, Some(json!([{ "type": "text", "text": "original answer" }])));
    }
}
