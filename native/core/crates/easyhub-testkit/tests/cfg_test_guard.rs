//! A replay in `crates/<lib>-replays` runs against its library compiled without `cfg(test)` but with the feature
//! `test-support`. So in a library whose replays moved out, a bare `test` cfg predicate on anything but a module of
//! tests would make the replay exercise other code than the same test did inside the library: such a site is written
//! `any(test, feature = "test-support")`. This guard fails on any other bare `test` predicate, unless it is listed in
//! [`ALLOWED`] with its reason.
//!
//! `cfg(test)` is per crate: the crates below these libraries were compiled without it for the library's own tests
//! too, so moving a test out of the library changes nothing for them.

use std::path::Path;

/// The libraries whose replays run from a separate package.
const LIBRARIES: &[&str] = &["easyhub-core", "easyhub-core-session"];

/// `(file under the crates dir, the item the predicate is on, why it may stay bare)`.
const ALLOWED: &[(&str, &str, &str)] = &[
    (
        "easyhub-core-session/src/session/store.rs",
        "pub(super) fn shape_now(",
        "a reader of the inline sensitive_carry tests alone: under `test-support` it would be unused",
    ),
    (
        "easyhub-core-session/src/session/store.rs",
        "pub(super) fn shape_and_open(",
        "a reader of the inline sensitive_carry tests alone: under `test-support` it would be unused",
    ),
    (
        "easyhub-core-session/src/session/prompt_submission.rs",
        "pub(crate) fn import_in_memory(",
        "the intake of the in-memory stores of the inline prompt_submission and phone_chat tests alone: under `test-support` it would be unused",
    ),
    (
        "easyhub-core-session/src/session/agent_registry/rows.rs",
        "pub fn total(&self) -> usize {",
        "only the inline agent_registry/tests.rs work-budget assertions call Counts::total; rows is a private module and those tests stay in the library, while moved replays use the existing individual counters",
    ),
    (
        "easyhub-core-session/src/session/secret_input/human_only.rs",
        "struct NoTakeovers;",
        "constructed only by the private free_lock fixture below, whose callers are the inline human_only/computer tests and the cfg(test) card_holds_tests/human_only_merge_tests modules",
    ),
    (
        "easyhub-core-session/src/session/secret_input/human_only.rs",
        "impl TakeoverHolds for NoTakeovers {",
        "implements only the NoTakeovers stand-in constructed by free_lock for inline secret_input tests; no production or moved replay caller can reach this private type",
    ),
    (
        "easyhub-core-session/src/session/secret_input/human_only.rs",
        "pub(super) fn free_lock() -> Arc<HumanOnlyLock> {",
        "called only by the inline human_only.rs and computer.rs tests plus card_holds_tests.rs and human_only_merge_tests.rs, both cfg(test) modules in secret_input.rs; moved replays do not call this parent-private fixture",
    ),
    (
        "easyhub-core/src/run_host/mod.rs",
        "mod grep_args;",
        "a module of its own inline tests only: nothing else calls `prepare_grep_args`, so a replay build loses nothing by not compiling it",
    ),
    (
        "easyhub-core-session/src/session/store.rs",
        "pub(super) fn of_one_read(",
        "a reader of the inline sensitive_carry_tests alone: under `test-support` it would be unused",
    ),
    (
        "easyhub-core-session/src/session/store.rs",
        "pub(super) fn of_no_log(",
        "a shape for the inline context_lens tests alone: under `test-support` it would be unused",
    ),
    (
        "easyhub-core-session/src/session/store.rs",
        "pub(super) fn tell_released(",
        "a release notice for the inline sensitive_carry_tests alone: under `test-support` it would be unused",
    ),
    (
        "easyhub-core-session/src/session/store.rs",
        "pub(super) fn context_len_kept_and_counted(",
        "a reader of the inline sensitive_carry_tests alone: under `test-support` it would be unused",
    ),
    (
        "easyhub-core-session/src/session/store.rs",
        "pub(super) fn shape_refused(",
        "a reader of the inline sensitive_carry_tests alone: under `test-support` it would be unused",
    ),
    (
        "easyhub-core-session/src/session/new_task.rs",
        "pub(super) writes: Mutex<Vec<(String, bool)>>,",
        "a record only the inline tests read (`pub(super)`): kept for a replay build it would grow for the life of its daemon, read by no one",
    ),
    ("easyhub-core-session/src/session/new_task.rs", "writes: Mutex::default(),", "the record above"),
    ("easyhub-core-session/src/session/new_task.rs", "lock(&self.writes).push(", "the record above"),
    (
        "easyhub-core-session/src/session/control.rs",
        "pub ask_marked: std::sync::atomic::AtomicBool,",
        "a turn mark only the inline tests set (`delete_idle_tests`; they write no turn rows, as Node's `markSessionAskStart` does not): a replay build has no one to set it, so it reads false there as in a release build",
    ),
    ("easyhub-core-session/src/session/directory.rs", "ask_marked: Default::default(),", "the mark above"),
    (
        "easyhub-core-session/src/session/actor/predicates.rs",
        "pub(super) fn ask_marked(&self) -> bool {",
        "the mark above, and the release build's constant in its place",
    ),
    (
        "easyhub-core-session/src/session/control.rs",
        "pub fn plant_retry(",
        "a failed turn's retry only the inline turn_ops_tests plant: under `test-support` it would be unused, and a replay build has no one to plant it",
    ),
    ("easyhub-core-session/src/session/control.rs", "pub fn planted_retry(", "the planted retry above"),
    ("easyhub-core-session/src/session/control.rs", "retry: Option<super::quota_lane::RetryTurn>,", "the planted retry above"),
    ("easyhub-core-session/src/session/actor/queue.rs", "if let Some(retry) = self.cell.stop_latches.planted_retry(", "the planted retry above"),
    ("easyhub-core-session/src/session/actor/inbox.rs", "AskEnded,", "the end of the mark above: only the inline tests send it"),
    ("easyhub-core-session/src/session/actor/inbox.rs", "Inbox::AskEnded => {", "the end of the mark above"),
    (
        "easyhub-core-session/src/session/control.rs",
        "pub fn latched_count(",
        "a read of the stop latches for the inline tests alone: under `test-support` it would be unused",
    ),
    ("easyhub-core-session/src/session/store.rs", "pub(super) fn refuse_next_projection(", "a fault injection into the projector, for the inline tests alone"),
    (
        "easyhub-core-session/src/session/store.rs",
        "fn spawn_with<P, Q, C>(project: P) -> Self",
        "a projector over a stand-in projection, for the inline projector tests alone: under `test-support` it would be unused",
    ),
    (
        "easyhub-core-session/src/session/agent_registry/mod.rs",
        "walks: std::sync::atomic::AtomicUsize,",
        "a count of the agent-session listings only the inline agent_registry/tests.rs read: kept for a replay build it would be written and read by no one",
    ),
    ("easyhub-core-session/src/session/agent_registry/mod.rs", "walks: std::sync::atomic::AtomicUsize::new(0),", "the count above"),
    ("easyhub-core-session/src/session/agent_registry/mod.rs", "self.walks.fetch_add(1, std::sync::atomic::Ordering::SeqCst);", "the count above"),
    (
        "easyhub-core-session/src/session/agent_registry/store_workers.rs",
        "pub(crate) async fn idle(&self) {",
        "a wait for the writers' tasks, for the inline write_marks and release_receipt tests alone: under `test-support` it would be unused",
    ),
    (
        "easyhub-core-session/src/session/agent_registry/store_workers.rs",
        "pub(crate) fn ledger_len(&self) -> usize {",
        "a read of the outcome ledger, for the inline write_marks tests alone: under `test-support` it would be unused",
    ),
    (
        "easyhub-core/src/run_host/result_reuse.rs",
        "fn has_session(&self, session_id: &str) -> bool {",
        "private cache-presence reader for the inline result_reuse tests alone: under `test-support` it would be unused",
    ),
    (
        "easyhub-core-session/src/session/agent_registry/store_workers.rs",
        "pub(super) fn changed_counts(&self) -> (usize, usize) {",
        "a reader of the change-map counts for the inline store_workers tests alone: under `test-support` it would be unused",
    ),
    (
        "easyhub-core-session/src/session/mark_journal.rs",
        "type SyncDirHook = Box<dyn FnMut(&Path) -> Result<(), String> + Send>;",
        "fault-injection hook for the inline mark_journal tests alone: under `test-support` it would be unused",
    ),
    (
        "easyhub-core-session/src/session/mark_journal.rs",
        "type ForgetHook = Box<dyn FnMut(&str) -> Option<Result<(), String>> + Send>;",
        "the fault-injection hooks above",
    ),
    (
        "easyhub-core-session/src/session/mark_journal.rs",
        "type PendingIoHook = Box<dyn FnMut(&Path) -> Result<(), String> + Send>;",
        "the fault-injection hooks above",
    ),
    (
        "easyhub-core-session/src/session/mark_journal.rs",
        "pub(crate) fn set_pending_io_hook(&self, hook: Option<PendingIoHook>) {",
        "the fault-injection hooks above",
    ),
    (
        "easyhub-core-session/src/session/mark_journal.rs",
        "pub(crate) fn take_published_paths(&self) -> Vec<PathBuf> {",
        "a reader of the files the journal published, for the inline mark_journal tests alone: under `test-support` it would be unused",
    ),
    (
        "easyhub-core-session/src/session/mark_journal.rs",
        "pub(crate) fn take_pending_dir_reads(&self) -> usize {",
        "the reader above, of the pending-folder reads",
    ),
    ("easyhub-core-session/src/session/mark_journal.rs", "self.test_hooks.publishes.lock()", "the readers above"),
    ("easyhub-core-session/src/session/mark_journal.rs", "self.test_hooks.pending_dir_reads.fetch_add(", "the readers above"),
    (
        "easyhub-core-session/src/session/mark_journal.rs",
        "if let Some(hook) = self.test_hooks.pending_io.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {",
        "the fault-injection hooks above",
    ),
    (
        "easyhub-core-session/src/session/mark_journal.rs",
        "pub(crate) fn forget_session(&self, session: &str) -> Result<(), String> {",
        "one session's forgetting, called by the inline mark_journal tests alone: under `test-support` it would be unused",
    ),
    (
        "easyhub-core-session/src/session/mark_journal.rs",
        "if let Some(result) = self.test_hooks.forget.lock().unwrap_or_else(PoisonError::into_inner).as_mut().and_then(|hook| hook(id)) {",
        "the fault-injection hooks above",
    ),
    ("easyhub-core-session/src/session/mark_journal.rs", "struct TestHooks {", "the fault-injection hooks above"),
    ("easyhub-core-session/src/session/mark_journal.rs", "test_hooks: TestHooks,", "the fault-injection hooks above"),
    ("easyhub-core-session/src/session/mark_journal.rs", "test_hooks: TestHooks::default(),", "the fault-injection hooks above"),
    (
        "easyhub-core-session/src/session/mark_journal.rs",
        "pub(crate) fn set_sync_dir_hook(&self, hook: Option<SyncDirHook>) {",
        "the fault-injection hooks above",
    ),
    ("easyhub-core-session/src/session/mark_journal.rs", "pub(crate) fn set_forget_hook(&self, hook: Option<ForgetHook>) {", "the fault-injection hooks above"),
    ("easyhub-core-session/src/session/mark_journal.rs", "if let Some(parent) = path.parent()", "the fault-injection hooks above"),
    (
        "easyhub-core-session/src/session/mark_journal.rs",
        "if let Some(hook) = self.test_hooks.sync_dir.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {",
        "the fault-injection hooks above",
    ),
    (
        "easyhub-core-session/src/session/run.rs",
        "pub(crate) async fn finish_consume_steers_for_test(",
        "a steer-consumption helper for the inline run tests alone: under `test-support` it would be unused",
    ),
    (
        "easyhub-core-session/src/session/thread_ops.rs",
        "fn gates_held(&self) -> (usize, usize) {",
        "private gate-count reader for the inline thread_ops tests alone: under `test-support` it would be unused",
    ),
    (
        "easyhub-core-session/src/session/transcript_writer.rs",
        "fn writers_held(&self) -> usize {",
        "private writer-count reader for the inline transcript_writer tests alone: under `test-support` it would be unused",
    ),
    (
        "easyhub-core-session/src/session/transcript_writer.rs",
        "fn draining_held(&self) -> usize {",
        "private draining-count reader for the inline transcript_writer tests alone: under `test-support` it would be unused",
    ),
];

