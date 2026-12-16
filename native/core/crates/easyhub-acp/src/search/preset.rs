//! Search-only preset shaping and prompt construction.

use easyhub_tools::web::AcpSearchError;
use easyhub_tools::web::AcpSearchRequest;
use serde_json::Value;

use crate::preset::AgentPreset;
use crate::preset::OwnToolsOff;

pub(super) const SEARCH_ONLY_RULES: &str = "\
You are running in a web-search-only session.
- Use ONLY your built-in web search tool (`search_web`) to answer the user's query.
- Do NOT inspect local files, run shell commands, fetch local paths, or call any other tool.
- Base your answer on the search results and cite sources with markdown links `[Title](https://...)`.";

/// Clones `preset` into a search-only preset: keeps every non-search built-in tool disabled while
/// enabling `search_web`, disables client-side `fs/read_text_file`, clears eager MCP servers (no
/// EasyHub tools are handed over), and disables EasyHub tool-preference guidance.
///
/// `OwnToolsOff::AgentFile` presets cannot disable non-search built-ins without EasyHub tool
/// handover (`handed: None`), so they are excluded from search-only sessions fail-closed.
pub(crate) fn search_only_preset(preset: &AgentPreset) -> Result<AgentPreset, AcpSearchError> {
    if matches!(preset.own_tools_off, Some(OwnToolsOff::AgentFile(_))) {
        return Err(AcpSearchError::unavailable(format!(
            "ACP provider \"{}\" cannot enforce search-only tool isolation without EasyHub tool handover",
            preset.provider
        )));
    }
    let mut search = preset.clone();
    search.quirks.append_tool_guidance = false;
    search.quirks.fs_read_text_file = false;
    search.quirks.replies_without_prompt = false;
    if let Some(OwnToolsOff::SessionMeta(meta)) = &mut search.own_tools_off {
        meta.disabled_tools.retain(|tool| !tool.eq_ignore_ascii_case("search_web"));
        meta.eager_mcp_servers.clear();
    }
    Ok(search)
}

pub(super) fn search_prompt(request: &AcpSearchRequest, unsent_rules: Option<String>) -> String {
    let mut parts = Vec::new();
    if let Some(rules) = unsent_rules.filter(|text| !text.trim().is_empty()) {
        parts.push(rules);
    }
    let mut prompt = format!("Search the web and answer the following query using your `search_web` tool.\n\nQuery: {}", request.query.trim());
    if let Some(site) = request.site.as_deref().map(str::trim).filter(|site| !site.is_empty()) {
        prompt.push_str(&format!("\nSite filter: restrict results to {site}"));
    }
    if let Some(locale) = &request.locale {
        let formatted = match locale {
            Value::String(text) if !text.trim().is_empty() => Some(text.trim().to_owned()),
            Value::Null => None,
            other => Some(other.to_string()),
        };
        if let Some(locale) = formatted {
            prompt.push_str(&format!("\nLocale: {locale}"));
        }
    }
    if request.max_results > 0 {
        prompt.push_str(&format!("\nTarget results: up to {}", request.max_results));
    }
    if !request.context_size.trim().is_empty() {
        prompt.push_str(&format!("\nSearch depth: {}", request.context_size.trim()));
    }
    prompt.push_str("\n\nProvide a concise, well-sourced answer with markdown links `[Title](https://...)` to the pages used.");
    parts.push(prompt);
    parts.join("\n\n")
}
