//! Accessibility captures and the semantic actions that act on their refs.

mod invoke;
mod merge;
mod observable;
mod predicates;
#[cfg(test)]
mod tests;
mod value;

use self::merge::{View, element_entry, merge_native, select_uia, source_or};
use super::{Host, Res};
use crate::a11y::{Accessibility, CANDIDATE_LIMIT, Node, integrity_refusal, truncation_warning};
use crate::obj;
use crate::observer::now_ms;
use crate::platform::WindowInfo;
use crate::protocol::{Obj, Req};
use crate::session::RefRecord;
use serde_json::{Value, json};

/// A short stable digest for continuation tokens.
fn fingerprint(value: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in value.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

struct Page<'a> {
    window: &'a WindowInfo,
    generation: i64,
    offset: usize,
    end: usize,
    bound_key: Option<&'a str>,
    include_structure: bool,
}

/// Ends a bounded snapshot's deadline with the snapshot, however it ends, so
/// no later read inherits it.
struct DeadlineScope<'a>(&'a dyn Accessibility);

impl Drop for DeadlineScope<'_> {
    fn drop(&mut self) {
        self.0.set_deadline(None);
    }
}

impl Host {
    pub(in crate::host) fn accessibility(&self) -> Res<&dyn Accessibility> {
        let a11y = self
            .desktop
            .accessibility()
            .ok_or_else(|| format!("accessibility_unavailable: {} exposes no accessibility tree to this host", self.desktop.name()))?;
        a11y.available()?;
        Ok(a11y)
    }

    /// Assert-AccessibleIntegrity (observation.ps1:273-277): Windows hides
    /// the controls of a window above this host's integrity.
    fn assert_accessible_integrity(&self, handle: crate::platform::Wid) -> Res<()> {
        match self.desktop.integrity(handle).as_ref().and_then(integrity_refusal) {
            Some(refusal) => Err(refusal),
            None => Ok(()),
        }
    }

    fn register_page(&self, found: &[Node], page: &Page) -> (Vec<Value>, Vec<String>) {
        let mut elements = Vec::new();
        let mut lines = Vec::new();
        for (index, node) in found.iter().enumerate().take(page.end).skip(page.offset) {
            let position = index - page.offset;
            let reference = format!("s{}:e{position}", page.generation);
            let record = RefRecord::new(node, page.window.id(), page.generation);
            let bound = page.bound_key == Some(record.identity.as_str());
            let mark = position as i64 + 1;
            let (mut element, line) = element_entry(node, &reference, mark, self.desktop.element_source());
            self.session(|session| {
                session.refs.insert(reference.clone(), record);
                session.marks.insert(mark, reference.clone());
            });
            if bound {
                element.insert("bound_ref".into(), json!(true));
                element.insert("is_password".into(), json!(node.element.masked()));
            }
            if page.include_structure {
                for (key, value) in node.element.structure() {
                    element.insert(key, value);
                }
            }
            elements.push(Value::Object(element));
            lines.push(line);
        }
        (elements, lines)
    }

