use super::*;
use easyhub_store::sqlite::SqliteStore;
use easyhub_store::summary::CatalogHead;

async fn index_in(data: &Path) -> SqliteStore {
    let tokens = easyhub_rt::testing::tokens();
    let root = data.to_path_buf();
    easyhub_rt::LaneToken::submit(tokens.maintenance_io, &easyhub_rt::CancellationToken::new(), move |lane| {
        SqliteStore::open(lane, tokens.sqlite_writer_thread, tokens.interactive_io, &root)
    })
    .expect("lane")
    .await
    .expect("job ran")
    .expect("index")
}

fn empty_projection(session: &str) -> Projection {
    let head = CatalogHead { session: session.into(), log_id: "L".into(), base_session: None, header: Default::default() };
    Projection { session: session.into(), frames: Vec::new(), head: Arc::new(head) }
}

/// A session write the index failed to take is never answered as in the index: the wait after it (`ThreadStore::indexed`,
/// which a header patch awaits before it answers) fails with the reason, and keeps failing for that session, as the index
/// keeps lacking it until the next start re-projects it; another session's write that went in answers done.
#[tokio::test]
async fn a_write_the_index_failed_to_take_is_not_answered_as_indexed() {
    let projector = Projector::spawn_with(|projection: Projection| {
        let session = projection.session.clone();
        async move { Ok(async move { if session == "sess_bad" { Err("disk I/O error".to_owned()) } else { Ok(()) } }) }
    });
    projector.send(empty_projection("sess_bad"));
    projector.send(empty_projection("sess_ok"));
    let failed = |result: Result<(), CoreError>| match result {
        Err(CoreError::Internal { incident_id }) => {
            assert!(incident_id.contains("index-write-failed") && incident_id.contains("sess_bad"), "{incident_id}")
        }
        Ok(()) => panic!("a write the index did not take was answered as indexed"),
        Err(other) => panic!("{other:?}"),
    };
    failed(projector.indexed("sess_bad").await);
    projector.indexed("sess_ok").await.expect("the write that went in");
    failed(projector.indexed("sess_bad").await);
}

/// Once a later projection of the session goes in, the index holds its head again (a projection carries the whole header),
/// so the header waits after it answer done instead of failing until a restart.
#[tokio::test]
async fn a_session_the_index_took_again_is_answered_as_indexed() {
    let refused = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let projector = Projector::spawn_with({
        let refused = refused.clone();
        move |_: Projection| {
            let refuse = refused.swap(false, std::sync::atomic::Ordering::SeqCst);
            async move { Ok(async move { if refuse { Err("disk I/O error".to_owned()) } else { Ok(()) } }) }
        }
    });
    projector.send(empty_projection("sess_bad"));
    assert!(projector.indexed("sess_bad").await.is_err(), "the refused write");
    projector.send(empty_projection("sess_bad"));
    projector.indexed("sess_bad").await.expect("the index holds the session again");
}

/// A retirement the index keeps unanswered (its row waits) holds no other session's answer behind it: a projection sent
/// after it is answered, and a list has nothing left to wait for.
#[tokio::test]
async fn a_retirement_left_unanswered_holds_no_other_sessions_answer() {
    let unanswered: QueueRetirement = Box::new(|_, _| {
        Box::pin(async {
            let never: futures::future::BoxFuture<'static, Result<(), String>> = Box::pin(std::future::pending());
            Ok(never)
        })
    });
    let projector = Projector::spawn_both(unanswered, |_: Projection| std::future::ready(Ok::<_, String>(std::future::ready(Ok::<(), String>(())))));
    let retirement = Retirement { log_id: "L".into(), end: FramePos { ordinal: 1, file_no: 0, offset: 1 }, activation: 1 };
    let mut retired = projector.retire(empty_projection("sess_fork"), retirement);
    projector.send(empty_projection("sess_other"));
    projector.indexed("sess_other").await.expect("answered behind the unanswered retirement");
    assert!(projector.settle().is_none(), "a list waits behind the unanswered retirement");
    assert!(retired.try_recv().is_err(), "the retirement was answered");
}

