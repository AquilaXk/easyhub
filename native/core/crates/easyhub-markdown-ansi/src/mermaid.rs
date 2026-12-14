//! TUI Unicode Mermaid diagram renderer for `flowchart`/`graph` and `sequenceDiagram` code fences.
//!
//! Enforces explicit fail-closed bounds on input size, line count, node/edge counts, label length,
//! rendered width, and rendered height. Unsupported diagram types, unsupported directives, parse errors,
//! or diagrams exceeding the available terminal width return `Err(...)` so the markdown renderer falls
//! back cleanly to the raw fenced code block.

use std::collections::HashMap;
use std::fmt;

use easyhub_termtext::display_width_with;
use easyhub_termtext::grapheme::next_boundary;

// WHY: caps raw mermaid source bytes before parsing to bound CPU and memory on untrusted text.
pub const MAX_MERMAID_INPUT_BYTES: usize = 16 * 1024;

// WHY: caps source line count to prevent excessive parsing or layout work.
pub const MAX_MERMAID_INPUT_LINES: usize = 256;

// WHY: caps flowchart nodes and sequence participants so TUI diagrams remain legible and bounded.
pub const MAX_MERMAID_NODES: usize = 32;

// WHY: caps flowchart edges and sequence messages to bound canvas height and routing work.
pub const MAX_MERMAID_EDGES: usize = 64;

// WHY: caps single node/edge/message label length so boxes fit terminal viewports.
pub const MAX_MERMAID_LABEL_CHARS: usize = 48;

// WHY: caps rendered Unicode diagram height in terminal rows.
pub const MAX_MERMAID_ROWS: usize = 120;

// WHY: hard upper bound on rendered canvas width regardless of terminal width.
pub const MAX_MERMAID_WIDTH: usize = 200;

// WHY: minimum horizontal cell gap between sibling boxes in flowchart layers.
const FLOW_H_GAP: usize = 3;

// WHY: minimum vertical cell gap between sibling boxes in horizontal flowcharts.
const FLOW_V_GAP: usize = 1;

// WHY: minimum horizontal gap between sequence diagram lifelines.
const SEQ_MIN_GAP: usize = 6;

/// Fail-closed reasons a mermaid block falls back to raw fenced code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MermaidError {
    InputTooLarge,
    TooManyLines,
    ControlCharacter,
    UnsupportedDiagram,
    UnsupportedSyntax,
    EmptyDiagram,
    TooManyNodes,
    TooManyEdges,
    LabelTooLong,
    ParseError,
    WidthExceeded,
    HeightExceeded,
}

impl fmt::Display for MermaidError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MermaidError::InputTooLarge => f.write_str("mermaid source exceeds byte limit"),
            MermaidError::TooManyLines => f.write_str("mermaid source exceeds line limit"),
            MermaidError::ControlCharacter => f.write_str("mermaid source contains forbidden control characters"),
            MermaidError::UnsupportedDiagram => f.write_str("mermaid diagram type is unsupported"),
            MermaidError::UnsupportedSyntax => f.write_str("mermaid statement syntax is unsupported"),
            MermaidError::EmptyDiagram => f.write_str("mermaid diagram has no renderable items"),
            MermaidError::TooManyNodes => f.write_str("mermaid diagram exceeds node limit"),
            MermaidError::TooManyEdges => f.write_str("mermaid diagram exceeds edge limit"),
            MermaidError::LabelTooLong => f.write_str("mermaid label exceeds character limit"),
            MermaidError::ParseError => f.write_str("mermaid diagram syntax could not be parsed"),
            MermaidError::WidthExceeded => f.write_str("mermaid diagram exceeds available terminal width"),
            MermaidError::HeightExceeded => f.write_str("mermaid diagram exceeds maximum row height"),
        }
    }
}

