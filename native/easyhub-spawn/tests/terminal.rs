//! DS-PROC-2, 3 and 8 and the terminal golden corpus: the Node twin's recorded behavior
//! (`fixtures/terminal-pipeline.json`, `fixtures/terminal-bridge.json`, the shared
//! `fixtures/terminal-corpus.json`) replayed against the Rust tab layer, and live
//! tabs over real shells.

mod common;

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Condvar;
use std::sync::Mutex;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::time::Duration;

use common::*;
use easyhub_core_api::domain::process::ProcessManager;
use easyhub_core_api::domain::process::PtySize;
use easyhub_spawn::LocalProcessManager;
use easyhub_spawn::terminal::*;
use serde_json::Value;
use serde_json::json;

// ----- the output pipeline, against the Node twin ----------------------------------------------

fn fnv(units: &[u16]) -> u32 {
    let mut hash: u32 = 0x811c_9dc5;
    for unit in units {
        hash ^= u32::from(*unit & 0xff);
        hash = hash.wrapping_mul(0x0100_0193);
        hash ^= u32::from(*unit >> 8);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

fn hex(text: &str) -> Vec<u8> {
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect()
}

fn state_json(state: Option<ActivityState>) -> Value {
    state.map_or(Value::Null, |s| json!(s.as_str()))
}

struct Pipeline {
    scanner: Option<MarkerScanner>,
    decoder: Utf8Decoder,
    buffer: ReplayBuffer,
    activity: ActivityTracker,
    transitions: Vec<Value>,
}

impl Pipeline {
    fn new(integrated: bool, infer_start: bool, start: u64, limit: usize) -> Self {
        Self {
            scanner: integrated.then(MarkerScanner::default),
            decoder: Utf8Decoder::default(),
            buffer: ReplayBuffer::new(limit, start),
            activity: ActivityTracker::new(infer_start),
            transitions: Vec::new(),
        }
    }

    fn note(&mut self, change: Option<Option<ActivityState>>) {
        if let Some(state) = change {
            self.transitions.push(state_json(state));
        }
    }

    fn data(&mut self, bytes: &[u8]) {
        let decoded = self.decoder.push(bytes);
        let (text, markers) = match self.scanner.as_mut() {
            Some(scanner) => scanner.scan(&decoded),
            None => (decoded, Vec::new()),
        };
        self.buffer.append(&text);
        for marker in markers {
            let change = self.activity.marker(marker);
            self.note(change);
        }
    }

    fn apply(&mut self, op: &Value) {
        if let Some(data) = op.get("data") {
            self.data(&hex(data.as_str().unwrap()));
        } else if let Some(focus) = op.get("focus") {
            let change = self.activity.set_focus(focus[0].as_str().unwrap(), focus[1].as_bool().unwrap());
            self.note(change);
        } else if let Some(input) = op.get("input") {
            if self.scanner.is_some() {
                let change = self.activity.input(input.as_str().unwrap());
                self.note(change);
            }
        } else if op.get("exit").is_some() {
            self.finish_stream();
            let change = self.activity.exit();
            self.note(change);
        } else if op.get("flush").is_some() {
            self.finish_stream();
        }
    }

    fn finish_stream(&mut self) {
        if let Some(scanner) = self.scanner.as_mut() {
            let held = scanner.flush();
            self.buffer.append(&held);
        }
    }
}

/// The deterministic 5 MB burst both sides generate.
fn burst() -> Vec<u8> {
    let mut out = String::new();
    let mut i = 0u32;
    while out.len() < 5 * 1024 * 1024 {
        out.push_str(&format!("burst line {i:08} é世 \r\n"));
        i += 1;
    }
    out.into_bytes()
}

fn assert_replay_matches(name: &str, pipe: Pipeline, expect: &Value) {
    let replay = pipe.buffer.read();
    let units: Vec<u16> = replay.encode_utf16().collect();
    assert_eq!(pipe.buffer.cursor(), expect["cursor"].as_u64().unwrap(), "{name}: cursor");
    assert_eq!(pipe.buffer.trimmed(), expect["trimmed"].as_bool().unwrap(), "{name}: trimmed");
    assert_eq!(units.len() as u64, expect["length"].as_u64().unwrap(), "{name}: length");
    assert_eq!(u64::from(fnv(&units)), expect["fnv"].as_u64().unwrap(), "{name}: replay text");
    assert_eq!(String::from_utf16_lossy(&units[..units.len().min(80)]), expect["head"].as_str().unwrap(), "{name}: head");
    assert_eq!(String::from_utf16_lossy(&units[units.len().saturating_sub(80)..]), expect["tail"].as_str().unwrap(), "{name}: tail");
    if let Some(full) = expect["replay"].as_str() {
        assert_eq!(replay, full, "{name}: replay");
    }
    assert_eq!(Value::Array(pipe.transitions), expect["transitions"], "{name}: activity transitions");
}

#[test]
fn output_pipeline_matches_terminal_manager() {
    let recorded = fixture("tests/fixtures/terminal-pipeline.json");
    let start = recorded["startOffset"].as_u64().unwrap();
    let limit = recorded["limit"].as_u64().unwrap() as usize;
    let mut count = 0;
    for scenario in recorded["scenarios"].as_array().unwrap() {
        let name = scenario["name"].as_str().unwrap();
        let options = &scenario["options"];
        let mut pipe = Pipeline::new(options["integrated"] != json!(false), options["inferStart"] == json!(true), start, limit);
        if scenario.get("burst").is_some() {
            let bytes = burst();
            assert_eq!(bytes.len() as u64, scenario["burst"]["bytes"].as_u64().unwrap());
            for chunk in bytes.chunks(scenario["burst"]["chunk"].as_u64().unwrap() as usize) {
                pipe.data(chunk);
            }
        }
        for op in scenario["ops"].as_array().unwrap() {
            pipe.apply(op);
        }
        assert_replay_matches(name, pipe, &scenario["expect"]);
        count += 1;
    }
    assert_eq!(count, 24);
}

#[test]
fn replay_window_keeps_cursors_stable_across_trimming() {
    let mut buffer = ReplayBuffer::new(10, 100);
    buffer.append("abcdefghij");
    buffer.append("klm");
    assert_eq!(buffer.read(), "defghijklm");
    assert_eq!(buffer.cursor(), 113);
    assert!(buffer.trimmed());
    let kept = buffer.read_since(110);
    assert_eq!((kept.text.as_str(), kept.cursor, kept.reset), ("klm", 113, false));
    assert!(buffer.read_since(100).reset, "a cursor below the window resets");
    assert!(buffer.read_since(114).reset, "a cursor from the future resets");
    assert_eq!(buffer.read_since(113).text, "");
    // An astral character counts as two positions, as in the Node twin.
    let mut wide = ReplayBuffer::new(100, 0);
    wide.append("a😀b");
    assert_eq!(wide.cursor(), 4);
    assert_eq!(cursor_epoch(1_700_000_000_000), 1_700_000_000_000_000);
}

#[test]
fn shell_integration_plans_match_the_node_twin() {
    let recorded = fixture("tests/fixtures/terminal-pipeline.json");
    let root = scratch_dir("plans");
    for case in recorded["plans"].as_array().unwrap() {
        let spawn = &case["spawn"];
        let profile = SpawnProfile {
            path: spawn["path"].as_str().unwrap().to_owned(),
            args: spawn["args"].as_array().map_or_else(Vec::new, |a| a.iter().map(|v| v.as_str().unwrap().to_owned()).collect()),
            env: spawn["env"].as_object().map_or_else(Vec::new, |o| o.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap().to_owned())).collect()),
        };
        let windows = case["platform"] == "win32";
        let plan = plan_shell_integration(&profile, (!case["noRoot"].as_bool().unwrap()).then_some(root.as_path()), &|_| None, windows);
        let expect = &case["plan"];
        assert_eq!(plan.path, expect["path"].as_str().unwrap());
        let args: Vec<&str> = plan.args.iter().map(String::as_str).collect();
        let want_args: Vec<&str> = expect["args"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
        assert_eq!(args, want_args, "{spawn}");
        let env: HashMap<&str, &str> = plan.env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let want_env: HashMap<&str, &str> = expect["env"].as_object().unwrap().iter().map(|(k, v)| (k.as_str(), v.as_str().unwrap())).collect();
        assert_eq!(env, want_env, "{spawn}");
        let integration = plan.integration.map(|i| format!("{i:?}").to_lowercase());
        assert_eq!(integration.as_deref(), expect["integration"].as_str(), "{spawn}");
    }
}

#[test]
fn shell_startup_files_match_the_node_twin() {
    let recorded = fixture("tests/fixtures/terminal-pipeline.json");
    let shell = &recorded["shellFiles"];
    let files_root = scratch_dir("plans-files");
    let bash =
        plan_shell_integration(&SpawnProfile { path: "/bin/bash".into(), args: vec!["-i".into()], env: vec![] }, Some(files_root.as_path()), &|_| None, false);
    assert_eq!(bash.integration, Some(Integration::Bash));
    let shape: Vec<&str> = bash.args.iter().enumerate().map(|(i, a)| if i == 1 { "<script>" } else { a.as_str() }).collect();
    let want: Vec<&str> = shell["bashArgsShape"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
    assert_eq!(shape, want);
    assert!(bash.args[1].ends_with("/bash/easyhub.bash"), "{:?}", bash.args);
    let zsh = plan_shell_integration(
        &SpawnProfile { path: "/bin/zsh".into(), args: vec![], env: vec![] },
        Some(files_root.as_path()),
        &|name| (name == "HOME").then(|| "/home/u".to_owned()),
        false,
    );
    let mut keys: Vec<&str> = zsh.env.iter().map(|(k, _)| k.as_str()).collect();
    keys.sort();
    let want_keys: Vec<&str> = shell["zshEnvKeys"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
    assert_eq!(keys, want_keys);
    let zsh_env: HashMap<&str, &str> = zsh.env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    assert_eq!(zsh_env["EASYHUB_USER_ZDOTDIR"], shell["zshUserZdotdir"].as_str().unwrap());
    assert_eq!(zsh_env["EASYHUB_ZDOTDIR_UNSET"], shell["zshUnsetFlag"].as_str().unwrap());
    let login = plan_shell_integration(
        &SpawnProfile { path: "/bin/bash".into(), args: vec!["--login".into()], env: vec![("PROMPT_COMMAND".into(), "inherited".into())] },
        Some(files_root.as_path()),
        &|_| None,
        false,
    );
    let prompt = &login.env.iter().find(|(k, _)| k == "PROMPT_COMMAND").unwrap().1;
    assert_eq!(prompt.ends_with("; inherited"), shell["loginPromptCommandSuffix"].as_bool().unwrap());
    assert!(prompt.starts_with(shell["loginPromptCommandPrefix"].as_str().unwrap()));
    let version_dir = std::fs::read_dir(&files_root).unwrap().next().unwrap().unwrap().path();
    let written = shell["files"].as_object().unwrap();
    for (relative, content) in written {
        let actual = std::fs::read_to_string(version_dir.join(relative)).unwrap_or_else(|e| panic!("{relative}: {e}"));
        assert_eq!(actual, content.as_str().unwrap().replace("\r\n", "\n"), "{relative}");
    }
}

#[test]
fn terminal_command_input_normalizes_line_endings() {
    assert_eq!(terminal_command_input("echo hi"), "echo hi\r");
    assert_eq!(terminal_command_input("echo a\r\necho b\r\n"), "echo a\recho b\r");
    assert_eq!(terminal_command_input("echo a\necho b\n\n"), "echo a\recho b\r");
    assert_eq!(terminal_command_input("echo a\recho b\r"), "echo a\recho b\r");
}

// ----- live tabs -------------------------------------------------------------------------------

#[derive(Clone, PartialEq, Debug)]
enum Ev {
    Activity(String, Option<ActivityState>),
    Owner(SizeOwnerChange),
    Forgotten(String),
}

#[derive(Default)]
struct Events {
    log: Mutex<Vec<Ev>>,
    changed: Condvar,
    /// Woken by each event, for the waits that run on a runtime thread (`announced`).
    logged: tokio::sync::Notify,
    /// A test's hold on the next announcement that a disposed tab's claims were forgotten: the announcement says it is in hand and
    /// returns once the gate opens, as a slow consumer would.
    hold_forgotten: Mutex<Option<(std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>)>>,
    /// The same for the next size-owner announcement (made under the id's claim gate).
    hold_owner: Mutex<Option<(std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>)>>,
    /// The ids whose claim gate a caller found taken and waited for (`TerminalConfig::gate_waiting`), in order.
    gate_waits: Mutex<Vec<String>>,
    gate_waited: Condvar,
}

/// How long a wait for an event of the product may take before it is a failure that names what was awaited.
const EVENT_DEADLINE: Duration = Duration::from_secs(60);

impl Events {
    fn all(&self) -> Vec<Ev> {
        self.log.lock().unwrap().clone()
    }

    fn activity(&self, id: &str) -> Vec<Option<ActivityState>> {
        self.all()
            .into_iter()
            .filter_map(|e| match e {
                Ev::Activity(i, s) if i == id => Some(s),
                _ => None,
            })
            .collect()
    }

    fn owners(&self, id: &str) -> Vec<SizeOwnerChange> {
        self.all()
            .into_iter()
            .filter_map(|e| match e {
                Ev::Owner(c) if c.id == id => Some(c),
                _ => None,
            })
            .collect()
    }

    fn wait_for(&self, what: &str, predicate: impl Fn(&[Ev]) -> bool) {
        let started = std::time::Instant::now();
        let mut log = self.log.lock().unwrap();
        while !predicate(&log) {
            let left = EVENT_DEADLINE.checked_sub(started.elapsed()).unwrap_or_else(|| panic!("no event within {EVENT_DEADLINE:?} for: {what}"));
            let (next, timeout) = self.changed.wait_timeout(log, left).unwrap();
            log = next;
            assert!(!timeout.timed_out() || predicate(&log), "no event within {EVENT_DEADLINE:?} for: {what}");
        }
    }

    /// Returns once `ready` holds for the events logged, woken by each event (no polling). The deadline fails a wait that never ends.
    async fn announced(&self, what: &str, ready: impl Fn(&[Ev]) -> bool) {
        let waited = tokio::time::timeout(EVENT_DEADLINE, async {
            loop {
                let logged = self.logged.notified();
                tokio::pin!(logged);
                // Registered before the check, so an event between check and await still wakes it.
                logged.as_mut().enable();
                if ready(&self.log.lock().unwrap()) {
                    return;
                }
                logged.await;
            }
        })
        .await;
        assert!(waited.is_ok(), "no event within {EVENT_DEADLINE:?} for: {what}");
    }

    /// Holds the next forgotten-claims announcement. Returns the receiver that says it is in hand and the sender that opens the gate.
    fn hold_next_forgotten(&self) -> (std::sync::mpsc::Receiver<()>, std::sync::mpsc::Sender<()>) {
        let (held_tx, held_rx) = std::sync::mpsc::channel();
        let (open_tx, open_rx) = std::sync::mpsc::channel();
        *self.hold_forgotten.lock().unwrap() = Some((held_tx, open_rx));
        (held_rx, open_tx)
    }

    /// Holds the next size-owner announcement, as [`Self::hold_next_forgotten`] does.
    fn hold_next_owner(&self) -> (std::sync::mpsc::Receiver<()>, std::sync::mpsc::Sender<()>) {
        let (held_tx, held_rx) = std::sync::mpsc::channel();
        let (open_tx, open_rx) = std::sync::mpsc::channel();
        *self.hold_owner.lock().unwrap() = Some((held_tx, open_rx));
        (held_rx, open_tx)
    }

    fn gate_waited(&self, id: &str) {
        self.gate_waits.lock().unwrap().push(id.to_owned());
        self.gate_waited.notify_all();
    }

    /// Returns once a caller waits for the claim gate of `id` (the product's own signal, given just before it blocks).
    fn wait_gate(&self, id: &str, what: &str) {
        let waits = self.gate_waits.lock().unwrap();
        let (waits, timeout) = self.gate_waited.wait_timeout_while(waits, EVENT_DEADLINE, |waits| !waits.iter().any(|w| w == id)).unwrap();
        drop(waits);
        assert!(!timeout.timed_out(), "{what}: nothing waited for the claim gate of {id} within {EVENT_DEADLINE:?}");
    }
}

impl TerminalEvents for Events {
    fn activity(&self, id: &str, state: Option<ActivityState>) {
        self.log.lock().unwrap().push(Ev::Activity(id.to_owned(), state));
        self.changed.notify_all();
        self.logged.notify_waiters();
    }

    fn size_owner(&self, change: &SizeOwnerChange) {
        let hold = self.hold_owner.lock().unwrap().take();
        if let Some((held, open)) = hold {
            held.send(()).expect("the test waits for the held announcement");
            open.recv_timeout(EVENT_DEADLINE).expect("the test never opened the gate on the held owner announcement");
        }
        self.log.lock().unwrap().push(Ev::Owner(change.clone()));
        self.changed.notify_all();
        self.logged.notify_waiters();
    }

    fn size_claims_forgotten(&self, id: &str) {
        let hold = self.hold_forgotten.lock().unwrap().take();
        if let Some((held, open)) = hold {
            held.send(()).expect("the test waits for the held announcement");
            open.recv_timeout(EVENT_DEADLINE).expect("the test never opened the gate on the held announcement");
        }
        self.log.lock().unwrap().push(Ev::Forgotten(id.to_owned()));
        self.changed.notify_all();
        self.logged.notify_waiters();
    }
}

struct Rig {
    tabs: Arc<TerminalTabs>,
    manager: LocalProcessManager,
    events: Arc<Events>,
    clock_reads: Arc<AtomicUsize>,
    profile: SpawnProfile,
    dir: std::path::PathBuf,
}

async fn rig(name: &str) -> Rig {
    rig_with(name, |_| {}).await
}

/// A shell of this machine that reports activity ([`reports_activity`]); the default one may not (macOS's /bin/bash).
async fn reporting_profile(tabs: &TerminalTabs) -> SpawnProfile {
    let mut listed = Vec::new();
    for profile in tabs.profiles().await {
        listed.push(tabs.resolve_profile(&profile.id).await.expect("a listed profile resolves"));
    }
    listed.into_iter().find(reports_activity).expect("this machine has a shell with terminal integration (PowerShell, bash, zsh or cmd)")
}

async fn rig_with(name: &str, set: impl FnOnce(&mut TerminalConfig)) -> Rig {
    let manager = manager();
    let events = Arc::new(Events::default());
    let clock_reads = Arc::new(AtomicUsize::new(0));
    let mut config = TerminalConfig::new(events.clone());
    let reads = Arc::clone(&clock_reads);
    config.now_ms = Arc::new(move || {
        reads.fetch_add(1, Ordering::SeqCst);
        1_700_000_000_000
    });
    config.shell_integration_dir = Some(scratch_dir(&format!("{name}-integration")));
    let waits = Arc::clone(&events);
    config.gate_waiting = Some(Arc::new(move |id: &str| waits.gate_waited(id)));
    set(&mut config);
    let tabs = Arc::new(TerminalTabs::new(manager.clone(), config));
    let profile = tabs.resolve_profile("").await.expect("this machine has a shell");
    Rig { tabs, manager, events, clock_reads, profile, dir: scratch_dir(name) }
}

impl Rig {
    fn request(&self) -> EnsureRequest {
        EnsureRequest { cwd: Some(self.dir.display().to_string()), profile: Some(self.profile.clone()), cols: Some(100), rows: Some(30) }
    }

    fn pty(&self, id: &str) -> Option<PtySize> {
        self.manager.info(&easyhub_protocol::ProcessHandle::from(id)).unwrap().pty
    }

    /// Returns once the tab's output feed has carried `needle` (its exit line included: the exit hook's bytes are the feed's last output).
    /// The replay window is appended before the feed publishes, so the replay then holds it too. The deadline fails a text that never comes.
    async fn wait_text(&self, id: &str, needle: &str) {
        use easyhub_core_api::domain::process::ProcessEvent;
        let mut events = self.manager.subscribe(&easyhub_protocol::ProcessHandle::from(id), Some(0)).expect("subscribe");
        let mut bytes = Vec::new();
        let seen = tokio::time::timeout(EVENT_DEADLINE, async {
            while let Some(event) = events.next().await {
                if let ProcessEvent::Output { bytes: chunk, .. } = event {
                    bytes.extend_from_slice(&chunk);
                    if bytes.windows(needle.len()).any(|w| w == needle.as_bytes()) {
                        return true;
                    }
                }
            }
            false
        })
        .await
        .unwrap_or_else(|_| panic!("{id}: {needle:?} never reached the output feed within {EVENT_DEADLINE:?}"));
        assert!(seen, "{id}: the output feed ended without {needle:?}");
        assert!(self.tabs.snapshot(id, None).is_some_and(|s| s.text.contains(needle)), "{id}: {needle:?} was fed but is not in the replay");
    }
}

/// Node's size-owner claim model (`terminal-manager.ts` `resize`): a phone's claim sets the size and the
/// newest claim owns, a claim of zero size releases it, a resize without a claim is ignored while any
/// claim stands, and a connection closing releases nothing (the lease does).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn size_owner_follows_claims_not_focus() {
    let rig = rig("size-owner").await;
    let attached = rig.tabs.ensure(Some("term_sizeowner"), rig.request()).await.unwrap();
    let id = attached.id.as_str();
    assert_eq!(id, "term_sizeowner");
    assert_eq!(attached.size_owner, None);
    assert_eq!(rig.pty(id), Some(PtySize { cols: 100, rows: 30 }));
    // The only reading of the clock is the cursor epoch of the spawn.
    assert_eq!(rig.clock_reads.load(Ordering::SeqCst), 1);

    // No claim stands: a view without a claim fits the PTY.
    rig.tabs.resize(id, 110, 31, "");
    assert_eq!(rig.pty(id), Some(PtySize { cols: 110, rows: 31 }));
    assert_eq!(rig.tabs.size_owner(id), None);

    // Focus is activity only; it claims nothing.
    rig.tabs.focus(id, "A", true);
    assert_eq!(rig.tabs.size_owner(id), None);

    rig.tabs.resize(id, 50, 20, "A");
    assert_eq!(rig.tabs.size_owner(id), Some(SizeOwner { cols: 50, rows: 20, owner: "A".into() }));
    assert_eq!(rig.pty(id), Some(PtySize { cols: 50, rows: 20 }));
    rig.tabs.resize(id, 90, 40, "");
    assert_eq!(rig.pty(id), Some(PtySize { cols: 50, rows: 20 }), "a resize without a claim is ignored while one stands");

    // The newest claim owns; a renewal by the older claimant keeps its place.
    rig.tabs.resize(id, 60, 25, "B");
    assert_eq!(rig.pty(id), Some(PtySize { cols: 60, rows: 25 }));
    rig.tabs.resize(id, 70, 26, "A");
    assert_eq!(rig.tabs.size_owner(id), Some(SizeOwner { cols: 60, rows: 25, owner: "B".into() }));
    assert_eq!(rig.pty(id), Some(PtySize { cols: 60, rows: 25 }));

    // The owner releases: the next claimant still holding one owns, at the size it last claimed.
    rig.tabs.resize(id, 0, 0, "B");
    assert_eq!(rig.tabs.size_owner(id), Some(SizeOwner { cols: 70, rows: 26, owner: "A".into() }));
    assert_eq!(rig.pty(id), Some(PtySize { cols: 70, rows: 26 }));

    // A closing connection releases nothing.
    rig.tabs.connection_closed("A");
    assert_eq!(rig.tabs.size_owner(id), Some(SizeOwner { cols: 70, rows: 26, owner: "A".into() }));

    // Sizes clamp to 2..500 x 2..200.
    rig.tabs.resize(id, 1, 900, "A");
    assert_eq!(rig.tabs.size_owner(id), Some(SizeOwner { cols: 2, rows: 200, owner: "A".into() }));
    rig.tabs.resize(id, 0, 0, "A");
    assert_eq!(rig.tabs.size_owner(id), None);

    // A reattaching view learns the owner's size.
    rig.tabs.resize(id, 90, 40, "A");
    let again = rig.tabs.attach(id).await.unwrap();
    assert_eq!(again.size_owner, Some(SizeOwner { cols: 90, rows: 40, owner: "A".into() }));

    let owners: Vec<(String, u16, u16)> = rig.events.owners(id).into_iter().map(|c| (c.owner, c.cols, c.rows)).collect();
    assert_eq!(
        owners,
        vec![
            ("A".to_owned(), 50, 20),
            ("B".to_owned(), 60, 25),
            ("A".to_owned(), 70, 26),
            ("A".to_owned(), 2, 200),
            (String::new(), 0, 0),
            ("A".to_owned(), 90, 40),
        ]
    );

    rig.tabs.dispose_all();
}

/// A disposal kills the shell and announces no owner change: the claims go with the tab, and its consumer is told once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn disposing_a_tab_forgets_its_claims_without_an_owner_event() {
    let rig = rig("dispose-claims").await;
    let attached = rig.tabs.ensure(Some("term_dispclaims"), rig.request()).await.unwrap();
    let id = attached.id.as_str();
    rig.tabs.resize(id, 50, 20, "A");
    let owners: Vec<(String, u16, u16)> = rig.events.owners(id).into_iter().map(|c| (c.owner, c.cols, c.rows)).collect();
    assert_eq!(owners, vec![("A".to_owned(), 50, 20)]);

    rig.tabs.dispose(id);
    let (_, exit) = collect(&rig.manager, &easyhub_protocol::ProcessHandle::from(id)).await;
    // On Windows the disposal closes the shell's terminal and the shell ends itself (its code is its own answer, which the replay
    // compares with Node's exit lines); elsewhere the tree is killed.
    if !cfg!(windows) {
        assert!(exit.killed.is_some(), "the shell ended because the tab was disposed");
    }
    assert_eq!(rig.tabs.size_owner(id), None);
    let after: Vec<(String, u16, u16)> = rig.events.owners(id).into_iter().map(|c| (c.owner, c.cols, c.rows)).collect();
    assert_eq!(after, owners, "a disposal announces no owner change");
    // The shell's end follows when node-pty would have raised it (after the disposal), so the forgetting need not be the last event.
    assert_eq!(rig.events.all().iter().filter(|ev| **ev == Ev::Forgotten(id.to_owned())).count(), 1, "and tells its consumer the claims are forgotten, once");
    assert_eq!(rig.clock_reads.load(Ordering::SeqCst), 1);
}

/// Node forgets a disposed tab's claims synchronously (terminal-manager.ts:549) and announces nothing. Here the announcement that the
/// claims are forgotten is made under the claims lock, so a claim that arrives meanwhile is queued behind it and its owner event follows
/// the forgetting; made after the lock, the claim's event came first and the forgetting wiped the owner it had just announced.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_claim_made_while_a_disposal_is_announced_is_not_undone_by_it() {
    let rig = rig("forget-gate").await;
    rig.tabs.ensure(Some("term_gate"), rig.request()).await.unwrap();
    rig.tabs.resize("term_gate", 50, 20, "A");
    let (held, open) = rig.events.hold_next_forgotten();
    let tabs = Arc::clone(&rig.tabs);
    let disposing = std::thread::spawn(move || tabs.dispose("term_gate"));
    held.recv_timeout(EVENT_DEADLINE).expect("the disposal never announced the forgetting of the claims");
    let tabs = Arc::clone(&rig.tabs);
    let (claimed, claim_done) = std::sync::mpsc::channel();
    let claiming = std::thread::spawn(move || {
        tabs.resize("term_gate", 60, 25, "B");
        claimed.send(()).unwrap();
    });
    // The claim reaches the gate the held disposal holds and waits there (the product's signal, given just before it blocks).
    rig.events.wait_gate("term_gate", "the claim made while the disposal's announcement is held");
    assert!(claim_done.try_recv().is_err(), "a claim was applied while the disposal's announcement was held: it is not ordered behind it");
    open.send(()).unwrap();
    disposing.join().unwrap();
    claim_done.recv_timeout(EVENT_DEADLINE).expect("the claim was never applied after the announcement was let go");
    claiming.join().unwrap();
    let ours: Vec<Ev> = rig
        .events
        .all()
        .into_iter()
        .filter(|e| matches!(e, Ev::Forgotten(id) if id == "term_gate") || matches!(e, Ev::Owner(c) if c.id == "term_gate"))
        .collect();
    let owner = |owner: &str, cols, rows| Ev::Owner(SizeOwnerChange { id: "term_gate".into(), cols, rows, owner: owner.into() });
    assert_eq!(ours, vec![owner("A", 50, 20), Ev::Forgotten("term_gate".into()), owner("B", 60, 25)], "the claim follows the forgetting");
    rig.tabs.dispose_all();
}

