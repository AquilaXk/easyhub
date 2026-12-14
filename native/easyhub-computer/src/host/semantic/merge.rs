//! Semantic element formatting, visibility filtering, and UIA/MSAA node merging.

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use serde_json::json;

use crate::a11y::{Node, format_value, is_interactive};
use crate::platform::WindowInfo;
use crate::protocol::Obj;

const NONINTERACTIVE_ROLES: [&str; 15] = [
    "Text",
    "Custom",
    "Group",
    "Pane",
    "Image",
    "DataGrid",
    "DataItem",
    "Header",
    "HeaderItem",
    "Table",
    "ProgressBar",
    "StatusBar",
    "ToolBar",
    "TitleBar",
    "Separator",
];

/// The source of the nodes a second accessibility API adds (MSAA).
pub(super) const MSAA: &str = "msaa";

/// The source a read names, where "" stands for the desktop's own.
pub(super) fn source_or(source: &'static str, desktop: &'static str) -> &'static str {
    if source.is_empty() { desktop } else { source }
}

fn node_state(node: &Node) -> String {
    if node.extra.source == MSAA {
        // Format-StructuredObservationState: MSAA's own state text.
        return format_value(&node.extra.native_state, 200);
    }
    let mut parts = Vec::new();
    if !node.toggle.is_empty() {
        parts.push(format!("toggle={}", node.toggle));
    }
    if !node.selected.is_empty() {
        parts.push(format!("selected={}", node.selected));
    }
    if !node.expanded.is_empty() {
        parts.push(format!("expanded={}", node.expanded));
    }
    if !node.range.is_empty() {
        parts.push(format!("range={}", node.range));
    }
    parts.join(";")
}

fn in_view(node: &Node, include_noninteractive: bool) -> bool {
    node.extra.text_surface || is_interactive(&node.role) || (include_noninteractive && NONINTERACTIVE_ROLES.contains(&node.role.as_str()))
}

/// One listed element: its reply object and its text line. `mark` is its
/// number on the page, from 1, and `source` the desktop's, for a node that
/// names none.
pub(super) fn element_entry(node: &Node, reference: &str, mark: i64, source: &'static str) -> (Obj, String) {
    let cx = (node.x + node.width / 2.0).round() as i64;
    let cy = (node.y + node.height / 2.0).round() as i64;
    // Help text that only repeats the name tells nothing.
    let help = node.extra.help.trim();
    let help = (!help.eq_ignore_ascii_case(node.name.trim())).then_some(help).filter(|help| !help.is_empty());
    let details = element_details(node, help);
    let actions = element_actions(node);
    let mut element = crate::obj! {
        "mark" => mark,
        "ref" => reference,
        "source" => source_or(node.extra.source, source),
        "role" => node.role.clone(),
        "name" => format_value(&node.name, 200),
        "value" => format_value(&node.value, 300),
        "state" => node_state(node),
        "enabled" => node.enabled,
        "x" => node.x.round() as i64,
        "y" => node.y.round() as i64,
        "width" => node.width.round() as i64,
        "height" => node.height.round() as i64,
        "center_x" => cx,
        "center_y" => cy,
        "actions" => actions,
    };
    if !node.accelerator.is_empty() {
        element.insert("accelerator".into(), json!(format_value(&node.accelerator, 40)));
    }
    if !node.extra.access_key.is_empty() {
        element.insert("access_key".into(), json!(format_value(&node.extra.access_key, 40)));
    }
    if let Some(help) = help {
        element.insert("help".into(), json!(format_value(help, 120)));
    }
    let disabled = if node.enabled { "" } else { " (disabled)" };
    let detail_text = if details.is_empty() { String::new() } else { format!(" {}", details.join(" ")) };
    let line = format!("[{reference}] {} \"{}\"{disabled}{detail_text} @{cx},{cy}", node.role, format_value(&node.name, 80));
    (element, line)
}

fn element_details(node: &Node, help: Option<&str>) -> Vec<String> {
    let msaa = node.extra.source == MSAA;
    let mut details = Vec::new();
    if msaa {
        details.push(format!("source={MSAA}"));
    }
    if !node.automation_id.is_empty() {
        details.push(format!("id=\"{}\"", format_value(&node.automation_id, 80)));
    }
    if !node.accelerator.is_empty() {
        details.push(format!("accelerator=\"{}\"", format_value(&node.accelerator, 40)));
    }
    if !node.extra.access_key.is_empty() {
        details.push(format!("access_key=\"{}\"", format_value(&node.extra.access_key, 40)));
    }
    if let Some(help) = help {
        details.push(format!("help=\"{}\"", format_value(help, 120)));
    }
    if !node.value.is_empty() {
        details.push(format!("value=\"{}\"", format_value(&node.value, 120)));
    }
    for (label, value) in [("toggle", &node.toggle), ("selected", &node.selected), ("expanded", &node.expanded), ("range", &node.range)] {
        if !value.is_empty() {
            details.push(format!("{label}={value}"));
        }
    }
    if msaa {
        for (label, value, maximum) in
            [("role", &node.extra.native_role, 80), ("state", &node.extra.native_state, 120), ("default_action", &node.extra.default_action, 80)]
        {
            if !value.is_empty() {
                details.push(format!("{label}=\"{}\"", format_value(value, maximum)));
            }
        }
    }
    details
}

