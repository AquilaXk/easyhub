//! Search call and citation extraction from turn state, tool output and answer text.

use std::collections::HashMap;
use std::collections::HashSet;

use easyhub_tools::web::NativeSource;
use easyhub_tools::web::SearchCall;
use serde_json::Value;
use url::Url;

use super::is_web_search_tool;
use super::permission::SearchTurnState;
use super::permission::is_completed_search_tool;

pub(super) fn extract_calls_and_citations(state: &SearchTurnState, fallback_query: &str) -> (Vec<SearchCall>, Vec<NativeSource>) {
    let mut calls = Vec::new();
    let mut all_citations = Vec::new();
    let mut seen_citations: HashMap<String, usize> = HashMap::new();

    for source in &state.chunk_citations {
        push_citation(&mut all_citations, &mut seen_citations, source.clone());
    }
    for source in extract_sources_from_text(&state.answer) {
        push_citation(&mut all_citations, &mut seen_citations, source);
    }

    for id in &state.order {
        if state.mcp_tools.contains(id) || state.refused_call_ids.contains(id) {
            continue;
        }
        let Some(tool) = state.tools.get(id) else { continue };
        if !is_web_search_tool(tool) || !is_completed_search_tool(tool) {
            continue;
        }
        let query = extract_query(&tool.input, &tool.title, fallback_query);
        let mut raw_sources = Vec::new();
        if let Some(output) = &tool.output {
            collect_sources_from_value(output, &mut raw_sources);
        }
        for block in &tool.content {
            collect_sources_from_content_block(block, &mut raw_sources);
        }
        let mut sources = Vec::new();
        let mut seen_call: HashMap<String, usize> = HashMap::new();
        for source in raw_sources {
            push_citation(&mut sources, &mut seen_call, source.clone());
            push_citation(&mut all_citations, &mut seen_citations, source);
        }
        let urls: Vec<String> = sources.iter().map(|source| source.url.clone()).collect();
        calls.push(SearchCall { query, sources, urls });
    }

    (calls, all_citations)
}

fn extract_query(input: &Value, title: &str, fallback: &str) -> String {
    if let Some(text) = input.as_str().map(str::trim).filter(|text| !text.is_empty()) {
        return text.to_owned();
    }
    if let Some(obj) = input.as_object() {
        for key in ["query", "q", "search_query", "searchQuery", "Query", "prompt"] {
            if let Some(text) = obj.get(key).and_then(Value::as_str).map(str::trim).filter(|text| !text.is_empty()) {
                return text.to_owned();
            }
        }
    }
    let trimmed_title = title.trim();
    if !trimmed_title.is_empty()
        && !matches!(
            trimmed_title.to_ascii_lowercase().as_str(),
            "search_web" | "web_search" | "search web" | "web search" | "run search_web?" | "running search_web"
        )
    {
        return trimmed_title.to_owned();
    }
    fallback.trim().to_owned()
}

fn push_citation(target: &mut Vec<NativeSource>, seen: &mut HashMap<String, usize>, mut source: NativeSource) {
    let Some(url) = normalize_http_url(&source.url) else { return };
    source.url = url.clone();
    source.title = source.title.trim().to_owned();
    source.snippet = source.snippet.trim().to_owned();
    if let Some(&idx) = seen.get(&url) {
        let existing = &mut target[idx];
        if existing.title.is_empty() && !source.title.is_empty() {
            existing.title = source.title;
        }
        if existing.snippet.is_empty() && !source.snippet.is_empty() {
            existing.snippet = source.snippet;
        }
        if existing.published_date.is_none() && source.published_date.is_some() {
            existing.published_date = source.published_date;
        }
        return;
    }
    seen.insert(url, target.len());
    target.push(source);
}

fn normalize_http_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_matches(|ch| matches!(ch, '<' | '>' | '"' | '\''));
    let parsed = Url::parse(trimmed).ok()?;
    matches!(parsed.scheme(), "http" | "https").then(|| parsed.to_string())
}