/// Node runs a claim and a dispose of one id one after the other (terminal-manager.ts:455, :536; recorded in golden.json,
/// trace.claims.order: the owner pushed, then the tab's end and the dispose's answer). A dispose that comes while a claim of the same
/// id is announcing its owner waits for it: the owner, then the tab's end, then its claims forgotten. Without the gate around the whole
/// disposal the tab's end came between the claim's change and its announcement, and the forgetting wiped the owner just announced.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_dispose_during_a_claims_announcement_waits_for_it() {
    let mut rig = rig("dispose-gate").await;
    // The tab's end is an activity change only for a shell that reported one.
    rig.profile = reporting_profile(&rig.tabs).await;
    rig.tabs.ensure(Some("term_dgate"), rig.request()).await.unwrap();
    rig.events.wait_for("the tab's first prompt", |log| log.iter().any(|e| matches!(e, Ev::Activity(id, Some(_)) if id == "term_dgate")));
    let (held, open) = rig.events.hold_next_owner();
    let tabs = Arc::clone(&rig.tabs);
    let claiming = std::thread::spawn(move || tabs.resize("term_dgate", 50, 20, "A"));
    held.recv_timeout(EVENT_DEADLINE).expect("the claim never announced its owner");
    let tabs = Arc::clone(&rig.tabs);
    let disposing = std::thread::spawn(move || tabs.dispose("term_dgate"));
    rig.events.wait_gate("term_dgate", "the dispose made during the claim's announcement");
    open.send(()).unwrap();
    claiming.join().unwrap();
    disposing.join().unwrap();
    let ours: Vec<Ev> = rig
        .events
        .all()
        .into_iter()
        .filter(|e| match e {
            Ev::Activity(id, None) | Ev::Forgotten(id) => id == "term_dgate",
            Ev::Owner(c) => c.id == "term_dgate",
            Ev::Activity(..) => false,
        })
        .collect();
    let owner = Ev::Owner(SizeOwnerChange { id: "term_dgate".into(), cols: 50, rows: 20, owner: "A".into() });
    assert_eq!(ours, vec![owner, Ev::Activity("term_dgate".into(), None), Ev::Forgotten("term_dgate".into())], "the dispose ran wholly after the claim");
}

