use super::*;
use easyhub_core_api::ThreadHandle;
use easyhub_core_api::call::{CallContext, CoreRequest, Reply};
use easyhub_core_api::ids::{ConnectionId, Method, SubscriptionId};
use easyhub_core_api::mock::{MockConnection, MockLimits};
use easyhub_protocol::ThreadItem;
use serde_json::{Value, json};

struct PositionedText;

impl super::super::seams::Transcript for PositionedText {
    fn items(&self, lane: &InLane<CpuInteractive>, record: &ItemRecord) -> Vec<super::super::seams::Shown> {
        let mut shown = super::super::testing::TextTranscript.items(lane, record);
        let rows = shown.iter_mut().filter_map(|shown| match shown {
            super::super::seams::Shown::Item(item) => Some(item),
            super::super::seams::Shown::Update(_) => None,
        });
        for (row, item) in rows.enumerate() {
            super::super::reads::mark_history_position(item, record.iid.as_str(), row);
        }
        shown
    }

    fn rows(&self, lane: &InLane<CpuInteractive>, record: &ItemRecord) -> Vec<(ThreadItem, usize)> {
        self.items(lane, record)
            .into_iter()
            .filter_map(|shown| match shown {
                super::super::seams::Shown::Item(item) => {
                    let bytes = serde_json::to_vec(&item).expect("protocol types serialize").len();
                    Some((item, bytes))
                }
                super::super::seams::Shown::Update(_) => None,
            })
            .collect()
    }

    fn queued(&self, qid: &str, entry: &Value) -> Value {
        super::super::testing::TextTranscript.queued(qid, entry)
    }

    fn user_message(&self, input: &easyhub_app_protocol::v2::thread::TurnInput, originals_missing: u32) -> Value {
        super::super::testing::TextTranscript.user_message(input, originals_missing)
    }

    fn summary(&self, id: &ThreadId, header: &Header) -> easyhub_protocol::ThreadSummary {
        super::super::testing::TextTranscript.summary(id, header)
    }
}

fn positioned_directory(rig: &super::super::testing::Rig, store: Arc<dyn ThreadStore>) -> super::super::SessionDirectory {
    let mut deps = rig.deps_parts(store);
    deps.transcript = Arc::new(PositionedText);
    deps.feeds = Arc::new(CoreThreadFeeds::new(&easyhub_app_protocol::limits::Limits::default(), easyhub_rt::testing::tokens().cpu_interactive));
    super::super::SessionDirectory::new(Arc::new(deps))
}

fn lane_frames(frames: &[String]) -> Vec<Value> {
    frames
        .iter()
        .filter(|frame| !frame.starts_with("control:"))
        .filter_map(|frame| frame.split_once(':'))
        .map(|(_, frame)| serde_json::from_str(frame).expect("lane frame JSON"))
        .collect()
}