/// A read of a thread waits for that thread's writes alone: another session's projection the index writer has not
/// answered yet holds it back no more, while the thread's own holds it until the index takes it.
#[tokio::test]
async fn a_thread_read_waits_for_its_own_writes_and_no_other_sessions() {
    let (commit, committed) = tokio::sync::watch::channel(false);
    let projector = Projector::spawn_with(move |projection: Projection| {
        let mut committed = committed.clone();
        async move {
            Ok(async move {
                if projection.session == "sess_idle" {
                    return Ok(());
                }
                committed.wait_for(|done| *done).await.map(drop).map_err(|error| error.to_string())
            })
        }
    });
    projector.send(empty_projection("sess_idle"));
    projector.taken_of("sess_idle").await.expect("the idle thread's own write");
    projector.send(empty_projection("sess_busy"));
    let idle = projector.taken_of("sess_idle");
    tokio::pin!(idle);
    assert!(matches!(futures::poll!(idle.as_mut()), std::task::Poll::Ready(Ok(()))), "the read waited for another session's write");
    assert!(projector.settle().is_some(), "the other session's write is still on its way");
    let busy = projector.taken_of("sess_busy");
    tokio::pin!(busy);
    assert!(futures::poll!(busy.as_mut()).is_pending(), "the read went on ahead of its own thread's write");
    commit.send_replace(true);
    busy.await.expect("the thread's own write, once the index took it");
}

