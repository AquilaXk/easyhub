use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use bytes::Bytes;
use easyhub_core_api::domain::process::ExitStatus;
use easyhub_core_api::domain::process::ProcessEvent;
use easyhub_core_api::domain::process::ProcessExit;
use easyhub_core_api::domain::process::ProcessManager;
use serde_json::Value;

use super::*;
use crate::service::terminal::terminal_json;

/// The output of a terminal whose shell ended without writing anything.
fn ended_output() -> Arc<Feed> {
    let output = Feed::new(1 << 20);
    output.push_exit(ProcessExit { status: ExitStatus::Code(0), killed: None });
    output
}

fn terminal(incarnation: u64) -> TerminalId {
    TerminalId { core: "test".into(), incarnation }
}

/// A tab disposed and opened again under the same id before the old pump ended: the old pump's end queues nothing for eviction,
/// in particular not the new tab's live feed (which the eviction would later close under it).
#[tokio::test]
async fn an_old_pump_does_not_retire_its_replacement() {
    let manager = LocalProcessManager::new(easyhub_rt::testing::tokens().spawn_io, crate::manager::ProcessConfig::default());
    let feeds = ProcessFeeds::new(manager, Arc::new(easyhub_core_api::mock::MockScopedFeeds::new(easyhub_core_api::mock::MockLimits::default())));
    feeds.terminal_opened("term_reused", terminal(1), ended_output(), Box::new(|| None));
    let old = feeds.entries.lock().unwrap().get("term_reused").cloned().unwrap();
    feeds.close("term_reused", &terminal(1));
    feeds.terminal_opened("term_reused", terminal(2), ended_output(), Box::new(|| None));
    let replacement = feeds.entries.lock().unwrap().get("term_reused").cloned().unwrap();
    assert!(!Arc::ptr_eq(&old, &replacement));
    feeds.pump(&old).await;
    let queued: Vec<Arc<Entry>> = feeds.finished.lock().unwrap().iter().cloned().collect();
    assert!(queued.iter().all(|queued| !Arc::ptr_eq(queued, &replacement)), "the old pump queued the new tab's live feed for eviction");
    assert_eq!(queued.len(), 1, "the retired feed is queued once");
}

/// A feed whose pump finished and which a dispose then closes is queued for eviction once: it takes one slot of the retained feeds.
#[tokio::test]
async fn a_finished_then_closed_feed_is_queued_once() {
    let manager = LocalProcessManager::new(easyhub_rt::testing::tokens().spawn_io, crate::manager::ProcessConfig::default());
    let feeds = ProcessFeeds::new(manager, Arc::new(easyhub_core_api::mock::MockScopedFeeds::new(easyhub_core_api::mock::MockLimits::default())));
    feeds.terminal_opened("term_twice", terminal(1), ended_output(), Box::new(|| None));
    let entry = feeds.entries.lock().unwrap().get("term_twice").cloned().unwrap();
    // The shell has ended: the pump ends as soon as it runs and queues its (current) feed.
    feeds.pump(&entry).await;
    feeds.close("term_twice", &terminal(1));
    assert_eq!(feeds.finished.lock().unwrap().len(), 1, "the feed is queued once");
}

/// A caller that still names an earlier terminal of the id (an attach or ensure that read the tab before its shell was respawned)
/// finds no feed for it: it never makes one that would pump that terminal a second time, and never takes the id's feed from the
/// later terminal.
#[tokio::test]
async fn an_earlier_terminal_of_the_id_never_gets_a_feed_again() {
    let manager = LocalProcessManager::new(easyhub_rt::testing::tokens().spawn_io, crate::manager::ProcessConfig::default());
    let feeds = ProcessFeeds::new(manager, Arc::new(easyhub_core_api::mock::MockScopedFeeds::new(easyhub_core_api::mock::MockLimits::default())));
    feeds.terminal_opened("term_stale", terminal(1), ended_output(), Box::new(|| None));
    feeds.terminal_opened("term_stale", terminal(2), ended_output(), Box::new(|| None));
    let later = feeds.entries.lock().unwrap().get("term_stale").cloned().unwrap();
    assert!(feeds.open_terminal("term_stale", &terminal(1)).is_none());
    assert!(feeds.terminal_cut("term_stale", &terminal(1)).is_none());
    assert!(feeds.hold("term_stale", &terminal(1)).is_none());
    feeds.close("term_stale", &terminal(1));
    let current = feeds.entries.lock().unwrap().get("term_stale").cloned().unwrap();
    assert!(Arc::ptr_eq(&current, &later), "the later terminal's feed stays the id's");
    assert!(!current.started.load(Ordering::Acquire), "nothing the earlier terminal's callers did started the later one's pump");
}