    pub(in crate::host) fn snapshot_window(&self, req: &Req) -> Res<Obj> {
        let started = now_ms();
        let info = self.resolve_window(req)?;
        let a11y = self.accessibility()?;
        // Refused before the session is touched, so the refs of the capture
        // the caller still holds stay valid.
        self.assert_accessible_integrity(info.handle)?;
        let bounded = req.truthy("bounded");
        // A bounded capture gives every provider read one shared budget
        // (Snapshot-Window's MixUiaDeadline).
        let _deadline = bounded.then(|| {
            a11y.set_deadline(req.int("deadline_ms").filter(|ms| *ms > 0).map(|ms| ms as u64));
            DeadlineScope(a11y)
        });
        let (expected_continuation, bound_key, generation) = self.session(|session| {
            let expected = session.continuation.take();
            // A ref the request names is read before the refs are retired:
            // the element it points at is marked in the reply by an identity
            // that survives this snapshot's new refs.
            let bound =
                req.str("ref").and_then(|reference| session.refs.get(&reference)).map(|record| record.identity.clone()).filter(|identity| !identity.is_empty());
            session.invalidate_refs();
            session.marks.clear();
            (expected, bound, session.generation)
        });
        let visible_only = if req.has("visible_only") { req.truthy("visible_only") } else { true };
        let include_noninteractive = req.truthy("include_noninteractive");
        let include_structure = req.truthy("include_structure");
        let max = req.int("max_elements").unwrap_or(200);
        if !(1..=1000).contains(&max) {
            return Err("max_elements must be 1..1000".into());
        }
        let max = max as usize;
        let query = req.text("query").trim().to_lowercase();
        let role_filter = req.text("role").trim().to_lowercase();
        let fingerprint =
            fingerprint(&json!([info.id(), max, visible_only, include_noninteractive, include_structure, bounded, query, role_filter]).to_string());
        let mut offset = 0usize;
        let mut continuation_total = None;
        if let Some(token) = req.str("continuation") {
            let (token_offset, token_total) = parse_continuation(&token, generation, expected_continuation.as_deref(), &fingerprint)?;
            offset = token_offset;
            continuation_total = Some(token_total);
        }
        let find_started = now_ms();
        let mut nodes = a11y.snapshot(&info, include_noninteractive, CANDIDATE_LIMIT + 1)?;
        let find_ms = now_ms() - find_started;
        // A tree past the limit is cut there, with a note, not refused.
        let mut warnings = Vec::new();
        if nodes.len() > CANDIDATE_LIMIT {
            nodes.truncate(CANDIDATE_LIMIT);
            warnings.push(truncation_warning());
        }
        let format_started = now_ms();
        let candidate_count = nodes.len();
        let view = View { window: &info, visible_only, include_noninteractive, role: &role_filter, query: &query };
        let (mut found, mut seen) = select_uia(nodes, &view);
        let format_ms = now_ms() - format_started;
        // The second tree is read after the first was filtered: a bounded
        // capture skips it when UIA already supplied the page.
        let msaa_started = now_ms();
        let (native, native_candidates, warning) = a11y.enrich(&info, found.len(), bounded, offset + max, candidate_count)?;
        let msaa_snapshot_ms = now_ms() - msaa_started;
        let candidate_count = candidate_count + native_candidates;
        merge_native(&mut found, &mut seen, native, &view);
        if continuation_total.is_some_and(|total| total != found.len()) {
            return Err("continuation is stale because the observed tree changed; capture the first page again".into());
        }
        let view_name = if include_noninteractive { "all" } else { "interactive" };
        let mut lines = vec![
            format!("Window: {} [{}]", info.title, info.id()),
            format!("Elements: total={} candidates={candidate_count} view={view_name} offset={offset} max={max} generation={generation}", found.len()),
        ];
        warnings.extend(warning);
        for warning in warnings {
            lines.push(format!("Warning: {warning}"));
        }
        let end = found.len().min(offset + max);
        let continuation = (end < found.len()).then(|| format!("{generation}:{end}:{fingerprint}:{}", found.len()));
        let page = Page { window: &info, generation, offset, end, bound_key: bound_key.as_deref(), include_structure };
        let (elements, element_lines) = self.register_page(&found, &page);
        lines.extend(element_lines);
        if found.is_empty() {
            lines.push("(no matching elements found)".into());
        }
        if let Some(token) = &continuation {
            lines.push(format!("Continuation: {token}"));
        }
        self.session(|session| session.continuation = continuation.clone());
        Ok(obj! {
            "text" => lines.join("\n"),
            "window_id" => info.id(),
            "generation" => generation,
            "total_elements" => found.len(),
            "continuation" => continuation,
            "elements" => elements,
            "timings_ms" => json!({
                "a11y_find_ms": find_ms,
                "a11y_format_ms": format_ms,
                "msaa_snapshot_ms": msaa_snapshot_ms,
                "total_ms": now_ms() - started,
            }),
        })
    }
}

/// The `(offset, total)` of a continuation token that this session issued for this exact request.
fn parse_continuation(token: &str, generation: i64, expected: Option<&str>, fingerprint: &str) -> Res<(usize, usize)> {
    let parts: Vec<&str> = token.split(':').collect();
    let parsed = (parts.len() == 4).then(|| (parts[0].parse::<i64>().ok(), parts[1].parse::<usize>().ok(), parts[3].parse::<usize>().ok()));
    match parsed {
        Some((Some(token_generation), Some(offset), Some(total)))
            if token_generation == generation - 1 && offset <= total && expected == Some(token) && parts[2] == fingerprint =>
        {
            Ok((offset, total))
        }
        _ => Err("continuation is stale or incompatible; capture the first page again".into()),
    }
}
