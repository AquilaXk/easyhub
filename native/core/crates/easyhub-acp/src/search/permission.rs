//! Search-turn state, permission gating and web-search tool classification.

use std::collections::HashMap;
use std::collections::HashSet;

use easyhub_core_api::domain::provider::UsdTicks;
use easyhub_tools::web::NativeSource;
use serde_json::Value;
use serde_json::json;

use crate::preset::Quirks;
use crate::rows::AgentTool;
use crate::rows::block_text;
use crate::session::ContextUse;

use super::extract::collect_sources_from_content_block;

#[derive(Default)]
pub(super) struct SearchTurnState {
    pub(super) answer: String,
    pub(super) notice_buf: crate::fallback::QuotaNoticeBuffer,
    pub(super) order: Vec<String>,
    pub(super) tools: HashMap<String, AgentTool>,
    pub(super) derived_search_tools: HashSet<String>,
    pub(super) mcp_tools: HashSet<String>,
    pub(super) refused_call_ids: HashSet<String>,
    pub(super) chunk_citations: Vec<NativeSource>,
    pub(super) seen_context: Option<(u64, ContextUse)>,
    pub(super) cost: Option<UsdTicks>,
    pub(super) refused_tools: Vec<String>,
}

impl SearchTurnState {
    fn flush_held(&mut self) {
        let flushed = self.notice_buf.flush_non_quota();
        if !flushed.is_empty() {
            self.answer.push_str(&flushed);
        }
    }

    pub(super) fn merge_tool(&mut self, update: &Value) -> Option<String> {
        let id = update.get("toolCallId").and_then(Value::as_str).filter(|id| !id.trim().is_empty())?.to_owned();
        if is_mcp_tool_call(update) {
            self.mcp_tools.insert(id.clone());
        }
        if !self.tools.contains_key(&id) {
            self.order.push(id.clone());
            self.tools.insert(id.clone(), AgentTool { id: id.clone(), ..AgentTool::default() });
        }
        let explicit_name = update.get("name").and_then(Value::as_str);
        if let Some(tool) = self.tools.get_mut(&id) {
            tool.merge(update);
            let is_mcp = self.mcp_tools.contains(&id);
            // A derived id stays checked for the rest of the turn, a name it is given later included.
            if self.derived_search_tools.contains(&id) {
                if !derived_search_web_conditions_hold(tool, update, is_mcp) {
                    self.derived_search_tools.remove(&id);
                    self.refused_call_ids.insert(id.clone());
                    if explicit_name.is_none() {
                        tool.tool.clear();
                    }
                }
            } else if tool.tool.is_empty()
                && !self.refused_call_ids.contains(&id)
                && derived_search_web_conditions_hold(tool, update, is_mcp)
                && matches!(tool.title.trim().to_ascii_lowercase().as_str(), "run search_web?" | "running search_web")
            {
                // Antigravity ACP 1.5.2 omits `name` on built-in `search_web` permission requests.
                tool.tool = "search_web".to_owned();
                self.derived_search_tools.insert(id.clone());
            }
        }
        Some(id)
    }

    /// `report` is the reading of a report of its context as the session routed it.
    pub(super) fn handle_update(&mut self, quirks: &Quirks, update: &Value, report: Option<(u64, ContextUse)>) {
        let kind = update.get("sessionUpdate").and_then(Value::as_str).unwrap_or_default();
        if matches!(kind, "agent_thought_chunk" | "tool_call" | "tool_call_update" | "plan") {
            self.flush_held();
        }
        match kind {
            "agent_message_chunk" => {
                if let Some(content) = update.get("content") {
                    match content.get("type").and_then(Value::as_str) {
                        Some("text") => {
                            if let Some(text) = content.get("text").and_then(Value::as_str).filter(|t| !t.is_empty()) {
                                match self.notice_buf.push(quirks, text) {
                                    crate::fallback::ChunkScan::Emit(safe) => self.answer.push_str(&safe),
                                    crate::fallback::ChunkScan::CapturedNotice { emit_before, .. } => {
                                        self.answer.push_str(&emit_before);
                                    }
                                }
                            }
                        }
                        Some("resource_link" | "resource") => {
                            self.flush_held();
                            collect_sources_from_content_block(content, &mut self.chunk_citations);
                        }
                        _ => {
                            self.flush_held();
                            if let Some(text) = block_text(content) {
                                self.answer.push_str(&text);
                            }
                        }
                    }
                }
            }
            "tool_call" | "tool_call_update" => {
                self.merge_tool(update);
            }
            "usage_update" => {
                if let Some(cost) = cost_of(update) {
                    self.cost = Some(cost);
                }
                if report.is_some() {
                    self.seen_context = report;
                }
            }
            _ => {}
        }
    }
}