/// What a list asks of the projector: pending from the moment a projection is queued until the index holds it, and nothing
/// to wait for (no future at all) when idle.
#[tokio::test]
async fn a_queued_projection_is_pending_until_the_index_holds_it() {
    let data = crate::session::testing::DataDir::default();
    let projector = Projector::spawn(data.index(index_in(data.path()).await));
    assert!(projector.settle().is_none(), "idle");
    projector.send(empty_projection("sess_ok"));
    let wait = projector.settle().expect("a queued projection is pending");
    wait.await;
    assert!(projector.settle().is_none(), "the index holds it");
}
/// The projector queues every projection sent at the index writer, in barrier order, without waiting for the commits of those
/// before it (so the writer commits them in one transaction), and a list's wait still ends only once each one is committed.
#[tokio::test]
async fn the_projections_sent_are_all_queued_at_the_index_before_the_first_is_committed() {
    let queued = Arc::new(std::sync::Mutex::new(Vec::new()));
    let (commit, committed) = tokio::sync::watch::channel(false);
    let projector = Projector::spawn_with({
        let queued = queued.clone();
        move |projection: Projection| {
            queued.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(projection.session);
            let mut committed = committed.clone();
            async move { Ok(async move { committed.wait_for(|done| *done).await.map(drop).map_err(|error| error.to_string()) }) }
        }
    });
    let sessions = ["sess_a", "sess_b", "sess_c"];
    for session in sessions {
        projector.send(empty_projection(session));
    }
    let mut wait = projector.settle().expect("the projections are pending");
    crate::session::testing::awaiting(|| "every projection sent to be queued at the index".to_owned(), async {
        while queued.lock().unwrap_or_else(std::sync::PoisonError::into_inner).len() < sessions.len() {
            tokio::task::yield_now().await;
        }
    })
    .await;
    assert_eq!(*queued.lock().unwrap_or_else(std::sync::PoisonError::into_inner), sessions, "queued in barrier order");
    assert!(futures::poll!(wait.as_mut()).is_pending(), "the list's wait ended before the commits");
    assert!(projector.settle().is_some(), "none is committed yet");
    commit.send_replace(true);
    wait.await;
    assert!(projector.settle().is_none(), "the index holds them all");
}
/// The exact class's wait: behind a projection that never ends it still waits one tick before
/// [`FENCE_BOUND`](super::super::thread_list::FENCE_BOUND), and at the bound it fails, saying the index is behind; it never goes
/// on to read.
#[tokio::test(start_paused = true)]
async fn an_exact_read_behind_a_stuck_projection_fails_at_the_bound() {
    let bound = super::super::thread_list::FENCE_BOUND;
    let _clock = crate::session::testing::HeldClock::hold();
    let projector = Projector::spawn_with(|_| std::future::ready(Ok(std::future::pending::<Result<(), String>>())));
    projector.send(empty_projection("sess_stuck"));
    let read = projector.caught_up();
    tokio::pin!(read);
    let mut polled = || read.as_mut().poll(&mut std::task::Context::from_waker(std::task::Waker::noop()));
    assert!(polled().is_pending(), "the read did not wait for the queued projection");
    tokio::time::advance(bound - std::time::Duration::from_millis(1)).await;
    assert!(polled().is_pending(), "the read stopped waiting before the bound");
    tokio::time::advance(std::time::Duration::from_millis(1)).await;
    match polled() {
        std::task::Poll::Ready(Err(CoreError::Internal { incident_id })) => assert!(incident_id.contains("index-behind"), "{incident_id}"),
        other => panic!("at the bound the exact read answered {other:?}, not that the index is behind"),
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_exact_read_fails_while_an_acknowledged_write_is_behind_the_bound() {
    let data = crate::session::testing::DataDir::default();
    let index = data.index(index_in(data.path()).await);
    let tokens = easyhub_rt::testing::tokens();
    let store = StoreThreads::over_data_dir(data.path(), index, Arc::new(easyhub_core_api::domain::mock::MockOwnership::default()), tokens.maintenance_io)
        .await
        .expect("store");
    let mut stuck = Projector::spawn_with(|_| std::future::ready(Ok(std::future::pending::<Result<(), String>>())));
    stuck.bound = std::time::Duration::ZERO;
    stuck.send(empty_projection("sess_a"));
    let store = Arc::new(StoreThreads { projector: stuck, ..store });
    let id = ThreadId::from("sess_a");
    let reads = easyhub_rt::LaneToken::submit(tokens.interactive_io, &easyhub_rt::CancellationToken::new(), {
        let store = store.clone();
        move |lane| {
            let failed = |result: Result<(), CoreError>| match result {
                Err(CoreError::Internal { incident_id }) if incident_id.contains("index-behind") => None,
                other => Some(format!("{other:?}")),
            };
            vec![
                ("thread_op", failed(ThreadStore::thread_op(&*store, lane, &id, "op-1").map(drop))),
                ("fenced_ops", failed(ThreadStore::fenced_ops(&*store, lane, &id).map(drop))),
                ("read_window", failed(ThreadStore::read_window(&*store, lane, &id, &HeadRead(Box::new(()))).map(drop))),
                ("user_rows", failed(ThreadStore::user_rows(&*store, lane, &id).map(drop))),
                ("history_rows", failed(ThreadStore::history_rows(&*store, lane, &id).map(drop))),
                ("history_row", failed(ThreadStore::history_row(&*store, lane, &id, "i-1").map(drop))),
                ("compaction_entry", failed(ThreadStore::compaction_entry(&*store, lane, &id, "i-1").map(drop))),
                ("context_io", failed(ThreadStore::context_io(&*store, lane, &id, None).map(drop))),
            ]
        }
    })
    .expect("lane")
    .await
    .expect("job ran");
    let purge = ThreadStore::purge_deleted(&*store).await;
    let mut answered: Vec<String> = reads.into_iter().filter_map(|(read, other)| other.map(|other| format!("{read}: {other}"))).collect();
    if !matches!(&purge, Err(CoreError::Internal { incident_id }) if incident_id.contains("index-behind")) {
        answered.push(format!("purge_deleted: {purge:?}"));
    }
    assert!(answered.is_empty(), "exact reads that did not fail as behind: {answered:?}");
}
/// A listing of stored sessions waits for the index once for all of them: behind an index writer that answers none of
/// their writes, it goes on at one bound, not at one bound per session.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_listing_waits_one_bound_for_all_its_sessions_writes() {
    const FIELDS: &[&str] = &["owner"];
    const SESSIONS: u32 = 10;
    let bound = std::time::Duration::from_millis(200);
    let data = crate::session::testing::DataDir::default();
    let index = data.index(index_in(data.path()).await);
    let tokens = easyhub_rt::testing::tokens();
    let store = StoreThreads::over_data_dir(data.path(), index, Arc::new(easyhub_core_api::domain::mock::MockOwnership::default()), tokens.maintenance_io)
        .await
        .expect("store");
    let mut stuck = Projector::spawn_with(|_| std::future::ready(Ok(std::future::pending::<Result<(), String>>())));
    stuck.bound = bound;
    let ids: Vec<ThreadId> = (0..SESSIONS).map(|at| ThreadId::from(format!("sess_{at}").as_str())).collect();
    for id in &ids {
        stuck.send(empty_projection(id.as_str()));
    }
    let store: Arc<dyn ThreadStore> = Arc::new(StoreThreads { projector: stuck, ..store });
    let rig = crate::session::testing::Rig::new();
    let directory = crate::session::SessionDirectory::new(rig.deps_on(store));
    let started = std::time::Instant::now();
    let listed = directory.listed_fields_of(&ids, FIELDS).await;
    let waited = started.elapsed();
    assert_eq!(listed.len(), ids.len());
    assert!(waited >= bound, "the listing did not wait for its sessions' writes: {waited:?}");
    assert!(waited < bound * 3, "the listing waited a bound per session: {waited:?} for {SESSIONS} sessions at {bound:?}");
}
/// A listed row picked as it is parsed holds what the whole row parsed and then picked holds: the asked members, in
/// the row's order, with their values whole; a row that is not one JSON object is no answer.
#[test]
fn a_listed_row_picked_while_parsed_is_the_whole_row_picked() {
    const FIELDS: &[&str] = &["cwd", "todo", "t\u{e9}", "createdAt", "absent"];
    let json = r#"{"createdAt":1,"agent":{"prompt":"long","tools":[1,2,{"a":null}]},"todo":[{"t":"x","done":false}],
        "t\u00e9":"escaped","cwd":"C:\\w","title":null}"#;
    let whole: Header = serde_json::from_str(json).expect("a row");
    let expected: Header = whole.into_iter().filter(|(key, _)| FIELDS.contains(&key.as_str())).collect();
    assert_eq!(expected.len(), 4, "{expected:?}");
    let picked = listed_members(json, FIELDS).expect("an object");
    assert_eq!(picked, expected);
    assert!(picked.keys().eq(expected.keys()), "the row's order: {picked:?}");
    for unanswered in ["[1]", "null", "{\"cwd\":1} x", "{\"cwd\":"] {
        assert_eq!(listed_members(unanswered, FIELDS), None, "{unanswered}");
    }
}