fn element_actions(node: &Node) -> Vec<&'static str> {
    let mut actions = Vec::new();
    if node.enabled {
        actions.push("click");
    }
    if node.can_invoke {
        actions.push("invoke");
    }
    if node.can_set_value {
        actions.push("set_value");
    }
    if node.can_toggle {
        actions.push("toggle");
    }
    if node.can_scroll {
        actions.push("scroll");
    }
    actions
}

/// Whether a capture of the visible part leaves the node out: it is off
/// screen or entirely outside the window.
fn hidden(info: &WindowInfo, node: &Node) -> bool {
    let (x, y, width, height) = (info.x as f64, info.y as f64, info.width as f64, info.height as f64);
    node.offscreen || node.x + node.width <= x || node.x >= x + width || node.y + node.height <= y || node.y >= y + height
}

/// The key two nodes of one place and name share (Snapshot-Window's
/// DedupeKey).
pub(super) fn dedupe_key(node: &Node) -> String {
    format!("{}|{}|{}|{}|{}|{}", node.x.round(), node.y.round(), node.width.round(), node.height.round(), node.name.to_lowercase(), node.role.to_lowercase())
}

/// What a capture keeps of the nodes a second API adds (Snapshot-Window's
/// filters, with `role` and `query` lowercased).
pub(super) struct View<'a> {
    pub(super) window: &'a WindowInfo,
    pub(super) visible_only: bool,
    pub(super) include_noninteractive: bool,
    pub(super) role: &'a str,
    pub(super) query: &'a str,
}

pub(super) fn select_uia(nodes: Vec<Node>, view: &View) -> (Vec<Node>, HashMap<String, usize>) {
    let mut found: Vec<Node> = Vec::new();
    let mut seen: HashMap<String, usize> = HashMap::new();
    for node in nodes {
        if !node.width.is_finite() || node.width <= 0.0 || node.height <= 0.0 {
            continue;
        }
        if !in_view(&node, view.include_noninteractive) {
            continue;
        }
        if view.visible_only && hidden(view.window, &node) {
            continue;
        }
        if !view.role.is_empty() && node.role.to_lowercase() != view.role {
            continue;
        }
        let search = format!("{} {} {} {}", node.name, node.automation_id, node.value, node.role).to_lowercase();
        if !view.query.is_empty() && !search.contains(view.query) {
            continue;
        }
        if let Entry::Vacant(slot) = seen.entry(dedupe_key(&node)) {
            slot.insert(found.len());
            found.push(node);
        }
    }
    (found, seen)
}

/// An MSAA node's capabilities, and a report-view list item's value, which
/// its proxy carries in the description (Get-MsaaObservation).
fn observe_native(node: &mut Node) {
    if node.value.trim().is_empty() && node.role == "ListItem" {
        node.value = node.extra.description.clone();
    }
    node.can_invoke = !node.extra.default_action.trim().is_empty();
    node.can_set_value = matches!(node.role.as_str(), "Edit" | "ComboBox");
}

/// UIA bounds a native control by its window rect and MSAA by its client
/// area, a border apart: the same named control inside that border, a few
/// pixels smaller, is one element.
fn within_border(uia: &Node, native: &Node) -> bool {
    native.x >= uia.x - 1.0
        && native.y >= uia.y - 1.0
        && native.x + native.width <= uia.x + uia.width + 1.0
        && native.y + native.height <= uia.y + uia.height + 1.0
        && uia.width - native.width <= 8.0
        && uia.height - native.height <= 8.0
}

pub(super) fn merge_native(found: &mut Vec<Node>, seen: &mut HashMap<String, usize>, native: Vec<Node>, view: &View) {
    let identity = |node: &Node| format!("{}|{}", node.name.to_lowercase(), node.role.to_lowercase());
    let mut by_identity: HashMap<String, Vec<usize>> = HashMap::new();
    for (index, node) in found.iter().enumerate() {
        by_identity.entry(identity(node)).or_default().push(index);
    }
    for mut node in native {
        if view.visible_only && hidden(view.window, &node) {
            continue;
        }
        if matches!(node.role.as_str(), "Window" | "Client") {
            continue;
        }
        if !view.include_noninteractive && !is_interactive(&node.role) {
            continue;
        }
        if !view.role.is_empty() && node.role.to_lowercase() != view.role {
            continue;
        }
        observe_native(&mut node);
        let search = format!("{} {} {} {} {} {}", node.name, node.value, node.extra.native_role, node.extra.native_state, node.extra.default_action, node.role)
            .to_lowercase();
        if !view.query.is_empty() && !search.contains(view.query) {
            continue;
        }
        let key = dedupe_key(&node);
        let existing = seen
            .get(&key)
            .copied()
            .or_else(|| by_identity.get(&identity(&node)).and_then(|candidates| candidates.iter().copied().find(|index| within_border(&found[*index], &node))));
        let adds_capability =
            existing.is_some_and(|index| (node.can_invoke && !found[index].can_invoke) || (node.can_set_value && !found[index].can_set_value));
        if existing.is_some() && !adds_capability {
            continue;
        }
        if existing.is_none() {
            seen.insert(key, found.len());
        }
        found.push(node);
    }
}
