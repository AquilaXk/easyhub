//! Deterministic JavaScript identifier sanitization and compact TypeScript declaration (`.d.ts`)
//! summary generation for the sandboxed `codemode` tool surface.

use std::collections::HashSet;

use serde_json::Value;

use crate::protocol::ToolDescriptor;

// WHY: Prevents deeply nested JSON schemas from causing stack overflow or huge TS type strings.
pub const MAX_SCHEMA_DEPTH: usize = 16;

// WHY: Default ceiling for rendered TypeScript declarations injected into model prompts (32 KiB).
pub const DEFAULT_MAX_DTS_BYTES: usize = 32 * 1024;

// WHY: Truncate long tool descriptions in `.d.ts` comments so catalog summaries stay token-efficient.
const MAX_DOC_COMMENT_CHARS: usize = 160;

// WHY: Cap inline object properties per schema node to avoid blowing up declaration size on giant schemas.
const MAX_INLINE_PROPERTIES: usize = 32;

const JS_RESERVED_WORDS: &[&str] = &[
    "await",
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "debugger",
    "default",
    "delete",
    "do",
    "else",
    "enum",
    "export",
    "extends",
    "false",
    "finally",
    "for",
    "function",
    "if",
    "implements",
    "import",
    "in",
    "instanceof",
    "interface",
    "let",
    "new",
    "null",
    "package",
    "private",
    "protected",
    "public",
    "return",
    "static",
    "super",
    "switch",
    "this",
    "throw",
    "true",
    "try",
    "typeof",
    "var",
    "void",
    "while",
    "with",
    "yield",
    "__proto__",
    "constructor",
    "prototype",
    "toString",
    "valueOf",
];