/// A disposal's hold keeps the pump from publishing (the killed shell's last output and its exit come after the dispose's answer,
/// as in Node). The process has exited and all its events are in the ring before the pump runs, so an unheld pump publishes them
/// and ends in its first poll; a held one is pending, and ends once the hold goes.
#[tokio::test]
async fn a_held_feed_publishes_nothing_until_the_hold_goes() {
    use std::future::Future;

    use easyhub_core_api::domain::common::AbsPath;
    use easyhub_core_api::domain::process::CommandSpec;
    use easyhub_core_api::domain::process::EnvSpec;
    use easyhub_core_api::domain::process::OutputMode;
    use easyhub_core_api::domain::process::ProcessOwner;
    use easyhub_core_api::domain::process::SpawnRequest;
    let manager = LocalProcessManager::new(easyhub_rt::testing::tokens().spawn_io, crate::manager::ProcessConfig::default());
    let handle = ProcessHandle::from("feed-hold");
    let (program, args) =
        if cfg!(windows) { ("cmd.exe", vec!["/c".to_owned(), "echo held".to_owned()]) } else { ("sh", vec!["-c".to_owned(), "echo held".to_owned()]) };
    manager
        // As a terminal tab's process: its output stays in the ring for the pump that subscribes after this reader.
        .spawn_with(
            SpawnRequest {
                handle: handle.clone(),
                command: CommandSpec::Argv { program: program.to_owned(), args },
                cwd: AbsPath::new(std::env::temp_dir()).unwrap(),
                env: EnvSpec { inherit: true, ..EnvSpec::default() },
                pty: None,
                stdin_piped: false,
                output: OutputMode::Merged,
                owner: ProcessOwner::Internal,
                time_limit: None,
                no_child_processes: false,
                sandbox: None,
            },
            crate::manager::SpawnOptions { replays_after_exit: true, ..Default::default() },
        )
        .await
        .unwrap();
    let mut events = manager.subscribe(&handle, Some(0)).unwrap();
    while let Some(event) = events.next().await {
        if matches!(event, ProcessEvent::Exited { .. }) {
            break;
        }
    }
    let output = manager.feed_of(&handle).expect("the process is listed");
    let feeds = ProcessFeeds::new(manager, Arc::new(easyhub_core_api::mock::MockScopedFeeds::new(easyhub_core_api::mock::MockLimits::default())));
    feeds.terminal_opened("feed-hold", terminal(1), output, Box::new(|| None));
    let entry = feeds.entries.lock().unwrap().get("feed-hold").cloned().unwrap();
    let hold = feeds.hold("feed-hold", &terminal(1)).expect("the feed exists");
    let mut pump = std::pin::pin!(feeds.pump(&entry));
    let first = std::future::poll_fn(|cx| std::task::Poll::Ready(pump.as_mut().poll(cx))).await;
    assert!(first.is_pending(), "the pump published the exited process's events while its feed was held");
    assert_eq!(entry.publisher.feed.position().seq, 0, "nothing was published while held");
    drop(hold);
    pump.await;
    assert!(entry.publisher.feed.position().seq >= 2, "the output and the exit are published once the hold goes");
}

/// A process that printed `text` and exited, its events all in the manager's ring.
async fn exited(name: &str, text: &str) -> LocalProcessManager {
    let manager = LocalProcessManager::new(easyhub_rt::testing::tokens().spawn_io, crate::manager::ProcessConfig::default());
    run_to_exit(&manager, name, text).await;
    manager
}