fn is_ident_continue(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// If `text[i..]` starts with a raw string literal (`r"..."`, `r#"..."#`, `br"..."`, `cr"..."`),
/// returns the byte index immediately after its closing delimiter (or `text.len()` if unterminated).
fn raw_string_end(text: &str, i: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    if i > 0 && is_ident_continue(bytes[i - 1]) {
        return None;
    }
    let r_pos = match bytes.get(i).copied() {
        Some(b'r') => i,
        Some(b'b' | b'c') if bytes.get(i + 1) == Some(&b'r') => i + 1,
        _ => return None,
    };
    let mut j = r_pos + 1;
    while bytes.get(j) == Some(&b'#') {
        j += 1;
    }
    let hashes = j - (r_pos + 1);
    if bytes.get(j) != Some(&b'"') {
        return None;
    }
    j += 1;
    while j < bytes.len() {
        if bytes[j] == b'"' && bytes[j + 1..].len() >= hashes && bytes[j + 1..j + 1 + hashes].iter().all(|&b| b == b'#') {
            return Some(j + 1 + hashes);
        }
        j += 1;
    }
    Some(bytes.len())
}

/// If `text[i..]` starts with a `//` line comment or nested `/* ... */` block comment,
/// returns the byte index immediately after it (leaving `\n` unconsumed for line comments).
fn skip_comment(text: &str, i: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    if bytes.get(i) != Some(&b'/') {
        return None;
    }
    match bytes.get(i + 1).copied() {
        Some(b'/') => {
            let mut j = i + 2;
            while j < bytes.len() && bytes[j] != b'\n' {
                j += 1;
            }
            Some(j)
        }
        Some(b'*') => {
            let mut j = i + 2;
            let mut depth = 1usize;
            while j < bytes.len() && depth > 0 {
                if bytes[j] == b'/' && bytes.get(j + 1) == Some(&b'*') {
                    depth += 1;
                    j += 2;
                } else if bytes[j] == b'*' && bytes.get(j + 1) == Some(&b'/') {
                    depth -= 1;
                    j += 2;
                } else {
                    j += 1;
                }
            }
            Some(j)
        }
        _ => None,
    }
}

/// If `text[i..]` starts with a Rust string, raw string, or character literal,
/// returns the byte index immediately after it. Lifetimes (`'a`) return `None`.
fn skip_literal(text: &str, i: usize) -> Option<usize> {
    if let Some(end) = raw_string_end(text, i) {
        return Some(end);
    }
    let bytes = text.as_bytes();
    match bytes.get(i).copied() {
        Some(b'"') => {
            let mut j = i + 1;
            while j < bytes.len() {
                match bytes[j] {
                    b'\\' => {
                        j += 1;
                        if j < bytes.len() {
                            j += text[j..].chars().next().map_or(1, char::len_utf8);
                        }
                    }
                    b'"' => return Some(j + 1),
                    _ => j += 1,
                }
            }
            Some(bytes.len())
        }
        Some(b'\'') => {
            let next = bytes.get(i + 1).copied()?;
            if next == b'\\' {
                let mut j = i + 2;
                if j < bytes.len() {
                    j += text[j..].chars().next().map_or(1, char::len_utf8);
                }
                while j < bytes.len() && bytes[j] != b'\'' && bytes[j] != b'\n' {
                    j += 1;
                }
                return (bytes.get(j) == Some(&b'\'')).then_some(j + 1);
            }
            let ch = text[i + 1..].chars().next()?;
            let after = i + 1 + ch.len_utf8();
            (ch != '\'' && ch != '\n' && bytes.get(after) == Some(&b'\'')).then_some(after + 1)
        }
        _ => None,
    }
}

fn skip_comment_or_literal(text: &str, i: usize) -> Option<usize> {
    skip_comment(text, i).or_else(|| skip_literal(text, i))
}

fn skip_trivia(text: &str, mut i: usize) -> usize {
    let bytes = text.as_bytes();
    while i < bytes.len() {
        if bytes[i].is_ascii_whitespace() {
            i += 1;
        } else if let Some(next) = skip_comment(text, i) {
            i = next;
        } else {
            break;
        }
    }
    i
}

/// Byte index immediately after the matching `close` for the first `open` in `text`,
/// skipping comments, string/raw-string literals, and character literals.
fn balanced_end(text: &str, open: u8, close: u8) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    let mut i = 0;
    while i < bytes.len() {
        if !bytes[i].is_ascii() {
            i += 1;
            continue;
        }
        if let Some(next) = skip_comment_or_literal(text, i) {
            i = next;
            continue;
        }
        if bytes[i] == open {
            depth += 1;
        } else if bytes[i] == close {
            depth = depth.checked_sub(1)?;
            if depth == 0 {
                return Some(i + 1);
            }
        }
        i += 1;
    }
    None
}