/// Converts an arbitrary tool name into a valid, non-reserved JavaScript identifier.
pub fn sanitize_tool_id(name: &str) -> String {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return "_tool".to_owned();
    }
    let mut out = String::with_capacity(trimmed.len() + 1);
    for (idx, ch) in trimmed.chars().enumerate() {
        let valid = if idx == 0 { ch.is_ascii_alphabetic() || ch == '_' || ch == '$' } else { ch.is_ascii_alphanumeric() || ch == '_' || ch == '$' };
        if valid {
            out.push(ch);
        } else if idx == 0 && ch.is_ascii_digit() {
            out.push('_');
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() || out.bytes().all(|b| b == b'_') {
        return "_tool".to_owned();
    }
    if JS_RESERVED_WORDS.contains(&out.as_str()) {
        out.push_str("_tool");
    }
    out
}

/// Assigns deterministic, collision-free JS identifiers for a slice of canonical tool names.
pub fn assign_tool_ids<S: AsRef<str>>(names: &[S]) -> Vec<String> {
    let mut used = HashSet::with_capacity(names.len());
    let mut ids = Vec::with_capacity(names.len());
    for raw in names {
        let base = sanitize_tool_id(raw.as_ref());
        if used.insert(base.clone()) {
            ids.push(base);
            continue;
        }
        let mut suffix: usize = 2;
        loop {
            let candidate = format!("{base}_{suffix}");
            if used.insert(candidate.clone()) {
                ids.push(candidate);
                break;
            }
            suffix += 1;
        }
    }
    ids
}

/// Renders a compact, bounded TypeScript declaration block describing the sandbox globals and
/// `tools.<id>(args)` signatures.
pub fn render_typescript_declarations(tools: &[ToolDescriptor], max_bytes: usize) -> String {
    let header = "declare interface ToolInfo { readonly id: string; readonly name: string; readonly description: string; readonly inputSchema: Record<string, unknown>; }\n\
         declare const ALL_TOOLS: readonly ToolInfo[];\n\
         declare function text(content: string | number | boolean | object): void;\n\
         declare function image(input: { mimeType: string; data: string } | string): void;\n\
         declare function exit(value?: unknown): never;\n\
         declare function store(key: string, value: unknown): void;\n\
         declare function load(key: string): unknown;\n\
         declare const tools: {\n";
    let closing = "};\n";
    let min_cap = header.len() + closing.len();
    let cap = max_bytes.max(min_cap);
    let mut out = String::from(header);

    let mut omitted = 0usize;
    for (idx, tool) in tools.iter().enumerate() {
        let mut entry = String::new();
        let comment = compact_doc(&tool.description);
        if !comment.is_empty() {
            entry.push_str("  /** ");
            entry.push_str(&comment);
            entry.push_str(" */\n");
        }
        let arg_type = schema_to_ts(&tool.input_schema, 0);
        let optional = !schema_has_required(&tool.input_schema);
        let param = if optional { format!("args?: {arg_type}") } else { format!("args: {arg_type}") };
        entry.push_str(&format!("  readonly {}: ({param}) => Promise<unknown>;\n", tool.id));

        let remaining_after = tools.len().saturating_sub(idx + 1);
        let reserve = if remaining_after > 0 { 64 } else { 0 };
        if out.len() + entry.len() + closing.len() + reserve > cap {
            omitted = tools.len().saturating_sub(idx);
            break;
        }
        out.push_str(&entry);
    }

    if omitted > 0 {
        let note = format!("  // ... {omitted} more tool(s) available in ALL_TOOLS\n");
        if out.len() + note.len() + closing.len() <= cap {
            out.push_str(&note);
        }
    }
    out.push_str(closing);
    out
}

fn compact_doc(raw: &str) -> String {
    let normalized: String = raw.split_whitespace().collect::<Vec<_>>().join(" ").replace("*/", "* /");
    if normalized.chars().count() <= MAX_DOC_COMMENT_CHARS {
        return normalized;
    }
    let prefix: String = normalized.chars().take(MAX_DOC_COMMENT_CHARS.saturating_sub(1)).collect();
    format!("{prefix}…")
}

fn schema_has_required(schema: &Value) -> bool {
    schema.get("required").and_then(Value::as_array).is_some_and(|items| items.iter().any(|v| v.as_str().is_some_and(|s| !s.is_empty())))
}

fn schema_to_ts(schema: &Value, depth: usize) -> String {
    if depth >= MAX_SCHEMA_DEPTH {
        return "unknown".to_owned();
    }
    let Some(obj) = schema.as_object() else {
        return "Record<string, unknown>".to_owned();
    };

    if let Some(const_val) = obj.get("const") {
        return literal_to_ts(const_val);
    }
    if let Some(Value::Array(variants)) = obj.get("enum")
        && !variants.is_empty()
    {
        let parts: Vec<String> = variants.iter().take(16).map(literal_to_ts).collect();
        return parts.join(" | ");
    }
    for union_key in ["anyOf", "oneOf"] {
        if let Some(Value::Array(branches)) = obj.get(union_key)
            && !branches.is_empty()
        {
            let parts: Vec<String> = branches.iter().take(8).map(|b| schema_to_ts(b, depth + 1)).collect();
            return parts.join(" | ");
        }
    }

    match obj.get("type") {
        Some(Value::String(ty)) => match ty.as_str() {
            "string" => "string".to_owned(),
            "number" | "integer" => "number".to_owned(),
            "boolean" => "boolean".to_owned(),
            "null" => "null".to_owned(),
            "array" => {
                let item_ts = obj.get("items").map_or_else(|| "unknown".to_owned(), |items| schema_to_ts(items, depth + 1));
                format!("Array<{item_ts}>")
            }
            "object" => object_schema_to_ts(obj, depth),
            _ => "unknown".to_owned(),
        },
        Some(Value::Array(types)) if !types.is_empty() => types
            .iter()
            .filter_map(Value::as_str)
            .map(|ty| match ty {
                "string" => "string",
                "number" | "integer" => "number",
                "boolean" => "boolean",
                "null" => "null",
                "array" => "unknown[]",
                "object" => "Record<string, unknown>",
                _ => "unknown",
            })
            .collect::<Vec<_>>()
            .join(" | "),
        _ if obj.contains_key("properties") => object_schema_to_ts(obj, depth),
        _ => "Record<string, unknown>".to_owned(),
    }
}

fn object_schema_to_ts(obj: &serde_json::Map<String, Value>, depth: usize) -> String {
    let Some(Value::Object(props)) = obj.get("properties") else {
        return "Record<string, unknown>".to_owned();
    };
    if props.is_empty() {
        return "Record<string, never>".to_owned();
    }
    let required: HashSet<&str> = obj.get("required").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
    let mut fields = Vec::with_capacity(props.len().min(MAX_INLINE_PROPERTIES));
    for (name, prop_schema) in props.iter().take(MAX_INLINE_PROPERTIES) {
        let key = format_ts_key(name);
        let opt = if required.contains(name.as_str()) { "" } else { "?" };
        let ty = schema_to_ts(prop_schema, depth + 1);
        fields.push(format!("{key}{opt}: {ty}"));
    }
    if props.len() > MAX_INLINE_PROPERTIES {
        fields.push("[key: string]: unknown".to_owned());
    }
    format!("{{ {} }}", fields.join("; "))
}

fn format_ts_key(key: &str) -> String {
    let is_ident = !key.is_empty()
        && key
            .chars()
            .enumerate()
            .all(|(i, c)| if i == 0 { c.is_ascii_alphabetic() || c == '_' || c == '$' } else { c.is_ascii_alphanumeric() || c == '_' || c == '$' });
    if is_ident { key.to_owned() } else { serde_json::to_string(key).unwrap_or_else(|_| "\"key\"".to_owned()) }
}

fn literal_to_ts(value: &Value) -> String {
    match value {
        Value::Null => "null".to_owned(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => serde_json::to_string(s).unwrap_or_else(|_| "string".to_owned()),
        Value::Array(_) => "unknown[]".to_owned(),
        Value::Object(_) => "Record<string, unknown>".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn sanitizes_and_deduplicates_tool_identifiers() {
        assert_eq!(sanitize_tool_id("read"), "read");
        assert_eq!(sanitize_tool_id("mcp__github__list-issues"), "mcp__github__list_issues");
        assert_eq!(sanitize_tool_id("123tool"), "_123tool");
        assert_eq!(sanitize_tool_id("delete"), "delete_tool");
        assert_eq!(sanitize_tool_id("__proto__"), "__proto___tool");
        assert_eq!(sanitize_tool_id(""), "_tool");

        let ids = assign_tool_ids(&["foo-bar", "foo_bar", "foo.bar"]);
        assert_eq!(ids, vec!["foo_bar", "foo_bar_2", "foo_bar_3"]);
    }

    #[test]
    fn renders_compact_typescript_declarations_with_depth_and_byte_caps() {
        let tools = vec![
            ToolDescriptor {
                id: "read".into(),
                name: "read".into(),
                description: "Read a file from workspace".into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "path": { "type": "string" },
                        "limit": { "type": "integer" },
                        "mode": { "enum": ["text", "lines"] }
                    },
                    "required": ["path"]
                }),
            },
            ToolDescriptor {
                id: "list".into(),
                name: "list".into(),
                description: "List directory".into(),
                input_schema: json!({ "type": "object", "properties": {} }),
            },
        ];
        let dts = render_typescript_declarations(&tools, DEFAULT_MAX_DTS_BYTES);
        assert!(dts.contains("declare const ALL_TOOLS: readonly ToolInfo[];"));
        assert!(dts.contains("declare function text("));
        assert!(dts.contains("declare function image("));
        assert!(dts.contains("declare function exit("));
        assert!(dts.contains("declare function store("));
        assert!(dts.contains("declare function load("));
        assert!(dts.contains("readonly read: (args: { path: string; limit?: number; mode?: \"text\" | \"lines\" }) => Promise<unknown>;"));
        assert!(dts.contains("readonly list: (args?: Record<string, never>) => Promise<unknown>;"));

        // Tight byte cap truncates cleanly with closing brace intact.
        let tiny = render_typescript_declarations(&tools, 620);
        assert!(tiny.ends_with("};\n"));
        assert!(tiny.len() <= 620, "len={}", tiny.len());
    }

    #[test]
    fn handles_deeply_nested_schema_without_stack_overflow() {
        let mut schema = json!({ "type": "string" });
        for _ in 0..64 {
            schema = json!({ "type": "array", "items": schema });
        }
        let ts = schema_to_ts(&schema, 0);
        assert!(ts.contains("unknown"));
    }
}
