//! Bounded `quick-xml` parser and structure-preserving editor for KS X 6101 `.hwpx` XML parts.
//! Enforces strict byte and nesting-depth caps and fails closed on hostile or malformed inputs.

use quick_xml::Reader;
use quick_xml::Writer;
use quick_xml::events::{BytesText, Event};

// WHY: caps XML nesting depth to prevent stack/heap abuse on deeply nested untrusted `.hwpx` sections.
pub const MAX_HWPX_XML_DEPTH: usize = 128;
// WHY: caps single XML part length parsed into memory.
pub const MAX_HWPX_XML_BYTES: usize = 32 * 1024 * 1024;
// WHY: caps number of XML events scanned in a single part to prevent billion-event DoS.
const MAX_HWPX_XML_EVENTS: usize = 500_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HwpxXmlError {
    LimitExceeded(String),
    Malformed(String),
}

impl std::fmt::Display for HwpxXmlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::LimitExceeded(msg) | Self::Malformed(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for HwpxXmlError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HwpxParagraph {
    pub text: String,
    /// Outline level 1..=10 (preserving levels 8–10 as well as 1–7), `None` for body paragraphs.
    pub outline_level: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HwpxTable {
    pub rows: Vec<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HwpxField {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HwpxSectionContent {
    pub paragraphs: Vec<HwpxParagraph>,
    pub tables: Vec<HwpxTable>,
    pub fields: Vec<HwpxField>,
}

fn local_name(bytes: &[u8]) -> &[u8] {
    match bytes.iter().rposition(|&b| b == b':') {
        Some(pos) => &bytes[pos + 1..],
        None => bytes,
    }
}

/// Checks `META-INF/manifest.xml` for OCF/HWPX encryption or DRM entries.
pub fn is_hwpx_encrypted_manifest(xml: &[u8]) -> Result<bool, HwpxXmlError> {
    if xml.len() > MAX_HWPX_XML_BYTES {
        return Err(HwpxXmlError::LimitExceeded("manifest.xml exceeds maximum XML byte limit".to_owned()));
    }
    let mut reader = Reader::from_reader(xml);
    let mut buf = Vec::new();
    let mut depth = 0usize;
    let mut events = 0usize;
    loop {
        events += 1;
        if events > MAX_HWPX_XML_EVENTS {
            return Err(HwpxXmlError::LimitExceeded("manifest.xml exceeds maximum XML event count".to_owned()));
        }
        buf.clear();
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                depth += 1;
                if depth > MAX_HWPX_XML_DEPTH {
                    return Err(HwpxXmlError::LimitExceeded("manifest.xml exceeds maximum XML nesting depth".to_owned()));
                }
                let raw_name = e.name();
                let name = local_name(raw_name.as_ref());
                if name.eq_ignore_ascii_case(b"encryption-data") || name.eq_ignore_ascii_case(b"algorithm") || name.eq_ignore_ascii_case(b"key-derivation") {
                    return Ok(true);
                }
            }
            Ok(Event::Empty(e)) => {
                let raw_name = e.name();
                let name = local_name(raw_name.as_ref());
                if name.eq_ignore_ascii_case(b"encryption-data") || name.eq_ignore_ascii_case(b"algorithm") || name.eq_ignore_ascii_case(b"key-derivation") {
                    return Ok(true);
                }
            }
            Ok(Event::End(_)) => {
                depth = depth.saturating_sub(1);
            }
            Ok(Event::Eof) => return Ok(false),
            Ok(_) => {}
            Err(err) => return Err(HwpxXmlError::Malformed(format!("malformed manifest.xml: {err}"))),
        }
    }
}

/// Parses outline levels (`paraPr id -> outline level 1..=10`, including levels 8–10) from `Contents/header.xml`.
pub fn parse_header_outline_levels(xml: &[u8]) -> Result<std::collections::HashMap<String, u8>, HwpxXmlError> {
    if xml.len() > MAX_HWPX_XML_BYTES {
        return Err(HwpxXmlError::LimitExceeded("header.xml exceeds maximum XML byte limit".to_owned()));
    }
    let mut reader = Reader::from_reader(xml);
    let mut buf = Vec::new();
    let mut depth = 0usize;
    let mut events = 0usize;
    let mut map = std::collections::HashMap::new();
    let mut current_para_pr_id: Option<String> = None;

    loop {
        events += 1;
        if events > MAX_HWPX_XML_EVENTS {
            return Err(HwpxXmlError::LimitExceeded("header.xml exceeds maximum XML event count".to_owned()));
        }
        buf.clear();
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                depth += 1;
                if depth > MAX_HWPX_XML_DEPTH {
                    return Err(HwpxXmlError::LimitExceeded("header.xml exceeds maximum XML nesting depth".to_owned()));
                }
                let raw_name = e.name();
                let lname = local_name(raw_name.as_ref());
                if lname == b"paraPr" {
                    current_para_pr_id = attr_str(&e, b"id");
                } else if lname == b"heading"
                    && let Some(pr_id) = &current_para_pr_id
                    && attr_str(&e, b"type").as_deref() == Some("OUTLINE")
                    && let Some(lvl) = attr_str(&e, b"level").and_then(|v| v.parse::<u8>().ok())
                {
                    // HWPX stores 0-based outline levels (0..=9 -> levels 1..=10) or 1-based (1..=10).
                    let normalized = if lvl == 0 { 1 } else { lvl.min(10) };
                    map.insert(pr_id.clone(), normalized);
                }
            }
            Ok(Event::Empty(e)) => {
                let raw_name = e.name();
                let lname = local_name(raw_name.as_ref());
                if lname == b"heading"
                    && let Some(pr_id) = &current_para_pr_id
                    && attr_str(&e, b"type").as_deref() == Some("OUTLINE")
                    && let Some(lvl) = attr_str(&e, b"level").and_then(|v| v.parse::<u8>().ok())
                {
                    let normalized = if lvl == 0 { 1 } else { lvl.min(10) };
                    map.insert(pr_id.clone(), normalized);
                }
            }
            Ok(Event::End(e)) => {
                depth = depth.saturating_sub(1);
                if local_name(e.name().as_ref()) == b"paraPr" {
                    current_para_pr_id = None;
                }
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(err) => return Err(HwpxXmlError::Malformed(format!("malformed header.xml: {err}"))),
        }
    }
    Ok(map)
}

fn attr_str(e: &quick_xml::events::BytesStart<'_>, wanted: &[u8]) -> Option<String> {
    for attr in e.attributes().flatten() {
        if local_name(attr.key.as_ref()) == wanted {
            return String::from_utf8(attr.value.into_owned()).ok();
        }
    }
    None
}

/// Parses a `Contents/section*.xml` part into paragraphs (with outline levels 1..=10), tables, and fields.
pub fn parse_section_xml(xml: &[u8], header_outlines: &std::collections::HashMap<String, u8>) -> Result<HwpxSectionContent, HwpxXmlError> {
    if xml.len() > MAX_HWPX_XML_BYTES {
        return Err(HwpxXmlError::LimitExceeded("section xml exceeds maximum byte limit".to_owned()));
    }
    let mut reader = Reader::from_reader(xml);
    let mut buf = Vec::new();
    let mut depth = 0usize;
    let mut events = 0usize;

    let mut content = HwpxSectionContent::default();
    let mut in_text = false;
    let mut in_para = false;
    let mut para_text = String::new();
    let mut para_outline: Option<u8> = None;

    let mut table_depth = 0usize;
    let mut current_table: Vec<Vec<String>> = Vec::new();
    let mut current_row: Vec<String> = Vec::new();
    let mut in_cell = false;
    let mut cell_text = String::new();

    let mut active_field_name: Option<String> = None;
    let mut active_field_value = String::new();

    loop {
        events += 1;
        if events > MAX_HWPX_XML_EVENTS {
            return Err(HwpxXmlError::LimitExceeded("section xml exceeds maximum event count".to_owned()));
        }
        buf.clear();
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                depth += 1;
                if depth > MAX_HWPX_XML_DEPTH {
                    return Err(HwpxXmlError::LimitExceeded("section xml exceeds maximum nesting depth".to_owned()));
                }
                match local_name(e.name().as_ref()) {
                    b"tbl" => {
                        table_depth += 1;
                        if table_depth == 1 {
                            current_table.clear();
                        }
                    }
                    b"tr" if table_depth == 1 => current_row.clear(),
                    b"tc" if table_depth == 1 => {
                        in_cell = true;
                        cell_text.clear();
                    }
                    b"p" if table_depth == 0 => {
                        in_para = true;
                        para_text.clear();
                        para_outline = attr_str(&e, b"outlineLevel")
                            .and_then(|v| v.parse::<u8>().ok())
                            .filter(|&l| (1..=10).contains(&l))
                            .or_else(|| attr_str(&e, b"paraPrIDRef").and_then(|id| header_outlines.get(&id).copied()));
                    }
                    b"t" => in_text = true,
                    b"fieldBegin" => {
                        active_field_name = attr_str(&e, b"name").or_else(|| attr_str(&e, b"type")).or_else(|| Some("field".to_owned()));
                        active_field_value.clear();
                    }
                    b"fieldEnd" => {
                        if let Some(name) = active_field_name.take() {
                            content.fields.push(HwpxField { name, value: active_field_value.trim().to_owned() });
                            active_field_value.clear();
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Empty(e)) => match local_name(e.name().as_ref()) {
                b"fieldBegin" => {
                    active_field_name = attr_str(&e, b"name").or_else(|| attr_str(&e, b"type")).or_else(|| Some("field".to_owned()));
                    active_field_value.clear();
                }
                b"fieldEnd" => {
                    if let Some(name) = active_field_name.take() {
                        content.fields.push(HwpxField { name, value: active_field_value.trim().to_owned() });
                        active_field_value.clear();
                    }
                }
                _ => {}
            },
            Ok(Event::Text(t)) => {
                if in_text {
                    let decoded = t.decode().map_err(|err| HwpxXmlError::Malformed(format!("invalid utf-8 in section xml: {err}")))?;
                    if in_cell {
                        cell_text.push_str(&decoded);
                    } else if in_para {
                        para_text.push_str(&decoded);
                    }
                    if active_field_name.is_some() {
                        active_field_value.push_str(&decoded);
                    }
                }
            }
            Ok(Event::End(e)) => {
                depth = depth.saturating_sub(1);
                match local_name(e.name().as_ref()) {
                    b"t" => in_text = false,
                    b"p" if table_depth == 0 => {
                        in_para = false;
                        content.paragraphs.push(HwpxParagraph { text: std::mem::take(&mut para_text), outline_level: para_outline.take() });
                    }
                    b"tc" if table_depth == 1 => {
                        in_cell = false;
                        current_row.push(cell_text.trim().to_owned());
                        cell_text.clear();
                    }
                    b"tr" if table_depth == 1 => {
                        if !current_row.is_empty() {
                            current_table.push(std::mem::take(&mut current_row));
                        }
                    }
                    b"tbl" => {
                        if table_depth == 1 && !current_table.is_empty() {
                            content.tables.push(HwpxTable { rows: std::mem::take(&mut current_table) });
                        }
                        table_depth = table_depth.saturating_sub(1);
                    }
                    _ => {}
                }
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(err) => return Err(HwpxXmlError::Malformed(format!("malformed section xml: {err}"))),
        }
    }
    Ok(content)
}

/// Rewrites targeted top-level paragraph texts in a `section*.xml` buffer while preserving all
/// surrounding XML structure, namespaces, attributes, tables, fields, and outline levels 1–10 (including 8–10).
pub fn rewrite_section_paragraphs_xml(xml: &[u8], edits: &std::collections::HashMap<usize, String>) -> Result<Vec<u8>, HwpxXmlError> {
    if xml.len() > MAX_HWPX_XML_BYTES {
        return Err(HwpxXmlError::LimitExceeded("section xml exceeds maximum byte limit".to_owned()));
    }
    let mut reader = Reader::from_reader(xml);
    let mut writer = Writer::new(Vec::with_capacity(xml.len()));
    let mut buf = Vec::new();
    let mut depth = 0usize;
    let mut events = 0usize;
    let mut table_depth = 0usize;
    let mut para_index = 0usize;
    let mut active_replacement: Option<String> = None;
    let mut replaced_first_text = false;
    let mut in_text = false;

    loop {
        events += 1;
        if events > MAX_HWPX_XML_EVENTS {
            return Err(HwpxXmlError::LimitExceeded("section xml exceeds maximum event count".to_owned()));
        }
        buf.clear();
        let event = reader.read_event_into(&mut buf).map_err(|err| HwpxXmlError::Malformed(format!("malformed section xml: {err}")))?;
        match event {
            Event::Start(e) => {
                depth += 1;
                if depth > MAX_HWPX_XML_DEPTH {
                    return Err(HwpxXmlError::LimitExceeded("section xml exceeds maximum nesting depth".to_owned()));
                }
                let raw_name = e.name();
                let lname = local_name(raw_name.as_ref());
                if lname == b"tbl" {
                    table_depth += 1;
                } else if lname == b"p" && table_depth == 0 {
                    active_replacement = edits.get(&para_index).cloned();
                    replaced_first_text = false;
                } else if lname == b"t" {
                    in_text = true;
                }
                writer.write_event(Event::Start(e)).map_err(|err| HwpxXmlError::Malformed(err.to_string()))?;
            }
            Event::Text(t) => {
                if in_text && table_depth == 0 && active_replacement.is_some() {
                    if !replaced_first_text {
                        let new_text = active_replacement.as_deref().unwrap_or("");
                        writer.write_event(Event::Text(BytesText::new(new_text))).map_err(|err| HwpxXmlError::Malformed(err.to_string()))?;
                        replaced_first_text = true;
                    }
                } else {
                    writer.write_event(Event::Text(t)).map_err(|err| HwpxXmlError::Malformed(err.to_string()))?;
                }
            }
            Event::End(e) => {
                depth = depth.saturating_sub(1);
                let raw_name = e.name();
                let lname = local_name(raw_name.as_ref());
                if lname == b"t" {
                    in_text = false;
                } else if lname == b"p" && table_depth == 0 {
                    active_replacement = None;
                    para_index += 1;
                } else if lname == b"tbl" {
                    table_depth = table_depth.saturating_sub(1);
                }
                writer.write_event(Event::End(e)).map_err(|err| HwpxXmlError::Malformed(err.to_string()))?;
            }
            Event::Eof => break,
            other => {
                writer.write_event(other).map_err(|err| HwpxXmlError::Malformed(err.to_string()))?;
            }
        }
    }
    Ok(writer.into_inner())
}