/// The item an attribute applies to: scans forward from `after`, skipping whitespace, comments,
/// and any outer `#[...]` attributes (inline or multi-line), then returns the first line of the item.
fn item_after(text: &str, after: usize) -> String {
    let bytes = text.as_bytes();
    let mut i = after;
    loop {
        i = skip_trivia(text, i);
        if bytes.get(i) == Some(&b'#') {
            let j = skip_trivia(text, i + 1);
            if bytes.get(j) == Some(&b'[') {
                if let Some(off) = balanced_end(&text[j..], b'[', b']') {
                    i = j + off;
                    continue;
                }
                return String::new();
            }
        }
        break;
    }
    let rest = &text[i..];
    let line_end = rest.find('\n').unwrap_or(rest.len());
    rest[..line_end].trim().to_owned()
}

fn is_test_module(item: &str) -> bool {
    let item = item.trim_start_matches("pub(crate) ").trim_start_matches("pub(super) ").trim_start_matches("pub ");
    let Some(name) = item.strip_prefix("mod ") else { return false };
    let name: String = name.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
    ["tests", "test", "golden", "goldens"].iter().any(|end| name.ends_with(end))
}

/// Normalizes a `cfg`, `cfg_attr`, or `cfg!` site onto one line: strips comments outside literals,
/// keeps string/char literals verbatim, collapses whitespace, and drops trailing commas before closing delimiters.
fn normalize_site(site: &str) -> String {
    let bytes = site.as_bytes();
    let mut out = String::with_capacity(site.len());
    let mut pending_space = false;
    let flush_space = |out: &mut String, pending: &mut bool| {
        if *pending && !out.is_empty() && !matches!(out.as_bytes().last(), Some(b'(' | b'[' | b'{' | b'#' | b'!')) {
            out.push(' ');
        }
        *pending = false;
    };
    let mut i = 0;
    while i < bytes.len() {
        if !bytes[i].is_ascii() {
            flush_space(&mut out, &mut pending_space);
            let ch = site[i..].chars().next().expect("valid utf-8");
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        if bytes[i].is_ascii_whitespace() {
            pending_space = true;
            i += 1;
            continue;
        }
        if let Some(next) = skip_comment(site, i) {
            pending_space = true;
            i = next;
            continue;
        }
        if let Some(next) = skip_literal(site, i) {
            flush_space(&mut out, &mut pending_space);
            out.push_str(&site[i..next]);
            i = next;
            continue;
        }
        let b = bytes[i];
        if matches!(b, b')' | b']' | b'}') {
            if out.ends_with(',') {
                out.pop();
            }
            pending_space = false;
            out.push(b as char);
        } else if b == b',' {
            out.push(',');
            pending_space = true;
        } else if matches!(b, b'[' | b'(' | b'{' | b'!') {
            pending_space = false;
            out.push(b as char);
        } else if b == b'=' {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push('=');
            pending_space = true;
        } else {
            flush_space(&mut out, &mut pending_space);
            out.push(b as char);
        }
        i += 1;
    }
    out
}

/// Replaces string/raw-string/char literals with spaces so words inside literals do not match as `cfg` identifiers.
fn strip_literals(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < bytes.len() {
        if !bytes[i].is_ascii() {
            let ch = text[i..].chars().next().expect("valid utf-8");
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        if let Some(next) = skip_literal(text, i) {
            out.push(' ');
            i = next;
            continue;
        }
        out.push(bytes[i] as char);
        i += 1;
    }
    out
}

/// True when the interior of `#[...]` or `#![...]` starts with a `cfg(...)` or `cfg_attr(...)` attribute path.
fn is_cfg_attr_head(text: &str, mut i: usize) -> bool {
    let bytes = text.as_bytes();
    let mut last_ident;
    loop {
        i = skip_trivia(text, i);
        if bytes.get(i) == Some(&b':') && bytes.get(i + 1) == Some(&b':') {
            i += 2;
            i = skip_trivia(text, i);
        }
        let start = i;
        while i < bytes.len() && is_ident_continue(bytes[i]) {
            i += 1;
        }
        if i == start {
            return false;
        }
        last_ident = &text[start..i];
        i = skip_trivia(text, i);
        if bytes.get(i) == Some(&b':') && bytes.get(i + 1) == Some(&b':') {
            i += 2;
            continue;
        }
        break;
    }
    matches!(last_ident, "cfg" | "cfg_attr") && bytes.get(i) == Some(&b'(')
}

/// True only when `site` is `#[cfg_attr(not(test), allow(..))]` (or `#![...]`) with no extra attributes.
fn is_lint_only_cfg_attr(site: &str) -> bool {
    let Some(rest) = site.strip_prefix("#![cfg_attr(not(test), ").or_else(|| site.strip_prefix("#[cfg_attr(not(test), ")) else {
        return false;
    };
    let Some(inner) = rest.strip_suffix(")]").map(str::trim) else {
        return false;
    };
    let Some(args) = inner.strip_prefix("allow") else {
        return false;
    };
    args.starts_with('(') && balanced_end(args, b'(', b')') == Some(args.len())
}

fn push_if_bare_test_site(text: &str, begin: usize, end: usize, out: &mut Vec<(usize, String, String)>) {
    let site = normalize_site(&text[begin..end]);
    let unwrapped = site.replace(r#"any(test, feature = "test-support")"#, "");
    let without_literals = strip_literals(&unwrapped);
    let names_test = without_literals.split(|c: char| !(c.is_alphanumeric() || c == '_')).any(|word| word == "test");
    if names_test && !is_lint_only_cfg_attr(&site) {
        let line = text[..end].matches('\n').count();
        let item = item_after(text, end);
        out.push((line, site, item));
    }
}

/// The `cfg`, `cfg_attr` and `cfg!` sites of a file that name `test` outside `any(test, feature = "test-support")`,
/// each with the index of the line it ends on, its normalized text, and the item it applies to.
fn bare_sites_with_items(text: &str) -> Vec<(usize, String, String)> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if !bytes[i].is_ascii() {
            i += 1;
            continue;
        }
        if let Some(next) = skip_comment_or_literal(text, i) {
            i = next;
            continue;
        }
        if bytes[i] == b'#' {
            let mut j = skip_trivia(text, i + 1);
            if bytes.get(j) == Some(&b'!') {
                j = skip_trivia(text, j + 1);
            }
            if bytes.get(j) == Some(&b'[') && is_cfg_attr_head(text, j + 1) {
                let end = j + balanced_end(&text[j..], b'[', b']').unwrap_or(bytes.len() - j);
                push_if_bare_test_site(text, i, end, &mut out);
                i = end;
                continue;
            }
        } else if bytes[i] == b'c'
            && (i == 0 || !is_ident_continue(bytes[i - 1]))
            && text[i..].starts_with("cfg")
            && !bytes.get(i + 3).is_some_and(|b| is_ident_continue(*b))
        {
            let j = skip_trivia(text, i + 3);
            if bytes.get(j) == Some(&b'!') {
                let k = skip_trivia(text, j + 1);
                if let Some((open, close)) = match bytes.get(k).copied() {
                    Some(b'(') => Some((b'(', b')')),
                    Some(b'[') => Some((b'[', b']')),
                    Some(b'{') => Some((b'{', b'}')),
                    _ => None,
                } {
                    let end = k + balanced_end(&text[k..], open, close).unwrap_or(bytes.len() - k);
                    push_if_bare_test_site(text, i, end, &mut out);
                    i = end;
                    continue;
                }
            }
        }
        i += 1;
    }
    out
}

/// The `cfg`, `cfg_attr` and `cfg!` sites of a file that name `test` outside `any(test, feature = "test-support")`,
/// each with the index of the line it ends on.
fn bare_sites(text: &str) -> Vec<(usize, String)> {
    bare_sites_with_items(text).into_iter().map(|(at, site, _)| (at, site)).collect()
}

fn non_test_mod_bare_sites(text: &str) -> Vec<(usize, String, String)> {
    bare_sites_with_items(text).into_iter().filter(|(_, site, item)| !(site == "#[cfg(test)]" && is_test_module(item))).collect()
}

fn scan(dir: &Path, crates: &Path, found: &mut Vec<String>) {
    for entry in easyhub_testkit::entry_names(dir) {
        let path = dir.join(&entry);
        if easyhub_testkit::is_dir(&path) {
            scan(&path, crates, found);
            continue;
        }
        if path.extension().is_none_or(|ext| ext != "rs") {
            continue;
        }
        let text = easyhub_testkit::read_string(&path);
        let rel = path.strip_prefix(crates).expect("under the crates dir").to_string_lossy().replace('\\', "/");
        for (at, site, item) in non_test_mod_bare_sites(&text) {
            if ALLOWED.iter().any(|(file, allowed, _)| *file == rel && item.starts_with(allowed)) {
                continue;
            }
            found.push(format!("{rel}:{}: {site} on `{item}`", at + 1));
        }
    }
}

#[test]
fn a_predicate_split_over_lines_is_read_as_one() {
    let split = "#[cfg(\n    any(\n        test,\n        feature = \"crash-gates\",\n    )\n)]\nfn gate() {}\n";
    assert_eq!(bare_sites(split), vec![(5, r#"#[cfg(any(test, feature = "crash-gates"))]"#.to_owned())]);
    let guarded = "#[cfg(\n    any(\n        test,\n        feature = \"test-support\",\n    )\n)]\nfn hook() {}\n";
    assert_eq!(bare_sites(guarded), vec![]);
}

#[test]
fn same_line_item_before_test_module_is_not_masked() {
    let src = "#[cfg(test)] fn helper() {}\nmod tests {}\n";
    assert_eq!(non_test_mod_bare_sites(src), vec![(0, "#[cfg(test)]".to_owned(), "fn helper() {}".to_owned())]);
    let with_attr = "#[cfg(test)] #[allow(dead_code)] fn helper() {}\nmod tests {}\n";
    assert_eq!(non_test_mod_bare_sites(with_attr), vec![(0, "#[cfg(test)]".to_owned(), "fn helper() {}".to_owned())]);
    let inline_mod = "#[cfg(test)] mod tests {}\n";
    assert_eq!(non_test_mod_bare_sites(inline_mod), vec![]);
}

#[test]
fn cfg_attr_with_non_allow_attribute_is_flagged() {
    let lint_only = "#[cfg_attr(not(test), allow(dead_code, reason = \"used in unit tests ) paren\"))]\nfn helper() {}\n";
    assert_eq!(bare_sites(lint_only), vec![]);
    let extra_attr = "#[cfg_attr(not(test), allow(dead_code), inline(never))]\nfn helper() {}\n";
    assert_eq!(bare_sites(extra_attr), vec![(0, "#[cfg_attr(not(test), allow(dead_code), inline(never))]".to_owned())]);
    let extra_path = "#[cfg_attr(not(test), allow(dead_code), path = \"prod.rs\")]\nmod x;\n";
    assert_eq!(bare_sites(extra_path), vec![(0, "#[cfg_attr(not(test), allow(dead_code), path = \"prod.rs\")]".to_owned())]);
}

#[test]
fn subsequent_line_inline_and_multiline_attrs_are_not_masked() {
    let next_line_inline = "#[cfg(test)]\n#[allow(dead_code)] fn helper() {}\nmod tests {}\n";
    assert_eq!(non_test_mod_bare_sites(next_line_inline), vec![(0, "#[cfg(test)]".to_owned(), "fn helper() {}".to_owned())]);

    let multiline_doc_bypass = "#[cfg(test)]\n#[doc = \"\nmod tests {}\n\"]\nfn helper() {}\n";
    assert_eq!(non_test_mod_bare_sites(multiline_doc_bypass), vec![(0, "#[cfg(test)]".to_owned(), "fn helper() {}".to_owned())]);

    let multiline_allow_on_tests = "#[cfg(test)]\n#[allow(\n    dead_code,\n    unused_imports,\n)]\nmod tests {}\n";
    assert_eq!(non_test_mod_bare_sites(multiline_allow_on_tests), vec![]);

    let char_literal_in_attr = "#[cfg(test)] #[attr(']')] fn helper() {}\nmod tests {}\n";
    assert_eq!(non_test_mod_bare_sites(char_literal_in_attr), vec![(0, "#[cfg(test)]".to_owned(), "fn helper() {}".to_owned())]);
}

#[test]
fn comments_raw_strings_and_literals_do_not_bypass_or_falsely_flag() {
    let line_comment_paren = "#[cfg(\n    // note (1)\n    test\n)]\nfn helper() {}\n";
    assert_eq!(bare_sites(line_comment_paren), vec![(3, "#[cfg(test)]".to_owned())]);

    let block_comment_paren = "#[cfg(\n    /* note (1) */\n    test\n)]\nfn helper() {}\n";
    assert_eq!(bare_sites(block_comment_paren), vec![(3, "#[cfg(test)]".to_owned())]);

    let raw_string_reason = "#[cfg_attr(not(test), allow(dead_code, reason = r#\"example \" ) \"#))]\nfn ok() {}\n";
    assert_eq!(bare_sites(raw_string_reason), vec![]);

    let raw_string_trailing_backslash = "#[cfg_attr(not(test), allow(dead_code, reason = r\"trailing \\\"))]\n#[cfg_attr(test, inline(never))]\nfn leak() {}\n";
    assert_eq!(bare_sites(raw_string_trailing_backslash), vec![(1, "#[cfg_attr(test, inline(never))]".to_owned())]);

    let trailing_comma_allow = "#[cfg_attr(not(test), allow(dead_code),)]\nfn ok() {}\n";
    assert_eq!(bare_sites(trailing_comma_allow), vec![]);

    let word_in_string = "#[cfg_attr(unix, doc = \"mentions test in string\")]\nfn ok() {}\n";
    assert_eq!(bare_sites(word_in_string), vec![]);

    let commented_and_quoted = "// #[cfg(test)]\nconst S: &str = \"#[cfg(test)]\";\n";
    assert_eq!(bare_sites(commented_and_quoted), vec![]);
}

#[test]
fn spaced_attrs_paths_and_alt_cfg_macro_delimiters_are_flagged() {
    let spaced_attr = "#[ cfg ( test ) ]\nfn helper() {}\n";
    assert_eq!(non_test_mod_bare_sites(spaced_attr), vec![(0, "#[cfg(test)]".to_owned(), "fn helper() {}".to_owned())]);

    let qualified_attr = "#[core::cfg(test)]\nfn helper() {}\n";
    assert_eq!(non_test_mod_bare_sites(qualified_attr), vec![(0, "#[core::cfg(test)]".to_owned(), "fn helper() {}".to_owned())]);

    let alt_macros = "let a = cfg![test];\nlet b = cfg!{test};\nlet c = cfg! ( test );\nlet d = cfg![any(test, feature = \"test-support\")];\n";
    assert_eq!(bare_sites(alt_macros), vec![(0, "cfg![test]".to_owned()), (1, "cfg!{test}".to_owned()), (2, "cfg!(test)".to_owned())]);
}

#[test]
fn the_libraries_with_moved_replays_put_test_behaviour_behind_test_support() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("the crates dir");
    let mut found = Vec::new();
    for library in LIBRARIES {
        scan(&crates.join(library).join("src"), crates, &mut found);
    }
    assert!(
        found.is_empty(),
        "a bare `test` cfg in a library whose replays run from its replay package (write `any(test, feature = \"test-support\")`, or list it in ALLOWED with the reason):\n{}",
        found.join("\n")
    );
}

#[test]
fn every_allowed_site_still_exists() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("the crates dir");
    for (file, item, _) in ALLOWED {
        let text = easyhub_testkit::read_string(crates.join(file));
        assert!(
            non_test_mod_bare_sites(&text).iter().any(|(_, _, found_item)| found_item.starts_with(item)),
            "{file}: `{item}` no longer guards a bare `test` cfg; remove its entry"
        );
    }
}