/// Decides a `session/request_permission` payload in a search-only session.
///
/// Only the agent's built-in web search tool is auto-approved (preferring `allow_once`);
/// every other tool call is refused (preferring `reject_once`, then `reject_always`, else `cancelled`).
/// Returns `(response_payload, is_grant)`.
pub(super) fn decide_search_permission(params: &Value, state: &mut SearchTurnState) -> (Value, bool) {
    let tool_call = params.get("toolCall").unwrap_or(&Value::Null);
    let options = options_of(params);

    let tool_id = state.merge_tool(tool_call);
    // A request for a derived id is approved on the query it states itself, not on one an earlier message left.
    if let Some(id) = tool_id.as_deref()
        && state.derived_search_tools.contains(id)
        && !has_search_web_query(tool_call.get("rawInput").unwrap_or(&Value::Null))
    {
        state.derived_search_tools.remove(id);
        state.refused_call_ids.insert(id.to_owned());
    }
    let merged = if let Some(id) = tool_id.as_deref() {
        state.tools.get(id).cloned().unwrap_or_default()
    } else {
        let mut tool = AgentTool::default();
        tool.merge(tool_call);
        tool
    };

    let call_id = tool_id.as_deref().filter(|id| !id.trim().is_empty());
    let is_mcp = is_mcp_tool_call(tool_call) || call_id.is_some_and(|id| state.mcp_tools.contains(id));
    let previously_refused = call_id.is_some_and(|id| state.refused_call_ids.contains(id));
    if call_id.is_some() && !previously_refused && !is_mcp && is_web_search_tool(&merged) {
        let allow =
            options.iter().find(|(_, kind)| kind == "allow_once").or_else(|| options.iter().find(|(_, kind)| kind == "allow_always")).map(|(id, _)| id.clone());
        if allow.is_some() {
            return (permission_outcome(allow), true);
        }
    }

    if let Some(id) = call_id {
        state.refused_call_ids.insert(id.to_owned());
    }
    let label = if !merged.tool.is_empty() {
        merged.tool.clone()
    } else if !merged.title.is_empty() {
        merged.title.clone()
    } else {
        "unknown".to_owned()
    };
    state.refused_tools.push(label);
    (permission_outcome(rejection_option(&options)), false)
}

fn is_mcp_tool_call(call: &Value) -> bool {
    if call.pointer("/_meta/mcp").is_some_and(|v| !v.is_null()) {
        return true;
    }
    if call.pointer("/rawInput/ServerName").and_then(Value::as_str).is_some() {
        return true;
    }
    ["name", "tool"].iter().filter_map(|key| call.get(*key).and_then(Value::as_str)).any(|name| {
        let lower = name.trim().to_ascii_lowercase();
        lower.starts_with("mcp_") || lower.starts_with("mcp__")
    })
}

/// Returns true only when `tool` has an explicit, verified built-in web search tool identity
/// with no MCP prefix, no non-search local/execution kind, and no local filesystem/shell input keys.
pub(crate) fn is_web_search_tool(tool: &AgentTool) -> bool {
    let name = tool.tool.trim().to_ascii_lowercase();
    if name.is_empty() || name.starts_with("mcp_") || name.starts_with("mcp__") {
        return false;
    }
    if matches!(tool.kind.as_str(), "read" | "edit" | "delete" | "move" | "execute" | "think" | "switch_mode") {
        return false;
    }
    if has_local_tool_input(&tool.input) {
        return false;
    }
    matches!(name.as_str(), "search_web" | "web_search" | "google_search" | "google_web_search")
}

