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

/// Byte index immediately after the matching `close` for the first `open` in `text`, ignoring string literals.
fn balanced_end(text: &str, open: char, close: char) -> Option<usize> {
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for (i, c) in text.char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            }
            continue;
        }
        if c == '"' {
            in_string = true;
        } else if c == open {
            depth += 1;
        } else if c == close {
            depth = depth.checked_sub(1)?;
            if depth == 0 {
                return Some(i + c.len_utf8());
            }
        }
    }
    None
}

/// Strips any leading outer attributes (`#[...]`) on the same line, returning the remaining item text.
fn strip_inline_attrs(mut text: &str) -> &str {
    loop {
        text = text.trim_start();
        if !text.starts_with("#[") {
            return text;
        }
        let Some(end) = balanced_end(&text[1..], '[', ']') else {
            return "";
        };
        text = &text[1 + end..];
    }
}

/// The item an attribute applies to: any non-attribute, non-comment remainder on the same line,
/// or otherwise the next line that is not itself an attribute or a comment.
fn item_after(lines: &[&str], at: usize, same_line_tail: &str) -> String {
    let tail = strip_inline_attrs(same_line_tail).trim();
    if !tail.is_empty() && !tail.starts_with("//") {
        return tail.to_owned();
    }
    lines
        .get(at + 1..)
        .unwrap_or_default()
        .iter()
        .map(|line| line.trim())
        .find(|line| !line.is_empty() && !line.starts_with("#[") && !line.starts_with("//"))
        .unwrap_or_default()
        .to_owned()
}

fn is_test_module(item: &str) -> bool {
    let item = item.trim_start_matches("pub(crate) ").trim_start_matches("pub(super) ").trim_start_matches("pub ");
    let Some(name) = item.strip_prefix("mod ") else { return false };
    let name: String = name.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
    ["tests", "test", "golden", "goldens"].iter().any(|end| name.ends_with(end))
}

/// A site on one line, as rustfmt writes a short one: a predicate split over lines reads the same as one that is not.
fn one_line(site: &str) -> String {
    site.split_whitespace().collect::<Vec<_>>().join(" ").replace("( ", "(").replace(", )", ")").replace(" )", ")")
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
    args.starts_with('(') && balanced_end(args, '(', ')') == Some(args.len())
}

/// The `cfg`, `cfg_attr` and `cfg!` sites of a file that name `test` outside `any(test, feature = "test-support")`,
/// each with the index of the line it ends on, its normalized text, and the item it applies to.
fn bare_sites_with_items(text: &str) -> Vec<(usize, String, String)> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    for start in ["#[cfg(", "#![cfg(", "#[cfg_attr(", "#![cfg_attr(", "cfg!("] {
        let mut from = 0;
        while let Some(at) = text[from..].find(start) {
            let begin = from + at;
            let end = begin + balanced_end(&text[begin..], '(', ')').unwrap_or(text.len() - begin);
            // An attribute ends at its closing bracket.
            let end = if text[end..].starts_with(']') { end + 1 } else { end };
            let site = one_line(&text[begin..end]);
            let unwrapped = site.replace(r#"any(test, feature = "test-support")"#, "");
            let names_test = unwrapped.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '-' || c == '"')).any(|word| word == "test");
            if names_test && !is_lint_only_cfg_attr(&site) {
                let line = text[..end].matches('\n').count();
                let line_end = text[end..].find('\n').map_or(text.len(), |off| end + off);
                let tail = text[end..line_end].trim_end_matches('\r');
                let item = item_after(&lines, line, tail);
                out.push((line, site, item));
            }
            from = end;
        }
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