/// An attach made while a claim is announcing its owner waits for the announcement (the owner is read under the id's gate): it never
/// shows an owner whose PTY fit and announcement are still to come, which Node, one thread, never could.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_attach_during_a_claims_announcement_waits_for_it() {
    let rig = rig("attach-gate").await;
    rig.tabs.ensure(Some("term_agate"), rig.request()).await.unwrap();
    let (held, open) = rig.events.hold_next_owner();
    let tabs = Arc::clone(&rig.tabs);
    let claiming = std::thread::spawn(move || tabs.resize("term_agate", 50, 20, "A"));
    held.recv_timeout(EVENT_DEADLINE).expect("the claim never announced its owner");
    let tabs = Arc::clone(&rig.tabs);
    let attaching = tokio::spawn(async move { tabs.attach("term_agate").await });
    rig.events.wait_gate("term_agate", "the attach made during the claim's announcement");
    // The waiter is the attach: it has not answered while the announcement is held (a lapse 30 s on would wait for the gate too).
    assert!(!attaching.is_finished(), "the attach answered while the claim's announcement was still held");
    open.send(()).unwrap();
    claiming.join().unwrap();
    let attached = attaching.await.unwrap().expect("the tab runs");
    assert_eq!(attached.size_owner, Some(SizeOwner { cols: 50, rows: 20, owner: "A".into() }));
    rig.tabs.dispose("term_agate");
}

/// One connection holds claims on at most 256 ids at once; a claim on one more id is ignored (no owner, no announcement), while a
/// renewal of a held claim still works. Node bounded nothing (`sizeClaims`, terminal-manager.ts:455).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_connection_holds_claims_on_a_bounded_number_of_ids() {
    let rig = rig("claim-cap").await;
    for n in 0..256 {
        rig.tabs.resize(&format!("term_cap_{n}"), 50, 20, "A");
    }
    rig.tabs.resize("term_cap_over", 50, 20, "A");
    assert_eq!(rig.tabs.size_owner("term_cap_over"), None, "the claim beyond the bound is ignored");
    assert!(rig.events.owners("term_cap_over").is_empty());
    rig.tabs.resize("term_cap_over", 50, 20, "B");
    assert!(rig.tabs.size_owner("term_cap_over").is_some(), "another connection still claims");
    rig.tabs.resize("term_cap_0", 60, 21, "A");
    assert_eq!(rig.tabs.size_owner("term_cap_0"), Some(SizeOwner { cols: 60, rows: 21, owner: "A".into() }), "a renewal is not a new claim");
}

