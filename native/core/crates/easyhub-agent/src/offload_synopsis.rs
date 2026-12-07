//! Deterministic single-pass structural synopsis for oversized tool outputs
//! (zero LLM calls).
//!
//! Design reference: DeerFlow `tool_output_synopsis.py` (MIT), reimplemented
//! clean-room in pure Rust with explicit byte, depth, column, and element caps
//! so pathological inputs (giant dumps, XML entity-expansion payloads, YAML
//! alias bombs, malformed CSV) always fail closed in linear time.

use std::collections::BTreeMap;
use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

// WHY: 5 MB hard cap bounds worst-case CPU/memory on huge offloaded tool dumps
// and prevents parser DoS on multi-megabyte log output.
pub const MAX_SYNOPSIS_INPUT_BYTES: usize = 5_000_000;

// WHY: keeps the rendered synopsis block small enough that offloading always
// strictly shrinks the transcript below `offload::MIN_PART` (2,000 units).
pub const MAX_SYNOPSIS_CHARS: usize = 1_200;

// WHY: caps YAML structural scanning at 500 KB, matching the reference guard.
const MAX_YAML_SCAN_BYTES: usize = 500_000;

// WHY: bounds XML stack depth so deeply nested documents fail closed without
// unbounded allocation.
pub(crate) const MAX_XML_DEPTH: usize = 128;

// WHY: bounds total XML elements scanned in one pass so adversarial tag floods
// terminate in deterministic linear time.
pub(crate) const MAX_XML_ELEMENTS: usize = 100_000;

// WHY: caps per-row column count when probing CSV/TSV delimiters.
const MAX_CSV_COLUMNS: usize = 256;

// WHY: caps single CSV field buffering on unterminated quoted strings.
const MAX_CSV_FIELD_BYTES: usize = 65_536;

const KEY_LIMIT: usize = 12;
const SCALAR_LIMIT: usize = 6;
const LABEL_CHARS: usize = 80;
const PATH_CHARS: usize = 200;
const TABLE_SAMPLE_ROWS: usize = 50;
const TABLE_MIN_DATA_ROWS: usize = 5;
const TABLE_COLUMN_LIMIT: usize = 18;
const TEXT_HEADER_LIMIT: usize = 16;
const CODE_IMPORT_LIMIT: usize = 12;
const CODE_SYMBOL_LIMIT: usize = 24;
const JSON_SHAPE_MAX_DEPTH: usize = 2;
const JSON_STRUCTURE_LIMIT: usize = 12;
const JSON_STRUCTURE_DEPTH: usize = 4;

static CODE_HINT_PATTERNS: LazyLock<[Regex; 3]> = LazyLock::new(|| {
    [
        Regex::new(r#"(?m)^\s*(?:from\s+\S+\s+import\s+|import\s+\S+|#include\s+[<"])"#).expect("valid regex"),
        Regex::new(r"(?m)^\s*(?:class|def|async\s+def|function|async\s+function|export\s+(?:default\s+)?(?:async\s+)?(?:function|class)|interface|func)\s+[A-Za-z_]\w*")
            .expect("valid regex"),
        Regex::new(
            r"(?m)^\s*(?:package\s+[A-Za-z_][\w.]*|use\s+[A-Za-z_][\w:{}*,\s]*;|(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+[A-Za-z_]\w*\s*[<(]|(?:pub(?:\([^)]*\))?\s+)?(?:struct|enum|trait)\s+[A-Za-z_]\w*|public\s+class\s+[A-Za-z_]\w*)",
        )
        .expect("valid regex"),
    ]
});

static CODE_IMPORT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"^(?:from\s+(\S+)\s+import\b|import\s+([^;\s]+)|use\s+([^;\s]+)\s*;|#include\s+([<"][^>"]+[>"]))"#).expect("valid regex"));

static CODE_SYMBOL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(?:(pub(?:\([^)]*\))?\s+(?:async\s+)?fn|async\s+fn|fn|pub(?:\([^)]*\))?\s+(?:struct|enum|trait)|struct|enum|trait|class|def|async\s+def|function|async\s+function|export\s+(?:default\s+)?(?:async\s+)?(?:function|class)|interface|func|public\s+class)\s+([A-Za-z_]\w*))",
    )
    .expect("valid regex")
});

static TABLE_HEADER_IDENT_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9_][A-Za-z0-9_.\-]*$").expect("valid regex"));

static JSON_IDENT_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z_][A-Za-z0-9_]*$").expect("valid regex"));

static MD_HEADER_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^#{1,6}\s+\S").expect("valid regex"));

static CAPS_HEADER_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Z0-9][A-Z0-9\s:_-]{6,}$").expect("valid regex"));

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SynopsisKind {
    Json,
    Csv,
    Tsv,
    Xml,
    Yaml,
    Code,
    Text,
    Binary,
    Oversized,
}

impl SynopsisKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Csv => "csv",
            Self::Tsv => "tsv",
            Self::Xml => "xml",
            Self::Yaml => "yaml",
            Self::Code => "code",
            Self::Text => "text",
            Self::Binary => "binary",
            Self::Oversized => "oversized",
        }
    }
}

/// Deterministic structural preview extracted without an LLM call.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ToolOutputSynopsis {
    pub kind: SynopsisKind,
    pub title: String,
    pub summary: Vec<String>,
    pub structure: Vec<String>,
    pub notable_items: Vec<String>,
}

/// Builds a typed synopsis for `content` using bounded single-pass Rust parsers.
/// Returns `None` only when `content` is empty or whitespace-only.
pub fn build_tool_output_synopsis(content: &str, tool_name: &str) -> Option<ToolOutputSynopsis> {
    let content = content.strip_prefix('\u{FEFF}').unwrap_or(content);
    if content.trim().is_empty() {
        return None;
    }

    if content.len() > MAX_SYNOPSIS_INPUT_BYTES {
        let mb = content.len() as f64 / (1024.0 * 1024.0);
        return Some(ToolOutputSynopsis {
            kind: SynopsisKind::Oversized,
            title: "Oversized output".to_owned(),
            summary: vec![format!("{} bytes ({mb:.1} MB) exceeds the 5 MB parse cap; structured parsing skipped.", content.len())],
            structure: Vec::new(),
            notable_items: Vec::new(),
        });
    }

    if looks_binary(content) {
        return Some(ToolOutputSynopsis {
            kind: SynopsisKind::Binary,
            title: "Binary-like output".to_owned(),
            summary: vec![format!("{} bytes containing non-text control bytes.", content.len())],
            structure: Vec::new(),
            notable_items: Vec::new(),
        });
    }

    let stripped = content.trim();
    if let Some(json) = try_json(stripped) {
        return Some(json);
    }
    if let Some(xml) = try_xml(stripped) {
        return Some(xml);
    }
    if content.contains('\t')
        && let Some(tsv) = try_table(content, b'\t', SynopsisKind::Tsv)
    {
        return Some(tsv);
    }
    if content.contains(',')
        && let Some(csv) = try_table(content, b',', SynopsisKind::Csv)
    {
        return Some(csv);
    }
    if let Some(yaml) = try_yaml(content) {
        return Some(yaml);
    }
    if looks_like_code(content) {
        return Some(summarize_code(content));
    }
    Some(summarize_text(content, tool_name))
}