pub(super) fn is_completed_search_tool(tool: &AgentTool) -> bool {
    let status = tool.status.trim().to_ascii_lowercase();
    if matches!(status.as_str(), "completed" | "complete" | "succeeded" | "success" | "done") {
        return true;
    }
    if matches!(status.as_str(), "pending" | "in_progress" | "running" | "failed" | "error" | "cancelled" | "canceled" | "refused" | "denied") {
        return false;
    }
    status.is_empty() && tool.output.is_some()
}

fn has_local_tool_input(input: &Value) -> bool {
    let Some(obj) = input.as_object() else { return false };
    const EXTRA_LOCAL_KEYS: [&str; 10] = ["paths", "file", "filepath", "directory", "targetdirectory", "target_directory", "dir", "cwd", "pattern", "regex"];
    obj.keys().any(|key| {
        crate::rows::FILE_INPUT_KEYS.iter().any(|local| key.eq_ignore_ascii_case(local))
            || crate::rows::COMMAND_INPUT_KEYS.iter().any(|local| key.eq_ignore_ascii_case(local))
            || EXTRA_LOCAL_KEYS.iter().any(|local| key.eq_ignore_ascii_case(local))
    })
}

fn has_mcp_tool_input(input: &Value) -> bool {
    let Some(obj) = input.as_object() else { return false };
    const MCP_INPUT_KEYS: [&str; 5] = ["servername", "server_name", "toolname", "tool_name", "mcpserver"];
    obj.keys().any(|key| {
        let lower = key.to_ascii_lowercase();
        MCP_INPUT_KEYS.contains(&lower.as_str()) || lower == "mcp" || lower.starts_with("mcp_")
    })
}

fn has_search_web_query(input: &Value) -> bool {
    input.as_object().and_then(|obj| obj.get("query")).and_then(Value::as_str).is_some_and(|query| !query.trim().is_empty())
}

fn has_locations(update: &Value) -> bool {
    match update.get("locations") {
        None | Some(Value::Null) => false,
        Some(Value::Array(locations)) => !locations.is_empty(),
        Some(_) => true,
    }
}

fn derived_search_web_conditions_hold(tool: &AgentTool, update: &Value, is_mcp: bool) -> bool {
    !is_mcp
        && tool.kind == "search"
        && tool.locations.is_empty()
        && !has_locations(update)
        && has_search_web_query(&tool.input)
        && !has_mcp_tool_input(&tool.input)
        && !has_local_tool_input(&tool.input)
}

fn options_of(params: &Value) -> Vec<(String, String)> {
    params
        .get("options")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|option| Some((option.get("optionId")?.as_str()?.to_owned(), option.get("kind")?.as_str()?.to_owned())))
        .collect()
}

fn rejection_option(options: &[(String, String)]) -> Option<String> {
    options.iter().find(|(_, kind)| kind == "reject_once").or_else(|| options.iter().find(|(_, kind)| kind == "reject_always")).map(|(id, _)| id.clone())
}

fn permission_outcome(option: Option<String>) -> Value {
    match option {
        Some(id) => json!({ "outcome": { "outcome": "selected", "optionId": id } }),
        None => json!({ "outcome": { "outcome": "cancelled" } }),
    }
}

fn cost_of(update: &Value) -> Option<UsdTicks> {
    let cost = update.get("cost")?.as_object()?;
    if let Some(currency) = cost.get("currency").and_then(Value::as_str)
        && !currency.eq_ignore_ascii_case("usd")
    {
        return None;
    }
    UsdTicks::from_usd(cost.get("amount").and_then(Value::as_f64)?)
}
