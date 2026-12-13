//! Okapi BM25 ranking for deferred tool discovery.
//!
//! Scores candidate tools across three fields:
//! - `name`: tool identifier tokens (`NAME_WEIGHT`, un-normalized by body length)
//! - `namespace`: MCP server prefix tokens (`NAMESPACE_WEIGHT`, un-normalized by body length)
//! - `body`: tool description plus parameter schema property names/descriptions (length-normalized via `BM25_B`)
//!
//! Results sort by `(exact_name desc, query_term_coverage desc, bm25_score desc, index asc)`.

use std::cmp::Ordering;
use std::collections::HashSet;

use serde_json::Value;

use super::bridge::ToolDoc;

// WHY: standard Okapi BM25 term-frequency saturation parameter.
const BM25_K1: f64 = 1.2;
// WHY: standard Okapi BM25 document-length normalization applied only to body (description + parameter schema).
const BM25_B: f64 = 0.75;
// WHY: boosts tool name matches above description matches so exact/canonical tool identifiers surface first.
const NAME_WEIGHT: f64 = 3.0;
// WHY: down-weights shared MCP server namespace tokens so all tools on one server do not drown specific tool names.
const NAMESPACE_WEIGHT: f64 = 0.5;
// WHY: partial substring credit when a query token is a prefix/substring of a longer identifier (e.g. "mail" -> "gmail").
const SUBSTRING_MATCH_TF: f64 = 0.5;
// WHY: bounds query tokenization work against hostile or oversized search strings.
const MAX_BM25_QUERY_TOKENS: usize = 32;
// WHY: bounds per-document body token extraction so huge tool schemas stay O(1) bounded.
const MAX_BM25_DOC_TOKENS: usize = 512;
// WHY: bounds recursive schema traversal depth against deeply nested/hostile MCP schemas.
const MAX_SCHEMA_WALK_DEPTH: usize = 16;
// WHY: bounds total schema nodes visited per tool during parameter text extraction.
const MAX_SCHEMA_WALK_NODES: usize = 256;

/// Splits an identifier or prose slice into lowercase alphanumeric tokens, breaking on punctuation,
/// whitespace, and camelCase/PascalCase/acronym boundaries (e.g. `parseHTMLDocument` -> `parse`, `html`, `document`),
/// capped at `limit`.
pub(crate) fn tokenize(text: &str, limit: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut prev_is_lower_or_digit = false;
    let mut prev_is_upper = false;
    let flush = |current: &mut String, out: &mut Vec<String>| {
        if !current.is_empty() && out.len() < limit {
            out.push(std::mem::take(current));
        } else {
            current.clear();
        }
    };
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if out.len() >= limit {
            break;
        }
        if ch.is_alphanumeric() {
            let is_upper = ch.is_uppercase();
            let next_is_lower = chars.peek().is_some_and(|next| next.is_lowercase());
            let split_camel = is_upper && prev_is_lower_or_digit;
            let split_acronym = is_upper && prev_is_upper && next_is_lower;
            if (split_camel || split_acronym) && !current.is_empty() {
                flush(&mut current, &mut out);
                if out.len() >= limit {
                    break;
                }
            }
            for lower in ch.to_lowercase() {
                current.push(lower);
            }
            prev_is_lower_or_digit = ch.is_lowercase() || ch.is_numeric();
            prev_is_upper = is_upper;
        } else {
            flush(&mut current, &mut out);
            prev_is_lower_or_digit = false;
            prev_is_upper = false;
        }
    }
    flush(&mut current, &mut out);
    out
}

/// Splits an MCP qualified tool name (`mcp__<server>__<tool>`) into `(namespace, local_name)`.
fn split_namespace(name: &str) -> (&str, &str) {
    if let Some(rest) = name.strip_prefix("mcp__")
        && let Some((server, tool)) = rest.split_once("__")
    {
        return (server, tool);
    }
    ("", name)
}