/// Renders a synopsis into a compact, bounded block suitable for embedding in
/// an offload preview.
pub fn format_synopsis(synopsis: &ToolOutputSynopsis, max_chars: usize) -> String {
    let mut lines = Vec::new();
    lines.push(format!("[synopsis: {} — {}]", synopsis.kind.as_str(), synopsis.title));
    for item in &synopsis.summary {
        lines.push(format!("- {item}"));
    }
    if !synopsis.structure.is_empty() {
        lines.push("Structure:".to_owned());
        for item in &synopsis.structure {
            lines.push(format!("- {item}"));
        }
    }
    if !synopsis.notable_items.is_empty() {
        lines.push("Notable:".to_owned());
        for item in &synopsis.notable_items {
            lines.push(format!("- {item}"));
        }
    }
    let body = lines.join("\n");
    clip_chars(&body, max_chars)
}

fn clip_chars(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let mut cut_at = text.len();
    for (count, (idx, _)) in text.char_indices().enumerate() {
        if count == max_chars {
            cut_at = idx;
            break;
        }
    }
    if cut_at == text.len() {
        return text.to_owned();
    }
    if max_chars <= 3 {
        return text[..cut_at].to_owned();
    }
    let keep = max_chars - 3;
    let prefix_end = text.char_indices().nth(keep).map_or(text.len(), |(idx, _)| idx);
    format!("{}...", &text[..prefix_end])
}

fn one_line(text: &str, limit: usize) -> String {
    let mut collapsed = String::with_capacity(text.len().min(limit.saturating_mul(2)));
    let mut last_ws = true;
    let mut char_count = 0usize;
    for ch in text.chars() {
        if ch.is_whitespace() {
            if !last_ws {
                collapsed.push(' ');
                char_count += 1;
                last_ws = true;
            }
        } else {
            collapsed.push(ch);
            char_count += 1;
            last_ws = false;
            if char_count > limit + 4 {
                break;
            }
        }
    }
    let trimmed = collapsed.trim();
    clip_chars(trimmed, limit)
}

fn looks_binary(content: &str) -> bool {
    let bytes = content.as_bytes();
    let sample_len = bytes.len().min(1_024);
    let sample = &bytes[..sample_len];
    if sample.contains(&0) {
        return true;
    }
    let controls = sample.iter().filter(|&&b| b < 0x20 && !matches!(b, b'\n' | b'\r' | b'\t')).count();
    controls * 20 > sample_len.max(1)
}

// ---------------------------------------------------------------------------
// JSON
// ---------------------------------------------------------------------------