pub(super) fn collect_sources_from_content_block(block: &Value, out: &mut Vec<NativeSource>) {
    let block = if block.get("type").and_then(Value::as_str) == Some("content") { block.get("content").unwrap_or(block) } else { block };
    match block.get("type").and_then(Value::as_str) {
        Some("resource_link") => {
            if let Some(uri) = block.get("uri").and_then(Value::as_str) {
                let title = block.get("title").or_else(|| block.get("name")).and_then(Value::as_str).unwrap_or_default().to_owned();
                let snippet = block.get("description").and_then(Value::as_str).unwrap_or_default().to_owned();
                out.push(NativeSource { url: uri.to_owned(), title, snippet, published_date: None });
            }
        }
        Some("resource") => {
            if let Some(resource) = block.get("resource") {
                if let Some(uri) = resource.get("uri").and_then(Value::as_str) {
                    let snippet = resource.get("text").and_then(Value::as_str).unwrap_or_default().to_owned();
                    out.push(NativeSource { url: uri.to_owned(), title: String::new(), snippet, published_date: None });
                } else if let Some(text) = resource.get("text").and_then(Value::as_str) {
                    collect_sources_from_text_or_json(text, out);
                }
            }
        }
        Some("text") => {
            if let Some(text) = block.get("text").and_then(Value::as_str) {
                collect_sources_from_text_or_json(text, out);
            }
        }
        _ => collect_sources_from_value(block, out),
    }
}

fn collect_sources_from_text_or_json(text: &str, out: &mut Vec<NativeSource>) {
    let trimmed = text.trim();
    if (trimmed.starts_with('{') || trimmed.starts_with('['))
        && let Ok(parsed) = serde_json::from_str::<Value>(trimmed)
    {
        collect_sources_from_value(&parsed, out);
        return;
    }
    out.extend(extract_sources_from_text(text));
}

fn collect_sources_from_value(value: &Value, out: &mut Vec<NativeSource>) {
    match value {
        Value::String(text) => {
            if let Some(url) = normalize_http_url(text) {
                out.push(NativeSource { url, ..NativeSource::default() });
            } else {
                collect_sources_from_text_or_json(text, out);
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_sources_from_value(item, out);
            }
        }
        Value::Object(map) => {
            let direct_url = ["url", "uri", "link", "href"].iter().find_map(|key| map.get(*key).and_then(Value::as_str));
            if let Some(url) = direct_url {
                let title = ["title", "name"].iter().find_map(|key| map.get(*key).and_then(Value::as_str)).unwrap_or_default().to_owned();
                let snippet = ["snippet", "description", "summary", "content", "text", "body"]
                    .iter()
                    .find_map(|key| map.get(*key).and_then(Value::as_str))
                    .unwrap_or_default()
                    .to_owned();
                let published_date =
                    ["published_date", "publishedDate", "date"].iter().find_map(|key| map.get(*key).and_then(Value::as_str)).map(str::to_owned);
                out.push(NativeSource { url: url.to_owned(), title, snippet, published_date });
            }
            for (key, nested) in map {
                if matches!(key.as_str(), "url" | "uri" | "link" | "href" | "title" | "name" | "published_date" | "publishedDate" | "date") {
                    continue;
                }
                if direct_url.is_some() && matches!(key.as_str(), "snippet" | "description" | "summary" | "content" | "text" | "body") {
                    continue;
                }
                collect_sources_from_value(nested, out);
            }
        }
        _ => {}
    }
}