impl std::error::Error for MermaidError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FlowDirection {
    TopDown,
    BottomTop,
    LeftRight,
    RightLeft,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NodeShape {
    Rect,
    Round,
    Diamond,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EdgeStyle {
    Solid,
    Dotted,
    Thick,
}

#[derive(Clone, Debug)]
struct FlowNode {
    label: String,
    shape: NodeShape,
}

#[derive(Clone, Debug)]
struct FlowEdge {
    from: usize,
    to: usize,
    label: Option<String>,
    style: EdgeStyle,
    directed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SeqArrowKind {
    SolidArrow,
    DottedArrow,
    SolidCross,
    DottedCross,
}

#[derive(Clone, Debug)]
struct SeqParticipant {
    label: String,
}

#[derive(Clone, Debug)]
struct SeqMessage {
    from: usize,
    to: usize,
    label: String,
    kind: SeqArrowKind,
}

enum Diagram {
    Flowchart { direction: FlowDirection, nodes: Vec<FlowNode>, edges: Vec<FlowEdge> },
    Sequence { participants: Vec<SeqParticipant>, messages: Vec<SeqMessage> },
}

/// Width-aware character grid where wide glyphs occupy two cells (`Char`/`Cluster` + `Cont`).
struct Canvas {
    width: usize,
    height: usize,
    wide: bool,
    cells: Vec<CanvasCell>,
}

#[derive(Clone, PartialEq, Eq)]
enum CanvasCell {
    Char(char),
    Cluster(String),
    Cont,
}

impl Canvas {
    fn new(width: usize, height: usize, wide: bool) -> Result<Self, MermaidError> {
        if width == 0 || width > MAX_MERMAID_WIDTH {
            return Err(MermaidError::WidthExceeded);
        }
        if height == 0 || height > MAX_MERMAID_ROWS {
            return Err(MermaidError::HeightExceeded);
        }
        Ok(Self { width, height, wide, cells: vec![CanvasCell::Char(' '); width * height] })
    }

    fn put_cell(&mut self, x: usize, y: usize, cell: CanvasCell, w: usize) {
        if x >= self.width || y >= self.height || w == 0 {
            return;
        }
        if w == 2 && x + 1 >= self.width {
            return;
        }
        let idx = y * self.width + x;
        // Clear any wide glyph we partially overwrite.
        if self.cells[idx] == CanvasCell::Cont && x > 0 {
            self.cells[idx - 1] = CanvasCell::Char(' ');
        }
        if x + 1 < self.width && self.cells[idx + 1] == CanvasCell::Cont {
            self.cells[idx + 1] = CanvasCell::Char(' ');
        }
        self.cells[idx] = cell;
        if w == 2 {
            let next = idx + 1;
            if next + 1 < (y + 1) * self.width && self.cells[next + 1] == CanvasCell::Cont {
                self.cells[next + 1] = CanvasCell::Char(' ');
            }
            self.cells[next] = CanvasCell::Cont;
        }
    }

    fn put_char(&mut self, x: usize, y: usize, ch: char) {
        let w = char_display_width(ch, self.wide);
        self.put_cell(x, y, CanvasCell::Char(ch), w);
    }

    fn get_char(&self, x: usize, y: usize) -> Option<char> {
        if x >= self.width || y >= self.height {
            return None;
        }
        match &self.cells[y * self.width + x] {
            CanvasCell::Char(c) => Some(*c),
            CanvasCell::Cluster(_) | CanvasCell::Cont => None,
        }
    }

    fn put_str(&mut self, mut x: usize, y: usize, text: &str) {
        let mut start = 0;
        while start < text.len() {
            let end = next_boundary(text, start);
            if end <= start {
                break;
            }
            let cluster = &text[start..end];
            start = end;
            let w = display_width_with(cluster, self.wide);
            if w == 0 {
                continue;
            }
            if x + w > self.width {
                break;
            }
            let mut chars = cluster.chars();
            let cell = match (chars.next(), chars.next()) {
                (Some(ch), None) => CanvasCell::Char(ch),
                _ => CanvasCell::Cluster(cluster.to_owned()),
            };
            self.put_cell(x, y, cell, w);
            x += w;
        }
    }

    fn draw_box(&mut self, x: usize, y: usize, box_w: usize, label: &str, shape: NodeShape) {
        if box_w < 4 || x + box_w > self.width || y + 2 >= self.height {
            return;
        }
        let (tl, tr, bl, br) = match shape {
            NodeShape::Rect | NodeShape::Diamond => ('┌', '┐', '└', '┘'),
            NodeShape::Round => ('╭', '╮', '╰', '╯'),
        };
        let inner_w = box_w - 2;
        self.put_char(x, y, tl);
        self.put_char(x + box_w - 1, y, tr);
        self.put_char(x, y + 2, bl);
        self.put_char(x + box_w - 1, y + 2, br);
        for dx in 1..box_w - 1 {
            self.put_char(x + dx, y, '─');
            self.put_char(x + dx, y + 2, '─');
        }
        self.put_char(x, y + 1, '│');
        self.put_char(x + box_w - 1, y + 1, '│');

        let display_text = if shape == NodeShape::Diamond { format!("◇ {label} ◇") } else { label.to_owned() };
        let text_w = display_width_with(&display_text, self.wide);
        let pad_left = inner_w.saturating_sub(text_w) / 2;
        self.put_str(x + 1 + pad_left, y + 1, &display_text);
    }

    fn into_lines(self) -> Vec<String> {
        let mut lines = Vec::with_capacity(self.height);
        for y in 0..self.height {
            let mut row = String::with_capacity(self.width);
            for x in 0..self.width {
                match &self.cells[y * self.width + x] {
                    CanvasCell::Char(ch) => row.push(*ch),
                    CanvasCell::Cluster(cluster) => row.push_str(cluster),
                    CanvasCell::Cont => {}
                }
            }
            let trimmed = row.trim_end_matches(' ').to_owned();
            lines.push(trimmed);
        }
        while lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        lines
    }
}

fn char_display_width(ch: char, wide: bool) -> usize {
    let mut buf = [0u8; 4];
    display_width_with(ch.encode_utf8(&mut buf), wide)
}

/// Renders a Mermaid `flowchart`/`graph` or `sequenceDiagram` to Unicode box-drawing lines fitting within `max_width`.
///
/// Returns `Err(...)` whenever the input exceeds bounds, uses unsupported syntax/diagram types, fails to parse, or
/// cannot fit within `max_width` columns or [`MAX_MERMAID_ROWS`] rows.
pub fn render_mermaid_unicode(source: &str, max_width: usize, wide: bool) -> Result<Vec<String>, MermaidError> {
    if source.len() > MAX_MERMAID_INPUT_BYTES {
        return Err(MermaidError::InputTooLarge);
    }
    if source.chars().any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t')) {
        return Err(MermaidError::ControlCharacter);
    }
    let effective_width = max_width.min(MAX_MERMAID_WIDTH);
    if effective_width < 8 {
        return Err(MermaidError::WidthExceeded);
    }

    let diagram = parse_diagram(source)?;
    let lines = match diagram {
        Diagram::Flowchart { direction, nodes, edges } => render_flowchart(direction, &nodes, &edges, effective_width, wide)?,
        Diagram::Sequence { participants, messages } => render_sequence(&participants, &messages, effective_width, wide)?,
    };

    if lines.is_empty() {
        return Err(MermaidError::EmptyDiagram);
    }
    if lines.len() > MAX_MERMAID_ROWS {
        return Err(MermaidError::HeightExceeded);
    }
    for line in &lines {
        if display_width_with(line, wide) > effective_width {
            return Err(MermaidError::WidthExceeded);
        }
    }
    Ok(lines)
}

fn parse_diagram(source: &str) -> Result<Diagram, MermaidError> {
    let mut raw_lines = Vec::new();
    for (total_lines, line) in source.lines().enumerate() {
        if total_lines >= MAX_MERMAID_INPUT_LINES {
            return Err(MermaidError::TooManyLines);
        }
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("%%") {
            continue;
        }
        raw_lines.push(trimmed);
    }
    let Some(&header) = raw_lines.first() else {
        return Err(MermaidError::EmptyDiagram);
    };
    let rest = &raw_lines[1..];
    if header == "sequenceDiagram" {
        parse_sequence(rest)
    } else if let Some(dir) = parse_flowchart_header(header)? {
        parse_flowchart(dir, rest)
    } else {
        Err(MermaidError::UnsupportedDiagram)
    }
}

fn parse_flowchart_header(header: &str) -> Result<Option<FlowDirection>, MermaidError> {
    let mut parts = header.split_whitespace();
    let Some(keyword) = parts.next() else {
        return Ok(None);
    };
    if keyword != "flowchart" && keyword != "graph" {
        return Ok(None);
    }
    let dir_token = parts.next();
    if parts.next().is_some() {
        return Err(MermaidError::ParseError);
    }
    let dir = match dir_token {
        None | Some("TD" | "TB") => FlowDirection::TopDown,
        Some("BT") => FlowDirection::BottomTop,
        Some("LR") => FlowDirection::LeftRight,
        Some("RL") => FlowDirection::RightLeft,
        Some(_) => return Err(MermaidError::UnsupportedSyntax),
    };
    Ok(Some(dir))
}

fn parse_flowchart(direction: FlowDirection, lines: &[&str]) -> Result<Diagram, MermaidError> {
    let mut nodes: Vec<FlowNode> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut edges: Vec<FlowEdge> = Vec::new();

    for &line in lines {
        for stmt in split_statements(line) {
            let stmt = stmt.trim();
            if stmt.is_empty() || stmt.starts_with("%%") {
                continue;
            }
            let first_word = stmt.split_whitespace().next().unwrap_or("");
            if matches!(first_word, "subgraph" | "end" | "classDef" | "class" | "style" | "linkStyle" | "click" | "direction") {
                return Err(MermaidError::UnsupportedSyntax);
            }
            parse_flow_statement(stmt, &mut nodes, &mut index, &mut edges)?;
        }
    }

    if nodes.is_empty() {
        return Err(MermaidError::EmptyDiagram);
    }
    Ok(Diagram::Flowchart { direction, nodes, edges })
}

fn split_statements(line: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut depth = 0i32;
    let mut in_quotes = false;
    let mut in_pipe = false;
    for (idx, ch) in line.char_indices() {
        match ch {
            '"' => in_quotes = !in_quotes,
            '|' if !in_quotes => in_pipe = !in_pipe,
            '[' | '(' | '{' if !in_quotes && !in_pipe => depth += 1,
            ']' | ')' | '}' if !in_quotes && !in_pipe => depth = (depth - 1).max(0),
            ';' if !in_quotes && !in_pipe && depth == 0 => {
                parts.push(&line[start..idx]);
                start = idx + 1;
            }
            _ => {}
        }
    }
    parts.push(&line[start..]);
    parts
}

struct EdgeMatch {
    start: usize,
    end: usize,
    style: EdgeStyle,
    directed: bool,
    label: Option<String>,
}

fn find_next_edge(input: &str) -> Result<Option<EdgeMatch>, MermaidError> {
    let bytes = input.as_bytes();
    let mut i = 0usize;
    let mut depth = 0i32;
    let mut in_quotes = false;
    while i < bytes.len() {
        let ch = bytes[i] as char;
        if ch == '"' {
            in_quotes = !in_quotes;
            i += 1;
            continue;
        }
        if !in_quotes {
            match ch {
                '[' | '(' | '{' => {
                    depth += 1;
                    i += 1;
                    continue;
                }
                ']' | ')' | '}' => {
                    depth = (depth - 1).max(0);
                    i += 1;
                    continue;
                }
                _ => {}
            }
        }
        if depth == 0 && !in_quotes {
            let rest = &input[i..];
            // Inline labelled edges: `-- label -->`, `-. label .->`, `== label ==>`.
            if let Some(after) = rest.strip_prefix("-- ")
                && let Some(end_rel) = after.find(" -->")
            {
                let label = after[..end_rel].trim();
                validate_label(label)?;
                return Ok(Some(EdgeMatch {
                    start: i,
                    end: i + 3 + end_rel + 4,
                    style: EdgeStyle::Solid,
                    directed: true,
                    label: (!label.is_empty()).then(|| label.to_owned()),
                }));
            }
            if let Some(after) = rest.strip_prefix("-. ")
                && let Some(end_rel) = after.find(" .->")
            {
                let label = after[..end_rel].trim();
                validate_label(label)?;
                return Ok(Some(EdgeMatch {
                    start: i,
                    end: i + 3 + end_rel + 4,
                    style: EdgeStyle::Dotted,
                    directed: true,
                    label: (!label.is_empty()).then(|| label.to_owned()),
                }));
            }
            if let Some(after) = rest.strip_prefix("== ")
                && let Some(end_rel) = after.find(" ==>")
            {
                let label = after[..end_rel].trim();
                validate_label(label)?;
                return Ok(Some(EdgeMatch {
                    start: i,
                    end: i + 3 + end_rel + 4,
                    style: EdgeStyle::Thick,
                    directed: true,
                    label: (!label.is_empty()).then(|| label.to_owned()),
                }));
            }

            // Standard arrow tokens with optional `|label|` suffix.
            let token: Option<(&str, EdgeStyle, bool)> = if rest.starts_with("-.->") {
                Some(("-.->", EdgeStyle::Dotted, true))
            } else if rest.starts_with("-.-") {
                Some(("-.-", EdgeStyle::Dotted, false))
            } else if rest.starts_with("-->") {
                Some(("-->", EdgeStyle::Solid, true))
            } else if rest.starts_with("---") {
                Some(("---", EdgeStyle::Solid, false))
            } else if rest.starts_with("==>") {
                Some(("==>", EdgeStyle::Thick, true))
            } else if rest.starts_with("===") {
                Some(("===", EdgeStyle::Thick, false))
            } else {
                None
            };

            if let Some((tok, style, directed)) = token {
                let mut end = i + tok.len();
                let mut label = None;
                let after = &input[end..];
                let ws_len = after.len() - after.trim_start().len();
                let trimmed_after = &after[ws_len..];
                if let Some(pipe_rest) = trimmed_after.strip_prefix('|') {
                    let Some(close) = pipe_rest.find('|') else {
                        return Err(MermaidError::ParseError);
                    };
                    let lbl = pipe_rest[..close].trim();
                    validate_label(lbl)?;
                    if !lbl.is_empty() {
                        label = Some(lbl.to_owned());
                    }
                    end += ws_len + 1 + close + 1;
                }
                return Ok(Some(EdgeMatch { start: i, end, style, directed, label }));
            }
        }
        i += input[i..].chars().next().map_or(1, char::len_utf8);
    }
    Ok(None)
}

fn parse_flow_statement(stmt: &str, nodes: &mut Vec<FlowNode>, index: &mut HashMap<String, usize>, edges: &mut Vec<FlowEdge>) -> Result<(), MermaidError> {
    let mut rest = stmt.trim();
    let mut prev_node: Option<usize> = None;

    loop {
        if let Some(edge) = find_next_edge(rest)? {
            let lhs = rest[..edge.start].trim();
            if lhs.is_empty() {
                return Err(MermaidError::ParseError);
            }
            let from_idx = upsert_node(lhs, nodes, index)?;
            if let Some(prev) = prev_node {
                if edges.len() >= MAX_MERMAID_EDGES {
                    return Err(MermaidError::TooManyEdges);
                }
                let _ = prev;
            }
            rest = rest[edge.end..].trim();
            if rest.is_empty() {
                return Err(MermaidError::ParseError);
            }
            // Peek if another edge follows (chained edges `A --> B --> C`).
            let next_edge = find_next_edge(rest)?;
            let rhs_str = match &next_edge {
                Some(next) => rest[..next.start].trim(),
                None => rest,
            };
            let to_idx = upsert_node(rhs_str, nodes, index)?;
            if edges.len() >= MAX_MERMAID_EDGES {
                return Err(MermaidError::TooManyEdges);
            }
            edges.push(FlowEdge { from: from_idx, to: to_idx, label: edge.label, style: edge.style, directed: edge.directed });
            prev_node = Some(to_idx);
            if next_edge.is_some() {
                // Keep `rhs_str` at the front of `rest` so the next iteration picks up `to_idx` -> next target.
                continue;
            }
            break;
        } else {
            if prev_node.is_none() {
                let _ = upsert_node(rest, nodes, index)?;
            }
            break;
        }
    }
    Ok(())
}

fn upsert_node(spec: &str, nodes: &mut Vec<FlowNode>, index: &mut HashMap<String, usize>) -> Result<usize, MermaidError> {
    let (id, parsed_label, shape) = parse_node_spec(spec)?;
    if let Some(&existing) = index.get(id) {
        if let Some(label) = parsed_label {
            nodes[existing].label = label;
            nodes[existing].shape = shape;
        }
        return Ok(existing);
    }
    if nodes.len() >= MAX_MERMAID_NODES {
        return Err(MermaidError::TooManyNodes);
    }
    let label = parsed_label.unwrap_or_else(|| id.to_owned());
    validate_label(&label)?;
    let idx = nodes.len();
    index.insert(id.to_owned(), idx);
    nodes.push(FlowNode { label, shape });
    Ok(idx)
}

fn parse_node_spec(spec: &str) -> Result<(&str, Option<String>, NodeShape), MermaidError> {
    let spec = spec.trim();
    if spec.is_empty() {
        return Err(MermaidError::ParseError);
    }
    let id_end = spec.find(|ch: char| !(ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.'))).unwrap_or(spec.len());
    if id_end == 0 {
        return Err(MermaidError::ParseError);
    }
    let id = &spec[..id_end];
    let tail = spec[id_end..].trim();
    if tail.is_empty() {
        return Ok((id, None, NodeShape::Rect));
    }
    let (inner, shape) = if let Some(rest) = tail.strip_prefix("([").and_then(|s| s.strip_suffix("])")) {
        (rest, NodeShape::Round)
    } else if let Some(rest) = tail.strip_prefix("((").and_then(|s| s.strip_suffix("))")) {
        (rest, NodeShape::Round)
    } else if let Some(rest) = tail.strip_prefix("[[").and_then(|s| s.strip_suffix("]]")) {
        (rest, NodeShape::Rect)
    } else if let Some(rest) = tail.strip_prefix("[(").and_then(|s| s.strip_suffix(")]")) {
        (rest, NodeShape::Round)
    } else if let Some(rest) = tail.strip_prefix("{{").and_then(|s| s.strip_suffix("}}")) {
        (rest, NodeShape::Diamond)
    } else if let Some(rest) = tail.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        (rest, NodeShape::Rect)
    } else if let Some(rest) = tail.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
        (rest, NodeShape::Round)
    } else if let Some(rest) = tail.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
        (rest, NodeShape::Diamond)
    } else {
        return Err(MermaidError::ParseError);
    };
    let trimmed = inner.trim();
    let unquoted = trimmed.strip_prefix('"').and_then(|s| s.strip_suffix('"')).unwrap_or(trimmed).trim();
    if unquoted.is_empty() {
        return Err(MermaidError::ParseError);
    }
    validate_label(unquoted)?;
    Ok((id, Some(unquoted.to_owned()), shape))
}

fn validate_label(label: &str) -> Result<(), MermaidError> {
    if label.chars().count() > MAX_MERMAID_LABEL_CHARS {
        return Err(MermaidError::LabelTooLong);
    }
    Ok(())
}

fn parse_sequence(lines: &[&str]) -> Result<Diagram, MermaidError> {
    let mut participants: Vec<SeqParticipant> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut messages: Vec<SeqMessage> = Vec::new();

    for &line in lines {
        let first_word = line.split_whitespace().next().unwrap_or("");
        if matches!(
            first_word,
            "loop"
                | "alt"
                | "else"
                | "opt"
                | "par"
                | "and"
                | "critical"
                | "option"
                | "break"
                | "rect"
                | "end"
                | "Note"
                | "note"
                | "activate"
                | "deactivate"
                | "autonumber"
                | "box"
        ) {
            return Err(MermaidError::UnsupportedSyntax);
        }
        if first_word == "participant" || first_word == "actor" {
            let rest = line[first_word.len()..].trim();
            if rest.is_empty() {
                return Err(MermaidError::ParseError);
            }
            let (id, label) = match rest.split_once(" as ") {
                Some((id, alias)) => (id.trim(), alias.trim()),
                None => (rest, rest),
            };
            if id.is_empty() || label.is_empty() || id.contains(char::is_whitespace) {
                return Err(MermaidError::ParseError);
            }
            validate_label(label)?;
            upsert_participant(id, Some(label), &mut participants, &mut index)?;
            continue;
        }
        let msg = parse_sequence_message(line, &mut participants, &mut index)?;
        if messages.len() >= MAX_MERMAID_EDGES {
            return Err(MermaidError::TooManyEdges);
        }
        messages.push(msg);
    }

    if participants.is_empty() || messages.is_empty() {
        return Err(MermaidError::EmptyDiagram);
    }
    Ok(Diagram::Sequence { participants, messages })
}

fn upsert_participant(
    id: &str,
    label: Option<&str>,
    participants: &mut Vec<SeqParticipant>,
    index: &mut HashMap<String, usize>,
) -> Result<usize, MermaidError> {
    if let Some(&existing) = index.get(id) {
        if let Some(lbl) = label {
            participants[existing].label = lbl.to_owned();
        }
        return Ok(existing);
    }
    if participants.len() >= MAX_MERMAID_NODES {
        return Err(MermaidError::TooManyNodes);
    }
    let lbl = label.unwrap_or(id);
    validate_label(lbl)?;
    let idx = participants.len();
    index.insert(id.to_owned(), idx);
    participants.push(SeqParticipant { label: lbl.to_owned() });
    Ok(idx)
}

fn parse_sequence_message(line: &str, participants: &mut Vec<SeqParticipant>, index: &mut HashMap<String, usize>) -> Result<SeqMessage, MermaidError> {
    // Match longer arrows before shorter prefixes.
    const ARROWS: [(&str, SeqArrowKind); 8] = [
        ("-->>", SeqArrowKind::DottedArrow),
        ("--x", SeqArrowKind::DottedCross),
        ("--)", SeqArrowKind::DottedArrow),
        ("-->", SeqArrowKind::DottedArrow),
        ("->>", SeqArrowKind::SolidArrow),
        ("-x", SeqArrowKind::SolidCross),
        ("-)", SeqArrowKind::SolidArrow),
        ("->", SeqArrowKind::SolidArrow),
    ];
    let (lhs, rhs_all) = line.split_once(':').unwrap_or((line, ""));
    let label = rhs_all.trim();
    validate_label(label)?;

    for (tok, kind) in ARROWS {
        if let Some((from_raw, to_raw)) = lhs.split_once(tok) {
            let from_id = from_raw.trim();
            let to_id = to_raw.trim().trim_start_matches(['+', '-']);
            if from_id.is_empty() || to_id.is_empty() || from_id.contains(char::is_whitespace) || to_id.contains(char::is_whitespace) {
                return Err(MermaidError::ParseError);
            }
            let from = upsert_participant(from_id, None, participants, index)?;
            let to = upsert_participant(to_id, None, participants, index)?;
            return Ok(SeqMessage { from, to, label: label.to_owned(), kind });
        }
    }
    Err(MermaidError::ParseError)
}

fn node_box_width(node: &FlowNode, wide: bool) -> usize {
    let text_w = display_width_with(&node.label, wide);
    let extra = if node.shape == NodeShape::Diamond { 8 } else { 4 };
    text_w + extra
}

fn assign_layers(node_count: usize, edges: &[FlowEdge]) -> Vec<usize> {
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); node_count];
    for (edge_idx, edge) in edges.iter().enumerate() {
        adj[edge.from].push(edge_idx);
    }

    // DFS cycle back-edge detection (0 = unvisited, 1 = on stack, 2 = done) so cycles never distort layers.
    let mut state = vec![0u8; node_count];
    let mut is_back_edge = vec![false; edges.len()];
    fn dfs(u: usize, edges: &[FlowEdge], adj: &[Vec<usize>], state: &mut [u8], is_back_edge: &mut [bool]) {
        state[u] = 1;
        for &edge_idx in &adj[u] {
            let v = edges[edge_idx].to;
            if state[v] == 1 {
                is_back_edge[edge_idx] = true;
            } else if state[v] == 0 {
                dfs(v, edges, adj, state, is_back_edge);
            }
        }
        state[u] = 2;
    }
    for u in 0..node_count {
        if state[u] == 0 {
            dfs(u, edges, &adj, &mut state, &mut is_back_edge);
        }
    }

    // Longest-path relaxation over the acyclic non-back-edge subgraph.
    let mut layer = vec![0usize; node_count];
    for _ in 0..node_count.saturating_sub(1) {
        let mut changed = false;
        for (edge_idx, edge) in edges.iter().enumerate() {
            if is_back_edge[edge_idx] {
                continue;
            }
            let candidate = layer[edge.from] + 1;
            if candidate > layer[edge.to] && candidate < node_count {
                layer[edge.to] = candidate;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    layer
}

fn render_flowchart(direction: FlowDirection, nodes: &[FlowNode], edges: &[FlowEdge], max_width: usize, wide: bool) -> Result<Vec<String>, MermaidError> {
    let raw_layers = assign_layers(nodes.len(), edges);
    let max_layer = raw_layers.iter().copied().max().unwrap_or(0);
    let num_layers = max_layer + 1;
    let reversed = matches!(direction, FlowDirection::BottomTop | FlowDirection::RightLeft);

    let mut groups: Vec<Vec<usize>> = vec![Vec::new(); num_layers];
    for (node_idx, &l) in raw_layers.iter().enumerate() {
        let target = if reversed { max_layer - l } else { l };
        groups[target].push(node_idx);
    }

    match direction {
        FlowDirection::TopDown | FlowDirection::BottomTop => render_flowchart_vertical(&groups, nodes, edges, reversed, max_width, wide),
        FlowDirection::LeftRight | FlowDirection::RightLeft => render_flowchart_horizontal(&groups, nodes, edges, reversed, max_width, wide),
    }
}

fn render_flowchart_vertical(
    groups: &[Vec<usize>],
    nodes: &[FlowNode],
    edges: &[FlowEdge],
    reversed: bool,
    max_width: usize,
    wide: bool,
) -> Result<Vec<String>, MermaidError> {
    let box_widths: Vec<usize> = nodes.iter().map(|n| node_box_width(n, wide)).collect();
    let layer_widths: Vec<usize> = groups
        .iter()
        .map(|layer| {
            let sum: usize = layer.iter().map(|&idx| box_widths[idx]).sum();
            sum + FLOW_H_GAP * layer.len().saturating_sub(1)
        })
        .collect();
    let content_width = layer_widths.iter().copied().max().unwrap_or(0);
    let has_back_edge = edges.iter().any(|e| {
        let l_from = find_layer(groups, e.from);
        let l_to = find_layer(groups, e.to);
        if reversed { l_to >= l_from } else { l_to <= l_from }
    });

    // Precompute node positions centered in `content_width` so collinear edge labels can reserve width.
    let gap_rows = 3usize;
    let mut coords: Vec<(usize, usize, usize)> = vec![(0, 0, 0); nodes.len()];
    for (layer_idx, layer) in groups.iter().enumerate() {
        let y = layer_idx * (3 + gap_rows);
        let lw = layer_widths[layer_idx];
        let mut x = content_width.saturating_sub(lw) / 2;
        for &node_idx in layer {
            let bw = box_widths[node_idx];
            coords[node_idx] = (x, y, bw);
            x += bw + FLOW_H_GAP;
        }
    }

    let mut label_right = content_width;
    for edge in edges {
        if let Some(label) = &edge.label {
            let (fx, _, fw) = coords[edge.from];
            let (tx, _, tw) = coords[edge.to];
            let fcx = fx + fw / 2;
            let tcx = tx + tw / 2;
            let lw = display_width_with(label, wide);
            let needed = if fcx == tcx { fcx + 2 + lw } else { ((fcx + tcx).saturating_sub(lw) / 2) + lw };
            label_right = label_right.max(needed);
        }
    }

    let side_margin = if has_back_edge { 4 } else { 0 };
    let total_width = label_right + side_margin;
    if total_width > max_width {
        return Err(MermaidError::WidthExceeded);
    }

    let total_height = groups.len() * 3 + groups.len().saturating_sub(1) * gap_rows;
    let mut canvas = Canvas::new(total_width, total_height, wide)?;

    for (node_idx, &(x, y, bw)) in coords.iter().enumerate() {
        canvas.draw_box(x, y, bw, &nodes[node_idx].label, nodes[node_idx].shape);
    }

    // Draw edges.
    for edge in edges {
        let (fx, fy, fw) = coords[edge.from];
        let (tx, ty, tw) = coords[edge.to];
        let fcx = fx + fw / 2;
        let tcx = tx + tw / 2;
        let v_ch = match edge.style {
            EdgeStyle::Solid => '│',
            EdgeStyle::Dotted => '┆',
            EdgeStyle::Thick => '┃',
        };
        let h_ch = match edge.style {
            EdgeStyle::Solid => '─',
            EdgeStyle::Dotted => '┄',
            EdgeStyle::Thick => '═',
        };

        let is_forward_down = !reversed && ty > fy + 2;
        let is_forward_up = reversed && fy > ty + 2;
        if is_forward_down {
            let y_start = fy + 3;
            let y_end = ty - 1;
            let y_mid = (y_start + y_end) / 2;
            if fcx == tcx {
                for y in y_start..y_end {
                    canvas.put_char(fcx, y, v_ch);
                }
                canvas.put_char(tcx, y_end, if edge.directed { '▼' } else { v_ch });
            } else {
                for y in y_start..y_mid {
                    canvas.put_char(fcx, y, v_ch);
                }
                let (lo, hi) = if fcx < tcx { (fcx, tcx) } else { (tcx, fcx) };
                for x in (lo + 1)..hi {
                    canvas.put_char(x, y_mid, h_ch);
                }
                canvas.put_char(fcx, y_mid, if fcx < tcx { '└' } else { '┘' });
                canvas.put_char(tcx, y_mid, if fcx < tcx { '┐' } else { '┌' });
                for y in (y_mid + 1)..y_end {
                    canvas.put_char(tcx, y, v_ch);
                }
                canvas.put_char(tcx, y_end, if edge.directed { '▼' } else { v_ch });
            }
            if let Some(label) = &edge.label {
                let lw = display_width_with(label, wide);
                let anchor_x = if fcx == tcx { fcx + 2 } else { (fcx + tcx).saturating_sub(lw) / 2 };
                if anchor_x + lw <= total_width {
                    canvas.put_str(anchor_x, y_mid, label);
                }
            }
        } else if is_forward_up {
            let y_start = fy - 1;
            let y_end = ty + 3;
            let y_mid = (y_start + y_end) / 2;
            if fcx == tcx {
                for y in (y_end + 1)..=y_start {
                    canvas.put_char(fcx, y, v_ch);
                }
                canvas.put_char(tcx, y_end, if edge.directed { '▲' } else { v_ch });
            } else {
                for y in (y_mid + 1)..=y_start {
                    canvas.put_char(fcx, y, v_ch);
                }
                let (lo, hi) = if fcx < tcx { (fcx, tcx) } else { (tcx, fcx) };
                for x in (lo + 1)..hi {
                    canvas.put_char(x, y_mid, h_ch);
                }
                canvas.put_char(fcx, y_mid, if fcx < tcx { '┌' } else { '┐' });
                canvas.put_char(tcx, y_mid, if fcx < tcx { '┘' } else { '└' });
                for y in (y_end + 1)..y_mid {
                    canvas.put_char(tcx, y, v_ch);
                }
                canvas.put_char(tcx, y_end, if edge.directed { '▲' } else { v_ch });
            }
            if let Some(label) = &edge.label {
                let lw = display_width_with(label, wide);
                let anchor_x = if fcx == tcx { fcx + 2 } else { (fcx + tcx).saturating_sub(lw) / 2 };
                if anchor_x + lw <= total_width {
                    canvas.put_str(anchor_x, y_mid, label);
                }
            }
        } else if edge.from == edge.to {
            // Self-loop routed cleanly along the right margin of the node.
            let track_x = total_width - 1;
            for x in (fx + fw)..track_x {
                canvas.put_char(x, fy, h_ch);
            }
            canvas.put_char(track_x, fy, '┐');
            canvas.put_char(track_x, fy + 1, v_ch);
            canvas.put_char(track_x, fy + 2, '┘');
            for x in (fx + fw + 1)..track_x {
                canvas.put_char(x, fy + 2, h_ch);
            }
            canvas.put_char(fx + fw, fy + 2, if edge.directed { '◄' } else { h_ch });
        } else if fy != ty {
            // Cycle back-edge (both TD upward and BT downward) routed along the right margin.
            let track_x = total_width - 1;
            let from_y = fy + 1;
            let to_y = ty + 1;
            let going_up = to_y < from_y;
            for x in (fx + fw)..track_x {
                canvas.put_char(x, from_y, h_ch);
            }
            canvas.put_char(track_x, from_y, if going_up { '┘' } else { '┐' });
            let (top_y, bot_y) = if going_up { (to_y, from_y) } else { (from_y, to_y) };
            for y in (top_y + 1)..bot_y {
                canvas.put_char(track_x, y, v_ch);
            }
            canvas.put_char(track_x, to_y, if going_up { '┐' } else { '┘' });
            for x in (tx + tw + 1)..track_x {
                canvas.put_char(x, to_y, h_ch);
            }
            canvas.put_char(tx + tw, to_y, if edge.directed { '◄' } else { h_ch });
        } else {
            // Fail closed rather than silently dropping an unroutable same-layer edge.
            return Err(MermaidError::UnsupportedSyntax);
        }
    }

    Ok(canvas.into_lines())
}

fn render_flowchart_horizontal(
    groups: &[Vec<usize>],
    nodes: &[FlowNode],
    edges: &[FlowEdge],
    reversed: bool,
    max_width: usize,
    wide: bool,
) -> Result<Vec<String>, MermaidError> {
    let box_widths: Vec<usize> = nodes.iter().map(|n| node_box_width(n, wide)).collect();
    let col_widths: Vec<usize> = groups.iter().map(|layer| layer.iter().map(|&idx| box_widths[idx]).max().unwrap_or(0)).collect();

    // Compute per-gap horizontal width accommodating any edge labels between adjacent layers.
    let mut col_gaps = vec![5usize; groups.len().saturating_sub(1)];
    for edge in edges {
        let lf = find_layer(groups, edge.from);
        let lt = find_layer(groups, edge.to);
        if lf.abs_diff(lt) == 1 {
            let gap_idx = lf.min(lt);
            if let Some(label) = &edge.label {
                let needed = display_width_with(label, wide) + 6;
                col_gaps[gap_idx] = col_gaps[gap_idx].max(needed);
            }
        }
    }

    let total_width: usize = col_widths.iter().sum::<usize>() + col_gaps.iter().sum::<usize>();
    if total_width > max_width {
        return Err(MermaidError::WidthExceeded);
    }

    let has_back_edge = edges.iter().any(|e| {
        let lf = find_layer(groups, e.from);
        let lt = find_layer(groups, e.to);
        if reversed { lt >= lf } else { lt <= lf }
    });
    let max_nodes_in_col = groups.iter().map(Vec::len).max().unwrap_or(1);
    let base_height = max_nodes_in_col * 3 + max_nodes_in_col.saturating_sub(1) * FLOW_V_GAP;
    let total_height = base_height + if has_back_edge { 3 } else { 0 };
    let mut canvas = Canvas::new(total_width, total_height, wide)?;

    let mut coords: Vec<(usize, usize, usize)> = vec![(0, 0, 0); nodes.len()];
    let mut x = 0usize;
    for (col_idx, layer) in groups.iter().enumerate() {
        let col_h = layer.len() * 3 + layer.len().saturating_sub(1) * FLOW_V_GAP;
        let mut y = base_height.saturating_sub(col_h) / 2;
        for &node_idx in layer {
            let bw = box_widths[node_idx];
            canvas.draw_box(x, y, bw, &nodes[node_idx].label, nodes[node_idx].shape);
            coords[node_idx] = (x, y, bw);
            y += 3 + FLOW_V_GAP;
        }
        x += col_widths[col_idx];
        if col_idx < col_gaps.len() {
            x += col_gaps[col_idx];
        }
    }

    for edge in edges {
        let (fx, fy, fw) = coords[edge.from];
        let (tx, ty, tw) = coords[edge.to];
        let fcy = fy + 1;
        let tcy = ty + 1;
        let h_ch = match edge.style {
            EdgeStyle::Solid => '─',
            EdgeStyle::Dotted => '┄',
            EdgeStyle::Thick => '═',
        };
        let v_ch = match edge.style {
            EdgeStyle::Solid => '│',
            EdgeStyle::Dotted => '┆',
            EdgeStyle::Thick => '┃',
        };

        let is_forward_lr = !reversed && tx >= fx + fw;
        let is_forward_rl = reversed && fx >= tx + tw;
        if is_forward_lr {
            let x_start = fx + fw;
            let x_end = tx - 1;
            let x_mid = (x_start + x_end) / 2;
            if fcy == tcy {
                for px in x_start..x_end {
                    canvas.put_char(px, fcy, h_ch);
                }
                canvas.put_char(x_end, tcy, if edge.directed { '►' } else { h_ch });
                if let Some(label) = &edge.label {
                    let lw = display_width_with(label, wide);
                    let span = x_end.saturating_sub(x_start);
                    if lw + 2 <= span {
                        let lx = x_start + (span - lw) / 2;
                        canvas.put_str(lx, fcy, label);
                    }
                }
            } else {
                for px in x_start..x_mid {
                    canvas.put_char(px, fcy, h_ch);
                }
                let (lo, hi) = if fcy < tcy { (fcy, tcy) } else { (tcy, fcy) };
                for py in (lo + 1)..hi {
                    canvas.put_char(x_mid, py, v_ch);
                }
                canvas.put_char(x_mid, fcy, if fcy < tcy { '┐' } else { '┘' });
                canvas.put_char(x_mid, tcy, if fcy < tcy { '└' } else { '┌' });
                for px in (x_mid + 1)..x_end {
                    canvas.put_char(px, tcy, h_ch);
                }
                canvas.put_char(x_end, tcy, if edge.directed { '►' } else { h_ch });
                if let Some(label) = &edge.label {
                    let lw = display_width_with(label, wide);
                    let target_span = x_end.saturating_sub(x_mid + 1);
                    if lw <= target_span {
                        let lx = x_mid + 1 + (target_span - lw) / 2;
                        canvas.put_str(lx, tcy, label);
                    } else if lw + 2 <= x_end.saturating_sub(x_start) {
                        let lx = x_start + (x_end.saturating_sub(x_start) - lw) / 2;
                        canvas.put_str(lx, tcy.saturating_sub(1), label);
                    }
                }
            }
        } else if is_forward_rl {
            let x_start = fx - 1;
            let x_end = tx + tw;
            let x_mid = (x_start + x_end) / 2;
            if fcy == tcy {
                for px in (x_end + 1)..=x_start {
                    canvas.put_char(px, fcy, h_ch);
                }
                canvas.put_char(x_end, tcy, if edge.directed { '◄' } else { h_ch });
                if let Some(label) = &edge.label {
                    let lw = display_width_with(label, wide);
                    let span = x_start.saturating_sub(x_end);
                    if lw + 2 <= span {
                        let lx = x_end + 1 + (span - lw) / 2;
                        canvas.put_str(lx, fcy, label);
                    }
                }
            } else {
                for px in (x_mid + 1)..=x_start {
                    canvas.put_char(px, fcy, h_ch);
                }
                let (lo, hi) = if fcy < tcy { (fcy, tcy) } else { (tcy, fcy) };
                for py in (lo + 1)..hi {
                    canvas.put_char(x_mid, py, v_ch);
                }
                canvas.put_char(x_mid, fcy, if fcy < tcy { '┌' } else { '└' });
                canvas.put_char(x_mid, tcy, if fcy < tcy { '┘' } else { '┐' });
                for px in (x_end + 1)..x_mid {
                    canvas.put_char(px, tcy, h_ch);
                }
                canvas.put_char(x_end, tcy, if edge.directed { '◄' } else { h_ch });
                if let Some(label) = &edge.label {
                    let lw = display_width_with(label, wide);
                    let target_span = x_mid.saturating_sub(x_end + 1);
                    if lw <= target_span {
                        let lx = x_end + 1 + (target_span - lw) / 2;
                        canvas.put_str(lx, tcy, label);
                    } else if lw + 2 <= x_start.saturating_sub(x_end) {
                        let lx = x_end + 1 + (x_start.saturating_sub(x_end) - lw) / 2;
                        canvas.put_str(lx, tcy.saturating_sub(1), label);
                    }
                }
            }
        } else if edge.from == edge.to {
            // Self-loop routed cleanly under the node on the bottom track.
            let track_y = total_height - 1;
            let exit_x = fx + fw.saturating_sub(2);
            let enter_x = fx + 1;
            for py in (fy + 3)..track_y {
                canvas.put_char(exit_x, py, v_ch);
            }
            canvas.put_char(exit_x, track_y, '┘');
            for px in (enter_x + 1)..exit_x {
                canvas.put_char(px, track_y, h_ch);
            }
            canvas.put_char(enter_x, track_y, '└');
            for py in (fy + 4)..track_y {
                canvas.put_char(enter_x, py, v_ch);
            }
            canvas.put_char(enter_x, fy + 3, if edge.directed { '▲' } else { v_ch });
        } else if fx != tx {
            // Horizontal cycle back-edge routed cleanly along the bottom track.
            let track_y = total_height - 1;
            let fcx = fx + fw / 2;
            let tcx = tx + tw / 2;
            let going_left = tcx < fcx;
            for py in (fy + 3)..track_y {
                canvas.put_char(fcx, py, v_ch);
            }
            canvas.put_char(fcx, track_y, if going_left { '┘' } else { '└' });
            let (lo, hi) = if going_left { (tcx, fcx) } else { (fcx, tcx) };
            for px in (lo + 1)..hi {
                canvas.put_char(px, track_y, h_ch);
            }
            canvas.put_char(tcx, track_y, if going_left { '└' } else { '┘' });
            for py in (ty + 4)..track_y {
                canvas.put_char(tcx, py, v_ch);
            }
            canvas.put_char(tcx, ty + 3, if edge.directed { '▲' } else { v_ch });
        } else {
            return Err(MermaidError::UnsupportedSyntax);
        }
    }

    Ok(canvas.into_lines())
}

fn find_layer(groups: &[Vec<usize>], node_idx: usize) -> usize {
    groups.iter().position(|layer| layer.contains(&node_idx)).unwrap_or(0)
}

fn render_sequence(participants: &[SeqParticipant], messages: &[SeqMessage], max_width: usize, wide: bool) -> Result<Vec<String>, MermaidError> {
    let n = participants.len();
    let box_widths: Vec<usize> = participants.iter().map(|p| display_width_with(&p.label, wide) + 4).collect();

    // Compute center x positions for each participant lifeline, expanding spacing to fit message labels.
    let mut centers = vec![0usize; n];
    centers[0] = box_widths[0] / 2;
    for i in 1..n {
        let min_dist = box_widths[i - 1].div_ceil(2) + box_widths[i] / 2 + SEQ_MIN_GAP;
        centers[i] = centers[i - 1] + min_dist;
    }

    for msg in messages {
        if msg.from == msg.to {
            if msg.from + 1 < n {
                // Keep self-message loop + label clear of the next participant's lifeline.
                let needed = 4 + display_width_with(&msg.label, wide) + 2;
                let current = centers[msg.from + 1].saturating_sub(centers[msg.from]);
                if needed > current {
                    let delta = needed - current;
                    for c in &mut centers[msg.from + 1..] {
                        *c += delta;
                    }
                }
            }
            continue;
        }
        let lo = msg.from.min(msg.to);
        let hi = msg.from.max(msg.to);
        let needed = display_width_with(&msg.label, wide) + 4;
        let current = centers[hi].saturating_sub(centers[lo]);
        if needed > current {
            let delta = needed - current;
            for c in &mut centers[hi..] {
                *c += delta;
            }
        }
    }

    let mut right_edge = centers[n - 1] + box_widths[n - 1].div_ceil(2);
    for msg in messages {
        if msg.from == msg.to {
            let needed_right = centers[msg.from] + 4 + display_width_with(&msg.label, wide);
            right_edge = right_edge.max(needed_right);
        }
    }
    if right_edge > max_width {
        return Err(MermaidError::WidthExceeded);
    }

    let mut total_height = 4usize; // 3 header rows + 1 lifeline row
    for msg in messages {
        if msg.from == msg.to {
            total_height += 3;
        } else {
            total_height += if msg.label.is_empty() { 2 } else { 3 };
        }
    }
    total_height += 1; // bottom lifeline caps

    let mut canvas = Canvas::new(right_edge, total_height, wide)?;

    // Participant header boxes.
    for (i, participant) in participants.iter().enumerate() {
        let bw = box_widths[i];
        let x = centers[i].saturating_sub(bw / 2);
        canvas.draw_box(x, 0, bw, &participant.label, NodeShape::Rect);
    }

    // Draw continuous lifelines from row 3 down to bottom - 1.
    for y in 3..total_height - 1 {
        for &cx in &centers {
            canvas.put_char(cx, y, '│');
        }
    }
    for &cx in &centers {
        canvas.put_char(cx, total_height - 1, '╵');
    }

    // Draw messages.
    let mut y = 4usize;
    for msg in messages {
        let is_dotted = matches!(msg.kind, SeqArrowKind::DottedArrow | SeqArrowKind::DottedCross);
        let is_cross = matches!(msg.kind, SeqArrowKind::SolidCross | SeqArrowKind::DottedCross);
        let line_ch = if is_dotted { '┄' } else { '─' };

        if msg.from == msg.to {
            let cx = centers[msg.from];
            canvas.put_char(cx, y, '├');
            canvas.put_char(cx + 1, y, line_ch);
            canvas.put_char(cx + 2, y, '┐');
            if !msg.label.is_empty() {
                canvas.put_str(cx + 4, y, &msg.label);
            }
            canvas.put_char(cx + 1, y + 1, if is_cross { '×' } else { '◄' });
            canvas.put_char(cx + 2, y + 1, '┘');
            y += 3;
            continue;
        }

        let from_x = centers[msg.from];
        let to_x = centers[msg.to];
        let (lo, hi) = if from_x < to_x { (from_x, to_x) } else { (to_x, from_x) };

        if !msg.label.is_empty() {
            let lw = display_width_with(&msg.label, wide);
            let span = hi.saturating_sub(lo);
            let lx = lo + 1 + span.saturating_sub(lw + 2) / 2;
            canvas.put_str(lx, y, &msg.label);
            y += 1;
        }

        let going_right = from_x < to_x;
        for x in (lo + 1)..hi {
            // Preserve crossing lifelines cleanly.
            if canvas.get_char(x, y) == Some('│') {
                canvas.put_char(x, y, '┼');
            } else {
                canvas.put_char(x, y, line_ch);
            }
        }
        if going_right {
            canvas.put_char(from_x, y, '├');
            canvas.put_char(to_x - 1, y, if is_cross { '×' } else { '►' });
            canvas.put_char(to_x, y, '┤');
        } else {
            canvas.put_char(from_x, y, '┤');
            canvas.put_char(to_x + 1, y, if is_cross { '×' } else { '◄' });
            canvas.put_char(to_x, y, '├');
        }
        y += 2;
    }

    Ok(canvas.into_lines())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_top_down_and_left_right_flowcharts_within_width() {
        let td = "flowchart TD\n  A[Start] --> B{Check}\n  B -->|yes| C(Done)\n  B -.->|no| D[Retry]\n";
        let lines = render_mermaid_unicode(td, 80, false).unwrap();
        let joined = lines.join("\n");
        assert!(joined.contains("Start") && joined.contains("◇ Check ◇") && joined.contains("Done") && joined.contains("Retry"), "{joined}");
        assert!(joined.contains('┌') && joined.contains('╭') && joined.contains('▼'), "{joined}");
        for line in &lines {
            assert!(display_width_with(line, false) <= 80, "line overflow: {line:?}");
        }

        let lr = "graph LR\n  A[Client] ==>|RPC| B[Daemon] --> C[Store]\n";
        let lr_lines = render_mermaid_unicode(lr, 80, false).unwrap();
        let lr_joined = lr_lines.join("\n");
        assert!(lr_joined.contains("Client") && lr_joined.contains("Daemon") && lr_joined.contains("Store") && lr_joined.contains("RPC"), "{lr_joined}");
        assert!(lr_joined.contains('►'), "{lr_joined}");
    }

    #[test]
    fn renders_sequence_diagram_with_solid_dotted_cross_and_self_messages() {
        let seq = "sequenceDiagram\n  participant C as Client\n  participant S as Server\n  C->>S: hello\n  S-->>C: world\n  S->>S: tick\n  C-xS: cancel\n";
        let lines = render_mermaid_unicode(seq, 80, false).unwrap();
        let joined = lines.join("\n");
        assert!(joined.contains("Client") && joined.contains("Server"), "{joined}");
        assert!(joined.contains("hello") && joined.contains("world") && joined.contains("tick") && joined.contains("cancel"), "{joined}");
        assert!(joined.contains('►') && joined.contains('◄') && joined.contains('×') && joined.contains('┄'), "{joined}");
        for line in &lines {
            assert!(display_width_with(line, false) <= 80, "line overflow: {line:?}");
        }
    }

    #[test]
    fn renders_cjk_labels_with_aligned_box_borders() {
        let cjk = "flowchart TD\n  A[시작] --> B[완료]\n";
        let lines = render_mermaid_unicode(cjk, 40, true).unwrap();
        let widths: Vec<usize> = lines.iter().take(3).map(|l| display_width_with(l, true)).collect();
        assert_eq!(widths[0], widths[1], "top and body rows of CJK box must align: {lines:?}");
        assert_eq!(widths[1], widths[2], "body and bottom rows of CJK box must align: {lines:?}");
    }

    #[test]
    fn handles_cyclic_flowchart_without_infinite_loop() {
        let cyclic = "flowchart TD\n  A[Init] --> B[Loop]\n  B --> A\n";
        let lines = render_mermaid_unicode(cyclic, 60, false).unwrap();
        let joined = lines.join("\n");
        assert!(joined.contains("Init") && joined.contains("Loop") && joined.contains('◄'), "{joined}");

        // Horizontal LR cycle renders back-edge on bottom track rather than silently dropping it.
        let lr_cyclic = "flowchart LR\n  A[Init] --> B[Loop]\n  B --> A\n";
        let lr_lines = render_mermaid_unicode(lr_cyclic, 60, false).unwrap();
        let lr_joined = lr_lines.join("\n");
        assert!(lr_joined.contains("Init") && lr_joined.contains("Loop") && lr_joined.contains('▲'), "{lr_joined}");

        // Self-loop renders rather than silently dropping the edge.
        let self_td = "flowchart TD\n  A[Retry] --> A\n";
        let self_lines = render_mermaid_unicode(self_td, 40, false).unwrap();
        assert!(self_lines.join("\n").contains('◄'), "{self_lines:?}");
    }

    #[test]
    fn renders_edge_labels_in_all_directions_and_preserves_graphemes_and_sequence_lifelines() {
        // Narrow collinear TD boxes still expand canvas for edge label.
        let td_label = "flowchart TD\n  A[A] -->|Proceed now| B[B]\n";
        let td_joined = render_mermaid_unicode(td_label, 40, false).unwrap().join("\n");
        assert!(td_joined.contains("Proceed now"), "{td_joined}");

        // BT and RL preserve edge labels.
        let bt = "flowchart BT\n  A[Start] -->|upward| B[End]\n";
        let bt_joined = render_mermaid_unicode(bt, 40, false).unwrap().join("\n");
        assert!(bt_joined.contains("upward") && bt_joined.contains('▲'), "{bt_joined}");

        let rl = "flowchart RL\n  A[Start] -->|leftward| B[End]\n";
        let rl_joined = render_mermaid_unicode(rl, 60, false).unwrap().join("\n");
        assert!(rl_joined.contains("leftward") && rl_joined.contains('◄'), "{rl_joined}");

        // Non-collinear LR edge labels are rendered.
        let lr_branch = "flowchart LR\n  A[Check] -->|yes| B[Ok]\n  A -->|no| C[Err]\n";
        let lr_joined = render_mermaid_unicode(lr_branch, 60, false).unwrap().join("\n");
        assert!(lr_joined.contains("yes") && lr_joined.contains("no"), "{lr_joined}");

        // Combining marks stay attached to their base glyph and keep borders aligned.
        let accented = "flowchart TD\n  A[Cafe\u{0301}] --> B[Done]\n";
        let acc_lines = render_mermaid_unicode(accented, 40, false).unwrap();
        assert!(acc_lines.join("\n").contains("Cafe\u{0301}"), "{acc_lines:?}");
        let widths: Vec<usize> = acc_lines.iter().take(3).map(|l| display_width_with(l, false)).collect();
        assert_eq!(widths[0], widths[1], "{acc_lines:?}");
        assert_eq!(widths[1], widths[2], "{acc_lines:?}");

        // Self-message on first participant does not overwrite second participant's lifeline.
        let seq = "sequenceDiagram\n  participant A\n  participant B\n  A->>A: long self check\n  A->>B: hi\n";
        let seq_lines = render_mermaid_unicode(seq, 80, false).unwrap();
        let self_row = seq_lines.iter().find(|l| l.contains("long self check")).expect("self-message row");
        assert!(self_row.ends_with('│'), "B's lifeline must remain intact after A's self-message: {self_row:?}");
    }

    #[test]
    fn fails_closed_on_width_overflow_unsupported_diagrams_syntax_and_limits() {
        // Width overflow -> Err(WidthExceeded)
        let wide_seq = "sequenceDiagram\n  A->>B: message wider than 18 cols\n";
        assert_eq!(render_mermaid_unicode(wide_seq, 18, false), Err(MermaidError::WidthExceeded));

        // Unsupported diagram type -> Err(UnsupportedDiagram)
        assert_eq!(render_mermaid_unicode("pie title Pets\n  \"Dogs\" : 386\n", 80, false), Err(MermaidError::UnsupportedDiagram));
        assert_eq!(render_mermaid_unicode("gantt\n  title Demo\n", 80, false), Err(MermaidError::UnsupportedDiagram));

        // Unsupported semantic statements fall back rather than silently dropping.
        assert_eq!(render_mermaid_unicode("flowchart TD\n  subgraph G\n    A --> B\n  end\n", 80, false), Err(MermaidError::UnsupportedSyntax));
        assert_eq!(render_mermaid_unicode("sequenceDiagram\n  loop Every minute\n    A->>B: ping\n  end\n", 80, false), Err(MermaidError::UnsupportedSyntax));

        // C0 and C1 control char injection rejected.
        assert_eq!(render_mermaid_unicode("flowchart TD\n  A[\x1b[31mRed] --> B\n", 80, false), Err(MermaidError::ControlCharacter));
        assert_eq!(render_mermaid_unicode("flowchart TD\n  A[\u{009b}31mRed] --> B\n", 80, false), Err(MermaidError::ControlCharacter));

        // Blank/comment lines still count against MAX_MERMAID_INPUT_LINES.
        let many_blank = format!("flowchart TD\n{}A --> B\n", "\n".repeat(MAX_MERMAID_INPUT_LINES));
        assert_eq!(render_mermaid_unicode(&many_blank, 80, false), Err(MermaidError::TooManyLines));

        // Input size / node count / edge count / label length bounds.
        let huge = format!("flowchart TD\n  {}", "A --> B\n".repeat(3000));
        assert_eq!(render_mermaid_unicode(&huge, 80, false), Err(MermaidError::InputTooLarge));

        let too_many_nodes: String =
            std::iter::once("flowchart TD\n".to_owned()).chain((0..=MAX_MERMAID_NODES).map(|i| format!("  N{i}[Node {i}]\n"))).collect();
        assert_eq!(render_mermaid_unicode(&too_many_nodes, 200, false), Err(MermaidError::TooManyNodes));

        let too_many_edges: String =
            std::iter::once("sequenceDiagram\n".to_owned()).chain((0..=MAX_MERMAID_EDGES).map(|i| format!("  A->>B: m{i}\n"))).collect();
        assert_eq!(render_mermaid_unicode(&too_many_edges, 80, false), Err(MermaidError::TooManyEdges));

        let long_label = format!("flowchart TD\n  A[{}] --> B\n", "x".repeat(MAX_MERMAID_LABEL_CHARS + 1));
        assert_eq!(render_mermaid_unicode(&long_label, 120, false), Err(MermaidError::LabelTooLong));
    }
}