fn json_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn json_short_value(value: &Value) -> String {
    match value {
        Value::String(s) => serde_json::to_string(&clip_chars(s, LABEL_CHARS)).unwrap_or_else(|_| "\"...\"".to_owned()),
        Value::Null => "null".to_owned(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => clip_chars(&n.to_string(), LABEL_CHARS),
        Value::Array(_) => "array".to_owned(),
        Value::Object(_) => "object".to_owned(),
    }
}

fn json_shape(value: &Value, depth: usize) -> String {
    if depth >= JSON_SHAPE_MAX_DEPTH {
        return "...".to_owned();
    }
    match value {
        Value::Object(map) => {
            let keys: Vec<String> = map.keys().take(KEY_LIMIT).map(|k| one_line(k, LABEL_CHARS)).collect();
            if keys.is_empty() { format!("object(keys={})", map.len()) } else { format!("object(keys={}: {})", map.len(), keys.join(", ")) }
        }
        Value::Array(items) => {
            let samples: Vec<String> = items.iter().take(3).map(|item| json_shape(item, depth + 1)).collect();
            if samples.is_empty() { format!("array(len={})", items.len()) } else { format!("array(len={}, first=[{}])", items.len(), samples.join(", ")) }
        }
        other => json_type_name(other).to_owned(),
    }
}

fn json_path(parent: &str, key: &str) -> String {
    let clipped = clip_chars(key, LABEL_CHARS);
    if JSON_IDENT_RE.is_match(&clipped) {
        clip_chars(&format!("{parent}.{clipped}"), PATH_CHARS)
    } else {
        let escaped = serde_json::to_string(&clipped).unwrap_or_else(|_| format!("\"{clipped}\""));
        clip_chars(&format!("{parent}[{escaped}]"), PATH_CHARS)
    }
}

fn json_container_desc(value: &Value) -> String {
    match value {
        Value::Object(map) => {
            let keys: Vec<String> = map.keys().take(KEY_LIMIT).map(|k| one_line(k, LABEL_CHARS)).collect();
            if keys.is_empty() { format!("object keys {}", map.len()) } else { format!("object keys {}; keys {}", map.len(), keys.join(", ")) }
        }
        Value::Array(items) => match items.first() {
            Some(first) => format!("array length {}; first item {}", items.len(), json_type_name(first)),
            None => "array length 0".to_owned(),
        },
        other => json_type_name(other).to_owned(),
    }
}

fn json_container_paths(value: &Value) -> Vec<String> {
    fn walk(node: &Value, current: &str, depth: usize, out: &mut Vec<String>) {
        if out.len() >= JSON_STRUCTURE_LIMIT || depth >= JSON_STRUCTURE_DEPTH {
            return;
        }
        match node {
            Value::Object(map) => {
                for (key, child) in map.iter().take(KEY_LIMIT) {
                    if out.len() >= JSON_STRUCTURE_LIMIT {
                        break;
                    }
                    if matches!(child, Value::Object(_) | Value::Array(_)) {
                        let next = json_path(current, key);
                        out.push(format!("{next}: {}", json_container_desc(child)));
                        walk(child, &next, depth + 1, out);
                    }
                }
            }
            Value::Array(items) => {
                if let Some(first @ (Value::Object(_) | Value::Array(_))) = items.first() {
                    let next = clip_chars(&format!("{current}[]"), PATH_CHARS);
                    walk(first, &next, depth + 1, out);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(value, "$", 0, &mut out);
    out
}

fn json_scalar_examples(value: &Value) -> Vec<String> {
    fn walk(node: &Value, current: &str, depth: usize, out: &mut Vec<String>) {
        if out.len() >= SCALAR_LIMIT || depth >= JSON_STRUCTURE_DEPTH {
            return;
        }
        match node {
            Value::Object(map) => {
                for (key, child) in map.iter().take(KEY_LIMIT) {
                    walk(child, &json_path(current, key), depth + 1, out);
                    if out.len() >= SCALAR_LIMIT {
                        break;
                    }
                }
            }
            Value::Array(items) => {
                for (index, child) in items.iter().take(2).enumerate() {
                    let next = clip_chars(&format!("{current}[{index}]"), PATH_CHARS);
                    walk(child, &next, depth + 1, out);
                    if out.len() >= SCALAR_LIMIT {
                        break;
                    }
                }
            }
            scalar => out.push(format!("{current}: {}", json_short_value(scalar))),
        }
    }
    let mut out = Vec::new();
    walk(value, "$", 0, &mut out);
    out
}

fn try_json(stripped: &str) -> Option<ToolOutputSynopsis> {
    if !stripped.starts_with('{') && !stripped.starts_with('[') {
        return None;
    }
    let mut stream = serde_json::Deserializer::from_str(stripped).into_iter::<Value>();
    let value = stream.next()?.ok()?;
    let trailing = stripped.get(stream.byte_offset()..).map_or(0, |rest| rest.trim().len());

    let mut summary = Vec::new();
    let mut structure = vec![format!("shape: {}", json_shape(&value, 0))];
    structure.extend(json_container_paths(&value));
    let mut notable = json_scalar_examples(&value);

    match &value {
        Value::Object(map) => {
            let keys: Vec<String> = map.keys().take(KEY_LIMIT).map(|k| one_line(k, LABEL_CHARS)).collect();
            summary.push(format!("JSON object with {} top-level keys.", map.len()));
            summary.push(format!("Top-level keys: {}", if keys.is_empty() { "(none)".to_owned() } else { keys.join(", ") }));
        }
        Value::Array(items) => {
            summary.push(format!("JSON array with {} items.", items.len()));
            if let Some(first) = items.first() {
                structure.push(format!("first item type: {}", json_type_name(first)));
            }
        }
        other => summary.push(format!("JSON {}.", json_type_name(other))),
    }

    if trailing > 0 {
        notable.push(format!("Trailing non-JSON bytes after first value: {trailing}"));
    }

    Some(ToolOutputSynopsis { kind: SynopsisKind::Json, title: "JSON output".to_owned(), summary, structure, notable_items: notable })
}

// ---------------------------------------------------------------------------
// XML (shared single-pass structural scanner — zero entity expansion)
// ---------------------------------------------------------------------------

pub(crate) struct XmlSummary {
    pub(crate) root_tag: String,
    pub(crate) root_attr_count: usize,
    pub(crate) total_elements: usize,
    pub(crate) child_counts: BTreeMap<String, usize>,
}

fn is_xml_name_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b == b':' || b >= 0x80
}

fn is_xml_name_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':') || b >= 0x80
}

/// Single-pass XML well-formedness & structure scanner.
///
/// Never expands entities (`&...;` or `<!DOCTYPE ...>`), enforces explicit
/// nesting depth (`MAX_XML_DEPTH`) and element count (`MAX_XML_ELEMENTS`) caps,
/// and rejects unclosed/mismatched tags, unclosed quotes, and trailing root
/// siblings. Shared by both the offload synopsis extractor and the pre-write
/// syntax guard.
pub(crate) fn scan_xml_structure(input: &str) -> Result<XmlSummary, String> {
    let text = input.strip_prefix('\u{FEFF}').unwrap_or(input);
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut stack: Vec<String> = Vec::new();
    let mut root_tag: Option<String> = None;
    let mut root_attr_count = 0usize;
    let mut total_elements = 0usize;
    let mut child_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut root_closed = false;

    while i < len {
        if bytes[i] != b'<' {
            if stack.is_empty() && !bytes[i].is_ascii_whitespace() {
                return Err("unexpected character data outside root XML element".to_owned());
            }
            i += 1;
            continue;
        }

        // Comment: <!-- ... -->
        if bytes.get(i..i + 4) == Some(b"<!--") {
            let Some(rel) = find_bytes(&bytes[i + 4..], b"-->") else {
                return Err("unclosed XML comment".to_owned());
            };
            i += 4 + rel + 3;
            continue;
        }

        // CDATA: <![CDATA[ ... ]]>
        if bytes.get(i..i + 9) == Some(b"<![CDATA[") {
            if stack.is_empty() {
                return Err("CDATA section outside root XML element".to_owned());
            }
            let Some(rel) = find_bytes(&bytes[i + 9..], b"]]>") else {
                return Err("unclosed XML CDATA section".to_owned());
            };
            i += 9 + rel + 3;
            continue;
        }

        // Processing instruction / XML declaration: <? ... ?>
        if bytes.get(i..i + 2) == Some(b"<?") {
            let Some(rel) = find_bytes(&bytes[i + 2..], b"?>") else {
                return Err("unclosed XML processing instruction".to_owned());
            };
            i += 2 + rel + 2;
            continue;
        }

        // DOCTYPE declaration: <!DOCTYPE ... > (only before root; skip safely without expanding entities)
        if bytes.get(i..i + 2) == Some(b"<!") {
            let is_doctype = bytes.get(i..i + 9) == Some(b"<!DOCTYPE") && bytes.get(i + 9).is_some_and(u8::is_ascii_whitespace);
            if !is_doctype || root_tag.is_some() {
                return Err("invalid or misplaced XML declaration".to_owned());
            }
            let mut j = i + 9;
            let mut bracket_depth = 0usize;
            let mut quote: Option<u8> = None;
            let mut closed = false;
            while j < len {
                let b = bytes[j];
                if let Some(q) = quote {
                    if b == q {
                        quote = None;
                    }
                } else {
                    match b {
                        b'"' | b'\'' => quote = Some(b),
                        b'[' => {
                            bracket_depth += 1;
                            if bracket_depth > MAX_XML_DEPTH {
                                return Err(format!("XML declaration nesting exceeds {MAX_XML_DEPTH}"));
                            }
                        }
                        b']' => {
                            bracket_depth = bracket_depth.saturating_sub(1);
                        }
                        b'>' if bracket_depth == 0 => {
                            i = j + 1;
                            closed = true;
                            break;
                        }
                        _ => {}
                    }
                }
                j += 1;
            }
            if !closed {
                return Err("unclosed XML declaration".to_owned());
            }
            continue;
        }

        // Closing tag: </name>
        if bytes.get(i..i + 2) == Some(b"</") {
            let mut j = i + 2;
            let name_start = j;
            if j >= len || !is_xml_name_start(bytes[j]) {
                return Err("invalid XML closing tag name".to_owned());
            }
            while j < len && is_xml_name_char(bytes[j]) {
                j += 1;
            }
            let close_name = &text[name_start..j];
            while j < len && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j >= len || bytes[j] != b'>' {
                return Err(format!("malformed closing tag </{close_name}>"));
            }
            let Some(expected) = stack.pop() else {
                return Err(format!("unexpected closing tag </{close_name}> with no open element"));
            };
            if expected != close_name {
                return Err(format!("mismatched closing tag </{close_name}> (expected </{expected}>)"));
            }
            if stack.is_empty() {
                root_closed = true;
            }
            i = j + 1;
            continue;
        }

        // Opening or self-closing tag: <name attr="val" ... [/]>
        if root_closed {
            return Err("multiple root XML elements".to_owned());
        }
        let mut j = i + 1;
        let name_start = j;
        if j >= len || !is_xml_name_start(bytes[j]) {
            return Err("invalid XML tag name".to_owned());
        }
        while j < len && is_xml_name_char(bytes[j]) {
            j += 1;
        }
        let tag_name = &text[name_start..j];

        // Parse attributes strictly (whitespace required before each attribute, no duplicates).
        let mut attr_count = 0usize;
        let mut seen_attrs: HashSet<&str> = HashSet::new();
        let mut self_closing = false;
        let mut tag_closed = false;
        while j < len {
            let ws_start = j;
            while j < len && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            let had_ws = j > ws_start;
            if j >= len {
                break;
            }
            if bytes[j] == b'>' {
                j += 1;
                tag_closed = true;
                break;
            }
            if bytes.get(j..j + 2) == Some(b"/>") {
                j += 2;
                self_closing = true;
                tag_closed = true;
                break;
            }
            if !had_ws {
                return Err(format!("missing whitespace before attribute in <{tag_name}>"));
            }
            if !is_xml_name_start(bytes[j]) {
                return Err(format!("invalid attribute name in <{tag_name}>"));
            }
            let attr_start = j;
            while j < len && is_xml_name_char(bytes[j]) {
                j += 1;
            }
            let attr_name = &text[attr_start..j];
            if !seen_attrs.insert(attr_name) {
                return Err(format!("duplicate attribute '{attr_name}' in <{tag_name}>"));
            }
            while j < len && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j >= len || bytes[j] != b'=' {
                return Err(format!("missing '=' after attribute in <{tag_name}>"));
            }
            j += 1;
            while j < len && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j >= len || !matches!(bytes[j], b'"' | b'\'') {
                return Err(format!("unquoted attribute value in <{tag_name}>"));
            }
            let quote = bytes[j];
            j += 1;
            let mut value_closed = false;
            while j < len {
                if bytes[j] == b'<' {
                    return Err(format!("unescaped '<' in attribute value of <{tag_name}>"));
                }
                if bytes[j] == quote {
                    j += 1;
                    value_closed = true;
                    break;
                }
                j += 1;
            }
            if !value_closed {
                return Err(format!("unclosed attribute quote in <{tag_name}>"));
            }
            attr_count += 1;
        }
        if !tag_closed {
            return Err(format!("unclosed start tag <{tag_name}>"));
        }

        total_elements += 1;
        if total_elements > MAX_XML_ELEMENTS {
            return Err(format!("XML element count exceeds {MAX_XML_ELEMENTS}"));
        }

        if root_tag.is_none() {
            root_tag = Some(tag_name.to_owned());
            root_attr_count = attr_count;
        } else if stack.len() == 1 {
            *child_counts.entry(tag_name.to_owned()).or_insert(0) += 1;
        }

        if self_closing {
            if stack.is_empty() {
                root_closed = true;
            }
        } else {
            if stack.len() >= MAX_XML_DEPTH {
                return Err(format!("XML nesting depth exceeds {MAX_XML_DEPTH}"));
            }
            stack.push(tag_name.to_owned());
        }
        i = j;
    }

    if let Some(open) = stack.last() {
        return Err(format!("unclosed XML element <{open}>"));
    }
    let Some(root_tag) = root_tag else {
        return Err("no root XML element found".to_owned());
    };
    Ok(XmlSummary { root_tag, root_attr_count, total_elements, child_counts })
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn try_xml(stripped: &str) -> Option<ToolOutputSynopsis> {
    if !stripped.starts_with('<') {
        return None;
    }
    let parsed = scan_xml_structure(stripped).ok()?;
    let mut counts: Vec<(&String, &usize)> = parsed.child_counts.iter().collect();
    counts.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));

    let mut structure = vec![
        format!("root tag: {}", one_line(&parsed.root_tag, LABEL_CHARS)),
        format!("root attributes: {}", parsed.root_attr_count),
        format!("total elements: {}", parsed.total_elements),
    ];
    for (tag, count) in counts.into_iter().take(KEY_LIMIT) {
        structure.push(format!("{}: {count}", one_line(tag, LABEL_CHARS)));
    }
    Some(ToolOutputSynopsis {
        kind: SynopsisKind::Xml,
        title: "XML output".to_owned(),
        summary: vec![format!("XML document with root tag <{}> ({} elements).", one_line(&parsed.root_tag, LABEL_CHARS), parsed.total_elements)],
        structure,
        notable_items: Vec::new(),
    })
}

// ---------------------------------------------------------------------------
// CSV / TSV (single-pass RFC-4180 scanner)
// ---------------------------------------------------------------------------

enum CsvParseError {
    Malformed,
    LimitExceeded,
}

fn parse_delimited_sample(content: &str, delimiter: u8, max_rows: usize) -> Result<(Vec<Vec<String>>, usize), CsvParseError> {
    let bytes = content.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut rows: Vec<Vec<String>> = Vec::new();

    while i < len && rows.len() < max_rows {
        let mut row: Vec<String> = Vec::new();
        let mut field = Vec::new();
        let mut in_quotes = false;
        let mut field_started = false;
        let mut after_quote = false;

        loop {
            if i >= len {
                if in_quotes {
                    return Err(CsvParseError::Malformed);
                }
                row.push(String::from_utf8_lossy(&field).into_owned());
                break;
            }
            let b = bytes[i];
            if in_quotes {
                if b == b'"' {
                    if bytes.get(i + 1) == Some(&b'"') {
                        if field.len() >= MAX_CSV_FIELD_BYTES {
                            return Err(CsvParseError::LimitExceeded);
                        }
                        field.push(b'"');
                        i += 2;
                    } else {
                        in_quotes = false;
                        after_quote = true;
                        i += 1;
                    }
                } else {
                    if field.len() >= MAX_CSV_FIELD_BYTES {
                        return Err(CsvParseError::LimitExceeded);
                    }
                    field.push(b);
                    i += 1;
                }
            } else if b == b'"' && !field_started {
                in_quotes = true;
                field_started = true;
                i += 1;
            } else if b == delimiter {
                if row.len() + 1 >= MAX_CSV_COLUMNS {
                    return Err(CsvParseError::LimitExceeded);
                }
                row.push(String::from_utf8_lossy(&field).into_owned());
                field.clear();
                field_started = false;
                after_quote = false;
                i += 1;
            } else if b == b'\r' || b == b'\n' {
                row.push(String::from_utf8_lossy(&field).into_owned());
                if b == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
                    i += 2;
                } else {
                    i += 1;
                }
                break;
            } else if after_quote {
                return Err(CsvParseError::Malformed);
            } else {
                if field.len() >= MAX_CSV_FIELD_BYTES {
                    return Err(CsvParseError::LimitExceeded);
                }
                field.push(b);
                field_started = true;
                i += 1;
            }
        }
        if row.iter().any(|cell| !cell.trim().is_empty()) {
            rows.push(row);
        }
    }

    Ok((rows, i))
}