fn collect_schema_tokens(value: &Value, depth: usize, nodes: &mut usize, out: &mut Vec<String>) {
    if depth >= MAX_SCHEMA_WALK_DEPTH || *nodes >= MAX_SCHEMA_WALK_NODES || out.len() >= MAX_BM25_DOC_TOKENS {
        return;
    }
    *nodes += 1;
    let Some(map) = value.as_object() else {
        if let Some(list) = value.as_array() {
            for item in list {
                if *nodes >= MAX_SCHEMA_WALK_NODES || out.len() >= MAX_BM25_DOC_TOKENS {
                    break;
                }
                collect_schema_tokens(item, depth + 1, nodes, out);
            }
        }
        return;
    };
    if let Some(desc) = map.get("description").and_then(Value::as_str) {
        let remaining = MAX_BM25_DOC_TOKENS.saturating_sub(out.len());
        out.extend(tokenize(desc, remaining));
    }
    if let Some(props) = map.get("properties").and_then(Value::as_object) {
        for (prop_name, prop_schema) in props {
            if *nodes >= MAX_SCHEMA_WALK_NODES || out.len() >= MAX_BM25_DOC_TOKENS {
                break;
            }
            let remaining = MAX_BM25_DOC_TOKENS.saturating_sub(out.len());
            out.extend(tokenize(prop_name, remaining));
            collect_schema_tokens(prop_schema, depth + 1, nodes, out);
        }
    }
    for key in ["items", "additionalProperties", "anyOf", "oneOf", "allOf", "$defs", "definitions"] {
        if *nodes >= MAX_SCHEMA_WALK_NODES || out.len() >= MAX_BM25_DOC_TOKENS {
            break;
        }
        if let Some(child) = map.get(key) {
            if let Some(defs) = child.as_object().filter(|_| matches!(key, "$defs" | "definitions")) {
                for def in defs.values() {
                    if *nodes >= MAX_SCHEMA_WALK_NODES || out.len() >= MAX_BM25_DOC_TOKENS {
                        break;
                    }
                    collect_schema_tokens(def, depth + 1, nodes, out);
                }
            } else {
                collect_schema_tokens(child, depth + 1, nodes, out);
            }
        }
    }
}

struct IndexedTool {
    candidate_index: usize,
    exact_name: bool,
    name_tokens: Vec<String>,
    namespace_tokens: Vec<String>,
    body_tokens: Vec<String>,
}

fn token_tf(tokens: &[String], term: &str) -> (f64, bool) {
    let mut exact = 0usize;
    let mut partial = false;
    for tok in tokens {
        if tok == term {
            exact += 1;
        } else if !partial && term.len() >= 2 && tok.contains(term) {
            partial = true;
        }
    }
    if exact > 0 {
        (exact as f64, true)
    } else if partial {
        (SUBSTRING_MATCH_TF, true)
    } else {
        (0.0, false)
    }
}