/// Runs a process under `name` in `manager` that prints `text` and exits, and waits until its events are all in the manager's ring.
async fn run_to_exit(manager: &LocalProcessManager, name: &str, text: &str) {
    use easyhub_core_api::domain::common::AbsPath;
    use easyhub_core_api::domain::process::CommandSpec;
    use easyhub_core_api::domain::process::EnvSpec;
    use easyhub_core_api::domain::process::OutputMode;
    use easyhub_core_api::domain::process::ProcessOwner;
    use easyhub_core_api::domain::process::SpawnRequest;
    let handle = ProcessHandle::from(name);
    let echo = format!("echo {text}");
    let (program, args) = if cfg!(windows) { ("cmd.exe", vec!["/c".to_owned(), echo]) } else { ("sh", vec!["-c".to_owned(), echo]) };
    manager
        // As a terminal tab's process: its output stays in the ring for the pump that subscribes after this reader.
        .spawn_with(
            SpawnRequest {
                handle: handle.clone(),
                command: CommandSpec::Argv { program: program.to_owned(), args },
                cwd: AbsPath::new(std::env::temp_dir()).unwrap(),
                env: EnvSpec { inherit: true, ..EnvSpec::default() },
                pty: None,
                stdin_piped: false,
                output: OutputMode::Merged,
                owner: ProcessOwner::Internal,
                time_limit: None,
                no_child_processes: false,
                sandbox: None,
            },
            crate::manager::SpawnOptions { replays_after_exit: true, ..Default::default() },
        )
        .await
        .unwrap();
    let mut events = manager.subscribe(&handle, Some(0)).unwrap();
    while let Some(event) = events.next().await {
        if matches!(event, ProcessEvent::Exited { .. }) {
            break;
        }
    }
}