fn count_remaining_delimited_rows(rest: &[u8], delimiter: u8) -> Result<usize, CsvParseError> {
    let mut count = 0usize;
    let mut i = 0usize;
    let len = rest.len();
    let mut in_quotes = false;
    let mut field_started = false;
    let mut after_quote = false;
    let mut row_has_non_ws = false;

    while i < len {
        let b = rest[i];
        if in_quotes {
            if b == b'"' {
                if rest.get(i + 1) == Some(&b'"') {
                    row_has_non_ws = true;
                    i += 2;
                } else {
                    in_quotes = false;
                    after_quote = true;
                    i += 1;
                }
            } else {
                if !b.is_ascii_whitespace() {
                    row_has_non_ws = true;
                }
                i += 1;
            }
        } else if b == b'"' && !field_started {
            in_quotes = true;
            field_started = true;
            i += 1;
        } else if b == delimiter {
            field_started = false;
            after_quote = false;
            i += 1;
        } else if b == b'\r' || b == b'\n' {
            if row_has_non_ws {
                count += 1;
            }
            row_has_non_ws = false;
            field_started = false;
            after_quote = false;
            if b == b'\r' && rest.get(i + 1) == Some(&b'\n') {
                i += 2;
            } else {
                i += 1;
            }
        } else if after_quote {
            return Err(CsvParseError::Malformed);
        } else {
            if !b.is_ascii_whitespace() {
                row_has_non_ws = true;
            }
            field_started = true;
            i += 1;
        }
    }
    if in_quotes {
        return Err(CsvParseError::Malformed);
    }
    if row_has_non_ws {
        count += 1;
    }
    Ok(count)
}