/// Ranks `candidates` (pairs of `(original_index, &ToolDoc)`) for `query` using Okapi BM25
/// and returns matching original indexes in ranked order, capped at `limit`.
pub fn rank_tools(candidates: &[(usize, &ToolDoc)], query: &str, limit: usize) -> Vec<usize> {
    if candidates.is_empty() || limit == 0 {
        return Vec::new();
    }
    let trimmed = query.trim().to_lowercase();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let mut seen_terms = HashSet::new();
    let query_terms: Vec<String> = tokenize(&trimmed, MAX_BM25_QUERY_TOKENS).into_iter().filter(|t| seen_terms.insert(t.clone())).collect();
    if query_terms.is_empty() {
        return Vec::new();
    }

    let docs: Vec<IndexedTool> = candidates
        .iter()
        .map(|&(candidate_index, doc)| {
            let (namespace, local_name) = split_namespace(&doc.name);
            let exact_name = doc.name.eq_ignore_ascii_case(&trimmed) || local_name.eq_ignore_ascii_case(&trimmed);
            let name_tokens = tokenize(local_name, MAX_BM25_DOC_TOKENS);
            let namespace_tokens = tokenize(namespace, MAX_BM25_DOC_TOKENS);
            let mut body_tokens = tokenize(&doc.description, MAX_BM25_DOC_TOKENS);
            let mut nodes = 0usize;
            collect_schema_tokens(&doc.input_schema, 0, &mut nodes, &mut body_tokens);
            IndexedTool { candidate_index, exact_name, name_tokens, namespace_tokens, body_tokens }
        })
        .collect();

    let n = docs.len() as f64;
    let total_body_len: usize = docs.iter().map(|d| d.body_tokens.len().max(1)).sum();
    let avgdl = (total_body_len as f64 / n).max(1.0);

    // Document frequency per distinct query term.
    let dfs: Vec<usize> = query_terms
        .iter()
        .map(|term| {
            docs.iter().filter(|d| token_tf(&d.name_tokens, term).1 || token_tf(&d.namespace_tokens, term).1 || token_tf(&d.body_tokens, term).1).count()
        })
        .collect();

    let mut scored: Vec<(usize, bool, usize, f64)> = Vec::new();
    for doc in &docs {
        let dl = doc.body_tokens.len().max(1) as f64;
        let body_norm = 1.0 - BM25_B + BM25_B * (dl / avgdl);
        let mut coverage = 0usize;
        let mut score = 0.0f64;
        for (term, &df) in query_terms.iter().zip(&dfs) {
            let (name_tf, name_hit) = token_tf(&doc.name_tokens, term);
            let (ns_tf, ns_hit) = token_tf(&doc.namespace_tokens, term);
            let (body_tf, body_hit) = token_tf(&doc.body_tokens, term);
            if !(name_hit || ns_hit || body_hit) {
                continue;
            }
            coverage += 1;
            let idf = (1.0 + (n - df as f64 + 0.5) / (df as f64 + 0.5)).ln();
            let weighted_tf = NAME_WEIGHT * name_tf + NAMESPACE_WEIGHT * ns_tf + (body_tf / body_norm);
            score += idf * ((weighted_tf * (BM25_K1 + 1.0)) / (weighted_tf + BM25_K1));
        }
        if coverage > 0 || doc.exact_name {
            scored.push((doc.candidate_index, doc.exact_name, coverage, score));
        }
    }

    scored.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.2.cmp(&a.2)).then_with(|| b.3.partial_cmp(&a.3).unwrap_or(Ordering::Equal)).then_with(|| a.0.cmp(&b.0)));
    scored.into_iter().take(limit).map(|(idx, _, _, _)| idx).collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn tool(name: &str, description: &str, schema: Value) -> ToolDoc {
        ToolDoc { name: name.into(), description: description.into(), input_schema: schema, annotations: json!({}) }
    }

    #[test]
    fn exact_name_and_name_weight_outrank_description_only_matches() {
        let tools = [
            tool("notes_archive", "fetch fetch fetch fetch web page data", json!({"type": "object"})),
            tool("web_fetch", "retrieve a url", json!({"type": "object"})),
            tool("fetch", "generic helper", json!({"type": "object"})),
        ];
        let refs: Vec<(usize, &ToolDoc)> = tools.iter().enumerate().collect();
        let ranked = rank_tools(&refs, "fetch", 5);
        assert_eq!(ranked[0], 2, "exact name match ranks first");
        assert_eq!(ranked[1], 1, "name token match outranks description-only match");
    }

    #[test]
    fn multi_term_query_coverage_and_schema_properties_rank_accurately() {
        let tools = [
            tool("mcp__slack__post_message", "send a message to a channel", json!({"type": "object", "properties": {"channel": {"type": "string"}}})),
            tool(
                "mcp__gmail__sendEmail",
                "compose outbound mail",
                json!({"type": "object", "properties": {"recipient": {"type": "string"}, "attachments": {"description": "file attachment list"}}}),
            ),
            tool("mcp__gmail__list", "list messages in inbox", json!({"type": "object"})),
        ];
        let refs: Vec<(usize, &ToolDoc)> = tools.iter().enumerate().collect();
        let ranked = rank_tools(&refs, "send email attachment", 5);
        assert_eq!(ranked[0], 1, "camelCase name + schema property description gives full query coverage");
    }

    #[test]
    fn namespace_is_downweighted_relative_to_tool_name() {
        let tools = [
            tool("mcp__calendar__delete", "remove an item", json!({"type": "object"})),
            tool("mcp__work__calendar", "open calendar view", json!({"type": "object"})),
        ];
        let refs: Vec<(usize, &ToolDoc)> = tools.iter().enumerate().collect();
        let ranked = rank_tools(&refs, "calendar", 5);
        assert_eq!(ranked[0], 1, "exact local tool name beats MCP server namespace");
    }

    #[test]
    fn deeply_nested_schema_stays_bounded() {
        let mut nested = json!({"type": "string", "description": "leaf_secret_token"});
        for _ in 0..64 {
            nested = json!({"type": "object", "properties": {"inner": nested}});
        }
        let tools = [tool("deep_tool", "nested schema", nested)];
        let refs: Vec<(usize, &ToolDoc)> = tools.iter().enumerate().collect();
        // Depth bound prevents walking to level 64; does not stack-overflow or hang.
        assert!(rank_tools(&refs, "leaf_secret_token", 5).is_empty());
        assert_eq!(rank_tools(&refs, "inner", 5), vec![0]);
    }

    #[test]
    fn acronym_camel_case_identifiers_split_cleanly() {
        assert_eq!(tokenize("parseHTMLDocument", 16), vec!["parse", "html", "document"]);
        assert_eq!(tokenize("XMLParser", 16), vec!["xml", "parser"]);
        assert_eq!(tokenize("getHTTP2Response", 16), vec!["get", "http2", "response"]);
        let tools = [
            tool("text_reader", "reads plain text files", json!({"type": "object"})),
            tool("parseHTMLDocument", "extract dom tree", json!({"type": "object"})),
        ];
        let refs: Vec<(usize, &ToolDoc)> = tools.iter().enumerate().collect();
        assert_eq!(rank_tools(&refs, "html document", 5), vec![1]);
    }
}