async fn cold_positioned_snapshot(directory: &super::super::SessionDirectory, id: &ThreadId, conn_id: u64) -> Value {
    let conn = MockConnection::new(ConnectionId(conn_id), MockLimits::default());
    let handle = directory.open_handle(id, &CallContext::internal("test")).await.expect("cold open");
    let params = json!({ "threadId": id, "window": { "lastItems": WINDOW_ROWS }, "positionedWindow": true });
    let Reply::Subscribe(reply) = handle.request(super::super::tests::request("thread/resume", params, "resume")).await.expect("thread/resume") else {
        panic!("thread/resume subscribes");
    };
    let sub = SubscriptionId::from("sub");
    let attached = easyhub_core_api::feed::subscribe(&reply.feed, sub.clone(), reply.window, reply.resume_from, &conn).expect("attach");
    easyhub_core_api::sink::ConnectionSink::send_control_release(&conn, bytes::Bytes::from_static(b"{}"), attached.release).expect("release");
    let frames = lane_frames(&conn.drain_text_until(|frames| frames.iter().any(|frame| frame.contains("thread/snapshot"))).await);
    reply.feed.detach(sub);
    frames.into_iter().find(|frame| frame["method"] == "thread/snapshot").expect("snapshot")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exact_page_size_cold_window_does_not_advertise_older_history() {
    let data = tempfile::tempdir().expect("data dir");
    let store = super::super::tests::real_store(data.path()).await;

    let rig = super::super::testing::Rig::new();
    let first = positioned_directory(&rig, store.clone());
    let handle = super::super::tests::start_thread(&first).await;
    let id = handle.id.clone();
    let messages: Vec<Value> = (0..WINDOW_ROWS).map(|n| json!({ "role": if n % 2 == 0 { "user" } else { "assistant" }, "content": format!("m{n}") })).collect();
    handle
        .request(CoreRequest {
            method: Method("thread/inheritedRows/append"),
            params: json!({ "messages": messages }),
            op: None,
            ctx: CallContext::internal("test"),
        })
        .await
        .expect("append exact page rows");
    first.shutdown().await;

    let second = positioned_directory(&rig, store.clone());
    let exact = cold_positioned_snapshot(&second, &id, 101).await;
    let exact_units = exact["params"]["window"]["added"][0]["units"].as_array().expect("exact tail units");
    assert_eq!(exact_units.len(), WINDOW_ROWS);
    assert_eq!(exact["params"]["hasOlder"], json!(false), "exact WINDOW_ROWS thread has no older rows");
    assert_eq!(exact["params"]["window"]["ranges"][0]["older"]["kind"], json!("end"));

    // Adding one more row makes the thread strictly larger than WINDOW_ROWS, so older history genuinely exists.
    let loaded = second.open_handle(&id, &CallContext::internal("test")).await.expect("loaded handle");
    loaded
        .request(CoreRequest {
            method: Method("thread/inheritedRows/append"),
            params: json!({ "messages": [{ "role": "user", "content": format!("m{WINDOW_ROWS}") }] }),
            op: None,
            ctx: CallContext::internal("test"),
        })
        .await
        .expect("append overflow row");
    second.shutdown().await;

    let third = positioned_directory(&rig, store.clone());
    let overflow = cold_positioned_snapshot(&third, &id, 102).await;
    let overflow_units = overflow["params"]["window"]["added"][0]["units"].as_array().expect("overflow tail units");
    assert_eq!(overflow_units.len(), WINDOW_ROWS);
    assert_eq!(overflow["params"]["hasOlder"], json!(true), "WINDOW_ROWS + 1 thread has older rows");
    assert_eq!(overflow["params"]["window"]["ranges"][0]["older"]["kind"], json!("continuation"));
    third.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deleting_a_session_cleans_up_its_mark_journal_entry() {
    use easyhub_services::memory::sensitive::MarkJournal as _;

    let data = tempfile::tempdir().expect("data dir");
    let tokens = easyhub_rt::testing::tokens();
    let root = data.path().to_path_buf();
    let index = easyhub_rt::LaneToken::submit(tokens.maintenance_io, &easyhub_rt::CancellationToken::new(), move |lane| {
        SqliteStore::open(lane, tokens.sqlite_writer_thread, tokens.interactive_io, &root)
    })
    .expect("lane")
    .await
    .expect("job ran")
    .expect("index");
    let store = Arc::new(
        StoreThreads::over_data_dir(data.path(), index, Arc::new(easyhub_core_api::domain::mock::MockOwnership::default()), tokens.maintenance_io)
            .await
            .expect("store"),
    );
    let sensitive = Arc::new(easyhub_services::memory::sensitive::SensitiveStore::default());
    let marks = Arc::new(SensitiveMarksOf::new(sensitive));
    store.redact_with(marks.clone()).ok().expect("bind marks");

    let rig = super::super::testing::Rig::new();
    let mut deps = rig.deps_parts(store.clone());
    deps.sensitive = marks;
    let directory = super::super::SessionDirectory::new(Arc::new(deps));
    let handle = super::super::tests::start_thread(&directory).await;
    let id = handle.id.clone();

    let journal = store.journal.get().expect("journal bound");
    journal.carried("sess_a", id.as_str());
    journal.carried(id.as_str(), "sess_b");
    journal.marked("sess_a", &["secret-from-live-origin".into()], &[(id.as_str().to_owned(), 1)]);
    journal.marked("sess_a", &["secret-shared".into()], &[(id.as_str().to_owned(), 2), ("sess_b".into(), 1)]);
    let solo_handle = super::super::tests::start_thread(&directory).await;
    let solo_id = solo_handle.id.clone();
    journal.marked(solo_id.as_str(), &["secret-only-deleted".into()], &[(solo_id.as_str().to_owned(), 1)]);

    handle
        .request(super::super::tests::request("thread/delete", json!({ "threadId": id.as_str(), "opId": "op-del-marks" }), "op-del-marks"))
        .await
        .expect("delete session");
    solo_handle
        .request(super::super::tests::request("thread/delete", json!({ "threadId": solo_id.as_str(), "opId": "op-del-solo" }), "op-del-solo"))
        .await
        .expect("delete solo session");

    let reloaded = super::super::mark_journal::MarksOnDisk::new(data.path()).load(&easyhub_fsio::Unlaned).expect("reload journal");
    assert_eq!(reloaded.carries, vec![("sess_a".to_owned(), "sess_b".to_owned())], "carries collapse around deleted session");
    assert_eq!(reloaded.pending.len(), 2, "solo deleted mark removed; live-origin and shared marks survive");
    let marks: Vec<&super::super::mark_journal::PendingMark> = reloaded.pending.values().collect();
    let live_origin = marks.iter().find(|m| m.values == vec!["secret-from-live-origin".to_owned()]).expect("live-origin mark");
    assert_eq!(live_origin.origin, "sess_a");
    assert!(live_origin.sessions.is_empty());
    let shared = marks.iter().find(|m| m.values == vec!["secret-shared".to_owned()]).expect("shared mark");
    assert_eq!(shared.origin, "sess_a");
    assert_eq!(shared.sessions.keys().cloned().collect::<Vec<_>>(), vec!["sess_b".to_owned()]);
    directory.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[allow(clippy::disallowed_methods, reason = "test manipulates temporary sessions directory to trigger metadata errors")]
async fn deleting_a_session_cleans_up_its_mark_journal_skips_forget_on_non_not_found_metadata_error() {
    use easyhub_services::memory::sensitive::MarkJournal as _;

    let data = tempfile::tempdir().expect("data dir");
    let tokens = easyhub_rt::testing::tokens();
    let root = data.path().to_path_buf();
    let index = easyhub_rt::LaneToken::submit(tokens.maintenance_io, &easyhub_rt::CancellationToken::new(), move |lane| {
        SqliteStore::open(lane, tokens.sqlite_writer_thread, tokens.interactive_io, &root)
    })
    .expect("lane")
    .await
    .expect("job ran")
    .expect("index");
    let store = Arc::new(
        StoreThreads::over_data_dir(data.path(), index.clone(), Arc::new(easyhub_core_api::domain::mock::MockOwnership::default()), tokens.maintenance_io)
            .await
            .expect("store"),
    );
    let sensitive = Arc::new(easyhub_services::memory::sensitive::SensitiveStore::default());
    let marks = Arc::new(SensitiveMarksOf::new(sensitive.clone()));
    store.redact_with(marks).ok().expect("bind marks");

    // Pre-populate durable journal with a live session's mark before boot recovery.
    std::fs::create_dir_all(data.path().join("sessions/s-live")).expect("live session dir");
    {
        let pre = super::super::mark_journal::MarksOnDisk::new(data.path());
        pre.marked("s-live", &["secret-live".into()], &[("s-live".into(), 1)]);
    }

    // Non-NotFound metadata error (e.g. PermissionDenied) must fail boot recovery and NOT delete marks.
    let err = store
        .owe_marks_with(tokens.durability_io, None, |_, _, _| Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "unreadable sessions dir")))
        .await
        .err()
        .expect("metadata error must fail boot recovery");
    assert!(format!("{err:?}").contains("unreadable sessions dir"), "unexpected error: {err:?}");
    let after = super::super::mark_journal::MarksOnDisk::new(data.path()).load(&easyhub_fsio::Unlaned).expect("reload after permission error");
    assert_eq!(after.pending.len(), 1, "live session mark must remain durable on metadata error");
    let mark = after.pending.values().next().expect("pending mark");
    assert_eq!(mark.origin, "s-live");
    assert_eq!(mark.sessions.keys().cloned().collect::<Vec<_>>(), vec!["s-live".to_owned()]);

    // Also verify real `owe_marks` surfaces a non-directory `sessions` path without forgetting marks.
    let data2 = tempfile::tempdir().expect("data dir 2");
    let root2 = data2.path().to_path_buf();
    let index2 = easyhub_rt::LaneToken::submit(tokens.maintenance_io, &easyhub_rt::CancellationToken::new(), move |lane| {
        SqliteStore::open(lane, tokens.sqlite_writer_thread, tokens.interactive_io, &root2)
    })
    .expect("lane")
    .await
    .expect("job ran")
    .expect("index2");
    let store2 = Arc::new(
        StoreThreads::over_data_dir(data2.path(), index2, Arc::new(easyhub_core_api::domain::mock::MockOwnership::default()), tokens.maintenance_io)
            .await
            .expect("store2"),
    );
    let sensitive2 = Arc::new(easyhub_services::memory::sensitive::SensitiveStore::default());
    store2.redact_with(Arc::new(SensitiveMarksOf::new(sensitive2))).ok().expect("bind marks 2");
    {
        let pre = super::super::mark_journal::MarksOnDisk::new(data2.path());
        pre.marked("s-live", &["secret-live-2".into()], &[("s-live".into(), 1)]);
    }
    std::fs::remove_dir(data2.path().join("sessions")).expect("remove empty sessions dir");
    std::fs::write(data2.path().join("sessions"), b"not-a-dir").expect("replace sessions dir with file");
    assert!(store2.owe_marks(tokens.durability_io, None).await.is_err(), "non-directory sessions path must fail boot recovery");
    let after2 = super::super::mark_journal::MarksOnDisk::new(data2.path()).load(&easyhub_fsio::Unlaned).expect("reload after not-a-dir");
    assert_eq!(after2.pending.len(), 1, "mark must not be deleted when sessions path is invalid");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[allow(clippy::disallowed_methods, reason = "test creates surviving session dir directly")]
async fn deleting_a_session_cleans_up_its_mark_journal_preserves_unjournaled_carry_recipient_at_boot() {
    use easyhub_services::memory::sensitive::MarkJournal as _;

    let data = tempfile::tempdir().expect("data dir");
    let tokens = easyhub_rt::testing::tokens();
    let root = data.path().to_path_buf();
    let index = easyhub_rt::LaneToken::submit(tokens.maintenance_io, &easyhub_rt::CancellationToken::new(), move |lane| {
        SqliteStore::open(lane, tokens.sqlite_writer_thread, tokens.interactive_io, &root)
    })
    .expect("lane")
    .await
    .expect("job ran")
    .expect("index");
    let store = Arc::new(
        StoreThreads::over_data_dir(data.path(), index.clone(), Arc::new(easyhub_core_api::domain::mock::MockOwnership::default()), tokens.maintenance_io)
            .await
            .expect("store"),
    );
    let sensitive = Arc::new(easyhub_services::memory::sensitive::SensitiveStore::default());
    let marks = Arc::new(SensitiveMarksOf::new(sensitive.clone()));
    store.redact_with(marks).ok().expect("bind marks");

    // `s-origin` was already purged (no session dir), while `s-recipient` survives on disk.
    // Only the carry edge records that `s-recipient` needs `s-origin`'s mark.
    std::fs::create_dir_all(data.path().join("sessions/s-recipient")).expect("surviving recipient dir");
    {
        let pre = super::super::mark_journal::MarksOnDisk::new(data.path());
        pre.carried("s-origin", "s-recipient");
        pre.marked("s-origin", &["secret-carry-only".into()], &[("s-origin".into(), 1)]);
    }

    let owed = store.owe_marks(tokens.durability_io, None).await.expect("owe_marks succeeds");
    assert_eq!(owed.owed(), 1, "surviving recipient must still owe its rewrite");
    assert!(index.is_withheld("s-recipient").await.expect("withheld check"), "surviving recipient must be withheld");
    assert!(!index.is_withheld("s-origin").await.expect("withheld check"), "deleted origin must not be withheld");
    assert!(sensitive.version("s-recipient") > 0, "surviving recipient must receive the restored mark");
    assert_eq!(sensitive.version("s-origin"), 0, "deleted origin must not be resurrected in memory");

    let reloaded = super::super::mark_journal::MarksOnDisk::new(data.path()).load(&easyhub_fsio::Unlaned).expect("reload journal");
    assert!(reloaded.carries.is_empty(), "deleted origin carry edge should be pruned");
    assert_eq!(reloaded.pending.len(), 1, "mark file must survive for recipient");
    let mark = reloaded.pending.values().next().expect("remaining mark");
    assert!(mark.origin.is_empty(), "deleted origin must be cleared on disk");
    assert_eq!(mark.sessions.keys().cloned().collect::<Vec<_>>(), vec!["s-recipient".to_owned()]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[allow(clippy::disallowed_methods, reason = "test creates surviving session dir directly")]
async fn deleting_a_session_cleans_up_its_mark_journal_retries_transient_boot_forget_failure() {
    use easyhub_services::memory::sensitive::MarkJournal as _;

    let data = tempfile::tempdir().expect("data dir");
    let tokens = easyhub_rt::testing::tokens();
    let root = data.path().to_path_buf();
    let index = easyhub_rt::LaneToken::submit(tokens.maintenance_io, &easyhub_rt::CancellationToken::new(), move |lane| {
        SqliteStore::open(lane, tokens.sqlite_writer_thread, tokens.interactive_io, &root)
    })
    .expect("lane")
    .await
    .expect("job ran")
    .expect("index");
    let store = Arc::new(
        StoreThreads::over_data_dir(data.path(), index.clone(), Arc::new(easyhub_core_api::domain::mock::MockOwnership::default()), tokens.maintenance_io)
            .await
            .expect("store"),
    );
    let sensitive = Arc::new(easyhub_services::memory::sensitive::SensitiveStore::default());
    let marks = Arc::new(SensitiveMarksOf::new(sensitive.clone()));
    store.redact_with(marks).ok().expect("bind marks");

    // `s-dead` (with carry to `s-live`) and `s-dead-alone` (no surviving recipients) are purged;
    // `s-live` survives on disk.
    std::fs::create_dir_all(data.path().join("sessions/s-live")).expect("live session dir");
    {
        let pre = super::super::mark_journal::MarksOnDisk::new(data.path());
        pre.carried("s-dead", "s-live");
        pre.marked("s-dead", &["secret-dead-only".into()], &[("s-dead".into(), 1)]);
        pre.marked("s-dead", &["secret-shared".into()], &[("s-dead".into(), 1), ("s-live".into(), 1)]);
        pre.marked("s-dead-alone", &["secret-alone".into()], &[("s-dead-alone".into(), 1)]);
    }

    // Inject a transient failure for both purged origins during boot recovery.
    let journal = store.journal.get().expect("journal bound");
    journal.set_forget_hook(Some(Box::new(|session| matches!(session, "s-dead" | "s-dead-alone").then(|| Err("simulated transient io error".to_owned())))));

    let owed = store.owe_marks(tokens.durability_io, None).await.expect("owe_marks recovers without resurrecting deleted origin");
    {
        let retry_set = store.purged_unforgotten.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        assert!(retry_set.contains("s-dead"), "failed boot forget_session must enqueue s-dead for retry");
        assert!(retry_set.contains("s-dead-alone"), "failed boot forget_session must enqueue s-dead-alone for retry");
    }
    assert_eq!(sensitive.version("s-dead"), 0, "deleted origin must not be resurrected in current process");
    assert_eq!(sensitive.version("s-dead-alone"), 0, "deleted solo origin must not be resurrected in current process");
    assert!(!index.is_withheld("s-dead").await.expect("withheld check"), "deleted origin must not be withheld");
    assert!(!index.is_withheld("s-dead-alone").await.expect("withheld check"), "deleted solo origin must not be withheld");
    assert_eq!(owed.owed(), 1, "only surviving session owes rewrite");
    assert!(index.is_withheld("s-live").await.expect("withheld check"), "surviving session must still be withheld");
    assert!(sensitive.version("s-live") > 0, "surviving session must still receive sensitive values");

    // Clear the transient failure and trigger retry through purge_deleted.
    journal.set_forget_hook(None);
    let purged = store.purge_deleted().await.expect("retry purge succeeds");
    assert!(purged.is_empty(), "no new index purges needed to retry unforgotten session");
    assert!(store.purged_unforgotten.lock().unwrap_or_else(std::sync::PoisonError::into_inner).is_empty(), "retry set must drain once forget_session succeeds");

    let reloaded = super::super::mark_journal::MarksOnDisk::new(data.path()).load(&easyhub_fsio::Unlaned).expect("reload after retry");
    assert!(reloaded.carries.is_empty(), "deleted origin carry edge cleaned on retry");
    assert_eq!(reloaded.pending.len(), 2, "solo dead mark deleted; both marks for s-live survive");
    for mark in reloaded.pending.values() {
        assert!(mark.origin.is_empty(), "deleted origin cleared on retry");
        assert_eq!(mark.sessions.keys().cloned().collect::<Vec<_>>(), vec!["s-live".to_owned()]);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[allow(clippy::disallowed_methods, reason = "test creates surviving session dirs directly")]
async fn deleting_a_session_cleans_up_its_mark_journal_keeps_live_origin_and_carry_at_boot() {
    use easyhub_services::memory::sensitive::MarkJournal as _;

    // Case 1: boot forget of purged `s-b` succeeds; `{origin: s-a, sessions: {s-b}}` + `s-a -> s-c` survives for s-a and s-c.
    let data = tempfile::tempdir().expect("data dir");
    let tokens = easyhub_rt::testing::tokens();
    let root = data.path().to_path_buf();
    let index = easyhub_rt::LaneToken::submit(tokens.maintenance_io, &easyhub_rt::CancellationToken::new(), move |lane| {
        SqliteStore::open(lane, tokens.sqlite_writer_thread, tokens.interactive_io, &root)
    })
    .expect("lane")
    .await
    .expect("job ran")
    .expect("index");
    let store = Arc::new(
        StoreThreads::over_data_dir(data.path(), index.clone(), Arc::new(easyhub_core_api::domain::mock::MockOwnership::default()), tokens.maintenance_io)
            .await
            .expect("store"),
    );
    let sensitive = Arc::new(easyhub_services::memory::sensitive::SensitiveStore::default());
    store.redact_with(Arc::new(SensitiveMarksOf::new(sensitive.clone()))).ok().expect("bind marks");

    std::fs::create_dir_all(data.path().join("sessions/s-a")).expect("s-a dir");
    std::fs::create_dir_all(data.path().join("sessions/s-c")).expect("s-c dir");
    {
        let pre = super::super::mark_journal::MarksOnDisk::new(data.path());
        pre.carried("s-a", "s-c");
        pre.marked("s-a", &["secret-live-origin".into()], &[("s-b".into(), 1)]);
    }

    let owed = store.owe_marks(tokens.durability_io, None).await.expect("owe_marks succeeds");
    assert_eq!(owed.owed(), 2, "live origin s-a and carry recipient s-c must both owe rewrites");
    assert!(index.is_withheld("s-a").await.expect("withheld s-a"));
    assert!(index.is_withheld("s-c").await.expect("withheld s-c"));
    assert!(!index.is_withheld("s-b").await.expect("withheld s-b"));
    assert!(sensitive.version("s-a") > 0);
    assert!(sensitive.version("s-c") > 0);
    assert_eq!(sensitive.version("s-b"), 0);

    // Case 2: boot forget of purged `s-b` FAILS; `sanitize_loaded_for_failed_cleanup` must still retain the mark for s-a and s-c.
    let data2 = tempfile::tempdir().expect("data dir 2");
    let root2 = data2.path().to_path_buf();
    let index2 = easyhub_rt::LaneToken::submit(tokens.maintenance_io, &easyhub_rt::CancellationToken::new(), move |lane| {
        SqliteStore::open(lane, tokens.sqlite_writer_thread, tokens.interactive_io, &root2)
    })
    .expect("lane")
    .await
    .expect("job ran")
    .expect("index2");
    let store2 = Arc::new(
        StoreThreads::over_data_dir(data2.path(), index2.clone(), Arc::new(easyhub_core_api::domain::mock::MockOwnership::default()), tokens.maintenance_io)
            .await
            .expect("store2"),
    );
    let sensitive2 = Arc::new(easyhub_services::memory::sensitive::SensitiveStore::default());
    store2.redact_with(Arc::new(SensitiveMarksOf::new(sensitive2.clone()))).ok().expect("bind marks 2");
    std::fs::create_dir_all(data2.path().join("sessions/s-a")).expect("s-a dir 2");
    std::fs::create_dir_all(data2.path().join("sessions/s-c")).expect("s-c dir 2");
    {
        let pre = super::super::mark_journal::MarksOnDisk::new(data2.path());
        pre.carried("s-a", "s-c");
        pre.marked("s-a", &["secret-live-origin-2".into()], &[("s-b".into(), 1)]);
    }
    store2.journal.get().expect("journal2").set_forget_hook(Some(Box::new(|session| (session == "s-b").then(|| Err("simulated failure".to_owned())))));

    let owed2 = store2.owe_marks(tokens.durability_io, None).await.expect("owe_marks succeeds with sanitized snapshot");
    assert_eq!(owed2.owed(), 2, "boot snapshot must retain live-origin mark for s-a and s-c when s-b cleanup fails");
    assert!(index2.is_withheld("s-a").await.expect("withheld s-a"));
    assert!(index2.is_withheld("s-c").await.expect("withheld s-c"));
    assert!(!index2.is_withheld("s-b").await.expect("withheld s-b"));
    assert!(sensitive2.version("s-a") > 0);
    assert!(sensitive2.version("s-c") > 0);
    assert_eq!(sensitive2.version("s-b"), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[allow(clippy::disallowed_methods, reason = "test creates surviving session dir directly")]
async fn deleting_a_session_cleans_up_its_mark_journal_mixed_boot_sync_failure_syncs_pending_before_pruning_carries() {
    use std::sync::atomic::AtomicUsize;
    use std::sync::atomic::Ordering;

    use easyhub_services::memory::sensitive::MarkJournal as _;

    let data = tempfile::tempdir().expect("data dir");
    let tokens = easyhub_rt::testing::tokens();
    let root = data.path().to_path_buf();
    let index = easyhub_rt::LaneToken::submit(tokens.maintenance_io, &easyhub_rt::CancellationToken::new(), move |lane| {
        SqliteStore::open(lane, tokens.sqlite_writer_thread, tokens.interactive_io, &root)
    })
    .expect("lane")
    .await
    .expect("job ran")
    .expect("index");
    let store = Arc::new(
        StoreThreads::over_data_dir(data.path(), index.clone(), Arc::new(easyhub_core_api::domain::mock::MockOwnership::default()), tokens.maintenance_io)
            .await
            .expect("store"),
    );
    let sensitive = Arc::new(easyhub_services::memory::sensitive::SensitiveStore::default());
    store.redact_with(Arc::new(SensitiveMarksOf::new(sensitive.clone()))).ok().expect("bind marks");

    // Two purged sessions (`s-dead-1` sorts before `s-dead-2`); `s-live` survives on disk.
    std::fs::create_dir_all(data.path().join("sessions/s-live")).expect("live dir");
    {
        let pre = super::super::mark_journal::MarksOnDisk::new(data.path());
        pre.carried("s-dead-2", "s-live");
        pre.marked("s-dead-1", &["secret-1".into()], &[("s-dead-1".into(), 1)]);
        pre.marked("s-dead-2", &["secret-2".into()], &[("s-dead-2".into(), 1)]);
    }

    // Let `s-dead-1`'s `pending/` unlink sync succeed (call 1), then fail `pending/` sync after rename on
    // `s-dead-2` during boot (call 2) and on first retry (call 3), succeeding on second retry (call 4).
    let pending_sync_calls = Arc::new(AtomicUsize::new(0));
    let sync_events: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
    let pending_calls = pending_sync_calls.clone();
    let events = sync_events.clone();
    let journal = store.journal.get().expect("journal bound");
    journal.set_sync_dir_hook(Some(Box::new(move |parent| {
        let name = parent.file_name().and_then(|n| n.to_str()).unwrap_or("").to_owned();
        if name == "pending" {
            let attempt = pending_calls.fetch_add(1, Ordering::SeqCst) + 1;
            events.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(format!("pending:{attempt}"));
            if attempt == 2 || attempt == 3 {
                return Err(format!("{}: simulated pending sync failure #{attempt}", parent.display()));
            }
        } else {
            events.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(name);
        }
        easyhub_store::fsio::sync_dir(parent).map_err(|error| format!("{}: {error}", parent.display()))
    })));

    let owed = store.owe_marks(tokens.durability_io, None).await.expect("mixed boot cleanup succeeds conservatively");
    assert_eq!(owed.owed(), 1, "s-live still owes its rewrite");
    assert!(index.is_withheld("s-live").await.expect("withheld s-live"));
    assert!(!index.is_withheld("s-dead-2").await.expect("not withheld s-dead-2"));
    assert!(store.purged_unforgotten.lock().unwrap_or_else(std::sync::PoisonError::into_inner).contains("s-dead-2"), "s-dead-2 must be enqueued for retry");
    // Boot must NOT have pruned `carries.json` because `pending/` sync for `s-dead-2` failed.
    let disk_after_boot = super::super::mark_journal::MarksOnDisk::new(data.path()).load(&easyhub_fsio::Unlaned).expect("disk read");
    assert_eq!(disk_after_boot.carries, vec![("s-dead-2".to_owned(), "s-live".to_owned())], "carries.json must remain intact before pending/ sync");

    // Retry 1: `pending/` sync fails again -> MUST return Err and MUST NOT prune `carries.json`.
    assert!(store.purge_deleted().await.is_err(), "retry 1 must fail when pending/ sync fails");
    assert_eq!(pending_sync_calls.load(Ordering::SeqCst), 3, "retry 1 must attempt pending/ sync");
    let disk_after_retry1 = super::super::mark_journal::MarksOnDisk::new(data.path()).load(&easyhub_fsio::Unlaned).expect("disk read 2");
    assert_eq!(disk_after_retry1.carries, vec![("s-dead-2".to_owned(), "s-live".to_owned())], "carries.json must NOT be pruned while pending/ sync is failing");

    // Retry 2: `pending/` sync succeeds -> THEN `carries.json` is pruned and retry set drains.
    store.purge_deleted().await.expect("retry 2 succeeds once pending/ sync succeeds");
    assert_eq!(pending_sync_calls.load(Ordering::SeqCst), 4);
    assert!(store.purged_unforgotten.lock().unwrap_or_else(std::sync::PoisonError::into_inner).is_empty());

    let recorded = sync_events.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
    let pending_ok_pos = recorded.iter().position(|e| e == "pending:4").expect("pending:4 recorded");
    let carries_pos = recorded.iter().position(|e| e == "sensitive").expect("carries parent sync recorded");
    assert!(pending_ok_pos < carries_pos, "pending/ sync must succeed before carries.json is pruned: {recorded:?}");

    let final_disk = super::super::mark_journal::MarksOnDisk::new(data.path()).load(&easyhub_fsio::Unlaned).expect("final reload");
    assert!(final_disk.carries.is_empty());
    assert_eq!(final_disk.pending.len(), 1);
    let mark = final_disk.pending.values().next().expect("surviving mark for s-live");
    assert!(mark.origin.is_empty());
    assert_eq!(mark.sessions.keys().cloned().collect::<Vec<_>>(), vec!["s-live".to_owned()]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[allow(clippy::disallowed_methods, reason = "test stages boot-settled pending mark and surviving session dirs directly")]
async fn owe_marks_seeds_boot_settled_watermarks_so_later_carry_and_forget_creates_no_debt() {
    let data = tempfile::tempdir().expect("data dir");
    let tokens = easyhub_rt::testing::tokens();
    let root = data.path().to_path_buf();
    let index = easyhub_rt::LaneToken::submit(tokens.maintenance_io, &easyhub_rt::CancellationToken::new(), move |lane| {
        SqliteStore::open(lane, tokens.sqlite_writer_thread, tokens.interactive_io, &root)
    })
    .expect("lane")
    .await
    .expect("job ran")
    .expect("index");
    let store = Arc::new(
        StoreThreads::over_data_dir(data.path(), index.clone(), Arc::new(easyhub_core_api::domain::mock::MockOwnership::default()), tokens.maintenance_io)
            .await
            .expect("store"),
    );
    let sensitive = Arc::new(easyhub_services::memory::sensitive::SensitiveStore::default());
    store.redact_with(Arc::new(SensitiveMarksOf::new(sensitive.clone()))).ok().expect("bind marks");

    std::fs::create_dir_all(data.path().join("sessions/s-a")).expect("s-a dir");
    std::fs::create_dir_all(data.path().join("sessions/s-b")).expect("s-b dir");
    let pending_dir = data.path().join("sensitive/pending");
    std::fs::create_dir_all(&pending_dir).expect("pending dir");
    std::fs::write(
        pending_dir.join("0.json"),
        serde_json::to_vec(&json!({
            "origin": "s-b",
            "values": ["secret-boot-settled"],
            "sessions": { "s-b": 1 },
            "settled": ["s-b"]
        }))
        .expect("json"),
    )
    .expect("write settled mark");

    let owed = store.owe_marks(tokens.durability_io, None).await.expect("owe_marks");
    assert_eq!(owed.owed(), 0, "s-b was already settled before restart");
    owed.run(&easyhub_rt::CancellationToken::new()).await.expect("retire settled boot mark");
    assert!(super::super::mark_journal::MarksOnDisk::new(data.path()).load(&easyhub_fsio::Unlaned).expect("reload after boot").pending.is_empty());

    // Later in the same process: s-a marks the same value and carries to s-b, then s-a is forgotten.
    let fill = json!({ "name": "browser", "arguments": { "action": "fill", "sensitive": true, "text": "secret-boot-settled" } });
    assert!(sensitive.remember("s-a", &[fill]));
    sensitive.carry("s-a", "s-b");
    store.journal.get().expect("journal").forget_session("s-a").expect("forget s-a");

    let after = super::super::mark_journal::MarksOnDisk::new(data.path()).load(&easyhub_fsio::Unlaned).expect("reload after forget");
    assert!(after.carries.is_empty());
    assert!(after.pending.is_empty(), "boot-settled s-b must acquire zero synthetic debt when s-a is forgotten");
}

#[test]
fn sanitize_loaded_preserves_outgoing_carry_of_failed_roster_root_when_origin_survives() {
    let mut loaded = super::super::mark_journal::Loaded {
        carries: vec![("s-b".to_owned(), "s-d".to_owned())],
        pending: std::collections::BTreeMap::from([(
            0,
            super::super::mark_journal::PendingMark {
                origin: "s-a".to_owned(),
                values: vec!["secret-roster-root".to_owned()],
                sessions: std::collections::BTreeMap::from([("s-b".to_owned(), 1)]),
                settled: std::collections::BTreeSet::new(),
            },
        )]),
    };
    let failed = std::collections::BTreeSet::from(["s-b".to_owned()]);

    sanitize_loaded_for_failed_cleanup(&mut loaded, &failed);

    assert!(loaded.carries.is_empty(), "failed session carry edge must be stripped from boot snapshot");
    let mark = loaded.pending.get(&0).expect("mark must survive");
    assert_eq!(mark.origin, "s-a", "surviving origin must stay intact");
    assert!(!mark.sessions.contains_key("s-b"), "failed roster root must be stripped");
    assert!(mark.sessions.contains_key("s-d"), "outgoing carry recipient of failed roster root must be preserved");

    let sensitive = easyhub_services::memory::sensitive::SensitiveStore::default();
    sensitive.restore_carries(loaded.carries);
    let restored = sensitive.restore(mark.origin.clone(), mark.sessions.keys().cloned().collect(), mark.values.clone());
    assert_eq!(restored, std::collections::BTreeSet::from(["s-a".to_owned(), "s-d".to_owned()]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deleting_a_session_cleans_up_its_mark_journal_and_forgets_sensitive_store_carry_graph() {
    let data = tempfile::tempdir().expect("data dir");
    let tokens = easyhub_rt::testing::tokens();
    let root = data.path().to_path_buf();
    let index = easyhub_rt::LaneToken::submit(tokens.maintenance_io, &easyhub_rt::CancellationToken::new(), move |lane| {
        SqliteStore::open(lane, tokens.sqlite_writer_thread, tokens.interactive_io, &root)
    })
    .expect("lane")
    .await
    .expect("job ran")
    .expect("index");
    let store = Arc::new(
        StoreThreads::over_data_dir(data.path(), index, Arc::new(easyhub_core_api::domain::mock::MockOwnership::default()), tokens.maintenance_io)
            .await
            .expect("store"),
    );
    let sensitive = Arc::new(easyhub_services::memory::sensitive::SensitiveStore::default());
    let marks = Arc::new(SensitiveMarksOf::new(sensitive.clone()));
    store.redact_with(marks.clone()).ok().expect("bind marks");

    let rig = super::super::testing::Rig::new();
    let mut deps = rig.deps_parts(store.clone());
    deps.sensitive = marks;
    let directory = super::super::SessionDirectory::new(Arc::new(deps));
    let handle_a = super::super::tests::start_thread(&directory).await;
    let handle_b = super::super::tests::start_thread(&directory).await;
    let id_a = handle_a.id.clone();
    let id_b = handle_b.id.clone();

    let fill = |secret: &str| json!({ "name": "browser", "arguments": { "action": "fill", "sensitive": true, "text": secret } });
    assert!(sensitive.remember(id_b.as_str(), &[fill("secret-on-b")]));
    sensitive.carry(id_a.as_str(), id_b.as_str());
    assert!(sensitive.version(id_b.as_str()) > 0);

    handle_b
        .request(super::super::tests::request("thread/delete", json!({ "threadId": id_b.as_str(), "opId": "op-del-b" }), "op-del-b"))
        .await
        .expect("delete session B");

    assert_eq!(sensitive.version(id_b.as_str()), 0, "purging B must clear B from SensitiveStore");

    // Later mark on A must NOT traverse A -> B or create any pending journal entry mentioning B.
    assert!(sensitive.remember(id_a.as_str(), &[fill("secret-after-purge")]));
    assert_eq!(sensitive.version(id_b.as_str()), 0, "later mark on A must not carry into purged B");

    let reloaded = super::super::mark_journal::MarksOnDisk::new(data.path()).load(&easyhub_fsio::Unlaned).expect("reload journal");
    assert!(reloaded.carries.is_empty(), "carries.json must not retain A -> B");
    for mark in reloaded.pending.values() {
        assert_ne!(mark.origin, id_b.as_str());
        assert!(!mark.sessions.contains_key(id_b.as_str()), "no pending file may reference purged B");
    }
    directory.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[allow(clippy::disallowed_methods, reason = "test stages boot journal and surviving session dirs directly")]
async fn owe_marks_prunes_many_missing_sessions_in_one_carries_publish() {
    async fn run_boot_prune(chain_len: usize) -> (usize, usize) {
        let data = tempfile::tempdir().expect("data dir");
        let tokens = easyhub_rt::testing::tokens();
        let root = data.path().to_path_buf();
        let index = easyhub_rt::LaneToken::submit(tokens.maintenance_io, &easyhub_rt::CancellationToken::new(), move |lane| {
            SqliteStore::open(lane, tokens.sqlite_writer_thread, tokens.interactive_io, &root)
        })
        .expect("lane")
        .await
        .expect("job ran")
        .expect("index");
        let store = Arc::new(
            StoreThreads::over_data_dir(data.path(), index.clone(), Arc::new(easyhub_core_api::domain::mock::MockOwnership::default()), tokens.maintenance_io)
                .await
                .expect("store"),
        );
        let sensitive = Arc::new(easyhub_services::memory::sensitive::SensitiveStore::default());
        store.redact_with(Arc::new(SensitiveMarksOf::new(sensitive.clone()))).ok().expect("bind marks");

        std::fs::create_dir_all(data.path().join("sessions/s-start")).expect("s-start dir");
        std::fs::create_dir_all(data.path().join("sessions/s-end")).expect("s-end dir");

        let sensitive_dir = data.path().join("sensitive");
        let pending_dir = sensitive_dir.join("pending");
        std::fs::create_dir_all(&pending_dir).expect("pending dir");

        let mut carries = Vec::with_capacity(chain_len + 1);
        carries.push(("s-start".to_owned(), "d-0".to_owned()));
        for i in 0..chain_len.saturating_sub(1) {
            carries.push((format!("d-{i}"), format!("d-{}", i + 1)));
        }
        carries.push((format!("d-{}", chain_len - 1), "s-end".to_owned()));
        std::fs::write(sensitive_dir.join("carries.json"), serde_json::to_vec(&carries).expect("carries json")).expect("write carries");
        std::fs::write(
            pending_dir.join("0.json"),
            serde_json::to_vec(&json!({ "origin": "d-0", "values": ["secret-chain"], "sessions": { "d-0": 1 } })).expect("mark 0"),
        )
        .expect("write mark 0");
        std::fs::write(
            pending_dir.join("1.json"),
            serde_json::to_vec(&json!({ "origin": "d-solo", "values": ["secret-solo"], "sessions": { "d-solo": 1 } })).expect("mark 1"),
        )
        .expect("write mark 1");

        let journal = store.journal.get().expect("journal bound");
        journal.take_published_paths();
        journal.take_pending_dir_reads();

        let owed = store.owe_marks(tokens.durability_io, None).await.expect("owe_marks succeeds");
        let carries_publishes =
            journal.take_published_paths().into_iter().filter(|path| path.file_name().and_then(|name| name.to_str()) == Some("carries.json")).count();
        let pending_reads = journal.take_pending_dir_reads();

        assert_eq!(owed.owed(), 1, "surviving s-end must owe its rewrite");
        assert!(index.is_withheld("s-end").await.expect("withheld s-end"));
        assert!(!index.is_withheld("d-0").await.expect("not withheld d-0"));
        assert!(sensitive.version("s-end") > 0, "surviving s-end must receive transferred mark");
        assert_eq!(sensitive.version("d-0"), 0, "deleted d-0 must not be resurrected");

        let reloaded = super::super::mark_journal::MarksOnDisk::new(data.path()).load(&easyhub_fsio::Unlaned).expect("reload");
        assert_eq!(reloaded.carries, vec![("s-start".to_owned(), "s-end".to_owned())], "transitive carry edge must collapse across missing chain");
        assert_eq!(reloaded.pending.len(), 1, "solo dead mark must be retired and chain mark preserved");
        let mark = reloaded.pending.values().next().expect("surviving mark");
        assert!(mark.origin.is_empty(), "deleted origin must be cleared");
        assert_eq!(mark.values, vec!["secret-chain".to_owned()]);
        assert_eq!(mark.sessions.keys().cloned().collect::<Vec<_>>(), vec!["s-end".to_owned()]);

        (carries_publishes, pending_reads)
    }

    let (small_publishes, small_reads) = run_boot_prune(2).await;
    let (large_publishes, large_reads) = run_boot_prune(40).await;
    assert_eq!(small_publishes, 1, "pruning 3 missing sessions must publish carries.json once");
    assert_eq!(large_publishes, 1, "pruning 41 missing sessions must still publish carries.json once");
    assert_eq!(small_reads, 1, "pruning 3 missing sessions must scan pending/ once");
    assert_eq!(large_reads, 1, "pruning 41 missing sessions must still scan pending/ once");
}