fn try_table(content: &str, delimiter: u8, kind: SynopsisKind) -> Option<ToolOutputSynopsis> {
    let (rows, offset) = parse_delimited_sample(content, delimiter, TABLE_SAMPLE_ROWS).ok()?;
    if rows.len() < 2 || rows[0].len() < 2 {
        return None;
    }

    let width = rows[0].len();
    let consistent = rows.iter().skip(1).take(10).filter(|row| row.len() == width).count();
    if consistent < TABLE_MIN_DATA_ROWS {
        return None;
    }

    let raw_header = &rows[0];
    if raw_header.iter().any(|cell| cell.starts_with([' ', '\t']) || !TABLE_HEADER_IDENT_RE.is_match(cell.trim())) {
        return None;
    }

    let columns: Vec<String> = raw_header
        .iter()
        .enumerate()
        .map(|(idx, cell)| {
            let trimmed = cell.trim();
            if trimmed.is_empty() { format!("column_{}", idx + 1) } else { trimmed.to_owned() }
        })
        .collect();

    let remaining_rows = count_remaining_delimited_rows(&content.as_bytes()[offset..], delimiter).ok();
    let row_count_text = match remaining_rows {
        Some(extra) => rows.len().saturating_add(extra).saturating_sub(1).to_string(),
        None => format!("at least {}", rows.len().saturating_sub(1)),
    };

    let first_data_pairs: Vec<String> =
        columns.iter().zip(rows[1].iter()).take(TABLE_COLUMN_LIMIT).map(|(col, cell)| format!("{col}={}", one_line(cell, LABEL_CHARS))).collect();

    let (title, label) = match kind {
        SynopsisKind::Csv => ("CSV table output", "CSV"),
        SynopsisKind::Tsv => ("TSV table output", "TSV"),
        _ => return None,
    };

    let shown_cols: Vec<&str> = columns.iter().take(TABLE_COLUMN_LIMIT).map(String::as_str).collect();
    Some(ToolOutputSynopsis {
        kind,
        title: title.to_owned(),
        summary: vec![format!("{label} table with {row_count_text} data rows and {width} columns.")],
        structure: vec![
            format!("columns: {}", shown_cols.join(", ")),
            format!("first data row: {}", if first_data_pairs.is_empty() { "(none)".to_owned() } else { first_data_pairs.join(" | ") }),
        ],
        notable_items: Vec::new(),
    })
}

// ---------------------------------------------------------------------------
// YAML (single-pass structural scanner — zero alias expansion)
// ---------------------------------------------------------------------------