/// A listing of a loaded and a stored session holds the members it asks for of each header as the header holds them,
/// in its order; the stored one's row comes from the index.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_listing_holds_the_asked_members_of_each_header() {
    const FIELDS: &[&str] = &["updatedAt", "cwd", "createdAt", "archivedAt"];
    let data = crate::session::testing::DataDir::default();
    let index = data.index(index_in(data.path()).await);
    let tokens = easyhub_rt::testing::tokens();
    let threads = Arc::new(
        StoreThreads::over_data_dir(data.path(), index, Arc::new(easyhub_core_api::domain::mock::MockOwnership::default()), tokens.maintenance_io)
            .await
            .expect("store"),
    );
    let rig = crate::session::testing::Rig::new();
    let directory = crate::session::SessionDirectory::new(rig.deps_on(threads.clone()));
    let loaded = crate::session::tests::start_thread(&directory).await.id.clone();
    let stored = crate::session::tests::start_thread(&directory).await.id.clone();
    directory.release(&stored).await;
    // The index answers for the stored row once its writer's retirement clears the row's writer mark.
    directory.unload_settled(&stored).await;
    assert!(directory.handle(&stored).is_none(), "the session is stored, not loaded");
    threads.projected().await;
    let mut expected = Vec::new();
    for id in [&loaded, &stored] {
        let header = directory.stored_header(id).await.expect("the header");
        expected.push(Some(header.into_iter().filter(|(key, _)| FIELDS.contains(&key.as_str())).collect::<Header>()));
    }
    assert!(expected.iter().flatten().all(|header| header.contains_key("createdAt") && header.contains_key("cwd")), "{expected:?}");
    let rows = easyhub_core_base::support::on_lane_wait(tokens.interactive_io, &easyhub_rt::CancellationToken::new(), {
        let (threads, stored) = (threads.clone(), stored.clone());
        move |lane| ThreadStore::listed_rows(&*threads, lane, &[stored], FIELDS)
    })
    .await
    .expect("job")
    .expect("the index rows");
    assert_eq!(rows, vec![Some(expected[1].clone())]);
    assert_eq!(directory.listed_fields_of(&[loaded, stored], FIELDS).await, expected);
}