/// A claim that is not renewed lapses after `SIZE_OWNER_LEASE` (30 s) and the PTY is fitted to the
/// next claimant; a renewal restarts the lease. Time is the paused tokio clock the core ticker follows.
#[tokio::test(start_paused = true)]
async fn a_size_claim_lapses_after_its_lease_unless_renewed() {
    let rig = rig("size-lease").await;
    let attached = rig.tabs.ensure(Some("term_sizelease"), rig.request()).await.unwrap();
    let id = attached.id.as_str();
    rig.tabs.resize(id, 50, 20, "A");
    rig.tabs.resize(id, 60, 25, "B");
    let held = |tabs: &TerminalTabs| tabs.size_owner(id).map(|o| (o.owner, o.cols, o.rows));
    tokio::time::advance(std::time::Duration::from_secs(20)).await;
    rig.tabs.resize(id, 61, 26, "B");
    tokio::time::advance(std::time::Duration::from_secs(20)).await;
    // A's lease ended at 30 s, B renewed at 20 s: B still owns and A is gone.
    assert_eq!(held(&rig.tabs), Some(("B".to_owned(), 61, 26)));
    tokio::time::advance(std::time::Duration::from_secs(11)).await;
    // The ticker's callback only hands the lapse to a task it spawns, so `advance` returning does not say the lapse has run: the
    // release event the task announces does. The wait is on that event; with the clock paused, a task that never announces leaves the
    // runtime idle, the clock then jumps to the wait's deadline, and the test fails naming the event instead of hanging.
    rig.events
        .announced("the 30 s lease lapsed and announced the release", |log| {
            log.iter().any(|e| matches!(e, Ev::Owner(c) if c.id == id && c.owner.is_empty() && c.cols == 0))
        })
        .await;
    assert_eq!(held(&rig.tabs), None, "B's lease ended 30 s after its renewal");
    let owners: Vec<(String, u16, u16)> = rig.events.owners(id).into_iter().map(|c| (c.owner, c.cols, c.rows)).collect();
    assert_eq!(owners, vec![("A".into(), 50, 20), ("B".into(), 60, 25), ("B".into(), 61, 26), (String::new(), 0, 0)]);
    rig.tabs.dispose(id);
}
/// A rig on the manual lease clock (its own directory and secret, given in the rig's config, not the process environment) and one tab.
/// The tests step the clock through the socket the core publishes in that directory, as the replay does.
#[cfg(feature = "lease-clock")]
async fn manual_lease_rig(name: &str) -> (Rig, String, LeaseClock) {
    let clock_dir = std::env::temp_dir().join(format!("easyhub-lease-clock-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&clock_dir).unwrap();
    let setting = easyhub_spawn::terminal::LeaseClockSetting { dir: clock_dir, secret: Some(LEASE_CLOCK_SECRET.to_owned()) };
    let rig = rig_with(name, |config| config.lease_clock = Some(setting)).await;
    let attached = rig.tabs.ensure(Some("term_manual"), rig.request()).await.unwrap();
    let id = attached.id.clone();
    let clock = LeaseClock::admitted(lease_clock_port(name));
    (rig, id, clock)
}
/// The run's secret this test process gives its core; a connection that does not send it moves nothing.
#[cfg(feature = "lease-clock")]
const LEASE_CLOCK_SECRET: &str = "terminal-test-secret";
/// The port the core published in the rig's clock directory: the seam as the replay uses it.
#[cfg(feature = "lease-clock")]
fn lease_clock_port(name: &str) -> u16 {
    let dir = std::env::temp_dir().join(format!("easyhub-lease-clock-{}-{name}", std::process::id()));
    std::fs::read_to_string(dir.join("port")).unwrap().parse().unwrap()
}
#[cfg(feature = "lease-clock")]
fn lease_clock_stream(port: u16) -> std::net::TcpStream {
    let stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    // A clock that never answers fails the test by its message instead of blocking it.
    stream.set_read_timeout(Some(std::time::Duration::from_secs(30))).unwrap();
    stream
}
/// The replay's end of the manual lease clock: a command line out, the core's answer line back (a blocking read).
#[cfg(feature = "lease-clock")]
struct LeaseClock {
    reader: std::io::BufReader<std::net::TcpStream>,
}
#[cfg(feature = "lease-clock")]
impl LeaseClock {
    /// A connection that has sent the run's secret.
    fn admitted(port: u16) -> Self {
        let mut clock = LeaseClock { reader: std::io::BufReader::new(lease_clock_stream(port)) };
        assert_eq!(clock.send(&format!("secret {LEASE_CLOCK_SECRET}")), "admitted");
        clock
    }
    fn send(&mut self, line: &str) -> String {
        use std::io::{BufRead, Write};
        writeln!(self.reader.get_mut(), "{line}").unwrap();
        let mut answer = String::new();
        self.reader.read_line(&mut answer).unwrap_or_else(|error| panic!("the lease clock did not answer `{line}` within 30 s: {error}"));
        answer.trim_end().to_owned()
    }
    fn advance(&mut self, ms: u64) -> String {
        self.send(&format!("advance {ms}"))
    }
}
/// A claim renewed at 10 s holds until 40 s and lapses at that edge, to the instant.
#[cfg(feature = "lease-clock")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_manual_lease_clock_moves_the_edge_with_a_renewal() {
    let (rig, id, mut clock) = manual_lease_rig("manual-renewal").await;
    rig.tabs.resize(&id, 50, 20, "A");
    assert_eq!(clock.advance(10_000), "lapsed 0");
    rig.tabs.resize(&id, 50, 20, "A");
    assert_eq!(clock.advance(29_999), "lapsed 0", "a renewal at 10 s holds until 40 s");
    assert!(rig.tabs.size_owner(&id).is_some());
    assert_eq!(clock.advance(1), "lapsed 1", "the renewed lease lapses at 40 s, to the instant");
    assert_eq!(rig.tabs.size_owner(&id), None);
    rig.tabs.dispose(&id);
}
/// An unrenewed claim holds until its 30 s edge, not a millisecond before, and lapses there.
#[cfg(feature = "lease-clock")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_manual_lease_clock_lapses_an_unrenewed_claim_at_exactly_30_seconds() {
    let (rig, id, mut clock) = manual_lease_rig("manual-edge").await;
    rig.tabs.resize(&id, 50, 20, "A");
    assert_eq!(clock.advance(29_999), "lapsed 0", "an unrenewed claim holds until its 30 s edge");
    assert_eq!(clock.advance(1), "lapsed 1", "and lapses at the 30 s edge");
    assert_eq!(rig.tabs.size_owner(&id), None);
    rig.tabs.dispose(&id);
}
/// A line that is not `advance <ms>` is refused and moves nothing; the clock answers the next command on the same connection.
#[cfg(feature = "lease-clock")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_manual_lease_clock_refuses_what_is_not_an_advance() {
    let (rig, id, mut clock) = manual_lease_rig("manual-refuse").await;
    rig.tabs.resize(&id, 50, 20, "A");
    assert_eq!(clock.send("advance soon"), "refused");
    assert_eq!(clock.send("rewind 1"), "refused");
    assert_eq!(clock.advance(29_999), "lapsed 0", "the refused lines moved no time");
    assert_eq!(clock.advance(1), "lapsed 1");
    rig.tabs.dispose(&id);
}
/// A local process that does not know the run's secret moves nothing: its first line is refused and its connection closed.
#[cfg(feature = "lease-clock")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_manual_lease_clock_refuses_a_client_without_the_secret() {
    use std::io::BufRead;
    let (rig, id, mut clock) = manual_lease_rig("manual-secret").await;
    rig.tabs.resize(&id, 50, 20, "A");
    let mut stranger = LeaseClock { reader: std::io::BufReader::new(lease_clock_stream(lease_clock_port("manual-secret"))) };
    assert_eq!(stranger.send("advance 30000"), "refused: the first line must be `secret <the run's secret>`");
    let mut rest = String::new();
    assert_eq!(stranger.reader.read_line(&mut rest).unwrap(), 0, "the stranger's connection is closed");
    assert_eq!(clock.advance(29_999), "lapsed 0", "the stranger moved no time");
    rig.tabs.dispose(&id);
}
/// A control connection that leaves a line unfinished must not stop another connection's dvance from being answered.
#[cfg(feature = "lease-clock")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stalled_clock_connection_does_not_block_another() {
    use std::io::Write;
    let (rig, id, _first) = manual_lease_rig("manual-stalled").await;
    let port = lease_clock_port("manual-stalled");
    let mut stalled = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    stalled.write_all(b"advance 1").unwrap();
    let mut late = LeaseClock::admitted(port);
    rig.tabs.resize(&id, 50, 20, "A");
    assert_eq!(late.advance(30_000), "lapsed 1", "a connection after a stalled one is still served");
    rig.tabs.dispose(&id);
}
/// The control connection has deadlines: a line left unfinished is answered with what was awaited, and the connection is closed (its
/// thread and socket are released), not held for ever.
#[cfg(feature = "lease-clock")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_connection_that_leaves_a_line_unfinished_is_refused_and_closed() {
    use std::io::{BufRead, Write};
    let (rig, id, _first) = manual_lease_rig("manual-unfinished").await;
    let port = lease_clock_port("manual-unfinished");
    let mut stalled = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    // The test's own guard, longer than the core's line deadline: a core without one fails here by its message instead of hanging.
    stalled.set_read_timeout(Some(std::time::Duration::from_secs(60))).unwrap();
    stalled.write_all(b"advance 1").unwrap();
    let mut reader = std::io::BufReader::new(stalled);
    let mut told = String::new();
    reader.read_line(&mut told).unwrap_or_else(|e| panic!("the core never answered a line left unfinished: {e}"));
    assert_eq!(told, "refused: the `advance <ms>` command was not finished with a newline within 10 s\n");
    let mut rest = String::new();
    assert_eq!(reader.read_line(&mut rest).unwrap(), 0, "the connection is closed after the refusal");
    rig.tabs.dispose(&id);
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn activity_follows_the_shell_markers_and_focus() {
    let rig = rig("activity").await;
    let attached = rig.tabs.ensure(Some("term_activity"), rig.request()).await.unwrap();
    let id = attached.id.clone();
    if !rig.profile.path.to_lowercase().contains("pwsh") && !rig.profile.path.to_lowercase().contains("powershell") {
        eprintln!("skipping: the default shell has no integration here");
        return;
    }
    // The prompt appears: idle. No marker text ever reaches the replay.
    rig.events.wait_for("the first prompt", |log| log.iter().any(|e| matches!(e, Ev::Activity(_, Some(ActivityState::Idle)))));
    assert_eq!(rig.tabs.activity_snapshot(), vec![(id.clone(), ActivityState::Idle)]);
    let _ = rig.tabs.write(&id, "Start-Sleep -Milliseconds 600; Write-Output EASYHUB_DONE_$((1+1))\r");
    rig.events.wait_for("running then finished", |log| {
        let states: Vec<_> = log.iter().filter_map(|e| if let Ev::Activity(_, s) = e { Some(*s) } else { None }).collect();
        states.ends_with(&[Some(ActivityState::Running), Some(ActivityState::Finished)])
    });
    rig.wait_text(&id, "EASYHUB_DONE_2").await;
    let snapshot = rig.tabs.snapshot(&id, None).unwrap();
    assert!(!snapshot.text.contains("]697;"), "marker text leaked into the replay: {:?}", snapshot.text);
    // Focusing the finished tab clears it.
    rig.tabs.focus(&id, "view-1", true);
    assert_eq!(rig.events.activity(&id).last(), Some(&Some(ActivityState::Idle)));
    // With a view focused, a finished command goes straight back to idle.
    let _ = rig.tabs.write(&id, "Write-Output EASYHUB_SECOND\r");
    rig.wait_text(&id, "EASYHUB_SECOND").await;
    rig.events.wait_for("second command cycle", |log| log.iter().filter(|e| matches!(e, Ev::Activity(_, Some(ActivityState::Running)))).count() >= 2);
    rig.tabs.connection_closed("view-1");
    rig.tabs.dispose(&id);
    assert_eq!(rig.events.activity(&id).last(), Some(&None), "disposing ends the activity");
    assert!(rig.tabs.activity_snapshot().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tabs_reuse_ids_share_one_spawn_and_report_exit() {
    let rig = rig("lifecycle").await;
    // Concurrent ensures for one id share one spawn.
    let (a, b) = tokio::join!(rig.tabs.ensure(Some("term_shared"), rig.request()), rig.tabs.ensure(Some("term_shared"), rig.request()));
    assert_eq!(a.unwrap().id, "term_shared");
    assert_eq!(b.unwrap().id, "term_shared");
    let running = |rig: &Rig| ProcessManager::list(&rig.manager).iter().filter(|p| p.exit.is_none()).count();
    assert_eq!(running(&rig), 1);
    // An id that is not requestable gets a generated one.
    let generated = rig.tabs.ensure(Some("not a valid id"), rig.request()).await.unwrap();
    assert!(generated.id.starts_with("term_"), "{}", generated.id);
    assert_ne!(generated.id, "not a valid id");

    let _ = rig.tabs.write("term_shared", "exit 3\r");
    rig.wait_text("term_shared", "[process exited with code 3]").await;
    assert_eq!(rig.tabs.attach("term_shared").await, None, "an exited tab is not running");
    let before = rig.tabs.snapshot("term_shared", None).unwrap();
    // Ensuring an exited tab starts a new process whose cursors begin above the old ones.
    let restarted = rig.tabs.ensure(Some("term_shared"), rig.request()).await.unwrap();
    assert_eq!(restarted.replay, "");
    let after = rig.tabs.snapshot("term_shared", None).unwrap();
    assert!(after.cursor > before.cursor);
    assert!(rig.tabs.snapshot("term_shared", Some(before.cursor)).unwrap().reset, "a stale cursor resets");

    // Dispose kills the tree and frees the id at once.
    rig.tabs.dispose("term_shared");
    assert_eq!(rig.tabs.snapshot("term_shared", None), None);
    let again = rig.tabs.ensure(Some("term_shared"), rig.request()).await.unwrap();
    assert_eq!(again.replay, "");
    rig.tabs.dispose_all();
    assert!(rig.tabs.session_tabs("x").is_empty());
    assert!(matches!(rig.tabs.ensure(Some("term_after"), rig.request()).await, Err(TerminalError::Disposed)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tabs_under_a_removed_worktree_are_disposed() {
    let rig = rig("worktree").await;
    let inner = rig.dir.join("wt");
    std::fs::create_dir_all(&inner).unwrap();
    let mut request = rig.request();
    request.cwd = Some(inner.display().to_string());
    rig.tabs.ensure(Some("term_inside"), request).await.unwrap();
    rig.tabs.ensure(Some("term_outside"), rig.request()).await.unwrap();
    let removed = rig.tabs.dispose_under(&inner.display().to_string());
    assert_eq!(removed, vec!["term_inside".to_owned()]);
    assert!(rig.tabs.snapshot("term_outside", None).is_some());
    // Case-folded where the file system is case-insensitive by default.
    assert!(is_path_under_root("C:\\Work\\Tree", "c:/work/tree/sub") == cfg!(any(windows, target_os = "macos")));
    rig.tabs.dispose_all();
}

// ----- the corpus ------------------------------------------------------------------------------

async fn assert_profile_list_has_the_recorded_shape(rig: &Rig, expect: &Value) {
    let profiles = rig.tabs.profiles().await;
    let got: Vec<Value> = profiles
        .iter()
        .map(|p| {
            let mut v = json!({ "id": p.id, "label": p.label, "path": p.path });
            if p.default {
                v["default"] = json!(true);
            }
            v
        })
        .collect();
    assert_eq!(got.iter().filter(|p| p["default"] == json!(true)).count(), 1, "one default profile");
    // The recorded corpus is the shape of the list, not one machine's shells.
    assert_eq!(expect["defaultCount"], json!(1));
    assert_eq!(expect["nonEmpty"], json!(!got.is_empty()));
    let allowed: Vec<&str> = expect["entryKeys"].as_array().unwrap().iter().map(|k| k.as_str().unwrap()).collect();
    for p in &got {
        assert!(std::path::Path::new(p["path"].as_str().unwrap()).is_absolute());
        for key in p.as_object().unwrap().keys() {
            assert!(allowed.contains(&key.as_str()), "unexpected key {key}");
        }
    }
    assert_eq!(expect["pathsAbsolute"], json!(true));
}

/// The terminal corpus of the Node twin, replayed operation by operation on a real tab.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn terminal_corpus_replays_on_a_real_tab() {
    let corpus = fixture("tests/fixtures/terminal-corpus.json");
    assert_eq!(corpus["domain"], "terminal");
    let rig = rig("corpus").await;
    let mut id = String::new();
    let mut seen = 0;
    for entry in corpus["entries"].as_array().unwrap() {
        let op = entry["op"].as_str().unwrap();
        let args = entry["args"].as_array();
        let expect = &entry["result"];
        match op {
            "termProfiles" => assert_profile_list_has_the_recorded_shape(&rig, expect).await,
            "termEnsure" => {
                let attached = rig.tabs.ensure(None, rig.request()).await.unwrap();
                id = attached.id.clone();
                assert!(id.starts_with("term_"));
                let got = json!({ "id": "<id>", "replayType": "string", "sizeOwner": attached.size_owner.as_ref().map(|o| o.owner.clone()) });
                assert_eq!(&got, expect);
            }
            "termActivity" => {
                let states = rig.tabs.activity_snapshot();
                assert_eq!(json!(states.len()), json!(expect.as_array().unwrap().len()));
            }
            "termWrite" => {
                let target = if args.unwrap()[0] == "<id>" { id.as_str() } else { args.unwrap()[0].as_str().unwrap() };
                // The recorded line has a literal backslash-r: typed, echoed, never submitted.
                let _ = rig.tabs.write(target, args.unwrap()[1].as_str().unwrap());
                assert_eq!(expect, &Value::Null);
            }
            "termSnapshot" => {
                rig.wait_text(&id, "EASYHUB_FIXTURE_MARKER").await;
                let snapshot = rig.tabs.snapshot(&id, None).unwrap();
                // `containsMarker` is when the recorder looked, not behaviour: the Node recorder
                // snapshots right after the write, and the two recordings of this corpus
                // disagree (true, then false). The test waits for the echo, so it is true here.
                assert!(snapshot.text.contains("EASYHUB_FIXTURE_MARKER"));
                let got = json!({
                    "cursorType": "number",
                    "keys": ["cursor", "reset", "text"],
                });
                let mut recorded = expect.clone();
                recorded.as_object_mut().unwrap().remove("containsMarker");
                assert_eq!(got, recorded);
            }
            "termResize" => {
                let a = args.unwrap();
                rig.tabs.resize(&id, a[1].as_u64().unwrap() as u32, a[2].as_u64().unwrap() as u32, a[3].as_str().unwrap());
                assert_eq!(rig.pty(&id), Some(PtySize { cols: 100, rows: 30 }));
            }
            "termFocus" => {
                let a = args.unwrap();
                rig.tabs.focus(&id, a[1].as_str().unwrap(), a[2].as_bool().unwrap());
                assert_eq!(rig.tabs.size_owner(&id).map(|o| o.owner), Some("client-a".to_owned()));
            }
            "termPause" => rig.tabs.pause_output(&id, "client-a"),
            "termResume" => rig.tabs.resume_output(&id, "client-a"),
            "termAttach" => {
                let attached = rig.tabs.attach(&id).await.unwrap();
                let got = json!({ "hasReplay": !attached.replay.is_empty(), "id": "<id>" });
                assert_eq!(&got, expect);
            }
            "termSessionTabs" => {
                assert_eq!(json!(rig.tabs.session_tabs(args.unwrap()[0].as_str().unwrap()).len()), json!(expect.as_array().unwrap().len()));
            }
            "termDispose" => rig.tabs.dispose(&id),
            "termAttach(after dispose)" => {
                assert_eq!(rig.tabs.attach(&id).await, None);
                assert_eq!(expect, &Value::Null);
            }
            "<emitted event kinds>" => {
                // The data events became the process feed (`process:<tabId>`), which the other
                // tests read; the count of the old listener events has no counterpart.
                assert_eq!(entry["emitted"], json!(true));
                continue;
            }
            other => panic!("unknown corpus op {other}"),
        }
        seen += 1;
    }
    assert_eq!(seen, 14);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn subscribe_output_notifies_on_output_and_exit() {
    let rig = rig("subscribe-output").await;
    let id = "session-terminal:sub-test";
    rig.tabs.ensure(Some(id), EnsureRequest { cwd: Some(rig.dir.display().to_string()), ..Default::default() }).await.unwrap();
    let mut rx = rig.tabs.subscribe_output(id).expect("live tab subscription");
    let before = rx.borrow_and_update().0;
    if let Some(pending) = rig.tabs.write(id, &terminal_command_input("echo sub-marker-99")) {
        pending.finish().await;
    }
    let advanced = tokio::time::timeout(EVENT_DEADLINE, async {
        loop {
            rx.changed().await.expect("sender stays alive");
            let (cursor, _exited) = *rx.borrow_and_update();
            if cursor > before {
                return cursor;
            }
        }
    })
    .await
    .expect("cursor advances on output");
    assert!(advanced > before);
    if let Some(pending) = rig.tabs.write(id, &terminal_command_input("exit")) {
        pending.finish().await;
    }
    let exited = tokio::time::timeout(EVENT_DEADLINE, async {
        loop {
            let (_, exited) = *rx.borrow_and_update();
            if exited {
                return true;
            }
            if rx.changed().await.is_err() {
                return false;
            }
        }
    })
    .await
    .expect("exit notification");
    assert!(exited);
    rig.tabs.dispose_all();
}

// ----- the terminal operations' failure paths, against the Node recording -----------------------

/// The window a late reader gets is the replay buffer at its boundary: 200,000 UTF-16 units, so two-byte characters count as one and a
/// non-BMP character on the cut loses its first unit. The lone low surrogate left first is carried as `replayLeadUnit` before `replay`
/// (which a Rust string can hold), and the units of the two together are the window, unit for unit.
#[test]
fn the_replay_window_holds_200000_units_at_its_boundary() {
    const EMOJI: &str = "\u{1F600}";
    type ReplayBoundaryCase<'a> = (&'a str, Vec<Vec<(&'a str, usize)>>, usize, [u64; 4], [u64; 4], u64, bool);
    // (case, chunks as (text, repeat), units in the window, its first and last four units, cursor, whether it was trimmed)
    let cases: [ReplayBoundaryCase<'_>; 6] = [
        ("exactly full", vec![vec![("a", 199_999)], vec![("b", 1)]], 200_000, [97, 97, 97, 97], [97, 97, 97, 98], 200_000, false),
        ("one unit over", vec![vec![("a", 200_000)], vec![("b", 1)]], 200_000, [97, 97, 97, 97], [97, 97, 97, 98], 200_001, true),
        ("cut inside a non-BMP character, one chunk", vec![vec![(EMOJI, 1), ("a", 199_999)]], 200_000, [0xDE00, 97, 97, 97], [97, 97, 97, 97], 200_001, true),
        (
            "cut inside a non-BMP character, its own chunk",
            vec![vec![(EMOJI, 1)], vec![("a", 199_999)]],
            200_000,
            [0xDE00, 97, 97, 97],
            [97, 97, 97, 97],
            200_001,
            true,
        ),
        (
            "non-BMP character wholly inside",
            vec![vec![("a", 1)], vec![(EMOJI, 1), ("b", 199_997)], vec![("c", 1)]],
            200_000,
            [0xD83D, 0xDE00, 98, 98],
            [98, 98, 98, 99],
            200_001,
            true,
        ),
        ("two-byte characters count as one unit", vec![vec![("\u{e9}", 200_001)]], 200_000, [233; 4], [233; 4], 200_001, true),
    ];
    for (name, chunks, length, head, tail, cursor, trimmed) in cases {
        let mut buffer = ReplayBuffer::new(REPLAY_BUFFER_LIMIT, 0);
        for chunk in chunks {
            let text: String = chunk.iter().map(|(part, times)| part.repeat(*times)).collect();
            buffer.append(&text);
        }
        let (replay_lead, replay) = buffer.read_window();
        let terminal = TerminalId { core: "core".into(), incarnation: 1 };
        let reply = easyhub_spawn::service::attached_reply(
            &Attached { id: "term_window".into(), replay, replay_lead, input_mode_preamble: None, terminal, size_owner: None },
            "",
        );
        let units: Vec<u64> = reply
            .get("replayLeadUnit")
            .map(|lead| lead.as_u64().unwrap())
            .into_iter()
            .chain(reply["replay"].as_str().unwrap().encode_utf16().map(u64::from))
            .collect();
        assert_eq!(units.len(), length, "{name}: length in units");
        assert_eq!(buffer.cursor(), cursor, "{name}: cursor");
        assert_eq!(buffer.trimmed(), trimmed, "{name}: trimmed");
        assert_eq!(&units[..4], head.as_slice(), "{name}: first units");
        assert_eq!(&units[units.len() - 4..], tail.as_slice(), "{name}: last units");
    }
}

/// Node is one thread, so a claim's change, its PTY fit and its announcement are one step. Here they are one step per id (a gate), and the claims
/// map's own lock is held only to change the map: an announcement held for one tab does not hold back the claims of another.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_held_announcement_does_not_hold_back_another_tabs_claims() {
    let rig = rig("gate-other").await;
    rig.tabs.ensure(Some("term_held"), rig.request()).await.unwrap();
    rig.tabs.ensure(Some("term_free"), rig.request()).await.unwrap();
    rig.tabs.resize("term_held", 50, 20, "A");
    let (held, open) = rig.events.hold_next_forgotten();
    let tabs = Arc::clone(&rig.tabs);
    let disposing = std::thread::spawn(move || tabs.dispose("term_held"));
    held.recv_timeout(EVENT_DEADLINE).expect("the disposal never announced the forgetting of the claims");
    let tabs = Arc::clone(&rig.tabs);
    let (claimed, claim_done) = std::sync::mpsc::channel();
    let claiming = std::thread::spawn(move || {
        tabs.resize("term_free", 60, 25, "B");
        claimed.send(()).unwrap();
    });
    claim_done.recv_timeout(EVENT_DEADLINE).expect("a claim on another tab waited for the announcement held for this one");
    open.send(()).unwrap();
    disposing.join().unwrap();
    claiming.join().unwrap();
    rig.tabs.dispose_all();
}

/// Entrypoint invoked by the detached terminal worker integration test via `spawn_detached`.
/// No-op in normal test runs when `EASYHUB_TEST_WORKER_SPEC` is absent.
#[test]
fn detached_worker_entrypoint() {
    let Ok(spec) = std::env::var("EASYHUB_TEST_WORKER_SPEC") else {
        return;
    };
    let code = easyhub_spawn::pty_worker::serve_terminal_worker(std::path::Path::new(&spec));
    assert_eq!(code, std::process::ExitCode::SUCCESS);
}

#[cfg(unix)]
struct WorkerCleanupGuard {
    cfg: easyhub_spawn::pty_worker::DetachedWorkerConfig,
    base: std::path::PathBuf,
}

#[cfg(unix)]
impl Drop for WorkerCleanupGuard {
    fn drop(&mut self) {
        for info in easyhub_spawn::pty_worker::list_live_workers(&self.cfg) {
            // SAFETY: Best-effort cleanup of test-spawned detached worker and its PTY shell on panic.
            unsafe {
                let _ = libc::kill(info.pid as libc::pid_t, libc::SIGKILL);
                let _ = libc::kill(info.worker_pid as libc::pid_t, libc::SIGKILL);
            }
        }
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn detached_terminal_worker_survives_daemon_shutdown_reattaches_and_disposes_under_worktree() {
    use std::io::Read as _;
    use std::io::Write as _;
    use std::os::unix::net::UnixStream;
    use std::path::PathBuf;

    use easyhub_spawn::ProcessConfig;
    use easyhub_spawn::ShutdownOutcome;
    use easyhub_spawn::pty_worker::DetachedWorkerConfig;
    use easyhub_spawn::pty_worker::list_live_workers;

    let base = std::env::temp_dir().join(format!("eh-dw-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let worker_dir = base.join("w");
    let worktree = base.join("wt");
    std::fs::create_dir_all(&worker_dir).unwrap();
    std::fs::create_dir_all(&worktree).unwrap();

    let exe = std::env::current_exe().unwrap();
    let script = format!("EASYHUB_TEST_WORKER_SPEC=\"$1\" exec \"{}\" --exact detached_worker_entrypoint --nocapture", exe.display());
    let worker_cfg = DetachedWorkerConfig { dir: worker_dir.clone(), program: PathBuf::from("/bin/sh"), args: vec!["-c".into(), script, "_".into()] };
    let _cleanup = WorkerCleanupGuard { cfg: worker_cfg.clone(), base: base.clone() };

    let tokens1 = easyhub_rt::testing::tokens();
    let manager1 = LocalProcessManager::new(tokens1.spawn_io, ProcessConfig::default());
    let events1 = Arc::new(Events::default());
    let mut cfg1 = TerminalConfig::new(Arc::clone(&events1) as Arc<dyn TerminalEvents>);
    cfg1.detached_worker = Some(worker_cfg.clone());
    let tabs1 = Arc::new(TerminalTabs::new(manager1.clone(), cfg1));

    let profile = SpawnProfile { path: "/bin/sh".into(), args: Vec::new(), env: Vec::new() };
    let req = EnsureRequest { cwd: Some(worktree.to_string_lossy().into_owned()), profile: Some(profile), cols: Some(80), rows: Some(24) };
    let attached1 = tabs1.ensure(Some("term_survive"), req).await.unwrap();
    assert_eq!(attached1.id, "term_survive");

    let _ = tabs1.write("term_survive", "echo BEFORE_DAEMON_RESTART\r");
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        if tabs1.snapshot("term_survive", None).is_some_and(|s| s.text.contains("BEFORE_DAEMON_RESTART")) {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "BEFORE_DAEMON_RESTART never arrived");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }

    let before_workers = list_live_workers(&worker_cfg);
    assert_eq!(before_workers.len(), 1);
    let surviving_pid = before_workers[0].pid;

    // Schedule output while Daemon #1 is shut down and before Daemon #2 starts.
    let _ = tabs1.write("term_survive", "(sleep 0.3; echo PRINTED_WHILE_DAEMON_DOWN) &\r");
    tokio::time::sleep(std::time::Duration::from_millis(80)).await;

    // Simulate easyhubd clean shutdown / upgrade: detach without killing detached workers.
    tabs1.detach_all();
    let shutdown_outcome = manager1.shutdown().await;
    assert_ne!(shutdown_outcome, ShutdownOutcome::ConfirmedFailure, "daemon shutdown must not report confirmed failure");
    drop(tabs1);
    drop(manager1);

    // Wait while no daemon is running so the surviving shell prints into the worker's ring buffer.
    tokio::time::sleep(std::time::Duration::from_millis(450)).await;
    let during_workers = list_live_workers(&worker_cfg);
    assert_eq!(during_workers.len(), 1, "detached worker must outlive daemon shutdown");
    assert_eq!(during_workers[0].pid, surviving_pid, "same PTY shell PID must survive daemon shutdown");

    // Verify wrong auth token is rejected fail-closed on the live worker socket without killing the worker.
    let sock_path = std::fs::read_dir(&worker_dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().and_then(|s| s.to_str()) == Some("sock"))
        .expect("worker socket exists");
    {
        let mut rogue = UnixStream::connect(&sock_path).unwrap();
        let _ = rogue.set_read_timeout(Some(std::time::Duration::from_secs(2)));
        let bad_tok = "0".repeat(64);
        let mut frame = Vec::with_capacity(5 + bad_tok.len());
        frame.push(0x01); // FRAME_AUTH
        frame.extend_from_slice(&(bad_tok.len() as u32).to_be_bytes());
        frame.extend_from_slice(bad_tok.as_bytes());
        rogue.write_all(&frame).unwrap();
        let mut resp = [0u8; 8];
        let read_res = rogue.read(&mut resp);
        assert!(matches!(read_res, Ok(0) | Err(_)), "wrong auth token must be rejected with EOF/error, got {read_res:?}");
    }
    assert_eq!(list_live_workers(&worker_cfg).len(), 1, "failed auth probe must leave live worker healthy");

    // Start brand-new Daemon #2 and recover surviving detached workers.
    let tokens2 = easyhub_rt::testing::tokens();
    let manager2 = LocalProcessManager::new(tokens2.spawn_io, ProcessConfig::default());
    let events2 = Arc::new(Events::default());
    let mut cfg2 = TerminalConfig::new(Arc::clone(&events2) as Arc<dyn TerminalEvents>);
    cfg2.detached_worker = Some(worker_cfg.clone());
    let tabs2 = Arc::new(TerminalTabs::new(manager2.clone(), cfg2));

    let recovered = tabs2.recover_detached().await;
    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0].id, "term_survive");

    // Verify buffered output printed while daemon was down is replayed on reattach.
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        if tabs2.snapshot("term_survive", None).is_some_and(|s| s.text.contains("PRINTED_WHILE_DAEMON_DOWN")) {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "buffered output from downtime was not replayed");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }

    // Verify bidirectional I/O and resize still work after reattach.
    tabs2.resize("term_survive", 100, 30, "");
    let _ = tabs2.write("term_survive", "echo AFTER_REATTACH_OK\r");
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        if tabs2.snapshot("term_survive", None).is_some_and(|s| s.text.contains("AFTER_REATTACH_OK")) {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "live input after reattach never echoed");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }

    // Verify TerminalFolderRelease contract (`dispose_under`) kills the surviving detached worker cleanly.
    let disposed = tabs2.dispose_under(&worktree.to_string_lossy());
    assert_eq!(disposed, vec!["term_survive".to_owned()]);
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        if list_live_workers(&worker_cfg).is_empty() {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "detached worker was not terminated by dispose_under");
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    tabs2.dispose_all();
    let _ = manager2.shutdown().await;
    let _ = std::fs::remove_dir_all(&base);
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn detached_terminal_worker_drains_final_output_before_exit() {
    use std::path::PathBuf;

    use easyhub_spawn::ProcessConfig;
    use easyhub_spawn::pty_worker::DetachedWorkerConfig;
    use easyhub_spawn::pty_worker::list_live_workers;

    let base = std::env::temp_dir().join(format!("eh-dw-exit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let worker_dir = base.join("w");
    let worktree = base.join("wt");
    std::fs::create_dir_all(&worker_dir).unwrap();
    std::fs::create_dir_all(&worktree).unwrap();

    let exe = std::env::current_exe().unwrap();
    let script = format!("EASYHUB_TEST_WORKER_SPEC=\"$1\" exec \"{}\" --exact detached_worker_entrypoint --nocapture", exe.display());
    let worker_cfg = DetachedWorkerConfig { dir: worker_dir.clone(), program: PathBuf::from("/bin/sh"), args: vec!["-c".into(), script, "_".into()] };
    let _cleanup = WorkerCleanupGuard { cfg: worker_cfg.clone(), base: base.clone() };

    let tokens = easyhub_rt::testing::tokens();
    let manager = LocalProcessManager::new(tokens.spawn_io, ProcessConfig::default());
    let events = Arc::new(Events::default());
    let mut cfg = TerminalConfig::new(Arc::clone(&events) as Arc<dyn TerminalEvents>);
    cfg.detached_worker = Some(worker_cfg.clone());
    let tabs = Arc::new(TerminalTabs::new(manager.clone(), cfg));

    let profile = SpawnProfile { path: "/bin/sh".into(), args: Vec::new(), env: Vec::new() };
    let req = EnsureRequest { cwd: Some(worktree.to_string_lossy().into_owned()), profile: Some(profile), cols: Some(80), rows: Some(24) };
    tabs.ensure(Some("term_exit_drain"), req).await.unwrap();
    let _ = tabs.write("term_exit_drain", "printf 'FINAL_OUTPUT_BEFORE_EXIT\\n'; exit 0\r");

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        if let Some(snap) = tabs.snapshot("term_exit_drain", None)
            && snap.text.contains("[process exited with code 0]")
        {
            assert!(snap.text.contains("FINAL_OUTPUT_BEFORE_EXIT"), "final output before exit was truncated: {:?}", snap.text);
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "detached shell never reported exit");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        if list_live_workers(&worker_cfg).is_empty() {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "worker did not clean up after shell exit");
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    tabs.dispose_all();
    let _ = manager.shutdown().await;
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cli_agent_needs_input_hook_and_osc_notification_through_terminal_tabs() {
    let rig = rig("needs-input").await;
    let req = EnsureRequest {
        cwd: Some(rig.dir.to_string_lossy().into_owned()),
        profile: Some(SpawnProfile { path: "/bin/sh".into(), args: Vec::new(), env: Vec::new() }),
        cols: Some(80),
        rows: Some(24),
    };
    let attached = rig.tabs.ensure(Some("term_agent_hook"), req).await.unwrap();
    let id = attached.id.clone();

    // Emit an OSC 9 attention notification from inside the running terminal.
    let _ = rig.tabs.write(&id, "printf '\\033]9;Agent needs approval\\007'\r");
    rig.events.wait_for("osc9 needs_input", |log| log.iter().any(|e| matches!(e, Ev::Activity(t, Some(ActivityState::NeedsInput)) if t == &id)));
    assert_eq!(rig.tabs.activity_snapshot(), vec![(id.clone(), ActivityState::NeedsInput)]);

    // Focusing alone (including ?1004h focus-in/focus-out reports) must NOT clear needs_input.
    rig.tabs.focus(&id, "desktop", true);
    let _ = rig.tabs.write(&id, "\x1b[I");
    assert_eq!(rig.tabs.activity_snapshot(), vec![(id.clone(), ActivityState::NeedsInput)]);

    // Sending user input clears needs_input (returning to None on non-integrated /bin/sh).
    let _ = rig.tabs.write(&id, "echo answered\r");
    rig.events.wait_for("input clears needs_input", |log| log.iter().filter(|e| matches!(e, Ev::Activity(t, None) if t == &id)).count() >= 1);

    // Explicit hook API sets and clears needs_input directly.
    rig.tabs.set_needs_input(&id, true);
    assert_eq!(rig.tabs.activity_snapshot(), vec![(id.clone(), ActivityState::NeedsInput)]);
    rig.tabs.set_needs_input(&id, false);
    assert!(rig.tabs.activity_snapshot().is_empty());

    rig.tabs.dispose(&id);
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn detached_worker_delta_resume_fg_pgid_and_post_exit_retention() {
    use std::path::PathBuf;

    use easyhub_core_api::domain::process::ExitStatus;
    use easyhub_core_api::domain::process::ProcessEvent;
    use easyhub_protocol::ProcessHandle;
    use easyhub_spawn::ProcessConfig;
    use easyhub_spawn::SpawnOptions;
    use easyhub_spawn::manager::DetachedWorkerMode;
    use easyhub_spawn::pty_worker::DetachedWorkerConfig;
    use easyhub_spawn::pty_worker::list_live_workers;
    use easyhub_spawn::pty_worker::query_foreground_pgid;

    let base = std::env::temp_dir().join(format!("eh-dw-delta-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let worker_dir = base.join("w");
    let worktree = base.join("wt");
    std::fs::create_dir_all(&worker_dir).unwrap();
    std::fs::create_dir_all(&worktree).unwrap();

    let exe = std::env::current_exe().unwrap();
    let script = format!(
        "EASYHUB_DETACHED_WORKER_RETENTION_MS=2000 EASYHUB_TEST_WORKER_SPEC=\"$1\" exec \"{}\" --exact detached_worker_entrypoint --nocapture",
        exe.display()
    );
    let worker_cfg = DetachedWorkerConfig { dir: worker_dir.clone(), program: PathBuf::from("/bin/sh"), args: vec!["-c".into(), script, "_".into()] };
    let _cleanup = WorkerCleanupGuard { cfg: worker_cfg.clone(), base: base.clone() };

    let tokens1 = easyhub_rt::testing::tokens();
    let manager1 = LocalProcessManager::new(tokens1.spawn_io, ProcessConfig::default());
    let events1 = Arc::new(Events::default());
    let mut cfg1 = TerminalConfig::new(Arc::clone(&events1) as Arc<dyn TerminalEvents>);
    cfg1.detached_worker = Some(worker_cfg.clone());
    let tabs1 = Arc::new(TerminalTabs::new(manager1.clone(), cfg1));

    let profile = SpawnProfile { path: "/bin/sh".into(), args: Vec::new(), env: Vec::new() };
    let req = EnsureRequest { cwd: Some(worktree.to_string_lossy().into_owned()), profile: Some(profile), cols: Some(80), rows: Some(24) };
    tabs1.ensure(Some("term_delta"), req).await.unwrap();

    let _ = tabs1.write("term_delta", "printf 'BEFORE_DETACH_MARKER\\n'\r");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        if tabs1.snapshot("term_delta", None).is_some_and(|s| s.text.contains("BEFORE_DETACH_MARKER")) {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "BEFORE_DETACH_MARKER never arrived");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // Verify Unix `tcgetpgrp` foreground process group query succeeds on a live detached PTY.
    let pgid_via_tab = tabs1.foreground_pgid("term_delta");
    let pgid_via_ipc = query_foreground_pgid(&worker_cfg, "term_delta").unwrap();
    assert!(pgid_via_tab.is_some_and(|p| p > 0), "expected positive foreground pgid via tab, got {pgid_via_tab:?}");
    assert_eq!(pgid_via_tab, pgid_via_ipc, "tab and standalone IPC fg pgid query must agree");

    // Capture exact monotonic byte offset after initial output settles.
    tokio::time::sleep(Duration::from_millis(80)).await;
    let (initial_cursor, saved_offset) = tabs1.detached_replay_cursor("term_delta").expect("detached replay cursor present");
    assert_eq!(initial_cursor.from, 0);
    assert_eq!(initial_cursor.skipped, 0);
    assert!(saved_offset > 0, "received offset must advance past initial output");

    // Schedule output + exit right after daemon #1 detaches.
    let _ = tabs1.write("term_delta", "sleep 0.25; printf 'WHILE_DETACHED_DELTA\\n'; exit 0\r");
    tokio::time::sleep(Duration::from_millis(40)).await;
    tabs1.detach_all();
    let _ = manager1.shutdown().await;
    drop(tabs1);
    drop(manager1);

    // Wait past the shell's exit while no daemon is attached; finite retention keeps worker alive.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(list_live_workers(&worker_cfg).len(), 1, "exited worker must be retained briefly while detached");
    assert_eq!(query_foreground_pgid(&worker_cfg, "term_delta").unwrap(), None, "exited worker fg pgid must report None without consuming retention");

    // Reattach using `AttachFrom` from `saved_offset`: must receive ONLY the delta + ExitStatus::Code(0).
    let tokens2 = easyhub_rt::testing::tokens();
    let manager2 = LocalProcessManager::new(tokens2.spawn_io, ProcessConfig::default());
    let attach_handle = ProcessHandle::from("term_delta");
    let attach_req = pty_request(&attach_handle, shell("", ""), PtySize { cols: 80, rows: 24 });
    let attach_opts = SpawnOptions {
        replays_after_exit: true,
        detached_worker: Some(DetachedWorkerMode::AttachFrom { config: worker_cfg.clone(), from_offset: saved_offset }),
        ..SpawnOptions::default()
    };
    let (_, mut sub) = manager2.spawn_subscribed_with(attach_req, attach_opts).await.unwrap();
    let mut delta_bytes = Vec::new();
    let mut exit_seen = None;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(ev) = sub.next().await {
            match ev {
                ProcessEvent::Output { bytes, .. } => delta_bytes.extend_from_slice(&bytes),
                ProcessEvent::Exited { exit, .. } => {
                    exit_seen = Some(exit.status);
                    break;
                }
            }
        } else {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "timed out reading retained delta output");
    }
    let delta_text = String::from_utf8_lossy(&delta_bytes);
    assert!(delta_text.contains("WHILE_DETACHED_DELTA"), "retained delta output missing: {delta_text:?}");
    assert!(!delta_text.contains("BEFORE_DETACH_MARKER"), "delta resume must not replay bytes before saved_offset: {delta_text:?}");
    assert_eq!(exit_seen, Some(ExitStatus::Code(0)));

    // Once the retained exit has been delivered to the reattached client, the worker cleans up.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if list_live_workers(&worker_cfg).is_empty() {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "worker did not clean up after delivering retained exit");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let _ = manager2.shutdown().await;
    let _ = std::fs::remove_dir_all(&base);
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn detached_worker_post_exit_retention_expires_cleanly_without_client() {
    use std::path::PathBuf;

    use easyhub_spawn::ProcessConfig;
    use easyhub_spawn::pty_worker::DetachedWorkerConfig;
    use easyhub_spawn::pty_worker::list_live_workers;

    let base = std::env::temp_dir().join(format!("eh-dw-expire-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let worker_dir = base.join("w");
    let worktree = base.join("wt");
    std::fs::create_dir_all(&worker_dir).unwrap();
    std::fs::create_dir_all(&worktree).unwrap();

    let exe = std::env::current_exe().unwrap();
    let script = format!(
        "EASYHUB_DETACHED_WORKER_RETENTION_MS=250 EASYHUB_TEST_WORKER_SPEC=\"$1\" exec \"{}\" --exact detached_worker_entrypoint --nocapture",
        exe.display()
    );
    let worker_cfg = DetachedWorkerConfig { dir: worker_dir.clone(), program: PathBuf::from("/bin/sh"), args: vec!["-c".into(), script, "_".into()] };
    let _cleanup = WorkerCleanupGuard { cfg: worker_cfg.clone(), base: base.clone() };

    let tokens = easyhub_rt::testing::tokens();
    let manager = LocalProcessManager::new(tokens.spawn_io, ProcessConfig::default());
    let events = Arc::new(Events::default());
    let mut cfg = TerminalConfig::new(Arc::clone(&events) as Arc<dyn TerminalEvents>);
    cfg.detached_worker = Some(worker_cfg.clone());
    let tabs = Arc::new(TerminalTabs::new(manager.clone(), cfg));

    let profile = SpawnProfile { path: "/bin/sh".into(), args: Vec::new(), env: Vec::new() };
    let req = EnsureRequest { cwd: Some(worktree.to_string_lossy().into_owned()), profile: Some(profile), cols: Some(80), rows: Some(24) };
    tabs.ensure(Some("term_expire"), req).await.unwrap();
    let _ = tabs.write("term_expire", "sleep 0.12; exit 0\r");
    tokio::time::sleep(Duration::from_millis(30)).await;
    tabs.detach_all();
    let _ = manager.shutdown().await;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if list_live_workers(&worker_cfg).is_empty() {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "retained exited worker never expired");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sandboxed_pty_refuses_detached_worker_mode() {
    use std::path::PathBuf;

    use easyhub_core_api::domain::process::LinuxProcessSandbox;
    use easyhub_core_api::domain::process::ProcessError;
    use easyhub_core_api::domain::process::ProcessSandbox;
    use easyhub_protocol::ProcessHandle;
    use easyhub_spawn::ProcessConfig;
    use easyhub_spawn::SpawnOptions;
    use easyhub_spawn::manager::DetachedWorkerMode;
    use easyhub_spawn::pty_worker::DetachedWorkerConfig;

    let dir = std::env::temp_dir().join(format!("eh-dw-sbx-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let tokens = easyhub_rt::testing::tokens();
    let manager = LocalProcessManager::new(tokens.spawn_io, ProcessConfig::default());
    let handle = ProcessHandle::from("term_sandbox_refused");
    let mut req = pty_request(&handle, shell("", ""), PtySize { cols: 80, rows: 24 });
    req.sandbox = Some(ProcessSandbox::LinuxLandlockSeccomp(LinuxProcessSandbox {
        min_landlock_abi: 1,
        no_new_privs: true,
        allow_network: false,
        no_child_processes: false,
        rules: Vec::new(),
        denied_syscalls: Vec::new(),
    }));
    let opts = SpawnOptions {
        detached_worker: Some(DetachedWorkerMode::Ensure(DetachedWorkerConfig { dir: dir.join("w"), program: PathBuf::from("/bin/sh"), args: Vec::new() })),
        ..SpawnOptions::default()
    };
    let err = manager.spawn_with(req, opts).await.unwrap_err();
    assert_eq!(err, ProcessError::Io { os_code: None }, "sandbox + detached worker must fail closed before launching");
    assert!(!dir.join("w").exists(), "detached worker dir must not be created when sandbox refusal triggers");
    let _ = manager.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn detached_worker_ensure_reclaims_post_exit_retained_worker_and_spawns_fresh_shell() {
    use std::path::PathBuf;

    use easyhub_spawn::ProcessConfig;
    use easyhub_spawn::pty_worker::DetachedWorkerConfig;
    use easyhub_spawn::pty_worker::list_live_workers;

    let base = std::env::temp_dir().join(format!("eh-dw-reclaim-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let worker_dir = base.join("w");
    let worktree = base.join("wt");
    std::fs::create_dir_all(&worker_dir).unwrap();
    std::fs::create_dir_all(&worktree).unwrap();

    let exe = std::env::current_exe().unwrap();
    let script = format!(
        "EASYHUB_DETACHED_WORKER_RETENTION_MS=5000 EASYHUB_TEST_WORKER_SPEC=\"$1\" exec \"{}\" --exact detached_worker_entrypoint --nocapture",
        exe.display()
    );
    let worker_cfg = DetachedWorkerConfig { dir: worker_dir.clone(), program: PathBuf::from("/bin/sh"), args: vec!["-c".into(), script, "_".into()] };
    let _cleanup = WorkerCleanupGuard { cfg: worker_cfg.clone(), base: base.clone() };

    let tokens1 = easyhub_rt::testing::tokens();
    let manager1 = LocalProcessManager::new(tokens1.spawn_io, ProcessConfig::default());
    let events1 = Arc::new(Events::default());
    let mut cfg1 = TerminalConfig::new(Arc::clone(&events1) as Arc<dyn TerminalEvents>);
    cfg1.detached_worker = Some(worker_cfg.clone());
    let tabs1 = Arc::new(TerminalTabs::new(manager1.clone(), cfg1));

    let profile = SpawnProfile { path: "/bin/sh".into(), args: Vec::new(), env: Vec::new() };
    let req1 = EnsureRequest { cwd: Some(worktree.to_string_lossy().into_owned()), profile: Some(profile.clone()), cols: Some(80), rows: Some(24) };
    tabs1.ensure(Some("term_reclaim"), req1).await.unwrap();
    let _ = tabs1.write("term_reclaim", "sleep 0.12; exit 0\r");
    tokio::time::sleep(Duration::from_millis(30)).await;
    tabs1.detach_all();
    let _ = manager1.shutdown().await;
    drop(tabs1);
    drop(manager1);

    // Wait past the first shell's exit while the worker remains in post-exit retention.
    tokio::time::sleep(Duration::from_millis(350)).await;
    let retained = list_live_workers(&worker_cfg);
    assert_eq!(retained.len(), 1, "exited worker should be retained before Ensure reclaims it");
    let old_pid = retained[0].pid;

    // `Ensure` for the same tab_id must reclaim the exited worker and spawn a brand-new live shell.
    let tokens2 = easyhub_rt::testing::tokens();
    let manager2 = LocalProcessManager::new(tokens2.spawn_io, ProcessConfig::default());
    let events2 = Arc::new(Events::default());
    let mut cfg2 = TerminalConfig::new(Arc::clone(&events2) as Arc<dyn TerminalEvents>);
    cfg2.detached_worker = Some(worker_cfg.clone());
    let tabs2 = Arc::new(TerminalTabs::new(manager2.clone(), cfg2));

    let req2 = EnsureRequest { cwd: Some(worktree.to_string_lossy().into_owned()), profile: Some(profile), cols: Some(80), rows: Some(24) };
    tabs2.ensure(Some("term_reclaim"), req2).await.unwrap();
    let _ = tabs2.write("term_reclaim", "printf 'FRESH_RECLAIMED_SHELL_OK\\n'\r");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        if tabs2.snapshot("term_reclaim", None).is_some_and(|s| s.text.contains("FRESH_RECLAIMED_SHELL_OK")) {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "FRESH_RECLAIMED_SHELL_OK never arrived");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let fresh = list_live_workers(&worker_cfg);
    assert_eq!(fresh.len(), 1);
    assert_ne!(fresh[0].pid, old_pid, "Ensure must launch a new shell rather than returning the exited worker");

    tabs2.dispose("term_reclaim");
    let _ = manager2.shutdown().await;
    let _ = std::fs::remove_dir_all(&base);
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn detached_worker_concurrent_ensure_serializes_reclaim_without_spec_loss() {
    use std::path::PathBuf;

    use easyhub_protocol::ProcessHandle;
    use easyhub_spawn::ProcessConfig;
    use easyhub_spawn::SpawnOptions;
    use easyhub_spawn::manager::DetachedWorkerMode;
    use easyhub_spawn::pty_worker::DetachedWorkerConfig;
    use easyhub_spawn::pty_worker::list_live_workers;

    let base = std::env::temp_dir().join(format!("eh-dw-race-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let worker_dir = base.join("w");
    let worktree = base.join("wt");
    std::fs::create_dir_all(&worker_dir).unwrap();
    std::fs::create_dir_all(&worktree).unwrap();

    let exe = std::env::current_exe().unwrap();
    let script = format!(
        "EASYHUB_DETACHED_WORKER_RETENTION_MS=5000 EASYHUB_TEST_WORKER_SPEC=\"$1\" exec \"{}\" --exact detached_worker_entrypoint --nocapture",
        exe.display()
    );
    let worker_cfg = DetachedWorkerConfig { dir: worker_dir.clone(), program: PathBuf::from("/bin/sh"), args: vec!["-c".into(), script, "_".into()] };
    let _cleanup = WorkerCleanupGuard { cfg: worker_cfg.clone(), base: base.clone() };

    // Spawn initial worker and let its shell exit into post-exit retention.
    let tokens0 = easyhub_rt::testing::tokens();
    let manager0 = LocalProcessManager::new(tokens0.spawn_io, ProcessConfig::default());
    let events0 = Arc::new(Events::default());
    let mut cfg0 = TerminalConfig::new(Arc::clone(&events0) as Arc<dyn TerminalEvents>);
    cfg0.detached_worker = Some(worker_cfg.clone());
    let tabs0 = Arc::new(TerminalTabs::new(manager0.clone(), cfg0));
    let profile = SpawnProfile { path: "/bin/sh".into(), args: Vec::new(), env: Vec::new() };
    let req0 = EnsureRequest { cwd: Some(worktree.to_string_lossy().into_owned()), profile: Some(profile), cols: Some(80), rows: Some(24) };
    tabs0.ensure(Some("term_race"), req0).await.unwrap();
    let _ = tabs0.write("term_race", "sleep 0.12; exit 0\r");
    tokio::time::sleep(Duration::from_millis(30)).await;
    tabs0.detach_all();
    let _ = manager0.shutdown().await;
    drop(tabs0);
    drop(manager0);

    tokio::time::sleep(Duration::from_millis(350)).await;
    let retained = list_live_workers(&worker_cfg);
    assert_eq!(retained.len(), 1, "exited worker should be retained before concurrent Ensure");
    let old_pid = retained[0].pid;

    // Launch two concurrent Ensure calls for the exact same tab_id simultaneously.
    let barrier = Arc::new(tokio::sync::Barrier::new(2));
    let mut handles = Vec::new();
    for _ in 0..2 {
        let b = Arc::clone(&barrier);
        let cfg = worker_cfg.clone();
        handles.push(tokio::spawn(async move {
            let tokens = easyhub_rt::testing::tokens();
            let manager = LocalProcessManager::new(tokens.spawn_io, ProcessConfig::default());
            let h = ProcessHandle::from("term_race");
            let req = pty_request(&h, shell("", "sleep 5"), PtySize { cols: 80, rows: 24 });
            let opts = SpawnOptions { detached_worker: Some(DetachedWorkerMode::Ensure(cfg)), ..SpawnOptions::default() };
            b.wait().await;
            let res = manager.spawn_with(req, opts).await;
            (manager, res)
        }));
    }

    let mut managers = Vec::new();
    let mut results = Vec::new();
    for jh in handles {
        let (manager, res) = jh.await.unwrap();
        managers.push(manager);
        results.push(res);
    }
    for (idx, res) in results.iter().enumerate() {
        assert!(res.is_ok(), "concurrent Ensure caller {idx} must succeed without spec-file race: {res:?}");
    }
    let live = list_live_workers(&worker_cfg);
    assert_eq!(live.len(), 1, "exactly one live worker should exist after concurrent Ensure");
    assert_ne!(live[0].pid, old_pid, "live worker must be a freshly spawned shell");

    for manager in managers {
        let _ = manager.shutdown().await;
    }
    let _ = std::fs::remove_dir_all(&base);
}