fn yaml_key_split(trimmed: &str) -> Option<(&str, &str)> {
    if let Some(quote) = trimmed.as_bytes().first().copied().filter(|&b| b == b'"' || b == b'\'') {
        let rest = &trimmed[1..];
        let mut escaped = false;
        let mut end_quote = None;
        for (idx, b) in rest.bytes().enumerate() {
            if quote == b'"' && escaped {
                escaped = false;
                continue;
            }
            if quote == b'"' && b == b'\\' {
                escaped = true;
                continue;
            }
            if b == quote {
                end_quote = Some(idx);
                break;
            }
        }
        let end = end_quote?;
        let key = &rest[..end];
        if key.is_empty() {
            return None;
        }
        let after_quote = &rest[end + 1..];
        let after_colon = after_quote.strip_prefix(':')?;
        if !after_colon.is_empty() && !after_colon.starts_with(' ') && !after_colon.starts_with('\t') {
            return None;
        }
        return Some((key, after_colon.trim()));
    }
    let colon = trimmed.find(':')?;
    let key = &trimmed[..colon];
    if key.is_empty() {
        return None;
    }
    let mut chars = key.chars();
    let first = chars.next()?;
    if !(first.is_ascii_alphabetic() || first == '_') {
        return None;
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')) {
        return None;
    }
    let after = &trimmed[colon + 1..];
    if !after.is_empty() && !after.starts_with(' ') && !after.starts_with('\t') {
        return None;
    }
    Some((key, after.trim()))
}

fn looks_yaml(content: &str) -> bool {
    let stripped = content.trim_start();
    if stripped.starts_with("---\n") || stripped.starts_with("---\r\n") || stripped == "---" {
        return true;
    }
    if looks_like_code(content) {
        return false;
    }
    let mut key_like = 0usize;
    for line in content.lines().take(80) {
        let trimmed = line.trim();
        let Some((key, val)) = yaml_key_split(trimmed) else {
            continue;
        };
        if val.is_empty() {
            key_like += 1;
        } else {
            // Reject uppercase log prefixes like "INFO: starting service".
            if key.chars().all(|c| c.is_ascii_uppercase()) && !key.contains('_') {
                continue;
            }
            key_like += 1;
        }
        if key_like >= 3 {
            return true;
        }
    }
    false
}

fn strip_yaml_anchor_or_tag(mut val: &str) -> &str {
    loop {
        let trimmed = val.trim_start();
        if (trimmed.starts_with('&') || trimmed.starts_with('!'))
            && let Some(ws) = trimmed.find(char::is_whitespace)
        {
            val = &trimmed[ws..];
            continue;
        }
        return trimmed;
    }
}

fn strip_yaml_inline_comment(val: &str) -> &str {
    let bytes = val.as_bytes();
    let mut quote: Option<u8> = None;
    let mut escaped = false;
    for (idx, &b) in bytes.iter().enumerate() {
        if let Some(q) = quote {
            if q == b'"' && escaped {
                escaped = false;
                continue;
            }
            if q == b'"' && b == b'\\' {
                escaped = true;
                continue;
            }
            if b == q {
                quote = None;
            }
        } else if b == b'"' || b == b'\'' {
            quote = Some(b);
        } else if b == b'#' && (idx == 0 || bytes[idx - 1] == b' ' || bytes[idx - 1] == b'\t') {
            return val[..idx].trim_end();
        }
    }
    val.trim_end()
}

fn infer_yaml_inline_kind(val: &str) -> &'static str {
    let v = strip_yaml_inline_comment(strip_yaml_anchor_or_tag(val)).trim();
    if v.is_empty() {
        return "null";
    }
    if v.starts_with('{') {
        return "object";
    }
    if v.starts_with('[') {
        return "array";
    }
    if matches!(v, "true" | "false" | "True" | "False" | "TRUE" | "FALSE") {
        return "boolean";
    }
    if matches!(v, "null" | "Null" | "NULL" | "~") {
        return "null";
    }
    if v.parse::<i64>().is_ok() || v.parse::<f64>().is_ok() {
        return "number";
    }
    "string"
}