/// A terminal's feed carries that one terminal: the id's next terminal (a respawn under the same handle) gets a feed of its own,
/// pumping the new process, whether the earlier terminal's pump has ended or is still held when the next process runs under the
/// handle (a natural-exit respawn, or a `dispose_under` and an ensure at once); each feed carries only its own terminal's output, and
/// every frame of it, the exit on the terminal lane included, names that terminal.
async fn a_respawned_terminal_gets_a_feed_of_its_own(earlier_ended: bool) {
    use easyhub_core_api::mock::FeedTap;
    const DEADLINE: std::time::Duration = std::time::Duration::from_secs(60);
    let name = if earlier_ended { "term_respawned_after" } else { "term_respawned_during" };
    let manager = exited(name, "first").await;
    let feeds = ProcessFeeds::new(manager.clone(), Arc::new(easyhub_core_api::mock::MockScopedFeeds::new(easyhub_core_api::mock::MockLimits::default())));
    let lane = FeedTap::attach(&feeds.lane.feed);
    let exit_of = |frames: &[Value], terminal: &TerminalId| {
        frames.iter().any(|frame| frame["method"] == "process/exited" && frame["params"]["terminal"] == terminal_json(terminal))
    };
    let text = |frames: &[Value]| {
        let output: Vec<&Value> = frames.iter().filter(|frame| frame["method"] == "process/outputDelta").collect();
        let text =
            output.iter().map(|frame| String::from_utf8(STANDARD.decode(frame["params"]["bytesB64"].as_str().unwrap()).unwrap()).unwrap()).collect::<String>();
        (text, output.iter().map(|frame| frame["params"]["terminal"].clone()).collect::<Vec<_>>())
    };
    let current = || feeds.entries.lock().unwrap().get(name).cloned().unwrap();
    let first = TerminalId { core: "run".into(), incarnation: 1 };
    let earlier = feeds.open_spawned(name, &first, || None);
    let first_feed = FeedTap::attach(&current().publisher.feed);
    let earlier = if earlier_ended {
        drop(earlier);
        tokio::time::timeout(DEADLINE, lane.notifications_until(|frames| exit_of(frames, &first))).await.expect("the earlier terminal's exit");
        None
    } else {
        Some(earlier)
    };
    run_to_exit(&manager, name, "second").await;
    let second = TerminalId { core: "run".into(), incarnation: 2 };
    let later = feeds.open_spawned(name, &second, || None);
    let second_feed = FeedTap::attach(&current().publisher.feed);
    drop(later);
    tokio::time::timeout(DEADLINE, lane.notifications_until(|frames| exit_of(frames, &second)))
        .await
        .expect("the respawned terminal's feed was never pumped, or its exit does not name it");
    drop(earlier);
    let frames = tokio::time::timeout(DEADLINE, lane.notifications_until(|frames| exit_of(frames, &first))).await.expect("the earlier terminal's exit");
    let exits: Vec<&Value> = frames.iter().filter(|frame| frame["method"] == "process/exited").collect();
    assert_eq!(exits.len(), 2, "one exit for each terminal: {exits:?}");
    for (feed, own, other, terminal) in [(&first_feed, "first", "second", &first), (&second_feed, "second", "first", &second)] {
        let frames = tokio::time::timeout(DEADLINE, feed.notifications_until(|frames| frames.iter().any(|frame| frame["method"] == "process/exited")))
            .await
            .expect("each terminal's feed ends with its exit");
        let (text, named) = text(&frames);
        assert!(text.contains(own) && !text.contains(other), "the feed of the {own} terminal carried {text:?}");
        assert!(named.iter().all(|named| *named == terminal_json(terminal)), "every output frame names its terminal: {named:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_terminal_respawned_while_the_earlier_ones_end_is_held_gets_a_feed_of_its_own() {
    a_respawned_terminal_gets_a_feed_of_its_own(false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_terminal_respawned_after_the_earlier_one_ended_gets_a_feed_of_its_own() {
    a_respawned_terminal_gets_a_feed_of_its_own(true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chunk_reaches_the_first_relay_reader_exactly_once() {
    use easyhub_core_api::feed::subscribe;
    use easyhub_core_api::ids::ConnectionId;
    use easyhub_core_api::mock::MockConnection;
    use easyhub_core_api::mock::MockLimits;
    use easyhub_core_api::sink::ConnectionSink;
    let manager = exited("relay-once", "once").await;
    let feeds = ProcessFeeds::new(manager, Arc::new(easyhub_core_api::mock::MockScopedFeeds::new(MockLimits::default())));
    let (ended, end) = tokio::sync::oneshot::channel();
    let ended = Mutex::new(Some(ended));
    feeds.on_exit(move |_| {
        if let Some(ended) = ended.lock().unwrap().take() {
            let _ = ended.send(());
        }
    });
    let conn = MockConnection::new(ConnectionId(1), MockLimits::default());
    let attached = subscribe(&feeds.lane.source(), SubscriptionId::from("s"), Window::Fixed, None, &conn).unwrap();
    conn.send_control_release(Bytes::from_static(b"ok"), attached.release).unwrap();
    drop(feeds.open_spawned("relay-once", &terminal(1), || None));
    tokio::time::timeout(std::time::Duration::from_secs(60), end).await.expect("the pump ended within 60 s").unwrap();
    let mut got = Vec::new();
    for line in conn.drain_text() {
        let Some(frame) = line.strip_prefix("s:") else { continue };
        let note: Value = serde_json::from_str(frame).unwrap();
        if note["method"] == "process/outputDelta" {
            got.extend(STANDARD.decode(note["params"]["bytesB64"].as_str().unwrap()).unwrap());
        }
    }
    let expected = if cfg!(windows) { "once\r\n" } else { "once\n" };
    assert_eq!(String::from_utf8(got).unwrap(), expected, "the output, once");
}

/// The ensure's hold is bounded by its request: kept in `after_answer`, it ends when the answer is queued, and also when the request
/// goes unanswered (cancelled, its connection gone: the last clone of `after_answer` dropped without a release).
#[tokio::test]
async fn an_ensure_hold_ends_with_an_unanswered_request() {
    use std::future::Future;
    let manager = exited("ensure-hold", "held").await;
    let feeds = ProcessFeeds::new(manager, Arc::new(easyhub_core_api::mock::MockScopedFeeds::new(easyhub_core_api::mock::MockLimits::default())));
    let _ = feeds.feed("ensure-hold", true);
    let entry = feeds.entries.lock().unwrap().get("ensure-hold").cloned().unwrap();
    let after = easyhub_core_api::call::AfterAnswer::default();
    after.keep(entry.hold());
    let mut pump = std::pin::pin!(feeds.pump(&entry));
    let first = std::future::poll_fn(|cx| std::task::Poll::Ready(pump.as_mut().poll(cx))).await;
    assert!(first.is_pending(), "held while the request lives");
    drop(after);
    pump.await;
    assert!(entry.publisher.feed.position().seq >= 2, "published once the unanswered request went");
}

/// A claim's cut and hold are one step: output the shell writes right after the cut (the seam writes it as soon as the hold is
/// taken, and waits until the pump has either sent it or stopped for the hold) does not reach the feed before the owner's
/// announcement can go, as in Node, which resized and announced before it read any later output (terminal-manager.ts:485-488).
#[tokio::test(flavor = "multi_thread")]
async fn output_written_right_after_a_claims_cut_is_held() {
    use easyhub_core_api::domain::common::AbsPath;
    use easyhub_core_api::domain::process::CommandSpec;
    use easyhub_core_api::domain::process::EnvSpec;
    use easyhub_core_api::domain::process::OutputMode;
    use easyhub_core_api::domain::process::ProcessOwner;
    use easyhub_core_api::domain::process::SpawnRequest;
    use easyhub_core_api::mock::FeedTap;
    const DEADLINE: std::time::Duration = std::time::Duration::from_secs(60);
    let manager = LocalProcessManager::new(easyhub_rt::testing::tokens().spawn_io, crate::manager::ProcessConfig::default());
    let handle = ProcessHandle::from(format!("claim-cut-{}", std::process::id()));
    let command = if cfg!(windows) {
        let script = "$null = [Console]::In.ReadLine(); [Console]::Out.Write('before'); $null = [Console]::In.ReadLine(); \
                      [Console]::Out.Write('after'); $null = [Console]::In.ReadLine()";
        CommandSpec::Argv { program: "powershell".to_owned(), args: vec!["-NoProfile".to_owned(), "-Command".to_owned(), script.to_owned()] }
    } else {
        CommandSpec::Argv { program: "sh".to_owned(), args: vec!["-c".to_owned(), "read a; printf before; read b; printf after; read c".to_owned()] }
    };
    manager
        // As a terminal tab's process: its output stays in the ring for the pump that subscribes after this reader.
        .spawn_with(
            SpawnRequest {
                handle: handle.clone(),
                command,
                cwd: AbsPath::new(std::env::temp_dir()).unwrap(),
                env: EnvSpec { inherit: true, ..EnvSpec::default() },
                pty: None,
                stdin_piped: true,
                output: OutputMode::Merged,
                owner: ProcessOwner::Internal,
                time_limit: None,
                no_child_processes: false,
                sandbox: None,
            },
            crate::manager::SpawnOptions { replays_after_exit: true, ..Default::default() },
        )
        .await
        .unwrap();
    let scoped = Arc::new(easyhub_core_api::mock::MockScopedFeeds::new(easyhub_core_api::mock::MockLimits::default()));
    let feeds = ProcessFeeds::new(manager.clone(), Arc::clone(&scoped) as Arc<dyn ScopedFeeds>);
    drop(feeds.open_spawned(handle.as_str(), &terminal(1), || None));
    let raw = scoped.find(&FeedId::from(format!("process:{handle}"))).expect("the raw feed exists");
    let tap = Arc::new(FeedTap::attach(&raw));
    let text = |frames: &[Value]| {
        frames
            .iter()
            .filter(|frame| frame["method"] == "process/outputDelta")
            .map(|frame| String::from_utf8(STANDARD.decode(frame["params"]["bytesB64"].as_str().unwrap()).unwrap()).unwrap())
            .collect::<String>()
    };
    manager.write_input(&handle, b"1\n".to_vec()).unwrap();
    tokio::time::timeout(DEADLINE, tap.notifications_until(|frames| text(frames).contains("before"))).await.expect("the first output went");

    let mut stops = feeds.stops_of(handle.as_str());
    let stopped = *stops.borrow_and_update();
    let (settled, settle) = std::sync::mpsc::channel();
    let watcher = Arc::clone(&tap);
    tokio::spawn(async move {
        tokio::select! {
            _ = stops.wait_for(|stops| *stops > stopped) => {}
            _ = watcher.notifications_until(|frames| text(frames).contains("after")) => {}
        }
        let _ = settled.send(());
    });
    let writer = manager.clone();
    let written = handle.clone();
    feeds.after_mark(handle.as_str(), move || {
        writer.write_input(&written, b"2\n".to_vec()).unwrap();
        settle.recv_timeout(DEADLINE).expect("the pump sent the later output or stopped for the hold within 60 s");
    });
    let held = feeds.hold_new_output(handle.as_str()).expect("the feed exists");
    let now = tokio::time::timeout(DEADLINE, tap.notifications_until(|_| true)).await.unwrap();
    assert!(!text(&now).contains("after"), "output written after the cut went out before the hold: {}", text(&now));
    drop(held);
    tokio::time::timeout(DEADLINE, tap.notifications_until(|frames| text(frames).contains("after"))).await.expect("the later output goes once the hold ends");
    let _ = manager.kill(&handle);
}

/// With no phone reading the terminal lane, output does not enter the relay buffer (remote-relay-push-lanes.ts:98-101): the raw feed
/// carries the output and the exit, the lane only the exit.
#[tokio::test]
async fn output_with_no_relay_reader_never_enters_the_relay_buffer() {
    use easyhub_core_api::domain::common::AbsPath;
    use easyhub_core_api::domain::process::CommandSpec;
    use easyhub_core_api::domain::process::EnvSpec;
    use easyhub_core_api::domain::process::OutputMode;
    use easyhub_core_api::domain::process::ProcessOwner;
    use easyhub_core_api::domain::process::SpawnRequest;
    let manager = LocalProcessManager::new(easyhub_rt::testing::tokens().spawn_io, crate::manager::ProcessConfig::default());
    let handle = ProcessHandle::from("relay-unread");
    let (program, args) =
        if cfg!(windows) { ("cmd.exe", vec!["/c".to_owned(), "echo unread".to_owned()]) } else { ("sh", vec!["-c".to_owned(), "echo unread".to_owned()]) };
    manager
        // As a terminal tab's process: its output stays in the ring for the pump that subscribes after this reader.
        .spawn_with(
            SpawnRequest {
                handle: handle.clone(),
                command: CommandSpec::Argv { program: program.to_owned(), args },
                cwd: AbsPath::new(std::env::temp_dir()).unwrap(),
                env: EnvSpec { inherit: true, ..EnvSpec::default() },
                pty: None,
                stdin_piped: false,
                output: OutputMode::Merged,
                owner: ProcessOwner::Internal,
                time_limit: None,
                no_child_processes: false,
                sandbox: None,
            },
            crate::manager::SpawnOptions { replays_after_exit: true, ..Default::default() },
        )
        .await
        .unwrap();
    let feeds = ProcessFeeds::new(manager, Arc::new(easyhub_core_api::mock::MockScopedFeeds::new(easyhub_core_api::mock::MockLimits::default())));
    let _ = feeds.feed("relay-unread", true);
    let entry = feeds.entries.lock().unwrap().get("relay-unread").cloned().unwrap();
    feeds.pump(&entry).await;
    assert!(entry.publisher.feed.position().seq >= 2, "the raw feed has the output and the exit");
    assert_eq!(feeds.lane.feed.position().seq, 1, "the lane has only the exit");
}

/// Hidden terminal output must never copy/materialize the full replay buffer on each chunk;
/// snapshot text is built inside the replay buffer only when a subscriber actually snapshots.
#[tokio::test(flavor = "multi_thread")]
async fn hidden_terminal_output_builds_replay_snapshot_text_only_on_snapshot() {
    use easyhub_core_api::domain::common::AbsPath;
    use easyhub_core_api::domain::process::CommandSpec;
    use easyhub_core_api::domain::process::EnvSpec;
    use easyhub_core_api::domain::process::OutputMode;
    use easyhub_core_api::domain::process::ProcessOwner;
    use easyhub_core_api::domain::process::SpawnRequest;
    use easyhub_core_api::feed::Window;
    use easyhub_core_api::feed::subscribe;
    use easyhub_core_api::ids::ConnectionId;
    use easyhub_core_api::ids::SubscriptionId;
    use easyhub_core_api::mock::MockConnection;
    use easyhub_core_api::mock::MockLimits;
    use easyhub_core_api::sink::ConnectionSink;
    let manager = LocalProcessManager::new(easyhub_rt::testing::tokens().spawn_io, crate::manager::ProcessConfig::default());
    let handle = ProcessHandle::from("lazy-replay-snapshot");
    let (program, args) = if cfg!(windows) {
        ("cmd.exe", vec!["/c".to_owned(), "for /L %i in (1,1,50) do @echo line-%i".to_owned()])
    } else {
        ("sh", vec!["-c".to_owned(), "i=1; while [ $i -le 50 ]; do echo line-$i; i=$((i+1)); done".to_owned()])
    };
    manager
        .spawn_with(
            SpawnRequest {
                handle: handle.clone(),
                command: CommandSpec::Argv { program: program.to_owned(), args },
                cwd: AbsPath::new(std::env::temp_dir()).unwrap(),
                env: EnvSpec { inherit: true, ..EnvSpec::default() },
                pty: None,
                stdin_piped: false,
                output: OutputMode::Merged,
                owner: ProcessOwner::Internal,
                time_limit: None,
                no_child_processes: false,
                sandbox: None,
            },
            crate::manager::SpawnOptions { replays_after_exit: true, ..Default::default() },
        )
        .await
        .unwrap();
    let feeds = ProcessFeeds::new(manager, Arc::new(easyhub_core_api::mock::MockScopedFeeds::new(MockLimits::default())));
    let source = feeds.feed("lazy-replay-snapshot", true);
    let entry = feeds.entries.lock().unwrap().get("lazy-replay-snapshot").cloned().unwrap();
    feeds.pump(&entry).await;

    let screen = entry.screen.as_ref().expect("terminal feed carries a lazy screen");
    assert_eq!(screen.lock().unwrap().snapshot_builds, 0, "hidden output must never materialize replay text");

    // Attaching a subscriber now triggers snapshot encoding exactly once and returns full text.
    let conn = MockConnection::new(ConnectionId(1), MockLimits::default());
    let attached = subscribe(&source, SubscriptionId::from("snap"), Window::Fixed, None, &conn).unwrap();
    conn.send_control_release(Bytes::from_static(b"ok"), attached.release).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let snapshot_frame = loop {
        if let Some(found) = conn.drain_text().into_iter().find_map(|line| {
            let raw = line.strip_prefix("snap:")?;
            let note: Value = serde_json::from_str(raw).ok()?;
            (note["method"] == "feed/snapshot").then_some(note)
        }) {
            break found;
        }
        assert!(std::time::Instant::now() < deadline, "timed out waiting for feed/snapshot");
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    };
    let text = snapshot_frame["params"]["state"]["text"].as_str().unwrap_or_default();
    assert!(text.contains("line-1") && text.contains("line-50"), "snapshot must contain full replay output: {text}");
    assert_eq!(snapshot_frame["params"]["state"]["exited"], true);
    assert_eq!(screen.lock().unwrap().snapshot_builds, 1, "snapshot text built exactly once on attach");
}