/// Scans a markdown link destination starting right after `[title](`, handling balanced
/// parentheses inside URLs (e.g. Wikipedia links), `<...>` wrapped URLs, and optional titles.
/// Returns `(raw_url, close_paren_offset)`.
fn scan_markdown_link_dest(rest: &str) -> Option<(&str, usize)> {
    let trimmed_start = rest.len() - rest.trim_start_matches([' ', '\t']).len();
    let body = &rest[trimmed_start..];
    if let Some(after_open) = body.strip_prefix('<') {
        let close_angle = after_open.find('>')?;
        let url = &after_open[..close_angle];
        if url.contains('\n') || url.contains('\r') {
            return None;
        }
        let after_angle = &after_open[close_angle + 1..];
        let close_paren = after_angle.find(')')?;
        if after_angle[..close_paren].contains('\n') {
            return None;
        }
        let end = trimmed_start + 1 + close_angle + 1 + close_paren;
        return Some((url.trim(), end));
    }

    let mut paren_depth = 0usize;
    let mut url_end: Option<usize> = None;
    for (idx, ch) in body.char_indices() {
        match ch {
            '\n' | '\r' => return None,
            '(' => {
                if url_end.is_none() {
                    paren_depth += 1;
                }
            }
            ')' => {
                if paren_depth == 0 {
                    let raw_url = &body[..url_end.unwrap_or(idx)];
                    return Some((raw_url.trim(), trimmed_start + idx));
                }
                paren_depth -= 1;
            }
            ch if ch.is_whitespace() && paren_depth == 0 && url_end.is_none() => {
                url_end = Some(idx);
            }
            _ => {}
        }
    }
    None
}

/// Scans a bare `http(s)://...` URL, preserving balanced parentheses inside the URL while stopping
/// at an unmatched `)` that closes surrounding prose.
fn scan_bare_url_end(rest: &str) -> usize {
    let mut paren_depth = 0usize;
    for (idx, ch) in rest.char_indices() {
        match ch {
            ch if ch.is_whitespace() || matches!(ch, ']' | '>' | '"' | '\'' | '`') => return idx,
            '(' => paren_depth += 1,
            ')' => {
                if paren_depth == 0 {
                    return idx;
                }
                paren_depth -= 1;
            }
            _ => {}
        }
    }
    rest.len()
}

/// Extracts markdown links `[Title](https://...)` and bare `http(s)://...` URLs from text.
pub(super) fn extract_sources_from_text(text: &str) -> Vec<NativeSource> {
    let mut sources = Vec::new();
    let mut seen_urls = HashSet::new();

    // First pass: markdown links `[title](url)`
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'['
            && let Some(close_bracket) = text[i + 1..].find(']')
        {
            let title_start = i + 1;
            let title_end = title_start + close_bracket;
            let after_bracket = title_end + 1;
            if bytes.get(after_bracket) == Some(&b'(')
                && let Some((raw_url, close_paren)) = scan_markdown_link_dest(&text[after_bracket + 1..])
            {
                let url_end = after_bracket + 1 + close_paren;
                let title = text[title_start..title_end].trim();
                if !title.contains('\n')
                    && let Some(url) = normalize_http_url(raw_url)
                {
                    seen_urls.insert(url.clone());
                    sources.push(NativeSource { url, title: title.to_owned(), snippet: String::new(), published_date: None });
                    i = url_end + 1;
                    continue;
                }
            }
        }
        i += 1;
    }

    // Second pass: bare `http://` or `https://` URLs not already captured with a markdown title.
    let mut search_from = 0;
    while let Some(offset) = find_http_scheme(&text[search_from..]) {
        let start = search_from + offset;
        let rest = &text[start..];
        let end = scan_bare_url_end(rest);
        let candidate = rest[..end].trim_end_matches(['.', ',', ';', ':', '!', '?']);
        if let Some(url) = normalize_http_url(candidate)
            && seen_urls.insert(url.clone())
        {
            sources.push(NativeSource { url, title: String::new(), snippet: String::new(), published_date: None });
        }
        search_from = start + end.max(1);
    }

    sources
}

fn find_http_scheme(text: &str) -> Option<usize> {
    let https = text.find("https://");
    let http = text.find("http://");
    match (https, http) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}