fn try_yaml(content: &str) -> Option<ToolOutputSynopsis> {
    if content.len() > MAX_YAML_SCAN_BYTES || !looks_yaml(content) {
        return None;
    }

    let lines: Vec<&str> = content.lines().collect();
    let mut base_indent: Option<usize> = None;
    let mut seq_items = 0usize;
    let mut first_seq_kind: Option<&'static str> = None;
    let mut top_keys: Vec<(String, &'static str)> = Vec::new();
    let mut total_keys = 0usize;
    let mut non_string_children = 0usize;
    let mut idx = 0usize;

    while idx < lines.len() {
        let line = lines[idx];
        let trimmed = line.trim();
        idx += 1;
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed == "---" || trimmed == "..." {
            continue;
        }
        // Reject tabs in leading indentation (invalid YAML indentation).
        let indent_bytes = line.len() - line.trim_start_matches(' ').len();
        if line[indent_bytes..].starts_with('\t') {
            return None;
        }
        let base = *base_indent.get_or_insert(indent_bytes);
        if indent_bytes != base {
            continue;
        }

        if let Some(rest) = trimmed.strip_prefix("- ") {
            seq_items += 1;
            if first_seq_kind.is_none() {
                first_seq_kind = Some(if yaml_key_split(rest.trim()).is_some() { "object" } else { infer_yaml_inline_kind(rest) });
            }
            continue;
        }
        if trimmed == "-" {
            seq_items += 1;
            if first_seq_kind.is_none() {
                first_seq_kind = Some("object");
            }
            continue;
        }

        let (key, val) = yaml_key_split(trimmed)?;
        let val_no_comment = strip_yaml_inline_comment(val).trim();
        let child_kind = if val_no_comment.is_empty() {
            // Peek next non-empty, non-comment line to determine nested kind.
            // YAML permits sequences under a mapping key at either greater or
            // equal indentation (`ports:\n- 8080`).
            let mut next_kind = "null";
            for &next_line in &lines[idx..] {
                let nt = next_line.trim();
                if nt.is_empty() || nt.starts_with('#') {
                    continue;
                }
                let next_indent = next_line.len() - next_line.trim_start_matches(' ').len();
                if next_indent >= base && (nt.starts_with("- ") || nt == "-") {
                    next_kind = "array";
                } else if next_indent > base {
                    if yaml_key_split(nt).is_some() {
                        next_kind = "object";
                    } else {
                        next_kind = "string";
                    }
                }
                break;
            }
            next_kind
        } else if matches!(val_no_comment, "|" | ">" | "|-" | ">-" | "|+" | ">+") {
            "string"
        } else {
            infer_yaml_inline_kind(val_no_comment)
        };

        total_keys += 1;
        if child_kind != "string" {
            non_string_children += 1;
        }
        if top_keys.len() < KEY_LIMIT {
            top_keys.push((key.to_owned(), child_kind));
        }
    }

    if seq_items > 0 && total_keys == 0 {
        let mut structure = Vec::new();
        if let Some(kind) = first_seq_kind {
            structure.push(format!("first item type: {kind}"));
        }
        return Some(ToolOutputSynopsis {
            kind: SynopsisKind::Yaml,
            title: "YAML output".to_owned(),
            summary: vec![format!("YAML sequence with {seq_items} items.")],
            structure,
            notable_items: Vec::new(),
        });
    }

    // Refuse flat all-string mappings so log dumps and tracebacks stay text.
    if total_keys == 0 || non_string_children == 0 {
        return None;
    }

    let key_names: Vec<&str> = top_keys.iter().map(|(k, _)| k.as_str()).collect();
    let structure: Vec<String> = top_keys.iter().map(|(k, kind)| format!("{k}: {kind}")).collect();
    Some(ToolOutputSynopsis {
        kind: SynopsisKind::Yaml,
        title: "YAML output".to_owned(),
        summary: vec![format!("YAML mapping with {total_keys} top-level keys."), format!("Top-level keys: {}", key_names.join(", "))],
        structure,
        notable_items: Vec::new(),
    })
}

// ---------------------------------------------------------------------------
// Source Code
// ---------------------------------------------------------------------------

fn looks_like_code(content: &str) -> bool {
    CODE_HINT_PATTERNS.iter().any(|re| re.is_match(content))
}

fn summarize_code(content: &str) -> ToolOutputSynopsis {
    let mut line_count = 0usize;
    let mut imports: Vec<String> = Vec::new();
    let mut symbols: Vec<String> = Vec::new();
    let mut seen_imports: HashSet<String> = HashSet::new();

    for line in content.lines() {
        line_count += 1;
        let stripped = line.trim();
        if stripped.is_empty() {
            continue;
        }
        if imports.len() < CODE_IMPORT_LIMIT
            && let Some(caps) = CODE_IMPORT_RE.captures(stripped)
            && let Some(m) = caps.get(1).or_else(|| caps.get(2)).or_else(|| caps.get(3)).or_else(|| caps.get(4))
        {
            let target = one_line(m.as_str(), LABEL_CHARS);
            if seen_imports.insert(target.clone()) {
                imports.push(target);
            }
            continue;
        }
        if symbols.len() < CODE_SYMBOL_LIMIT
            && let Some(caps) = CODE_SYMBOL_RE.captures(stripped)
            && let (Some(kind), Some(name)) = (caps.get(1), caps.get(2))
        {
            symbols.push(one_line(&format!("{} {}", kind.as_str(), name.as_str()), 120));
        }
    }

    let mut structure = vec![format!("line count: {line_count}")];
    if !imports.is_empty() {
        structure.push(format!("imports: {}", imports.join(", ")));
    }
    ToolOutputSynopsis {
        kind: SynopsisKind::Code,
        title: "Code output".to_owned(),
        summary: vec![format!("Source code with {line_count} lines ({} imports, {} symbols detected).", imports.len(), symbols.len())],
        structure,
        notable_items: symbols,
    }
}

// ---------------------------------------------------------------------------
// Text fallback
// ---------------------------------------------------------------------------

fn summarize_text(content: &str, tool_name: &str) -> ToolOutputSynopsis {
    let mut line_count = 0usize;
    let mut word_count = 0usize;
    let mut headers: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    for line in content.lines() {
        line_count += 1;
        word_count += line.split_whitespace().count();
        if headers.len() >= TEXT_HEADER_LIMIT {
            continue;
        }
        let stripped = line.trim();
        if stripped.is_empty() {
            continue;
        }
        if MD_HEADER_RE.is_match(stripped) || CAPS_HEADER_RE.is_match(stripped) {
            let header = one_line(stripped, LABEL_CHARS);
            if seen.insert(header.clone()) {
                headers.push(header);
            }
        }
    }

    let tool_hint = if tool_name.is_empty() { String::new() } else { format!(" from {}", one_line(tool_name, 40)) };
    let mut summary = vec![format!("Text output{tool_hint}: {} chars, {word_count} words, {line_count} lines.", content.chars().count())];
    if !headers.is_empty() {
        summary.push(format!("Section headers: {}", headers.join(" | ")));
    }

    ToolOutputSynopsis { kind: SynopsisKind::Text, title: "Text output".to_owned(), summary, structure: Vec::new(), notable_items: Vec::new() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summarizes_json_object_and_array_with_two_level_shape() {
        let input = serde_json::json!({
            "status": "ok",
            "total": 42,
            "items": [
                { "id": 1, "name": "alpha", "nested": { "flag": true } },
                { "id": 2, "name": "beta" }
            ],
            "meta": { "page": 1 }
        })
        .to_string();
        let syn = build_tool_output_synopsis(&input, "web_fetch").expect("json synopsis");
        assert_eq!(syn.kind, SynopsisKind::Json);
        assert!(syn.summary.iter().any(|s| s.contains("4 top-level keys")));
        assert!(syn.structure.iter().any(|s| s.contains("shape: object(keys=4: status, total, items, meta)")));
        assert!(syn.structure.iter().any(|s| s.contains("$.items: array length 2; first item object")));
        assert!(syn.notable_items.iter().any(|s| s.contains("$.status: \"ok\"")));
    }

    #[test]
    fn summarizes_csv_and_tsv_with_quoted_multiline_cells() {
        let mut csv = String::from("id,name,notes\n");
        for i in 1..=8 {
            csv.push_str(&format!("{i},\"item, {i}\",\"line1\nline2\"\n"));
        }
        let syn = build_tool_output_synopsis(&csv, "shell").expect("csv synopsis");
        assert_eq!(syn.kind, SynopsisKind::Csv);
        assert!(syn.summary[0].contains("8 data rows and 3 columns"), "{:?}", syn.summary);
        assert!(syn.structure[0].contains("columns: id, name, notes"));
        assert!(syn.structure[1].contains("name=item, 1"));

        let mut tsv = String::from("col_a\tcol_b\n");
        for i in 1..=6 {
            tsv.push_str(&format!("v{i}\t{i}\n"));
        }
        let syn = build_tool_output_synopsis(&tsv, "shell").expect("tsv synopsis");
        assert_eq!(syn.kind, SynopsisKind::Tsv);
        assert!(syn.summary[0].contains("6 data rows and 2 columns"));
    }

    #[test]
    fn summarizes_xml_without_expanding_entities_and_caps_depth() {
        let xml = r#"<?xml version="1.0"?>
<!DOCTYPE lolz [
  <!ENTITY lol "lol">
  <!ENTITY lol2 "&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;">
]>
<catalog version="1">
  <item id="1">&lol2;</item>
  <item id="2">b</item>
  <meta/>
</catalog>"#;
        let syn = build_tool_output_synopsis(xml, "fetch").expect("xml synopsis");
        assert_eq!(syn.kind, SynopsisKind::Xml);
        assert!(syn.summary[0].contains("root tag <catalog>"));
        assert!(syn.structure.iter().any(|s| s == "item: 2"));
        assert!(syn.structure.iter().any(|s| s == "meta: 1"));

        // Adversarial deeply nested XML fails closed to text fallback.
        let deep = format!("{}x{}", "<a>".repeat(MAX_XML_DEPTH + 10), "</a>".repeat(MAX_XML_DEPTH + 10));
        assert!(scan_xml_structure(&deep).is_err());
        let syn = build_tool_output_synopsis(&deep, "fetch").expect("fallback");
        assert_ne!(syn.kind, SynopsisKind::Xml);
    }

    #[test]
    fn summarizes_yaml_and_rejects_flat_logs_and_alias_bombs_safely() {
        let yaml = "---\nservice: api\nreplicas: 3\nports:\n  - 8080\n  - 8443\nenv:\n  mode: prod\n";
        let syn = build_tool_output_synopsis(yaml, "read").expect("yaml synopsis");
        assert_eq!(syn.kind, SynopsisKind::Yaml);
        assert!(syn.summary[0].contains("4 top-level keys"));
        assert!(syn.structure.iter().any(|s| s == "ports: array"));
        assert!(syn.structure.iter().any(|s| s == "env: object"));

        // Plain log lines with uppercase prefixes must not be misclassified as YAML.
        let logs = "INFO: starting server\nWARN: slow query\nERROR: timeout\nINFO: done\n";
        let syn = build_tool_output_synopsis(logs, "shell").expect("text synopsis");
        assert_eq!(syn.kind, SynopsisKind::Text);

        // YAML alias bomb executes in linear time without expanding aliases.
        let bomb = "a: &a [\"x\", \"x\"]\nb: &b [*a, *a, *a, *a]\nc: &c [*b, *b, *b, *b]\n";
        let syn = build_tool_output_synopsis(bomb, "read").expect("bounded yaml");
        assert_eq!(syn.kind, SynopsisKind::Yaml);
    }

    #[test]
    fn summarizes_code_imports_and_symbols() {
        let code = "use std::collections::HashMap;\nuse crate::limits::TurnLimits;\n\npub struct Budget {\n    cap: u64,\n}\n\npub fn check_budget(b: &Budget) -> bool {\n    b.cap > 0\n}\n";
        let syn = build_tool_output_synopsis(code, "grep").expect("code synopsis");
        assert_eq!(syn.kind, SynopsisKind::Code);
        assert!(syn.structure.iter().any(|s| s.contains("std::collections::HashMap")));
        assert!(syn.notable_items.iter().any(|s| s.contains("pub struct Budget")));
        assert!(syn.notable_items.iter().any(|s| s.contains("pub fn check_budget")));
    }

    #[test]
    fn skips_parsing_above_five_mb_hard_cap_and_detects_binary() {
        let huge = "a".repeat(MAX_SYNOPSIS_INPUT_BYTES + 1);
        let syn = build_tool_output_synopsis(&huge, "shell").expect("oversized synopsis");
        assert_eq!(syn.kind, SynopsisKind::Oversized);

        let bin = "header\0\x01\x02\x03binary";
        let syn = build_tool_output_synopsis(bin, "shell").expect("binary synopsis");
        assert_eq!(syn.kind, SynopsisKind::Binary);
    }

    #[test]
    fn handles_utf8_bom_strict_xml_yaml_comments_zero_indent_seq_and_tiny_clip() {
        // UTF-8 BOM stripped cleanly for JSON and CSV.
        let bom_json = "\u{FEFF}{\"ok\": true, \"items\": [1, 2]}";
        assert_eq!(build_tool_output_synopsis(bom_json, "fetch").expect("bom json").kind, SynopsisKind::Json);

        let mut bom_csv = String::from("\u{FEFF}id,name\n");
        for i in 1..=6 {
            bom_csv.push_str(&format!("{i},row{i}\n"));
        }
        let csv_syn = build_tool_output_synopsis(&bom_csv, "read").expect("bom csv");
        assert_eq!(csv_syn.kind, SynopsisKind::Csv);
        assert!(csv_syn.structure[0].contains("columns: id, name"), "{:?}", csv_syn.structure);

        // Strict XML: reject bogus declarations, missing attr whitespace, duplicate attrs; allow Unicode tags.
        assert!(scan_xml_structure("<root><!- broken --></root>").is_err());
        assert!(scan_xml_structure("<root><!DOCTYPE x></root>").is_err());
        assert!(scan_xml_structure("<root a=\"1\"b=\"2\"/>").is_err());
        assert!(scan_xml_structure("<root a=\"1\" a=\"2\"/>").is_err());
        let uni = scan_xml_structure("<항목 이름=\"값\"><자식/></항목>").expect("unicode xml");
        assert_eq!(uni.root_tag, "항목");
        assert_eq!(uni.root_attr_count, 1);

        // YAML inline comments, zero-indent sequence under mapping key, and quoted keys.
        let yaml = "replicas: 3 # prod\nenabled: true # flag\nports:\n- 8080\n- 8443\n\"/v1/health\":\n  ok: true\n";
        let yaml_syn = build_tool_output_synopsis(yaml, "read").expect("yaml with comments");
        assert_eq!(yaml_syn.kind, SynopsisKind::Yaml);
        assert!(yaml_syn.structure.iter().any(|s| s == "replicas: number"), "{:?}", yaml_syn.structure);
        assert!(yaml_syn.structure.iter().any(|s| s == "enabled: boolean"), "{:?}", yaml_syn.structure);
        assert!(yaml_syn.structure.iter().any(|s| s == "ports: array"), "{:?}", yaml_syn.structure);
        assert!(yaml_syn.structure.iter().any(|s| s == "/v1/health: object"), "{:?}", yaml_syn.structure);

        // clip_chars never exceeds max_chars even for tiny limits <= 3.
        assert_eq!(clip_chars("abcdef", 0), "");
        assert_eq!(clip_chars("abcdef", 2), "ab");
        assert_eq!(clip_chars("abcdef", 3), "abc");
        assert_eq!(clip_chars("abcdef", 4), "a...");
    }
}