/// What the reads of a thread kept (its shape, the header members asked for, under the members and not the list that
/// named them, and its context length) goes when the thread is unloaded.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unloaded_thread_leaves_nothing_kept_for_its_reads() {
    static FIELDS: [&str; 2] = ["cwd", "createdAt"];
    static SAME: [&str; 2] = ["cwd", "createdAt"];
    assert_ne!(FIELDS.as_ptr(), SAME.as_ptr(), "two lists of the same members");
    let (_data, _rig, threads, directory) = kept_rig().await;
    let tokens = easyhub_rt::testing::tokens();
    let id = crate::session::tests::start_thread(&directory).await.id.clone();
    threads.projected().await;
    let read = easyhub_core_base::support::on_lane_wait(tokens.interactive_io, &easyhub_rt::CancellationToken::new(), {
        let (threads, id) = (threads.clone(), id.clone());
        move |lane| {
            let fields = ThreadStore::read_header_fields(&*threads, lane, &id, &FIELDS)?;
            let same = ThreadStore::read_header_fields(&*threads, lane, &id, &SAME)?;
            ThreadStore::context_len(&*threads, lane, &id)?;
            Ok::<_, CoreError>((fields, same))
        }
    })
    .await
    .expect("job")
    .expect("the reads");
    assert_eq!(read.0, read.1);
    assert_eq!(threads.kept_for(&id), (true, 1, true), "one entry for the members, whichever list named them");
    directory.release(&id).await;
    directory.unload_settled(&id).await;
    assert!(directory.handle(&id).is_none(), "the thread was unloaded");
    assert_eq!(threads.kept_for(&id), (false, 0, false));
}

/// A store over a data dir of its own, and a directory over it.
async fn kept_rig() -> (crate::session::testing::DataDir, crate::session::testing::Rig, Arc<StoreThreads>, crate::session::SessionDirectory) {
    let data = crate::session::testing::DataDir::default();
    let index = data.index(index_in(data.path()).await);
    let threads = Arc::new(
        StoreThreads::over_data_dir(
            data.path(),
            index,
            Arc::new(easyhub_core_api::domain::mock::MockOwnership::default()),
            easyhub_rt::testing::tokens().maintenance_io,
        )
        .await
        .expect("store"),
    );
    let rig = crate::session::testing::Rig::new();
    let directory = crate::session::SessionDirectory::new(rig.deps_on(threads.clone()));
    (data, rig, threads, directory)
}

/// Reads of `id` that keep what they read: its shape, one list of header members and its context length.
async fn keep_reads(threads: &Arc<StoreThreads>, id: &ThreadId) {
    static FIELDS: [&str; 2] = ["cwd", "createdAt"];
    easyhub_core_base::support::on_lane_wait(easyhub_rt::testing::tokens().interactive_io, &easyhub_rt::CancellationToken::new(), {
        let (threads, id) = (threads.clone(), id.clone());
        move |lane| {
            ThreadStore::read_header_fields(&*threads, lane, &id, &FIELDS)?;
            ThreadStore::context_len(&*threads, lane, &id)?;
            Ok::<_, CoreError>(())
        }
    })
    .await
    .expect("job")
    .expect("the reads");
    assert_eq!(threads.kept_for(id), (true, 1, true), "what the reads keep");
}

/// An auto-retention delete (`thread/delete` with `ifIdle`) leaves nothing kept for the thread: what the store kept for its
/// reads goes with its slot, and the directory's own records of it (its Stop latches) with the delete.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_idle_delete_leaves_nothing_kept_for_the_thread() {
    use easyhub_core_api::ThreadHandle;
    let (_data, _rig, threads, directory) = kept_rig().await;
    let handle = crate::session::tests::start_thread(&directory).await;
    let id = handle.id.clone();
    threads.projected().await;
    keep_reads(&threads, &id).await;
    directory.latch_work(&id, &["sub-1".to_owned()]);
    assert!(directory.work_latched(&id, "sub-1"));
    let archived = serde_json::json!({ "threadId": id, "set": { "archivedAt": 1_793_306_570_000_i64 }, "unset": [] });
    let patch = easyhub_core_api::CoreRequest {
        method: easyhub_core_api::ids::Method("thread/header/patch"),
        params: archived,
        op: None,
        ctx: easyhub_core_api::CallContext::internal("test"),
    };
    handle.request(patch).await.expect("archived");
    let used = directory.session_meta(&id).await.expect("meta").expect("listed").last_used_at;
    let params = serde_json::json!({ "threadId": id, "opId": "op-d", "ifIdle": { "lastUsedAt": used } });
    match handle.request(crate::session::tests::request("thread/delete", params, "op-d")).await.expect("delete") {
        easyhub_core_api::Reply::Value(answer) => assert_eq!(answer, serde_json::json!({ "deleted": true })),
        other => panic!("{other:?}"),
    }
    assert_eq!(threads.kept_for(&id), (false, 0, false));
    assert!(!directory.work_latched(&id, "sub-1"), "its Stop latch");
}

/// The idle sweep's close leaves nothing kept for the thread: what the store kept for the reads of the stored thread goes
/// when the close's tombstone takes the slot.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_idle_close_leaves_nothing_kept_for_the_thread() {
    let (_data, _rig, threads, directory) = kept_rig().await;
    let id = crate::session::tests::start_thread(&directory).await.id.clone();
    threads.projected().await;
    directory.release(&id).await;
    directory.unload_settled(&id).await;
    assert!(directory.handle(&id).is_none(), "the thread was unloaded");
    let read = crate::session::sub_agent_retention::activity_at(&directory.stored_header(&id).await.expect("header"));
    static FIELDS: [&str; 2] = ["cwd", "createdAt"];
    easyhub_core_base::support::on_lane_wait(easyhub_rt::testing::tokens().interactive_io, &easyhub_rt::CancellationToken::new(), {
        let (threads, id) = (threads.clone(), id.clone());
        move |lane| {
            ThreadStore::read_header_fields(&*threads, lane, &id, &FIELDS)?;
            ThreadStore::context_len(&*threads, lane, &id)?;
            Ok::<_, CoreError>(())
        }
    })
    .await
    .expect("job")
    .expect("the reads");
    assert_eq!(threads.kept_for(&id), (true, 1, true), "unloaded probes warm bounded shape and picked header cache");
    assert!(directory.close_stored(id.as_str(), read, &easyhub_rt::CancellationToken::new()).await.expect("close"));
    assert!(directory.handle(&id).is_none(), "the tombstone took the slot");
    assert_eq!(threads.kept_for(&id), (false, 0, false));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn probing_unloaded_sessions_retains_bounded_shape_and_picked_header_cache() {
    static FIELDS: [&str; 2] = ["cwd", "createdAt"];
    let (_data, _rig, threads, directory) = kept_rig().await;
    let tokens = easyhub_rt::testing::tokens();

    // Keep one loaded thread pinned so eviction never drops retained entries.
    let pinned = crate::session::tests::start_thread(&directory).await.id.clone();
    threads.projected().await;
    keep_reads(&threads, &pinned).await;

    let total = UNLOADED_READ_CACHE_CAP + 4;
    let mut unloaded = Vec::with_capacity(total);
    for _ in 0..total {
        let id = crate::session::tests::start_thread(&directory).await.id.clone();
        threads.projected().await;
        directory.release(&id).await;
        directory.unload_settled(&id).await;
        assert_eq!(threads.kept_for(&id), (false, 0, false));
        unloaded.push(id);
    }

    // Probing the first unloaded session warms both LogShape and PickedHeader and reuses the same shape on immediate re-read.
    let first = unloaded[0].clone();
    let (reused, header_present) = easyhub_core_base::support::on_lane_wait(tokens.interactive_io, &easyhub_rt::CancellationToken::new(), {
        let (threads, id) = (threads.clone(), first.clone());
        move |lane| {
            let header = ThreadStore::read_header_fields(&*threads, lane, &id, &FIELDS)?;
            let shape1 = threads.shape(lane, &id)?;
            let shape2 = threads.shape(lane, &id)?;
            Ok::<_, CoreError>((shape1.of_one_read(&shape2), header.is_some()))
        }
    })
    .await
    .expect("job")
    .expect("unloaded probes");
    assert!(header_present, "unloaded header probe answers");
    assert!(reused, "immediate re-read reuses warmed unloaded LogShape");
    assert_eq!(threads.kept_for(&first), (true, 1, false), "unloaded probe retains shape and picked header");

    // Probing the remaining unloaded sessions pushes past UNLOADED_READ_CACHE_CAP and evicts the oldest entries.
    easyhub_core_base::support::on_lane_wait(tokens.interactive_io, &easyhub_rt::CancellationToken::new(), {
        let (threads, ids) = (threads.clone(), unloaded[1..].to_vec());
        move |lane| {
            for id in &ids {
                let _ = ThreadStore::read_header_fields(&*threads, lane, id, &FIELDS)?;
                let _ = threads.shape(lane, id)?;
            }
            Ok::<_, CoreError>(())
        }
    })
    .await
    .expect("job")
    .expect("probes past cap");

    for evicted in &unloaded[..4] {
        assert_eq!(threads.kept_for(evicted), (false, 0, false), "oldest unloaded entry evicted once over cap");
    }
    for retained in &unloaded[4..] {
        assert_eq!(threads.kept_for(retained), (true, 1, false), "recent unloaded entries remain warm up to cap");
    }
    assert_eq!(threads.kept_for(&pinned), (true, 1, true), "loaded retained thread is never evicted by unloaded probes");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dropping_an_unretained_store_log_clears_shape_and_picked_header() {
    static FIELDS: [&str; 2] = ["cwd", "createdAt"];
    let (_data, _rig, threads, directory) = kept_rig().await;
    let id = crate::session::tests::start_thread(&directory).await.id.clone();
    threads.projected().await;
    directory.release(&id).await;
    directory.unload_settled(&id).await;
    assert_eq!(threads.kept_for(&id), (false, 0, false));

    let log = easyhub_core_base::support::on_lane_wait(easyhub_rt::testing::tokens().durability_io, &easyhub_rt::CancellationToken::new(), {
        let (threads, id) = (threads.clone(), id.clone());
        move |lane| ThreadStore::open_log(&*threads, lane, &id, AppendPosition(Arc::new(std::sync::Mutex::new(None::<log::OpenedLog>))))
    })
    .await
    .expect("durability job")
    .expect("open log");

    easyhub_core_base::support::on_lane_wait(easyhub_rt::testing::tokens().interactive_io, &easyhub_rt::CancellationToken::new(), {
        let (threads, id) = (threads.clone(), id.clone());
        move |lane| {
            let _ = ThreadStore::read_header_fields(&*threads, lane, &id, &FIELDS)?;
            let _ = threads.shape(lane, &id)?;
            Ok::<_, CoreError>(())
        }
    })
    .await
    .expect("read job")
    .expect("reads while log open");
    let (has_shape, picked_count, _) = threads.kept_for(&id);
    assert_eq!((has_shape, picked_count), (true, 1), "open log keeps shape and picked header cached");

    drop(log);
    let (has_shape, picked_count, _) = threads.kept_for(&id);
    assert_eq!((has_shape, picked_count), (false, 0), "dropping the last unretained StoreLog clears shape and picked header");
}

/// The index reads a store job makes on the read lane run on the job's own thread: a job never waits for a lane slot behind
/// itself. The lane here refuses every job submitted from inside the job, as a lane whose every thread is held and whose queue is
/// full refuses it; the reads still answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_store_read_inside_a_lane_job_takes_no_second_lane_slot() {
    let data = crate::session::testing::DataDir::default();
    let index = data.index(index_in(data.path()).await);
    let tokens = easyhub_rt::testing::tokens();
    let store = Arc::new(
        StoreThreads::over_data_dir(data.path(), index, Arc::new(easyhub_core_api::domain::mock::MockOwnership::default()), tokens.maintenance_io)
            .await
            .expect("store"),
    );
    let id = ThreadId::from("sess_unknown");
    let (ops, fenced) = easyhub_rt::LaneToken::submit(tokens.interactive_io, &easyhub_rt::CancellationToken::new(), move |lane| {
        let _held = easyhub_rt::testing::refuse_jobs_on_this_thread();
        (ThreadStore::thread_op(&*store, lane, &id, "op-1").map(|op| op.is_none()), ThreadStore::fenced_ops(&*store, lane, &id))
    })
    .expect("lane")
    .await
    .expect("job ran");
    assert!(ops.expect("thread_op read on the job's thread"), "an unknown thread recorded no op");
    assert_eq!(fenced.expect("fenced_ops read on the job's thread"), Vec::<String>::new());
}
