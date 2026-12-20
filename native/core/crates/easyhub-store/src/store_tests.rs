//! Store behaviour (SM §11.8): writer transitions with fault injection, projection,
//! rewind and lineage paging, catalog upsert, folds and refold.
#![allow(clippy::disallowed_methods, clippy::disallowed_types, reason = "tests inspect log files and the index directly")]

use std::io;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;

use easyhub_core_api::domain::mock::MockOwnership;
use easyhub_rt::CancellationToken;
use easyhub_rt::DurabilityIo;
use easyhub_rt::InLane;
use easyhub_rt::LaneToken;
use easyhub_rt::testing::tokens;
use serde_json::json;

use crate::blobs::BlobStore;
use crate::encode::Encoded;
use crate::fold::LineageIndex;
use crate::fsio::IoError;
use crate::log::*;
use crate::sqlite::*;
use crate::title::PlaceholderLabels;

const LOG_ID: &str = "4f1c2a9e0b7d3c5a6e8f9012";

fn rec(v: serde_json::Value) -> Encoded {
    Encoded::new(serde_json::from_value(v).expect("record"), Vec::new()).expect("encodes")
}

fn session(id: &str, base: Option<(&str, u64)>) -> Encoded {
    let mut v = json!({"k":"session","v":2,"id":id,"log_id":LOG_ID,"header":{"inline":{"title":"t"}}});
    if let Some((b, end)) = base {
        v["base"] = json!({"session":b,"log_id":LOG_ID,"end_ordinal_exclusive":end});
    }
    rec(v)
}

fn item(iid: &str) -> Encoded {
    rec(json!({"k":"item","iid":iid,"role":"user","form":"message","model":true,"visible":true,"refs":[],
        "body":{"inline":{"content":iid,"role":"user"}}}))
}

async fn on_lane<R: Send + 'static>(f: impl FnOnce(&InLane<DurabilityIo>) -> R + Send + 'static) -> R {
    tokens().durability_io.submit(&CancellationToken::new(), f).expect("lane").await.expect("job ran")
}

#[derive(Default)]
struct Faults {
    write: usize,
    sync: usize,
    truncate: usize,
}

/// `OsIo` with injected failures of the next N writes / syncs / truncates.
#[derive(Clone, Default)]
struct FaultIo(Arc<Mutex<Faults>>);

struct FaultFile(Box<dyn LogFile>, Arc<Mutex<Faults>>);

fn take(n: &mut usize) -> io::Result<()> {
    if *n > 0 {
        *n -= 1;
        return Err(io::Error::other("injected"));
    }
    Ok(())
}

impl LogFile for FaultFile {
    fn write_at(&mut self, offset: u64, bytes: &[u8]) -> io::Result<()> {
        take(&mut self.1.lock().unwrap().write)?;
        self.0.write_at(offset, bytes)
    }
    fn sync(&mut self) -> io::Result<()> {
        take(&mut self.1.lock().unwrap().sync)?;
        self.0.sync()
    }
    fn truncate(&mut self, len: u64) -> io::Result<()> {
        take(&mut self.1.lock().unwrap().truncate)?;
        self.0.truncate(len)
    }
    fn size(&mut self) -> io::Result<u64> {
        self.0.size()
    }
}

impl WriterIo for FaultIo {
    fn open_append(&self, path: &Path) -> io::Result<Box<dyn LogFile>> {
        Ok(Box::new(FaultFile(OsIo.open_append(path)?, self.0.clone())))
    }
    fn publish(&self, path: &Path, bytes: &[u8]) -> Result<(), IoError> {
        OsIo.publish(path, bytes)
    }
}

/// `SqliteStore::open` as a maintenance job (the test backend runs it inline).
fn open_index(data: &Path) -> Result<SqliteStore, DbError> {
    let (tx, rx) = std::sync::mpsc::channel();
    let data = data.to_path_buf();
    let _job = tokens()
        .maintenance_io
        .submit(&CancellationToken::new(), move |lane| {
            let _ = tx.send(SqliteStore::open(lane, tokens().sqlite_writer_thread, tokens().interactive_io, &data));
        })
        .expect("lane");
    rx.recv().expect("job ran")
}

struct Env {
    _tmp: tempfile::TempDir,
    data: PathBuf,
    store: SqliteStore,
    io: FaultIo,
    /// The activation that last marked each session ([`Env::mark`]).
    activations: Mutex<std::collections::HashMap<String, u64>>,
}

impl Env {
    fn new() -> Env {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().to_path_buf();
        let store = open_index(&data).unwrap();
        Env { _tmp: tmp, data, store, io: FaultIo::default(), activations: Mutex::default() }
    }

    fn deps(&self) -> WriterDeps {
        WriterDeps {
            io: Arc::new(self.io.clone()),
            blobs: BlobStore::new(&self.data),
            ownership: Arc::new(MockOwnership::default()),
            index: Arc::new(self.store.clone()),
        }
    }

    fn dir(&self, id: &str) -> PathBuf {
        self.data.join("sessions").join(id)
    }

    async fn create(&self, id: &str, base: Option<(&str, u64)>) -> LogWriter {
        self.create_from(id, session(id, base)).await
    }

    async fn create_from(&self, id: &str, rec: Encoded) -> LogWriter {
        self.store.upsert(head(id, "task", "Title"), DirtyMark::Set).await.unwrap();
        let (dir, deps) = (self.dir(id), self.deps());
        let (w, ack) = on_lane(move |l| LogWriter::create(l, &dir, rec, deps).unwrap()).await;
        self.store.project(ack.projection).await.unwrap();
        w
    }

    async fn append(&self, w: LogWriter, batch: Vec<Encoded>) -> (LogWriter, Result<BatchAck, AppendError>) {
        on_lane(move |l| {
            let mut w = w;
            let r = w.append_barrier(l, batch);
            (w, r)
        })
        .await
    }

    async fn commit(&self, w: LogWriter, batch: Vec<Encoded>) -> (LogWriter, Vec<u64>) {
        let (w, r) = self.append(w, batch).await;
        let ack = r.unwrap();
        let ordinals = ack.positions.iter().map(|p| p.ordinal).collect();
        self.store.project(ack.projection).await.unwrap();
        (w, ordinals)
    }

    async fn reopen(&self, id: &str) -> OpenedLog {
        let (dir, blobs, store) = (self.dir(id), BlobStore::new(&self.data), self.store.clone());
        on_lane(move |l| open_log(l, &dir, &blobs, &store as &dyn LineageIndex).unwrap()).await
    }
}

use crate::summary::CatalogHead;

fn head(id: &str, classification: &str, title: &str) -> CatalogHead {
    let header = serde_json::json!({
        "id": id,
        "title": title,
        "updatedAt": 1,
        "desktopSession": {"classification": classification, "projectPath": "/p"},
    });
    CatalogHead { session: id.into(), log_id: LOG_ID.into(), base_session: None, header: header.as_object().unwrap().clone().into() }
}

fn lineage(levels: &[(&str, Option<u64>)]) -> Vec<LineageLevel> {
    levels.iter().map(|(s, e)| LineageLevel { session: (*s).into(), end: *e }).collect()
}

fn iids(rows: &[HistoryRow]) -> Vec<String> {
    rows.iter().map(|r| r.iid.clone()).collect()
}

/// A client's row id is found through the indexes of `iid` and of aliases (a submission id, a display row's own id): the
/// oldest row it can name, how many rows can be named, and a page from there that starts with that row.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_row_a_client_names_is_found_without_walking_the_history() {
    let env = Env::new();
    let w = env.create("s1", None).await;
    let prompt = rec(json!({"k":"item","iid":"d","role":"user","form":"message","model":true,"visible":true,"refs":[],
        "body":{"inline":{"content":"d","role":"user","meta":{"transcript":{"clientSubmissionId":"sub"}}}}}));
    let shown = rec(json!({"k":"item","iid":"z","form":"display","model":false,"visible":true,"refs":[],
        "body":{"inline":{"kind":"user","id":"bid","text":"t","clientSubmissionId":"cs"}}}));
    let (_w, _) = env.commit(w, vec![item("a"), item("b"), item("c"), prompt, shown]).await;
    let one = || lineage(&[("s1", None)]);
    let find = |ids: &[&str], alias: &str| {
        let (store, ids, alias) = (&env.store, ids.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>(), alias.to_owned());
        async move { store.history_anchor(one(), None, ids, alias).await.unwrap() }
    };
    let b = find(&["b"], "b").await.expect("b is a row");
    assert_eq!((b.named, b.cursor.level, b.cursor.before), (1, 0, 3));
    let (rows, _) = env.store.history_page(one(), None, Some(b.cursor), 10).await.unwrap();
    assert_eq!(iids(&rows), ["b", "a"]);
    // The submission id of a message names the prompt, which its own iid names too.
    let sub = find(&["sub"], "sub").await.expect("the submission id names a row");
    assert_eq!((sub.named, sub.cursor.before), (1, 5));
    assert_eq!(find(&["d"], "sub").await.expect("named twice").named, 2);
    // A display row is named by its own id and by its submission id.
    assert_eq!(find(&["bid"], "bid").await.expect("own id").cursor.before, 6);
    assert_eq!(find(&["cs"], "cs").await.expect("submission").cursor.before, 6);
    assert_eq!(find(&["nope", "nope:1"], "nope").await, None);
}

/// Every batch's catalog head shares the values of the session's header instead of copying them, whether or not the batch
/// before is still held; a batch that changes the header carries the change and still shares the rest.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_batchs_catalog_head_shares_the_headers_values() {
    let env = Env::new();
    let mut w = env.create("s1", None).await;
    let renamed = rec(json!({"k":"meta","change":{"inline":{"set":{"title":"renamed"},"unset":[]}}}));
    let mut heads = Vec::new();
    for batch in [vec![item("a")], vec![item("b")], vec![renamed]] {
        let (next, ack) = env.append(w, batch).await;
        let ack = ack.unwrap();
        heads.push(ack.projection.head.clone());
        env.store.project(ack.projection).await.unwrap();
        w = next;
    }
    let shared = |a: usize, b: usize, key: &str| Arc::ptr_eq(heads[a].header.get_shared(key).unwrap(), heads[b].header.get_shared(key).unwrap());
    assert!(heads[0].header.keys().all(|key| shared(0, 1, key)), "an unchanged header is not copied: {:?}", heads[0].header);
    assert_eq!((heads[1].header.get("title"), heads[2].header.get("title")), (Some(&json!("t")), Some(&json!("renamed"))));
    assert!(heads[1].header.iter().filter(|(key, value)| heads[2].header.get(key) == Some(*value)).all(|(key, _)| shared(1, 2, key)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn barrier_projects_and_reopens() {
    let env = Env::new();
    let w = env.create("s1", None).await;
    let (w, ords) = env.commit(w, vec![item("a"), item("b"), item("c")]).await;
    assert_eq!(ords, vec![1, 2, 3]);
    assert_eq!(*w.state(), WriterState::Clean { end: std::fs::metadata(env.dir("s1").join(log_name(0))).unwrap().len() });
    let (rows, next) = env.store.history_page(lineage(&[("s1", None)]), None, None, 2).await.unwrap();
    assert_eq!(iids(&rows), ["c", "b"]);
    let (rows, _) = env.store.history_page(lineage(&[("s1", None)]), None, next, 2).await.unwrap();
    assert_eq!(iids(&rows), ["a"]);
    let opened = env.reopen("s1").await;
    assert_eq!(opened.status, LogStatus::Clean);
    assert_eq!((opened.fold.rows, opened.fold.next_ordinal), (3, 4));
    assert_eq!(env.store.dirty_sessions().await.unwrap(), ["s1"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn thread_ops_are_looked_up_by_session_and_id() {
    let env = Env::new();
    let w = env.create("s1", None).await;
    let op = "0190f0a0-1c2d-7e3f-8a4b-5c6d7e8f9a0b";
    let digest = "sha256:a20b52fae57cc7a99c9651f1b573950fd211823e3ace3bb9c273c06430f24cd3";
    let mut v = serde_json::to_value(item("a").record()).unwrap();
    v["op"] = json!({"id":op,"method":"thread/rename","digest":digest});
    let (_w, ords) = env.commit(w, vec![rec(v)]).await;
    let found = env.store.thread_op("s1", op).await.unwrap().unwrap();
    assert_eq!((found.method.as_str(), found.payload_digest.as_str()), ("thread/rename", digest));
    assert_eq!((found.state, found.pos.ordinal), (crate::schema::record::OpState::Applied, ords[0]));
    assert_eq!(env.store.thread_op("s2", op).await.unwrap(), None);
}

/// A user prompt row of turn `turn` that a send of `submission` started.
fn prompt_of(iid: &str, turn: &str, submission: &str) -> Encoded {
    rec(json!({"k":"item","iid":iid,"turn":turn,"role":"user","form":"message","model":true,"visible":true,"refs":[],
        "body":{"inline":{"content":iid,"role":"user","meta":{"transcript":{"clientSubmissionId":submission}}}}}))
}

/// A queue entry a send of `submission` queued.
fn enqueue_of(qid: &str, submission: &str) -> Encoded {
    rec(json!({"k":"queue","qid":qid,"action":"enqueue","entry":{"inline":{"message":qid,"options":{"clientSubmissionId":submission}}}}))
}

/// A submission's receipt is its first acceptance, kept for the session's life: a queued prompt that later starts keeps its
/// queued receipt, a rewind leaves receipts, a row of no turn (a carried copy) is no acceptance, a fork does not inherit its
/// base's, and a checkpoint and an index rebuilt from the logs keep them all.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn submission_receipts_are_first_acceptances_kept_for_the_sessions_life() {
    let env = Env::new();
    let w = env.create("s1", None).await;
    let carried = rec(json!({"k":"item","iid":"c1","role":"user","form":"message","model":true,"visible":true,"refs":[],
        "body":{"inline":{"content":"c1","role":"user","meta":{"transcript":{"clientSubmissionId":"subC"}}}}}));
    let (w, _) = env.commit(w, vec![enqueue_of("q1", "subA"), prompt_of("p1", "t1", "subA"), prompt_of("p2", "t2", "subB"), carried]).await;
    let queued = json!({"kind":"queued","queuedId":"q1"});
    let started = json!({"kind":"started","turnId":"t2"});
    assert_eq!(env.store.submission("s1", "subA").await.unwrap(), Some(queued.clone()), "the first acceptance stays");
    assert_eq!(env.store.submission("s1", "subB").await.unwrap(), Some(started.clone()));
    assert_eq!(env.store.submission("s1", "subC").await.unwrap(), None, "a carried row accepted nothing");
    let (w, _) = env.commit(w, vec![rec(json!({"k":"rewind","to_ordinal":1,"reason":"edit"}))]).await;
    assert_eq!(env.store.submission("s1", "subB").await.unwrap(), Some(started.clone()), "a rewind leaves it");
    // The session frame, four acceptances and the rewind: ordinals 0 to 5.
    let fork = env.create("f1", Some(("s1", 6))).await;
    drop(fork);
    assert_eq!(env.store.submission("f1", "subA").await.unwrap(), None, "a fork does not inherit it");
    // Past a checkpoint (`CHECKPOINT_EVERY` bytes of frames), and one more acceptance after it.
    let mut w = w;
    for batch in 0..4 {
        (w, _) = env.commit(w, (0..2500).map(|n| item(&format!("x{batch}-{n}"))).collect()).await;
    }
    let (w, _) = env.commit(w, vec![enqueue_of("q9", "subD")]).await;
    drop(w);
    assert_eq!(env.store.submission("s1", "subD").await.unwrap(), Some(json!({"kind":"queued","queuedId":"q9"})));
    // An index of version 16 (before `submissions`) is rebuilt from the logs, receipts included.
    let other = tempfile::tempdir().unwrap();
    copy_tree(&env.data.join("sessions"), &other.path().join("sessions"));
    let db = other.path().join(INDEX_FILE);
    std::fs::create_dir_all(db.parent().unwrap()).unwrap();
    let old = rusqlite::Connection::open(&db).unwrap();
    old.execute_batch(crate::schema::sql::INDEX_DDL).unwrap();
    old.execute_batch("DROP TABLE submissions; PRAGMA user_version = 16;").unwrap();
    drop(old);
    let rebuilt = open_index(other.path()).unwrap();
    assert_eq!(rebuilt.submission("s1", "subA").await.unwrap(), Some(queued));
    assert_eq!(rebuilt.submission("s1", "subB").await.unwrap(), Some(started));
    assert_eq!(rebuilt.submission("s1", "subD").await.unwrap(), Some(json!({"kind":"queued","queuedId":"q9"})));
    assert_eq!(rebuilt.submission("s1", "subC").await.unwrap(), None);
    drop(rebuilt);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fenced_ops_are_listed_by_session() {
    let env = Env::new();
    let w = env.create("s1", None).await;
    let op = "0190f0a0-1c2d-7e3f-8a4b-5c6d7e8f9a0b";
    let digest = "sha256:a20b52fae57cc7a99c9651f1b573950fd211823e3ace3bb9c273c06430f24cd3";
    let fence = rec(json!({"k":"op","op":{"id":op,"method":"op/status","digest":digest},"state":"fenced","at":1}));
    env.commit(w, vec![item("a"), fence]).await;
    assert_eq!(env.store.fenced_ops("s1").await.unwrap(), [op]);
    assert!(env.store.fenced_ops("s2").await.unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rewind_supersedes_rows_and_stales_cursors() {
    let env = Env::new();
    let w = env.create("s1", None).await;
    let (w, _) = env.commit(w, vec![item("a"), item("b"), item("c")]).await;
    let (_, cursor) = env.store.history_page(lineage(&[("s1", None)]), None, None, 1).await.unwrap();
    let rewind = rec(json!({"k":"rewind","to_ordinal":2,"reason":"edit"}));
    let (w, _) = env.commit(w, vec![rewind, item("d")]).await;
    assert_eq!((w.fold().rows, w.fold().history_rev), (2, 1));
    let (rows, _) = env.store.history_page(lineage(&[("s1", None)]), None, None, 10).await.unwrap();
    assert_eq!(iids(&rows), ["d", "a"]);
    assert!(matches!(env.store.history_page(lineage(&[("s1", None)]), None, cursor, 10).await, Err(DbError::CursorStale)));
    assert_eq!(env.store.live_rows("s1", 0, 6).unwrap(), (2, 2));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lineage_pages_across_bases() {
    let env = Env::new();
    let base = env.create("b0", None).await;
    let (base, _) = env.commit(base, vec![item("b1"), item("b2"), item("b3")]).await;
    // Fork after b2 (ordinals 1, 2); a later rewind in the base does not reach the fork.
    let rewind = rec(json!({"k":"rewind","to_ordinal":2,"reason":"edit"}));
    let (_base, _) = env.commit(base, vec![rewind]).await;
    let mid = env.create("m0", Some(("b0", 3))).await;
    let (mid, _) = env.commit(mid, vec![item("m1")]).await;
    drop(mid);
    // m0's own log starts at ordinal 3 (session frame), m1 is 4.
    let child = env.create("c0", Some(("m0", 5))).await;
    let (_child, _) = env.commit(child, vec![item("c1")]).await;
    let levels = lineage(&[("c0", None), ("m0", Some(5)), ("b0", Some(3))]);
    let mut all = Vec::new();
    let mut cursor = None;
    loop {
        let (rows, next) = env.store.history_page(levels.clone(), None, cursor, 1).await.unwrap();
        all.extend(iids(&rows));
        match next {
            Some(n) => cursor = Some(n),
            None => break,
        }
    }
    assert_eq!(all, ["c1", "m1", "b2", "b1"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fork_rewind_into_the_base_cuts_the_lineage_view() {
    let env = Env::new();
    let base = env.create("b0", None).await;
    let (_base, _) = env.commit(base, vec![item("b1"), item("b2"), item("b3")]).await;
    // Fork after b3 (ordinals 1..=3): the child starts at 4, its item is 5.
    let child = env.create("c0", Some(("b0", 4))).await;
    let (child, _) = env.commit(child, vec![item("c1")]).await;
    let rewind = rec(json!({"k":"rewind","to_ordinal":2,"reason":"edit"}));
    let (child, _) = env.commit(child, vec![rewind, item("c2")]).await;
    assert_eq!(child.fold().base_cut, Some(2));
    assert_eq!((child.fold().rows, child.fold().history_rev), (1, 1));
    let levels = lineage(&[("c0", None), ("b0", Some(4))]);
    let (rows, _) = env.store.history_page(levels.clone(), child.fold().base_cut, None, 10).await.unwrap();
    assert_eq!(iids(&rows), ["c2", "b1"]);
    // The base itself is untouched.
    let (rows, _) = env.store.history_page(lineage(&[("b0", None)]), None, None, 10).await.unwrap();
    assert_eq!(iids(&rows), ["b3", "b2", "b1"]);
    // The cut survives the checkpoint at clean close and the bounded reopen.
    let mut child = child;
    let ack = on_lane(move |l| {
        let a = child.close(l).unwrap();
        (child, a)
    })
    .await;
    env.store.project(ack.1.unwrap().projection).await.unwrap();
    let opened = env.reopen("c0").await;
    assert_eq!((opened.fold.base_cut, opened.fold.rows), (Some(2), 1));
}

fn big_item(iid: &str) -> Encoded {
    let body = "x".repeat(200 * 1024);
    rec(json!({"k":"item","iid":iid,"role":"user","form":"message","model":true,"visible":true,"refs":[],
        "body":{"inline":{"content":body,"role":"user"}}}))
}

// ───────────── groups (FORMAT.md §3.6): recovery takes a write whole or not at all ─────────────

/// The records a forward scan of `bytes` (a file's bytes from a frame start, `ordinal` due there, to its end) returns
/// (every frame but the anchors), and how it ended.
fn scanned_from(bytes: &[u8], ordinal: u64) -> (Vec<(u64, Vec<u8>)>, crate::schema::frame::ScanEnd) {
    let scan = crate::framing::scan(bytes, 0, 0, ordinal);
    let records =
        scan.frames.iter().filter(|frame| !is_anchor_payload(frame.payload(bytes))).map(|frame| (frame.ordinal, frame.payload(bytes).to_vec())).collect();
    (records, scan.end)
}

fn is_anchor_payload(payload: &[u8]) -> bool {
    payload.starts_with(br#"{"k":"checkpoint","#) || payload.starts_with(br#"{"k":"session","#)
}

/// A log whose last write is the group under test, from the last frame before that write (`ordinal` due there) to its
/// end: those bytes, where the write starts in them, the records before and after it, and the positions the writer
/// acknowledged for it (file offsets; `from` is the file offset of `bytes[0]`).
struct Written {
    bytes: Vec<u8>,
    from: usize,
    ordinal: u64,
    write_start: usize,
    before: Vec<(u64, Vec<u8>)>,
    after: Vec<(u64, Vec<u8>)>,
    acked: Vec<crate::schema::checkpoint::FramePos>,
}

/// Writes `prefix` (one write each) then `group` as the last write of a fresh session `s1`.
async fn written(prefix: Vec<Vec<Encoded>>, group: Vec<Encoded>) -> (Env, Written) {
    let env = Env::new();
    let mut w = env.create("s1", None).await;
    for batch in prefix {
        w = env.commit(w, batch).await.0;
    }
    let path = env.dir("s1").join(log_name(0));
    let write_start = std::fs::metadata(&path).unwrap().len() as usize;
    let before_bytes = std::fs::read(&path).unwrap();
    let (w, ack) = env.append(w, group).await;
    let ack = ack.expect("the group is written");
    let acked = ack.positions.clone();
    env.store.project(ack.projection).await.unwrap();
    drop(w);
    let file = std::fs::read(&path).unwrap();
    let last = crate::framing::scan(&before_bytes, 0, 0, 0).frames.last().copied().expect("a frame before the write");
    let (from, ordinal) = (last.start, last.ordinal);
    let (before, end) = scanned_from(&before_bytes[from..], ordinal);
    assert_eq!(end, crate::schema::frame::ScanEnd::Clean);
    let bytes = file[from..].to_vec();
    let (after, end) = scanned_from(&bytes, ordinal);
    assert_eq!(end, crate::schema::frame::ScanEnd::Clean);
    (env, Written { bytes, from, ordinal, write_start: write_start - from, before, after, acked })
}

impl Written {
    /// The recovered records of `bytes` are exactly those before the group or those after it, never between: which.
    fn before_or_after(&self, what: &str, bytes: &[u8]) -> bool {
        let (records, end) = scanned_from(bytes, self.ordinal);
        assert!(
            records == self.before || records == self.after,
            "{what}: recovered {} records ({end:?}), before {} after {}",
            records.len(),
            self.before.len(),
            self.after.len()
        );
        records == self.after
    }

    /// The marker of the group (in `bytes`): the frame start `GROUP_MARKER_LEN + FRAME_OVERHEAD` before the first
    /// acknowledged member.
    fn marker(&self) -> usize {
        self.acked[0].offset as usize - self.from - (crate::schema::frame::GROUP_MARKER_LEN + crate::schema::frame::FRAME_OVERHEAD)
    }
}

/// Re-encodes the group's marker with `payload` (same length, a valid frame): a forged count, length or digest.
fn with_marker(w: &Written, payload: &[u8]) -> Vec<u8> {
    let mut bytes = w.bytes.clone();
    let mut frame = Vec::new();
    crate::framing::encode_into(&mut frame, w.acked[0].ordinal, payload);
    let at = w.marker();
    bytes[at..at + frame.len()].copy_from_slice(&frame);
    bytes
}

fn marker_payload(w: &Written) -> Vec<u8> {
    let at = w.marker() + crate::schema::frame::HEADER_LEN;
    w.bytes[at..at + crate::schema::frame::GROUP_MARKER_LEN].to_vec()
}

/// Every way a group of three (and one whose write starts with a checkpoint) can be damaged, at every byte: the
/// recovered records are exactly those before the group or after it, never some of it; the positions the writer
/// acknowledged are where the members are found.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_group_is_recovered_whole_or_not_at_all_however_it_is_damaged() {
    // `since_anchor` past CHECKPOINT_EVERY: the second layout's group write starts with its leading checkpoint.
    let big: Vec<Encoded> = (0..6).map(|i| big_item(&format!("p{i}"))).collect();
    for (layout, prefix) in [("a group of three", vec![vec![item("x")]]), ("a group of three after a leading checkpoint", vec![big])] {
        let (_env, w) = written(prefix, vec![item("a"), item("b"), item("c")]).await;
        assert_eq!(w.after.len(), w.before.len() + 3, "{layout}");
        // The acknowledged positions are the members' frames.
        let scan = crate::framing::scan(&w.bytes, 0, 0, w.ordinal);
        let members: Vec<(u64, u64)> = scan.frames.iter().rev().take(3).rev().map(|f| (f.ordinal, (w.from + f.start) as u64)).collect();
        assert_eq!(members, w.acked.iter().map(|p| (p.ordinal, p.offset)).collect::<Vec<_>>(), "{layout}: BatchAck agrees");
        if layout.contains("checkpoint") {
            assert!(w.marker() > w.write_start, "{layout}: the leading checkpoint precedes the marker");
        }
        let len = w.bytes.len();
        for cut in w.write_start..=len {
            let after = w.before_or_after(&format!("{layout}: cut at {cut}"), &w.bytes[..cut]);
            assert_eq!(after, cut == len, "{layout}: cut at {cut}");
            let mut zeroed = w.bytes.clone();
            zeroed[cut..].fill(0);
            assert_eq!(w.before_or_after(&format!("{layout}: zero from {cut}"), &zeroed), cut == len, "{layout}: zero from {cut}");
        }
        for at in w.write_start..len {
            let mut flipped = w.bytes.clone();
            flipped[at] ^= 0x01;
            assert!(!w.before_or_after(&format!("{layout}: byte {at} flipped"), &flipped), "{layout}: byte {at} flipped");
        }
        // Forged markers, each a well-formed frame: count ±1, length ±1, a digest of other bytes.
        let marker = marker_payload(&w);
        let text = String::from_utf8(marker.clone()).unwrap();
        let count = u64::from_str_radix(&text[7..15], 16).unwrap();
        let bytes = u64::from_str_radix(&text[16..32], 16).unwrap();
        for (what, forged) in [
            ("count + 1", format!("#group {:08x}{}", count + 1, &text[15..])),
            ("count - 1", format!("#group {:08x}{}", count - 1, &text[15..])),
            ("length + 1", format!("{}{:016x}{}", &text[..16], bytes + 1, &text[32..])),
            ("length - 1", format!("{}{:016x}{}", &text[..16], bytes - 1, &text[32..])),
            ("another digest", format!("{}{}", &text[..33], "0".repeat(64))),
        ] {
            assert!(!w.before_or_after(&format!("{layout}: {what}"), &with_marker(&w, forged.as_bytes())), "{layout}: {what}");
        }
    }
}

/// A room post writes its rows and the `updatedAt` it stamps (a `meta` record) as one batch: a kill at any offset of the write
/// (cut there, or zeroed from there) before the sync leaves the log with neither the rows nor the stamp, never the rows alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_room_post_killed_before_its_sync_recovers_neither_its_rows_nor_its_stamp() {
    let stamp = rec(json!({"k":"meta","change":{"inline":{"set":{"updatedAt":5000u64},"unset":[]}}}));
    let (_env, w) = written(vec![vec![item("x")]], vec![item("row1"), item("row2"), stamp]).await;
    assert_eq!(w.after.len(), w.before.len() + 3, "the rows and the stamp");
    let len = w.bytes.len();
    for kill in w.write_start..=len {
        assert_eq!(w.before_or_after(&format!("killed after {kill} bytes"), &w.bytes[..kill]), kill == len, "cut at {kill}");
        let mut zeroed = w.bytes.clone();
        zeroed[kill..].fill(0);
        assert_eq!(w.before_or_after(&format!("zeroed from {kill}"), &zeroed), kill == len, "zero from {kill}");
    }
}

/// Stale bytes after a new marker (a longer earlier write whose truncation did not last): the members the marker names
/// are not there, so none of the stale frames completes the group.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stale_bytes_after_a_marker_never_complete_its_group() {
    use crate::schema::frame::*;
    let (_env, longer) = written(vec![vec![item("x")]], vec![item("p"), item("q"), item("r"), item("s")]).await;
    // The new write: three other records at the same ordinals, of which only the marker landed.
    let members: Vec<u8> = [item("a"), item("b"), item("c")]
        .iter()
        .enumerate()
        .flat_map(|(i, e)| {
            let mut out = Vec::new();
            crate::framing::encode_into(&mut out, longer.acked[0].ordinal + i as u64, &e.payload);
            out
        })
        .collect();
    let mut stale = longer.bytes.clone();
    let mut marker = Vec::new();
    crate::framing::encode_into(&mut marker, longer.acked[0].ordinal, &group_marker(3, &members));
    let at = longer.marker();
    stale[at..at + marker.len()].copy_from_slice(&marker);
    let (records, end) = scanned_from(&stale, longer.ordinal);
    assert_eq!(records, longer.before, "{end:?}");
    // The same stale bytes with the new members fully landed: the whole new group.
    let mut landed = stale[..at + marker.len()].to_vec();
    landed.extend_from_slice(&members);
    let (records, end) = scanned_from(&landed, longer.ordinal);
    assert_eq!((records.len(), end), (longer.before.len() + 3, ScanEnd::Clean));
}

/// Two groups back to back, each damaged in turn: the first damaged leaves what was before it; the second damaged
/// leaves the first whole. A damaged group mid-log is damage (FORMAT.md §3.4, as a damaged frame always was): the
/// session opens read-only there and nothing after it is truncated.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_damaged_group_mid_log_is_damage_and_nothing_after_it_is_truncated() {
    use crate::schema::frame::*;
    let env = Env::new();
    let w = env.create("s1", None).await;
    let path = env.dir("s1").join(log_name(0));
    let (w, first) = env.append(w, vec![item("a"), item("b"), item("c")]).await;
    let first = first.unwrap();
    let first_acked = first.positions.clone();
    env.store.project(first.projection).await.unwrap();
    let (w, second) = env.append(w, vec![item("d"), item("e"), item("f")]).await;
    let second = second.unwrap();
    let second_acked = second.positions.clone();
    env.store.project(second.projection).await.unwrap();
    drop(w);
    let bytes = std::fs::read(&path).unwrap();
    let marker_of = |acked: &[crate::schema::checkpoint::FramePos]| acked[0].offset as usize - (GROUP_MARKER_LEN + FRAME_OVERHEAD);
    for (what, damaged_at, marker, rows) in [
        ("the first group damaged", first_acked[1].offset as usize + 60, marker_of(&first_acked), 0),
        ("the second group damaged", second_acked[1].offset as usize + 60, marker_of(&second_acked), 3),
    ] {
        let mut damaged = bytes.clone();
        damaged[damaged_at] ^= 0x01;
        std::fs::write(&path, &damaged).unwrap();
        let opened = env.reopen("s1").await;
        assert_eq!(opened.fold.rows, rows, "{what}");
        assert!(matches!(opened.status, LogStatus::Damaged(ref d) if d.offset == marker as u64), "{what}: {:?}", opened.status);
        // Open-for-append refuses a damaged log: nothing is truncated.
        let deps = env.deps();
        let refused = on_lane(move |l| LogWriter::open(l, opened, deps).err()).await;
        assert!(matches!(refused, Some(OpenAppendError::StoreDamaged(_))), "{what}");
        assert_eq!(std::fs::read(&path).unwrap(), damaged, "{what}: the file is as it was");
    }
    // The policy is the one a damaged single frame always had.
    let env = Env::new();
    let mut w = env.create("s2", None).await;
    for iid in ["a", "b"] {
        w = env.commit(w, vec![item(iid)]).await.0;
    }
    drop(w);
    let path = env.dir("s2").join(log_name(0));
    let mut bytes = std::fs::read(&path).unwrap();
    let scan = crate::framing::scan(&bytes, 0, 0, 0);
    bytes[scan.frames[1].start + 60] ^= 0x01;
    std::fs::write(&path, &bytes).unwrap();
    let opened = env.reopen("s2").await;
    assert!(matches!(opened.status, LogStatus::Damaged(ref d) if d.offset == scan.frames[1].start as u64), "{:?}", opened.status);
}

fn sized_item(iid: &str, kib: usize) -> Encoded {
    let body = "x".repeat(kib * 1024);
    rec(json!({"k":"item","iid":iid,"role":"user","form":"message","model":true,"visible":true,"refs":[],
        "body":{"inline":{"content":body,"role":"user"}}}))
}

/// The whole recovered state of an open: the state a checkpoint at its end would carry (FORMAT.md §6.2), however reached.
fn state_of(opened: &OpenedLog) -> serde_json::Value {
    serde_json::to_value(opened.fold.checkpoint_state()).expect("state")
}

fn first_ordinal(bytes: &[u8]) -> u64 {
    u64::from_str_radix(std::str::from_utf8(&bytes[..16]).unwrap(), 16).unwrap()
}

/// A payload the test wrote, as a reader hands its record on: what a read of it must return.
fn as_read(payload: &[u8]) -> serde_json::Value {
    serde_json::to_value(serde_json::from_slice::<crate::schema::record::Record>(payload).expect("a record")).expect("record")
}

/// Every record the log of `id` holds, whole and in order, as the projection rebuild reads them: forward from the
/// `session` frame through every file (`read_forward`, 1 MiB windows); and how the read ended.
fn recovered(env: &Env, id: &str) -> (Vec<serde_json::Value>, ForwardEnd) {
    let dir = env.dir(id);
    let mut pos = crate::schema::checkpoint::FramePos { ordinal: first_ordinal_unlaned(&dir).unwrap(), file_no: 0, offset: 0 };
    let mut records = Vec::new();
    loop {
        let read = read_forward_unlaned(&dir, pos, 1 << 20).unwrap();
        records.extend(read.frames.iter().map(|(record, _, _)| serde_json::to_value(record).expect("record")));
        match read.next {
            ForwardEnd::More(next) => pos = next,
            end => return (records, end),
        }
    }
}

/// Whether the reader o1 shipped (vendored, `framing_o1`) opens a newest file of these bytes: it anchors at the newest
/// `checkpoint`/`session` line its reverse scan finds, with none at the file's first frame, and opens only when the frame
/// it anchors at is a committed `checkpoint` or `session` record (o1 `log.rs`: `read_head`, `read_tail`).
fn o1_opens(bytes: &[u8]) -> bool {
    use crate::schema::record::Record;
    let first = std::str::from_utf8(bytes.get(..16).unwrap_or_default()).ok().and_then(|t| u64::from_str_radix(t, 16).ok()).unwrap_or(0);
    let anchor = crate::framing_o1::reverse_scan(bytes, true).unwrap_or(crate::framing_o1::Anchor { start: 0, ordinal: first });
    let scan = crate::framing_o1::scan(bytes, 0, anchor.start, anchor.ordinal);
    scan.frames.first().is_some_and(|f| matches!(serde_json::from_slice::<Record>(f.payload(bytes)), Ok(Record::Checkpoint(_) | Record::Session(_))))
}

impl Env {
    async fn try_reopen(&self, id: &str) -> Result<OpenedLog, String> {
        let (dir, blobs, store) = (self.dir(id), BlobStore::new(&self.data), self.store.clone());
        on_lane(move |l| open_log(l, &dir, &blobs, &store as &dyn LineageIndex).map_err(|e| e.to_string())).await
    }
}

/// What an open and a forward read of a session hold.
#[derive(Debug, Clone, PartialEq)]
struct Seen {
    /// The open's whole state and its status; `None` when the log does not open.
    opened: Option<(serde_json::Value, LogStatus)>,
    /// Every record a forward read returns, and how it ended.
    rows: Vec<serde_json::Value>,
    read: ForwardEnd,
}

/// A session `s1` whose last file is a group file (FORMAT.md §1), `log.000002` after `log.000000`.
struct GroupFile {
    env: Env,
    path: PathBuf,
    bytes: Vec<u8>,
    /// Where the members start: the length of the head frame.
    head_len: usize,
    /// The head's ordinal: its checkpoint's.
    ordinal: u64,
    /// The `checkpoint` record payload the head carries.
    checkpoint: Vec<u8>,
    /// The session with the group file whole: every member.
    whole: Seen,
    /// The session with the group file damaged after its head: exactly what it held before the group.
    none: Seen,
}

impl GroupFile {
    /// Over the group file `bytes` at `path` of `env`'s `s1`, whose records before it are `rows_before` and whose member
    /// records are `members`. The layout is checked from the bytes; the two expected views are built from what the test
    /// wrote, the states from an open of the head alone (checked against the segment's own state) and of the file whole.
    async fn of(env: Env, path: PathBuf, bytes: Vec<u8>, rows_before: Vec<serde_json::Value>, members: Vec<serde_json::Value>) -> GroupFile {
        use crate::schema::frame::*;
        let ordinal = first_ordinal(&bytes);
        let head_len = crate::framing::check_header(&bytes[..HEADER_LEN], ordinal).unwrap().expect("a whole header") + FRAME_OVERHEAD;
        let head = crate::framing::check_frame(&bytes[..head_len], ordinal).expect("the head frame");
        assert!(head.starts_with(GROUP_FILE_HEAD) && head[GROUP_MARKER_LEN] == b' ', "the file starts with a group file head");
        let fields = std::str::from_utf8(&head[..GROUP_MARKER_LEN]).unwrap();
        let named = (u64::from_str_radix(&fields[7..15], 16).unwrap(), u64::from_str_radix(&fields[16..32], 16).unwrap());
        assert_eq!(named, (members.len() as u64, (bytes.len() - head_len) as u64), "the head names its members; nothing follows them");
        let checkpoint = head[GROUP_MARKER_LEN + 1..].to_vec();
        assert!(is_anchor_payload(&checkpoint), "the head carries the checkpoint of the state before the group");
        let scan = crate::framing::scan(&bytes, 0, 0, ordinal);
        assert_eq!(scan.end, ScanEnd::Clean);
        assert!(scan.frames.iter().all(|f| !is_anchor_payload(f.payload(&bytes))), "no frame of a group file is an anchor on its own");

        // Without the group file the segment before it is the newest file: the state before the group, but for the
        // head's own ordinal.
        std::fs::remove_file(&path).unwrap();
        let mut segment = state_of(&env.reopen("s1").await);
        segment["covers_ordinal"] = json!(ordinal + 1);
        let damage = Damage { file_no: 2, offset: 0, ordinal };
        std::fs::write(&path, &bytes[..head_len]).unwrap();
        let before = env.reopen("s1").await;
        assert_eq!((state_of(&before), before.status), (segment, LogStatus::Damaged(damage)), "the head alone: the group is missing");
        std::fs::write(&path, &bytes).unwrap();
        let after = env.reopen("s1").await;
        assert_eq!((after.status, after.fold.rows), (LogStatus::Clean, before.fold.rows + members.len() as u64));
        let mut rows_after = rows_before.clone();
        rows_after.push(as_read(&checkpoint));
        rows_after.extend(members);
        let whole = Seen {
            opened: Some((state_of(&after), LogStatus::Clean)),
            rows: rows_after,
            read: ForwardEnd::Done { file_no: 2, end: bytes.len() as u64, torn: false },
        };
        let none = Seen { opened: Some((state_of(&before), LogStatus::Damaged(damage))), rows: rows_before, read: ForwardEnd::Damaged(damage) };
        GroupFile { env, path, bytes, head_len, ordinal, checkpoint, whole, none }
    }

    /// The session with a group file that has no head: it does not open; a forward read stops at the file.
    fn no_anchor(&self) -> Seen {
        Seen { opened: None, ..self.none.clone() }
    }

    /// The session with the group file replaced by `file`.
    async fn seen_with(&self, file: &[u8]) -> Seen {
        std::fs::write(&self.path, file).unwrap();
        let opened = self.env.try_reopen("s1").await.ok().map(|o| (state_of(&o), o.status));
        let (rows, read) = recovered(&self.env, "s1");
        std::fs::write(&self.path, &self.bytes).unwrap();
        Seen { opened, rows, read }
    }
}

/// A session whose last write is a group file: one item, then `members` big items in one write.
async fn group_file_session(members: usize) -> GroupFile {
    let env = Env::new();
    let w = env.create("s1", None).await;
    let (w, _) = env.commit(w, vec![item("x")]).await;
    let batch: Vec<Encoded> = (0..members).map(|i| big_item(&format!("i{i}"))).collect();
    let member_rows = batch.iter().map(|e| as_read(&e.payload)).collect();
    let (w, ack) = env.append(w, batch).await;
    let ack = ack.unwrap();
    assert!(ack.positions.iter().all(|p| p.file_no == 2), "a group over GROUP_IN_PLACE_MAX is a group file, after a gap");
    let acked: Vec<(u64, u64)> = ack.positions.iter().map(|p| (p.ordinal, p.offset)).collect();
    env.store.project(ack.projection).await.unwrap();
    drop(w);
    assert_eq!(list_logs(&env.dir("s1")).unwrap(), [0, 2]);
    let path = env.dir("s1").join(log_name(2));
    let bytes = std::fs::read(&path).unwrap();
    let rows_before = vec![as_read(&session("s1", None).payload), as_read(&item("x").payload)];
    let g = GroupFile::of(env, path, bytes, rows_before, member_rows).await;
    let scan = crate::framing::scan(&g.bytes, 0, 0, g.ordinal);
    assert_eq!(acked, scan.frames[1..].iter().map(|f| (f.ordinal, f.start as u64)).collect::<Vec<_>>(), "the acknowledged positions are the members' frames");
    g
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_group_file_is_used_only_whole_wherever_a_stale_checkpoint_lies() {
    use crate::schema::frame::*;
    // Members past REVERSE_SCAN_MAX + GROUP_LOOKBACK: every window class lies inside them.
    let g = group_file_session(60).await;
    let head_len = g.head_len;
    let member = (head_len + g.bytes.len()) / 2;
    // A checkpoint line as a segment holds one: a frame of its own with the head's checkpoint record.
    let mut line = Vec::new();
    crate::framing::encode_into(&mut line, g.ordinal, &g.checkpoint);
    let l = line.len();
    let splice = |file: &mut Vec<u8>, q: usize| {
        file[q - 1] = b'\n';
        file[q..q + l].copy_from_slice(&line);
    };
    let w1 = MAX_FRAME_LEN + 1;
    let w2 = REVERSE_SCAN_MAX as usize + 1;
    let lookback = GROUP_LOOKBACK as usize;
    let classes = |size: usize| {
        [
            ("inside the first window", size - 1000 - l),
            ("across the first window's start", size - w1 - l / 2),
            ("between the windows", size - w1 - l - 10),
            ("across the second window's start", size - w2 - l / 2),
            ("before the second window", size - w2 - l - 10),
            ("before the lookback beyond it", size - w2 - lookback - l - 10),
        ]
    };
    assert_eq!(g.seen_with(&g.bytes).await, g.whole, "whole: every member");
    assert_eq!(g.seen_with(&g.bytes[..head_len]).await, g.none, "cut right after the head: the group is missing, not absent");
    let mut head_broken = g.bytes.clone();
    head_broken[CRC_AT] ^= 0x01;
    let mut member_damaged = g.bytes.clone();
    member_damaged[member] ^= 0x01;
    let mut both = head_broken.clone();
    both[member] ^= 0x01;
    let shapes: [(&str, Vec<u8>, Seen); 5] = [
        ("as written", g.bytes.clone(), g.none.clone()),
        ("cut inside the members", g.bytes[..g.bytes.len() - 5000].to_vec(), g.none.clone()),
        ("a member damaged", member_damaged.clone(), g.none.clone()),
        ("the head's checksum broken", head_broken, g.no_anchor()),
        ("the head's checksum broken and a member damaged", both, g.no_anchor()),
    ];
    for (shape, base, want) in &shapes {
        if *shape != "as written" {
            assert_eq!(&g.seen_with(base).await, want, "{shape}");
        }
        for (class, q) in classes(base.len()) {
            assert!(q > head_len, "{shape}, {class}: inside the members");
            let mut file = base.clone();
            splice(&mut file, q);
            assert_eq!(&g.seen_with(&file).await, want, "{shape}, a checkpoint line {class}");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_segment_after_a_group_file_opens_from_its_own_checkpoint() {
    let g = group_file_session(60).await;
    let member = (g.head_len + g.bytes.len()) / 2;
    let mut member_damaged = g.bytes.clone();
    member_damaged[member] ^= 0x01;
    // The next write starts a new segment with a checkpoint.
    let opened = g.env.reopen("s1").await;
    let deps = g.env.deps();
    let w = on_lane(move |l| LogWriter::open(l, opened, deps).unwrap()).await;
    let (w, _) = g.env.commit(w, vec![item("next")]).await;
    drop(w);
    assert_eq!(list_logs(&g.env.dir("s1")).unwrap(), [0, 2, 3]);
    let next = state_of(&g.env.reopen("s1").await);
    let (rows, read) = recovered(&g.env, "s1");
    assert_eq!(rows[..g.whole.rows.len()], g.whole.rows[..], "the group's records, then the segment's");
    assert_eq!(rows.last(), Some(&as_read(&item("next").payload)));
    assert!(matches!(read, ForwardEnd::Done { file_no: 3, torn: false, .. }), "{read:?}");
    std::fs::write(&g.path, &member_damaged).unwrap();
    let opened = g.env.reopen("s1").await;
    assert_eq!((state_of(&opened), opened.status), (next, LogStatus::Clean), "the segment after it opens from its own checkpoint");
    assert_eq!(recovered(&g.env, "s1"), (g.none.rows.clone(), g.none.read), "a forward read stops at the damaged group file: nothing of it, nothing after it");
    let scan = crate::framing::scan(&g.bytes, 0, 0, g.ordinal);
    let damaged = scan.frames.iter().find(|f| f.start <= member && member < f.end()).copied().unwrap();
    let dir = g.env.dir("s1");
    let pos = crate::schema::checkpoint::FramePos { ordinal: damaged.ordinal, file_no: 2, offset: damaged.start as u64 };
    let read = on_lane(move |l| read_frame_at(l, &dir, pos)).await;
    assert!(read.is_err(), "a damaged member fails its positioned read");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_byte_of_a_group_file_recovers_before_or_after_the_group() {
    use sha2::Digest;
    let env = Env::new();
    let w = env.create("s1", None).await;
    let (mut w, _) = env.commit(w, vec![item("x")]).await;
    let log0 = env.dir("s1").join(log_name(0));
    let segment = std::fs::read(&log0).unwrap();
    let closed = on_lane(move |l| {
        let ack = w.close(l).unwrap();
        (w, ack)
    })
    .await;
    drop(closed.0);
    let with_cp = std::fs::read(&log0).unwrap();
    std::fs::write(&log0, &segment).unwrap();
    let cp_frame = &with_cp[segment.len()..];
    let cp_ordinal = first_ordinal(cp_frame);
    let checkpoint = crate::framing::check_frame(cp_frame, cp_ordinal).expect("the closing checkpoint").to_vec();
    let records = [item("a"), item("b"), item("c")];
    let mut members = Vec::new();
    for (i, e) in records.iter().enumerate() {
        crate::framing::encode_into(&mut members, cp_ordinal + 1 + i as u64, &e.payload);
    }
    let digest: String = sha2::Sha256::digest(&members).iter().map(|b| format!("{b:02x}")).collect();
    let mut head = format!("#gfile {:08x} {:016x} {digest} ", records.len(), members.len()).into_bytes();
    head.extend_from_slice(&checkpoint);
    let mut bytes = Vec::new();
    crate::framing::encode_into(&mut bytes, cp_ordinal, &head);
    bytes.extend_from_slice(&members);
    let path = env.dir("s1").join(log_name(2));
    std::fs::write(&path, &bytes).unwrap();
    let rows_before = vec![as_read(&session("s1", None).payload), as_read(&item("x").payload)];
    let g = GroupFile::of(env, path, bytes, rows_before, records.iter().map(|e| as_read(&e.payload)).collect()).await;
    let len = g.bytes.len();
    let want = |k: usize| if k < g.head_len { g.no_anchor() } else { g.none.clone() };
    for k in 0..=len {
        let mut zeroed = g.bytes.clone();
        zeroed[k..].fill(0);
        for (what, file) in [("cut at", &g.bytes[..k]), ("zero from", &zeroed[..])] {
            let want = if k == len { g.whole.clone() } else { want(k) };
            assert_eq!(g.seen_with(file).await, want, "{what} {k}");
            assert!(!o1_opens(file), "{what} {k}: the old reader opens no group file");
        }
    }
    for k in 0..len {
        let mut changed = g.bytes.clone();
        changed[k] ^= 0x01;
        assert_eq!(g.seen_with(&changed).await, want(k), "byte {k} changed");
        assert!(!o1_opens(&changed), "byte {k} changed: the old reader opens no group file");
    }
}

/// The kind of a file is its name's (FORMAT.md §1): a number after a gap is a group file. No writer path leaves a gap
/// before a segment; a segment found after one (a file removed from outside) is not read as a segment and not taken for
/// a group: the log does not open and a forward read returns nothing of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_segment_after_a_gap_is_damage_not_a_group() {
    let env = Env::new();
    let w = env.create("s1", None).await;
    let (mut w, _) = env.commit(w, vec![item("x")]).await;
    let log0 = env.dir("s1").join(log_name(0));
    let segment = std::fs::read(&log0).unwrap();
    let closed = on_lane(move |l| {
        let ack = w.close(l).unwrap();
        (w, ack)
    })
    .await;
    drop(closed.0);
    let with_cp = std::fs::read(&log0).unwrap();
    std::fs::write(&log0, &segment).unwrap();
    // A well-formed segment (a checkpoint, then a record) under the number after a gap.
    let mut rotated = with_cp[segment.len()..].to_vec();
    let ordinal = first_ordinal(&rotated);
    crate::framing::encode_into(&mut rotated, ordinal + 1, &item("y").payload);
    assert!(o1_opens(&rotated), "a segment by its bytes");
    std::fs::write(env.dir("s1").join(log_name(2)), &rotated).unwrap();
    assert!(env.try_reopen("s1").await.is_err(), "no group file head: no anchor");
    let rows_before = vec![as_read(&session("s1", None).payload), as_read(&item("x").payload)];
    assert_eq!(recovered(&env, "s1"), (rows_before, ForwardEnd::Damaged(Damage { file_no: 2, offset: 0, ordinal })));
}

/// `session.repair` of a damaged group file (FORMAT.md §3.4, §3.6) moves the file whole to quarantine, wherever in it
/// the damage is: the session then opens clean with exactly what it held before the group, and its next write goes on
/// from the segment.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn repairing_a_damaged_group_file_moves_it_whole() {
    let g = group_file_session(11).await;
    let mut damaged = g.bytes.clone();
    damaged[(g.head_len + g.bytes.len()) / 2] ^= 0x01;
    std::fs::write(&g.path, &damaged).unwrap();
    let opened = g.env.reopen("s1").await;
    let LogStatus::Damaged(damage) = opened.status else { panic!("{:?}", opened.status) };
    let data = g.env.data.clone();
    let quarantine = on_lane(move |l| repair_damage(l, &data, "s1", damage).unwrap()).await;
    assert_eq!(std::fs::read(quarantine.join(log_name(2))).unwrap(), damaged, "the whole file, as it was");
    assert_eq!(list_logs(&g.env.dir("s1")).unwrap(), [0]);
    let opened = g.env.reopen("s1").await;
    // The state before the group, without the head's own ordinal.
    let mut before = g.none.opened.clone().expect("opened").0;
    before["covers_ordinal"] = json!(g.ordinal);
    assert_eq!((state_of(&opened), opened.status), (before, LogStatus::Clean));
    let (rows, read) = recovered(&g.env, "s1");
    assert_eq!(rows, g.none.rows);
    assert!(matches!(read, ForwardEnd::Done { file_no: 0, torn: false, .. }), "{read:?}");
    let deps = g.env.deps();
    let w = on_lane(move |l| LogWriter::open(l, opened, deps).unwrap()).await;
    let (w, ordinals) = g.env.commit(w, vec![item("next")]).await;
    drop(w);
    assert_eq!((ordinals, list_logs(&g.env.dir("s1")).unwrap()), (vec![g.ordinal], vec![0]));
}

/// A place damaged again after its repair is repaired into a folder of its own (FORMAT.md §3.4): the next group file takes
/// the number the moved one had, so its damage is reported at the same place; the first repair's file and reason stay
/// byte for byte what they were.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_repair_of_the_same_place_keeps_the_first_repairs_evidence() {
    let reason = crate::schema::migration::REASON_FILE;
    let g = group_file_session(11).await;
    let at = (g.head_len + g.bytes.len()) / 2;
    let mut first = g.bytes.clone();
    first[at] ^= 0x01;
    std::fs::write(&g.path, &first).unwrap();
    let opened = g.env.reopen("s1").await;
    let LogStatus::Damaged(damage) = opened.status else { panic!("{:?}", opened.status) };
    let place = (damage.file_no, damage.offset);
    let data = g.env.data.clone();
    let first_dir = on_lane(move |l| repair_damage(l, &data, "s1", damage).unwrap()).await;
    let first_reason = std::fs::read(first_dir.join(reason)).unwrap();

    let opened = g.env.reopen("s1").await;
    let deps = g.env.deps();
    let w = on_lane(move |l| LogWriter::open(l, opened, deps).unwrap()).await;
    let batch: Vec<Encoded> = (0..11).map(|i| big_item(&format!("i{i}"))).collect();
    let (w, ack) = g.env.append(w, batch).await;
    g.env.store.project(ack.unwrap().projection).await.unwrap();
    drop(w);
    assert_eq!(list_logs(&g.env.dir("s1")).unwrap(), [0, 2], "the next group file takes the moved file's number");
    let mut second = std::fs::read(&g.path).unwrap();
    second[at] ^= 0x02;
    assert_ne!(second, first, "the two damaged files differ");
    std::fs::write(&g.path, &second).unwrap();
    let opened = g.env.reopen("s1").await;
    let LogStatus::Damaged(damage) = opened.status else { panic!("{:?}", opened.status) };
    assert_eq!((damage.file_no, damage.offset), place, "the same place is damaged again");
    let data = g.env.data.clone();
    let second_dir = on_lane(move |l| repair_damage(l, &data, "s1", damage).unwrap()).await;

    assert_ne!(second_dir, first_dir, "a folder of its own");
    assert_eq!(std::fs::read(first_dir.join(log_name(2))).unwrap(), first, "the first repair's file, as it was");
    assert_eq!(std::fs::read(first_dir.join(reason)).unwrap(), first_reason, "the first repair's reason, as it was");
    assert_eq!(std::fs::read(second_dir.join(log_name(2))).unwrap(), second, "the second repair's file");
    assert_eq!(list_logs(&g.env.dir("s1")).unwrap(), [0]);
}

/// Open cost (FORMAT.md §6.3): a log ending in a group file reads it once (in chunks); the next write starts a new
/// segment, also after the writer was reopened, so the open after a small tail reads the window and lookback only; a long
/// file of small writes reads the window only.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_open_reads_the_last_group_once_and_otherwise_the_window() {
    use crate::schema::frame::*;
    let g = group_file_session(30).await;
    let group = (g.bytes.len() - g.head_len) as u64;
    let window = MAX_FRAME_LEN as u64 + 1 + GROUP_LOOKBACK + 4096;
    let opened = g.env.reopen("s1").await;
    assert_eq!((opened.status, opened.fold.rows), (LogStatus::Clean, 31));
    assert!(opened.bytes_read >= group && opened.bytes_read <= g.bytes.len() as u64 + 4096, "the group once: {} of {}", opened.bytes_read, g.bytes.len());

    // A small tail through a reopened writer: a new segment, the window only.
    let deps = g.env.deps();
    let w = on_lane(move |l| LogWriter::open(l, opened, deps).unwrap()).await;
    let (w, _) = g.env.commit(w, vec![item("next")]).await;
    drop(w);
    let opened = g.env.reopen("s1").await;
    assert_eq!((opened.status, opened.fold.rows, opened.newest_file_no), (LogStatus::Clean, 32, 3));
    assert!(opened.bytes_read <= window && opened.bytes_read < group, "{}", opened.bytes_read);

    // A long file of small writes.
    let env = Env::new();
    let mut w = env.create("s2", None).await;
    for n in 0..50 {
        w = env.commit(w, (0..3).map(|i| sized_item(&format!("i{n}.{i}"), 100)).collect()).await.0;
    }
    drop(w);
    let size = std::fs::metadata(env.dir("s2").join(log_name(0))).unwrap().len();
    let opened = env.reopen("s2").await;
    assert_eq!((opened.status, opened.fold.rows), (LogStatus::Clean, 150));
    assert!(size > REVERSE_SCAN_MAX + window, "{size}");
    assert!(opened.bytes_read <= REVERSE_SCAN_MAX + window, "{} of {size}", opened.bytes_read);
}

/// The open starts from the newest anchor of the newest file however far from its end it lies within the bound: the header
/// changed before and after that anchor reads as written.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_header_reads_as_written_from_an_anchor_far_from_the_end() {
    use crate::schema::frame::*;
    let env = Env::new();
    let mut w = env.create("s1", None).await;
    let meta = |n: usize| rec(json!({"k":"meta","change":{"inline":{"set":{"step":n},"unset":[]}}}));
    let mut n = 0;
    loop {
        w = env.commit(w, vec![sized_item(&format!("i{n}"), 100), meta(n)]).await.0;
        n += 1;
        let bytes = std::fs::read(env.dir("s1").join(log_name(0))).unwrap();
        let scan = crate::framing::scan(&bytes, 0, 0, first_ordinal(&bytes));
        let newest = scan.frames.iter().filter(|frame| is_anchor_payload(frame.payload(&bytes))).map(|frame| frame.start).last().expect("the session frame");
        // Past a checkpoint, and further from the end than two of the reverse scan's first windows.
        if newest > 0 && bytes.len() - newest > 2 * (MAX_FRAME_LEN + 1) {
            break;
        }
    }
    drop(w);
    let opened = env.reopen("s1").await;
    let mut header = serde_json::Map::new();
    header.insert("title".into(), json!("t"));
    header.insert("step".into(), json!(n - 1));
    assert_eq!((opened.status, opened.fold.rows, opened.fold.header.to_map()), (LogStatus::Clean, n as u64, header));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_old_reader_never_misreads_a_log_with_groups() {
    use crate::schema::frame::*;
    let big = |n: usize| (0..n).map(|i| big_item(&format!("p{i}"))).collect::<Vec<_>>();
    let layouts: Vec<(&str, Vec<Vec<Encoded>>, &[u32])> = vec![
        ("a group first", vec![vec![item("a"), item("b")]], &[0]),
        ("a group between single records", vec![vec![item("a")], vec![item("b"), item("c"), item("d")], vec![item("e")]], &[0]),
        ("two groups back to back", vec![vec![item("a"), item("b")], vec![item("c"), item("d")]], &[0]),
        (
            "a group, a large in-place group with a leading checkpoint, a group",
            vec![vec![item("a"), item("b")], big(6), vec![item("c"), item("d")], vec![item("e"), item("f")]],
            &[0],
        ),
        ("a group file last", vec![vec![item("a")], big(11)], &[0, 2]),
        ("a group file, then a segment with an in-place group", vec![vec![item("a")], big(11), vec![item("c"), item("d")], vec![item("e")]], &[0, 2, 3]),
        ("two group files back to back", vec![big(11), big(11)], &[0, 2, 4]),
    ];
    for (layout, writes, want_files) in layouts {
        let env = Env::new();
        let mut w = env.create("s1", None).await;
        for batch in writes {
            w = env.commit(w, batch).await.0;
        }
        drop(w);
        let files = list_logs(&env.dir("s1")).unwrap();
        assert_eq!(files, want_files, "{layout}");
        let mut met = 0;
        for &file_no in &files {
            let path = env.dir("s1").join(log_name(file_no));
            let bytes = std::fs::read(&path).unwrap();
            let group_file = is_group_file(&files, file_no);
            let what = format!("{layout}, log {file_no}{}", if group_file { " (group file)" } else { "" });
            let first = first_ordinal(&bytes);
            let new = crate::framing::scan(&bytes, 0, 0, first);
            assert_eq!(new.end, ScanEnd::Clean, "{what}");
            if group_file {
                assert_eq!(crate::framing_o1::reverse_scan(&bytes, true), None, "{what}: no line of it is an anchor");
                assert!(!o1_opens(&bytes), "{what}: the old reader does not open it");
                met += 1;
            } else {
                assert!(o1_opens(&bytes), "{what}: a segment opens from its newest anchor");
                let anchors = [Some(crate::framing_o1::Anchor { start: 0, ordinal: first }), crate::framing_o1::reverse_scan(&bytes, true)];
                for anchor in anchors.into_iter().flatten() {
                    let old = crate::framing_o1::scan(&bytes, 0, anchor.start, anchor.ordinal);
                    let new_from: Vec<(u64, usize)> = new.frames.iter().filter(|f| f.start >= anchor.start).map(|f| (f.ordinal, f.start)).collect();
                    let old_frames: Vec<(u64, usize)> = old.frames.iter().map(|f| (f.ordinal, f.start)).collect();
                    match old.frames.iter().position(|f| f.payload(&bytes).starts_with(GROUP_MARKER)) {
                        None => assert_eq!((old_frames, &old.end), (new_from, &ScanEnd::Clean), "{what} from {anchor:?}"),
                        Some(at) => {
                            met += 1;
                            assert_eq!(at, old.frames.len() - 1, "{what}: the old reader stops at its first marker");
                            assert_eq!(old_frames[..at], new_from[..at], "{what}: the same frames before it");
                            assert!(
                                matches!(old.end, ScanEnd::Corrupt { cause: CorruptCause::Ordinal, .. }),
                                "{what}: damage, nothing to truncate: {:?}",
                                old.end
                            );
                            assert!(
                                serde_json::from_slice::<crate::schema::record::Record>(old.frames[at].payload(&bytes)).is_err(),
                                "{what}: the marker is no record"
                            );
                        }
                    }
                }
            }
            for frame in &new.frames {
                let line = &bytes[frame.start..frame.end()];
                assert_eq!(
                    crate::framing_o1::check_frame(line, frame.ordinal).ok(),
                    crate::framing::check_frame(line, frame.ordinal).ok(),
                    "{what}: a positioned read"
                );
            }
        }
        assert!(met > 0, "{layout}: the old reader met a group");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn migration_projection_matches_the_logs() {
    let env = Env::new();
    let base = env.create("b0", None).await;
    let rewind = rec(json!({"k":"rewind","to_ordinal":2,"reason":"edit"}));
    let (base, _) = env.commit(base, vec![item("b1"), item("b2"), rewind, item("b3")]).await;
    drop(base);
    let child = env.create("c0", Some(("b0", 3))).await;
    let (child, _) = env.commit(child, vec![big_item("c1")]).await;
    drop(child);
    let db = env.data.join("migrated.sqlite");
    let ids = vec!["b0".to_owned(), "c0".to_owned()];
    project_index(&env.data, &db, &ids).unwrap();
    assert!(!env.data.join("migrated.sqlite-wal").exists());
    let conn = rusqlite::Connection::open(&db).unwrap();
    for (id, rows) in [("b0", 2), ("c0", 1)] {
        let (count, offset, dirty): (i64, i64, i64) =
            conn.query_row("SELECT row_count, projected_offset, dirty FROM sessions WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
        let size = std::fs::metadata(env.dir(id).join(log_name(0))).unwrap().len() as i64;
        assert_eq!((count, offset, dirty), (rows, size, 0), "{id}");
    }
    let live: i64 = conn.query_row("SELECT count(*) FROM history WHERE session = 'b0' AND superseded_rev IS NULL", [], |r| r.get(0)).unwrap();
    assert_eq!(live, 2);
}

#[test]
fn prompt_keys_match_the_vectors() {
    let doc: serde_json::Value = serde_json::from_str(include_str!("schema/vectors/prompts.json")).unwrap();
    for case in doc["keys"].as_array().unwrap() {
        let text = case["text"].as_str().unwrap();
        assert_eq!(crate::title::prompt_history_key(text), case["key"].as_str().unwrap(), "{text:?}");
    }
}

fn user(iid: &str, text: &str) -> Encoded {
    rec(json!({"k":"item","iid":iid,"role":"user","form":"message","model":true,"visible":true,"prompt":{"inline":text},
        "refs":[],"body":{"inline":{"content":text,"role":"user"}}}))
}

fn answer(iid: &str) -> Encoded {
    rec(json!({"k":"item","iid":iid,"role":"assistant","form":"message","model":true,"visible":true,"refs":[],
        "body":{"inline":{"content":iid,"role":"assistant"}}}))
}

async fn prompts(env: &Env, session: &str) -> Vec<String> {
    lineage_prompts(env, lineage(&[(session, None)]), None).await
}

async fn lineage_prompts(env: &Env, levels: Vec<LineageLevel>, cut: Option<u64>) -> Vec<String> {
    let store = env.store.clone();
    tokens().interactive_io.submit(&CancellationToken::new(), move |l| store.prompts_on_lane(l, &levels, cut).unwrap()).unwrap().await.unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn prompt_history_is_deduped_newest_first_and_follows_rewinds() {
    let env = Env::new();
    let w = env.create("s1", None).await;
    let (w, ords) = env.commit(w, vec![user("u1", "first"), user("u2", " second  prompt "), answer("a"), user("u3", "first\n")]).await;
    assert_eq!(prompts(&env, "s1").await, ["first", "second  prompt"]);
    // Rewinding past the newest "first" falls back to its older occurrence.
    let rewind = rec(json!({"k":"rewind","to_ordinal":ords[3],"reason":"edit"}));
    let (w, _) = env.commit(w, vec![rewind]).await;
    assert_eq!(prompts(&env, "s1").await, ["second  prompt", "first"]);
    let clear = rec(json!({"k":"rewind","to_ordinal":1,"reason":"clear"}));
    let (w, _) = env.commit(w, vec![clear]).await;
    assert!(prompts(&env, "s1").await.is_empty());
    // At most 50, the newest.
    let batch = (0..60).map(|i| user(&format!("p{i}"), &format!("prompt {i}"))).collect();
    let (_w, _) = env.commit(w, batch).await;
    let list = prompts(&env, "s1").await;
    assert_eq!((list.len(), list[0].as_str(), list[49].as_str()), (50, "prompt 59", "prompt 10"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fork_prompts_continue_with_the_base_below_the_cut() {
    let env = Env::new();
    let base = env.create("b0", None).await;
    // Ordinals 1..=4; the fork continues after 3.
    let (base, _) = env.commit(base, vec![user("b1", "one"), user("b2", "two"), user("b3", "three"), user("b4", "four")]).await;
    // A later rewind in the base does not reach the fork.
    let rewind = rec(json!({"k":"rewind","to_ordinal":2,"reason":"edit"}));
    let (_base, _) = env.commit(base, vec![rewind]).await;
    let child = env.create("c0", Some(("b0", 4))).await;
    let (child, _) = env.commit(child, vec![user("c1", "two"), user("c2", "own")]).await;
    let levels = lineage(&[("c0", None), ("b0", Some(4))]);
    assert_eq!(lineage_prompts(&env, levels.clone(), None).await, ["own", "two", "three", "one"]);
    // Rewound into the base: only base prompts below the cut remain.
    let rewind = rec(json!({"k":"rewind","to_ordinal":2,"reason":"edit"}));
    let (child, _) = env.commit(child, vec![rewind]).await;
    assert_eq!(lineage_prompts(&env, levels, child.fold().base_cut).await, ["one"]);
}

#[test]
fn every_interactive_query_is_index_backed() {
    let dir = tempfile::tempdir().unwrap();
    let conn = rusqlite::Connection::open(dir.path().join("i.sqlite")).unwrap();
    conn.execute_batch(crate::schema::sql::INDEX_DDL).unwrap();
    conn.execute_batch(crate::sqlite::WITHHELD_DDL).unwrap();
    let plan = |sql: &str| -> Vec<String> {
        let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
        let n = stmt.parameter_count();
        let args: Vec<rusqlite::types::Value> = (0..n).map(|_| rusqlite::types::Value::Integer(1)).collect();
        stmt.query_map(rusqlite::params_from_iter(args), |r| r.get::<_, String>(3)).unwrap().collect::<Result<_, _>>().unwrap()
    };
    let check = |name: &str, sql: &str, allow_sort: bool| {
        let steps = plan(sql);
        for s in &steps {
            let scan = s.starts_with("SCAN") && !s.contains("VIRTUAL TABLE");
            let sort = s.contains("TEMP B-TREE");
            assert!(!scan && (allow_sort || !sort), "{name}: {steps:?}");
        }
    };
    for (name, sql, trigram) in [
        ("search empty first", crate::sqlite::SEARCH_EMPTY_FIRST_SQL, false),
        ("search empty after", crate::sqlite::SEARCH_EMPTY_AFTER_SQL, false),
        ("search short first", crate::sqlite::SEARCH_SHORT_FIRST_SQL, false),
        ("search short after partition", crate::sqlite::SEARCH_SHORT_AFTER_PARTITION_SQL, false),
        ("search short archived", crate::sqlite::SEARCH_SHORT_ARCHIVED_SQL, false),
        ("search trigram first", crate::sqlite::SEARCH_TRIGRAM_FIRST_SQL, true),
        ("search trigram after", crate::sqlite::SEARCH_TRIGRAM_AFTER_SQL, true),
        ("lead scan first", crate::sqlite::lead::SCAN_FIRST_SQL, false),
        ("lead scan after", crate::sqlite::lead::SCAN_AFTER_SQL, false),
        ("list first", crate::sqlite::listing::LIST_FIRST_SQL, false),
        ("list after", crate::sqlite::listing::LIST_AFTER_SQL, false),
    ] {
        check(name, sql, trigram);
    }
    check("page", crate::sqlite::PAGE_SQL, false);
    check("page after", crate::sqlite::PAGE_AFTER_SQL, false);
    check("boundaries", crate::sqlite::BOUNDARIES_SQL, false);
    check("boundaries newest first", crate::sqlite::BOUNDARIES_NEWEST_SQL, false);
    check("boundary named", crate::sqlite::BOUNDARY_NAMED_SQL, false);
    check("live rows", crate::sqlite::LIVE_ROWS_SQL, false);
    check("previous compaction", crate::sqlite::LIVE_COMPACTION_SQL, false);
    check("projected", crate::sqlite::PROJECTED_SQL, false);
    check("thread op", crate::sqlite::THREAD_OP_SQL, false);
    check("prompt history", crate::sqlite::PROMPTS_SQL, false);
    check("base prompts", crate::sqlite::BASE_PROMPTS_SQL, false);
    check("prompt refresh", crate::sqlite::PROMPT_NEWEST_SQL, false);
    check("context start", crate::context::CONTEXT_START_SQL, false);
    check("context base start", crate::context::CONTEXT_BASE_START_SQL, false);
    check("context rows", crate::context::CONTEXT_LIVE_SQL, false);
    check("context base rows", crate::context::CONTEXT_BASE_SQL, false);
    check("context base row", crate::context::CONTEXT_BASE_ROW_SQL, false);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn write_fault_rolls_back_and_is_not_applied() {
    let env = Env::new();
    let w = env.create("s1", None).await;
    let path = env.dir("s1").join(log_name(0));
    let len = std::fs::metadata(&path).unwrap().len();
    env.io.0.lock().unwrap().write = 1;
    let (w, r) = env.append(w, vec![item("a")]).await;
    assert!(matches!(r, Err(AppendError::BarrierFailed(_))));
    assert_eq!(*w.state(), WriterState::Clean { end: len });
    let (_w, ords) = env.commit(w, vec![item("a")]).await;
    assert_eq!(ords, vec![1]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn second_fault_is_indeterminate_until_rollback_succeeds() {
    let env = Env::new();
    let w = env.create("s1", None).await;
    let path = env.dir("s1").join(log_name(0));
    let len = std::fs::metadata(&path).unwrap().len();
    // A reader holds the file open across the rollback's truncate (Windows sharing).
    let _reader = std::fs::File::open(&path).unwrap();
    {
        let mut f = env.io.0.lock().unwrap();
        f.sync = 1;
        f.truncate = 2;
    }
    let (w, r) = env.append(w, vec![item("a")]).await;
    assert!(matches!(r, Err(AppendError::Indeterminate(_))));
    assert_eq!(r.as_ref().unwrap_err().outcome(), Outcome::Unknown);
    assert!(matches!(w.state(), WriterState::PendingRollback { target, second: true, .. } if *target == len));
    let (w, r) = env.append(w, vec![item("b")]).await;
    assert!(matches!(r, Err(AppendError::Refused(_))));
    let (w, ords) = env.commit(w, vec![item("b")]).await;
    assert_eq!(ords, vec![1]);
    drop(w);
    let opened = env.reopen("s1").await;
    assert_eq!((opened.status, opened.fold.rows), (LogStatus::Clean, 1));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn torn_tail_is_truncated_at_open_for_append() {
    let env = Env::new();
    let w = env.create("s1", None).await;
    let (w, _) = env.commit(w, vec![item("a")]).await;
    drop(w);
    let path = env.dir("s1").join(log_name(0));
    let good = std::fs::metadata(&path).unwrap().len();
    let mut bytes = std::fs::read(&path).unwrap();
    // A frame cut short by a crash: its declared length runs past end of file.
    let mut frame = Vec::new();
    crate::framing::encode_into(&mut frame, 2, &item("b").payload);
    bytes.extend_from_slice(&frame[..frame.len() / 2]);
    std::fs::write(&path, &bytes).unwrap();
    let opened = env.reopen("s1").await;
    assert_eq!(opened.status, LogStatus::Torn { offset: good });
    let deps = env.deps();
    let w = on_lane(move |l| LogWriter::open(l, opened, deps).unwrap()).await;
    assert_eq!(*w.state(), WriterState::Clean { end: good });
    assert_eq!(std::fs::metadata(&path).unwrap().len(), good);
}

/// A log whose torn tail its writer's open cut off and whose next frame grew it back to the length it had is the same
/// files at the same lengths, and another version (`log_epoch`): what a reader folded from it before is not kept. An
/// open that only reads leaves the version.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_log_truncated_and_grown_back_to_its_length_is_another_version() {
    use crate::log_epoch::settled;
    let id = "epoch-truncated-and-grown-back";
    let env = Env::new();
    let w = env.create(id, None).await;
    let (w, _) = env.commit(w, vec![item("a")]).await;
    drop(w);
    let path = env.dir(id).join(log_name(0));
    let good = std::fs::metadata(&path).unwrap().len();
    // The frame the next append writes, and a longer one cut to its length: a tail torn exactly as long.
    let mut next = Vec::new();
    crate::framing::encode_into(&mut next, 2, &item("c").payload);
    let mut longer = Vec::new();
    crate::framing::encode_into(&mut longer, 2, &item("a-longer-item-id").payload);
    assert!(longer.len() > next.len());
    let mut bytes = std::fs::read(&path).unwrap();
    bytes.extend_from_slice(&longer[..next.len()]);
    std::fs::write(&path, &bytes).unwrap();
    let torn = std::fs::metadata(&path).unwrap().len();

    let read = settled(id).expect("nothing writes the log");
    let opened = env.reopen(id).await;
    assert_eq!(opened.status, LogStatus::Torn { offset: good });
    assert_eq!(settled(id), Some(read), "an open that only reads");

    let deps = env.deps();
    let w = on_lane(move |l| LogWriter::open(l, opened, deps).unwrap()).await;
    let truncated = settled(id).expect("nothing writes the log");
    assert_ne!(truncated, read, "the writer's open cut the tail off");
    let (_w, _) = env.commit(w, vec![item("c")]).await;
    assert_eq!(std::fs::metadata(&path).unwrap().len(), torn, "grown back to the length it had");
    let grown = settled(id).expect("nothing writes the log");
    assert!(grown != read && grown != truncated);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn large_projection_spans_bounded_transactions() {
    let env = Env::new();
    let w = env.create("s1", None).await;
    let batch: Vec<Encoded> = (0..(APPEND_ROWS * 3)).map(|i| item(&format!("i{i}"))).collect();
    let (_w, ords) = env.commit(w, batch).await;
    let n = ords.len() as u64;
    assert_eq!(env.store.live_rows("s1", 0, n + 1).unwrap(), (n, n));
    assert_eq!(env.store.projected("s1").await.unwrap().unwrap().ordinal, n + 1);
}

/// A process that ends right after a barrier is acked never projects it (the projection runs
/// behind the ack): the next open projects every acked frame of a session still marked dirty,
/// so the rows a crash interrupted (a prompt whose turn never ran) are read again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn boot_projects_the_frames_a_crash_left_unprojected() {
    let env = Env::new();
    let w = env.create("s1", None).await;
    let (w, _) = env.commit(w, vec![item("a")]).await;
    // Acked on disk, its projection lost with the process.
    let (_w, acked) = env.append(w, vec![item("b"), item("c")]).await;
    let end = acked.unwrap().positions.last().unwrap().ordinal + 1;
    let (rows, _) = env.store.history_page(lineage(&[("s1", None)]), None, None, 10).await.unwrap();
    assert_eq!(iids(&rows), ["a"]);
    let reopened = open_index(&env.data).unwrap();
    let (rows, _) = reopened.history_page(lineage(&[("s1", None)]), None, None, 10).await.unwrap();
    assert_eq!(iids(&rows), ["c", "b", "a"]);
    assert_eq!(reopened.projected("s1").await.unwrap().unwrap().ordinal, end);
    // Its writer ends first: the step it takes after the repair holds the write lock the next open's repair takes.
    reopened.close();
    // A session whose index holds its whole log is left as it is.
    let again = open_index(&env.data).unwrap();
    let (rows, _) = again.history_page(lineage(&[("s1", None)]), None, None, 10).await.unwrap();
    assert_eq!(iids(&rows), ["c", "b", "a"]);
}

/// Every column of every `sessions` row of the index under `data`, in id order.
fn session_rows(data: &Path) -> Vec<Vec<rusqlite::types::Value>> {
    let conn = rusqlite::Connection::open(data.join(INDEX_FILE)).unwrap();
    let mut stmt = conn.prepare("SELECT * FROM sessions ORDER BY id").unwrap();
    let width = stmt.column_count();
    stmt.query_map([], |r| (0..width).map(|i| r.get(i)).collect()).unwrap().collect::<Result<_, _>>().unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn catalog_upsert_keeps_sid_and_searches_folds() {
    let env = Env::new();
    let db = env.data.join(INDEX_FILE);
    let mut h = head("s_A", "task", "Ünïcode Spec Review");
    h.header.insert("cwd".into(), "C:\\Work\\Repo".into());
    env.store.upsert(h.clone(), DirtyMark::Set).await.unwrap();
    let sid = |db: &Path| -> i64 { rusqlite::Connection::open(db).unwrap().query_row("SELECT sid FROM sessions WHERE id='s_A'", [], |r| r.get(0)).unwrap() };
    let first = sid(&db);
    let summary = |env: &Env| {
        let store = env.store.clone();
        async move { store.summary("s_A").await.unwrap().unwrap() }
    };
    let before = summary(&env).await;
    h.header.insert("title".into(), "Changed title".into());
    env.store.upsert(h.clone(), DirtyMark::Clear).await.unwrap();
    assert_eq!(sid(&db), first);
    assert!(env.store.dirty_sessions().await.unwrap().is_empty());
    env.store.upsert(head("s_B", "chat", "Title"), DirtyMark::Set).await.unwrap();
    let hit = |q: &'static str| {
        let store = env.store.clone();
        async move { store.search(q, 50, None).await.unwrap() }
    };
    let after = summary(&env).await;
    assert_ne!(before, after);
    assert_eq!(hit("changed").await, std::slice::from_ref(&after));
    assert_eq!(hit("wo").await, std::slice::from_ref(&after));
    assert!(hit("ünïcode spec").await.is_empty(), "the old title fold was replaced");
    assert_eq!(hit("").await, std::slice::from_ref(&after), "chat rows are not searchable");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn placeholder_titles_refold_on_language_change() {
    let env = Env::new();
    env.store.upsert(head("s1", "task", "[Video #1]"), DirtyMark::Set).await.unwrap();
    assert_eq!(env.store.search("video", 50, None).await.unwrap().len(), 1);
    let summary = env.store.summary("s1").await.unwrap().unwrap();
    let ko = PlaceholderLabels { image: "이미지".into(), video: "영상".into(), file: "파일".into() };
    env.store.set_placeholder_labels(ko).await.unwrap();
    // The refold step runs right after the transaction that stored the labels, so the
    // next append transaction is ordered after it.
    env.store.mark_dirty("s1", LOG_ID, new_activation()).await.unwrap();
    assert_eq!(env.store.search("영상", 50, None).await.unwrap(), [summary]);
    let title_fold: String =
        rusqlite::Connection::open(env.data.join(INDEX_FILE)).unwrap().query_row("SELECT title_fold FROM sessions WHERE id = 's1'", [], |r| r.get(0)).unwrap();
    assert_eq!(title_fold, "영상");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn compaction_keeps_history_marks_dropped_rows_and_places_the_divider() {
    let env = Env::new();
    let w = env.create("s1", None).await;
    let (w, _) = env.commit(w, vec![user("a", "one"), user("b", "two"), user("c", "three"), user("d", "four")]).await;
    // The compaction keeps c and d and adds a summary (ordinal 5); e follows (6).
    let compacted = rec(json!({"k":"compacted","cid":"k1","at":1792567960000_i64,
        "dropped":{"messageIds":["a","b"],"callIds":["call1"]},
        "replacement":{"inline":[
        {"iid":"sum","body":{"role":"user","content":"summary"}},
        {"iid":"c","body":{"role":"user","content":"three"}},
        {"iid":"d","body":{"role":"user","content":"four"}}]}}));
    let (w, _) = env.commit(w, vec![compacted, user("e", "five")]).await;
    let page = |env: &Env| {
        let store = env.store.clone();
        async move { store.history_page(lineage(&[("s1", None)]), None, None, 10).await.unwrap().0 }
    };
    let rows = page(&env).await;
    let marks: Vec<(String, bool)> = rows.iter().map(|r| (r.iid.clone(), r.archived)).collect();
    assert_eq!(marks, [("e".into(), false), ("d".into(), false), ("c".into(), false), ("b".into(), true), ("a".into(), true)]);
    let copies: Vec<Vec<(u64, u32)>> = rows.iter().map(|r| r.kept.iter().map(|k| (k.compaction.ordinal, k.idx)).collect()).collect();
    assert_eq!(copies, [vec![], vec![(5, 2)], vec![(5, 1)], vec![], vec![]], "the rewritten copies of d and c");
    let dividers = env.store.dividers(lineage(&[("s1", None)]), None, 0, 0, u64::MAX).await.unwrap();
    // The divider is where the compaction happened (its own record), not before the oldest row it kept.
    assert_eq!(dividers.iter().map(|d| (d.cid.as_str(), d.boundary, d.pos.ordinal)).collect::<Vec<_>>(), [("k1", 5, 5)]);
    assert_eq!(dividers[0].at, Some(1792567960000));
    // Rewinding before the compaction removes both the divider and the marks.
    let (_w, _) = env.commit(w, vec![rec(json!({"k":"rewind","to_ordinal":5,"reason":"edit"}))]).await;
    assert!(env.store.dividers(lineage(&[("s1", None)]), None, 0, 0, u64::MAX).await.unwrap().is_empty());
    assert!(page(&env).await.iter().all(|r| !r.archived));
}

/// A compaction names a message by its message id (`meta.transcript.messageId`), which is not the id of the row a core wrote
/// it as: that row is archived too, and a row naming no message id is matched by its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_compaction_archives_a_row_by_the_message_id_it_names() {
    let env = Env::new();
    let w = env.create("s1", None).await;
    let core_written = message("itm1", json!({"role":"user","content":"five","meta":{"transcript":{"messageId":"msg_1"}}}));
    let (w, _) = env.commit(w, vec![user("a", "one"), user("b", "two"), user("c", "three"), core_written]).await;
    let compacted = rec(json!({"k":"compacted","cid":"k1","at":1792567960000_i64,
        "dropped":{"messageIds":["a","msg_1"],"callIds":[]},
        "replacement":{"inline":[{"iid":"sum","body":{"role":"user","content":"summary"}},{"iid":"b","body":{"role":"user","content":"two"}},{"iid":"c","body":{"role":"user","content":"three"}}]}}));
    let (_w, _) = env.commit(w, vec![compacted, user("d", "four")]).await;
    let rows = env.store.history_page(lineage(&[("s1", None)]), None, None, 10).await.unwrap().0;
    let marks: Vec<(String, bool)> = rows.iter().map(|r| (r.iid.clone(), r.archived)).collect();
    assert_eq!(marks, [("d".into(), false), ("itm1".into(), true), ("c".into(), false), ("b".into(), false), ("a".into(), true)]);
}

fn message(iid: &str, body: serde_json::Value) -> Encoded {
    rec(json!({"k":"item","iid":iid,"form":"message","model":true,"visible":true,"refs":[],
        "body":{"inline":body}}))
}

async fn archive_marks(env: &Env, levels: Vec<LineageLevel>) -> Vec<(String, bool, bool, Vec<String>)> {
    let (rows, _) = env.store.history_page(levels, None, None, 50).await.unwrap();
    rows.iter().rev().map(|r| (r.iid.clone(), r.archived, r.dropped_text, r.dropped_calls.clone())).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_kept_message_that_lost_its_text_or_calls_is_classified_by_the_dropped_identities() {
    let env = Env::new();
    let w = env.create("s1", None).await;
    let (w, _) = env
        .commit(
            w,
            vec![
                message("u1", json!({"role":"user","content":"a long prompt"})),
                message("t1", json!({"role":"assistant","content":"plan","toolCalls":[{"id":"c1"}]})),
                message("r1", json!({"role":"tool","content":"out","toolCallId":"c1"})),
                message("w1", json!({"role":"assistant","content":"","toolCalls":[{"id":"c2"}]})),
                message("r2", json!({"role":"tool","content":"out","toolCallId":"c2"})),
            ],
        )
        .await;
    // u1 is kept but lost all its text; t1 is kept without its text but keeps its call c1;
    // the pair w1/r2 is gone. Membership in the replacement says "nothing archived" for
    // u1, t1 and r1 and "archived" for w1 and r2; the identities say otherwise for u1.
    let compacted = rec(json!({"k":"compacted","cid":"k1","dropped":{"messageIds":["u1","t1","w1","r2"],"callIds":["c2"]},
        "replacement":{"inline":[
            {"iid":"u1","body":{"role":"user","content":""}},
            {"iid":"t1","body":{"role":"assistant","content":"","toolCalls":[{"id":"c1"}]}},
            {"iid":"r1","body":{"role":"tool","content":"out","toolCallId":"c1"}}]}}));
    let (_w, _) = env.commit(w, vec![compacted]).await;
    assert_eq!(
        archive_marks(&env, lineage(&[("s1", None)])).await,
        [
            ("u1".into(), true, true, vec![]),
            ("t1".into(), false, true, vec![]),
            ("r1".into(), false, false, vec![]),
            ("w1".into(), true, false, vec!["c2".into()]),
            ("r2".into(), true, false, vec!["c2".into()]),
        ]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_forks_compaction_archives_the_rows_it_inherited() {
    let env = Env::new();
    let base = env.create("b0", None).await;
    let (_base, _) = env.commit(base, vec![user("b1", "one"), user("b2", "two"), user("b3", "three")]).await;
    let child = env.create("c0", Some(("b0", 4))).await;
    // The fork compacts away its whole inherited context.
    let compacted = rec(json!({"k":"compacted","cid":"k1","dropped":{"messageIds":["b1","b2","b3"],"callIds":[]},
        "replacement":{"inline":[{"iid":"sum","body":{"role":"user","content":"summary"}}]}}));
    let (child, _) = env.commit(child, vec![compacted, user("c1", "after")]).await;
    let levels = lineage(&[("c0", None), ("b0", Some(4))]);
    let (rows, _) = env.store.history_page(levels.clone(), child.fold().base_cut, None, 10).await.unwrap();
    assert_eq!(rows.iter().map(|r| (r.iid.as_str(), r.archived)).collect::<Vec<_>>(), [("c1", false), ("b3", true), ("b2", true), ("b1", true)]);
    // The base alone keeps showing its own rows live.
    assert!(archive_marks(&env, lineage(&[("b0", None)])).await.iter().all(|m| !m.1));
}

/// A `silent` compaction restarts the model context like any other but lists no divider, before
/// and after a reload of the log; a compaction that is not silent keeps its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_silent_compaction_restarts_the_context_and_lists_no_divider() {
    let env = Env::new();
    let w = env.create("s1", None).await;
    let (w, _) = env.commit(w, vec![user("a", "one"), user("b", "two")]).await;
    let dividers = |env: &Env| {
        let store = env.store.clone();
        async move { store.dividers(lineage(&[("s1", None)]), None, 0, 0, u64::MAX).await.unwrap().into_iter().map(|d| d.cid).collect::<Vec<_>>() }
    };
    let silent = rec(json!({"k":"compacted","cid":"k1","dropped_count":0,"silent":true,
        "replacement":{"inline":[{"iid":"b","body":{"role":"user","content":"two"}}]}}));
    let (w, _) = env.commit(w, vec![silent]).await;
    assert!(dividers(&env).await.is_empty(), "no divider for a silent compaction");
    let loud = rec(json!({"k":"compacted","cid":"k2","dropped_count":0,
        "replacement":{"inline":[{"iid":"b","body":{"role":"user","content":"two"}}]}}));
    let (w, _) = env.commit(w, vec![loud]).await;
    assert_eq!(dividers(&env).await, ["k2"], "a compaction that is not silent keeps its divider");
    drop(w);
    let opened = env.reopen("s1").await;
    assert_eq!(opened.fold.context.map(|c| c.ordinal), Some(4), "the newest compaction owns the context");
    assert_eq!(dividers(&env).await, ["k2"], "the reload lists the same dividers");
    let rows = env.store.history_page(lineage(&[("s1", None)]), None, None, 10).await.unwrap().0;
    assert!(rows.iter().all(|r| !r.archived), "a silent compaction takes nothing out of the transcript");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_forks_divider_is_at_its_own_compaction_and_the_inherited_rows_it_kept_stay_live() {
    let env = Env::new();
    let base = env.create("b0", None).await;
    let (_base, _) = env.commit(base, vec![user("b1", "one"), user("b2", "two"), user("b3", "three")]).await;
    // The fork keeps b2 and b3 (inherited) behind a summary: the divider is at the fork's own
    // compaction, after the rows it inherited.
    let keeps = env.create("c0", Some(("b0", 4))).await;
    let kept = rec(json!({"k":"compacted","cid":"k1","dropped_count":1,"replacement":{"inline":[
        {"iid":"sum","body":{"role":"user","content":"summary"}},
        {"iid":"b2","body":{"role":"user","content":"two"}},
        {"iid":"b3","body":{"role":"user","content":"three"}}]}}));
    let (_keeps, kept_at) = env.commit(keeps, vec![kept, user("c1", "after")]).await;
    let levels = lineage(&[("c0", None), ("b0", Some(4))]);
    let at = |level| {
        let (store, levels) = (env.store.clone(), levels.clone());
        async move { store.dividers(levels, None, level, 0, u64::MAX).await.unwrap().iter().map(|d| (d.cid.clone(), d.level, d.boundary)).collect::<Vec<_>>() }
    };
    assert_eq!(at(0).await, [("k1".to_owned(), 0, kept_at[0])]);
    assert!(at(1).await.is_empty());
    // `droppedMessages: 1` without identities archives the rows before the compaction that its
    // replacement did not keep: b1 left, the kept b2 and b3 stay live.
    let (rows, _) = env.store.history_page(levels.clone(), None, None, 10).await.unwrap();
    assert_eq!(rows.iter().map(|r| (r.iid.as_str(), r.archived)).collect::<Vec<_>>(), [("c1", false), ("b3", false), ("b2", false), ("b1", true)]);
    // A fork that keeps nothing it inherited puts its divider after them, in its own rows.
    let drops = env.create("c1", Some(("b0", 4))).await;
    let gone = rec(json!({"k":"compacted","cid":"k2","dropped_count":3,"replacement":{"inline":[
        {"iid":"sum","body":{"role":"user","content":"summary"}}]}}));
    let (_drops, ords) = env.commit(drops, vec![gone]).await;
    let levels = lineage(&[("c1", None), ("b0", Some(4))]);
    let got = env.store.dividers(levels.clone(), None, 0, 0, u64::MAX).await.unwrap();
    assert_eq!(got.iter().map(|d| (d.level, d.boundary)).collect::<Vec<_>>(), [(0, ords[0])]);
    assert!(env.store.dividers(levels.clone(), None, 1, 0, u64::MAX).await.unwrap().is_empty());
    // Nothing kept: every inherited row is before the divider, so all are archived.
    let (rows, _) = env.store.history_page(levels, None, None, 10).await.unwrap();
    assert_eq!(rows.iter().map(|r| (r.iid.as_str(), r.archived)).collect::<Vec<_>>(), [("b3", true), ("b2", true), ("b1", true)]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_compaction_event_without_identities_follows_its_count() {
    let env = Env::new();
    let summary = json!({"replacement":{"inline":[{"iid":"sum","body":{"role":"user","content":"summary"}}]}});
    let with = |extra: serde_json::Value| {
        let mut v = summary.clone();
        v["k"] = json!("compacted");
        v["cid"] = json!("k1");
        v.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        rec(v)
    };
    // A pass that took out nothing visible (`droppedMessages: 0`, no identities): live.
    // A positive count, or no count at all (imported history): every row before the divider.
    let cases = [("n0", json!({"dropped_count":0}), false), ("n3", json!({"dropped_count":3}), true), ("nn", json!({}), true)];
    for (id, extra, archived) in cases {
        let w = env.create(id, None).await;
        let (w, _) = env.commit(w, vec![user("a", "one"), user("b", "two")]).await;
        let (_w, _) = env.commit(w, vec![with(extra)]).await;
        let marks = archive_marks(&env, lineage(&[(id, None)])).await;
        assert!(marks.iter().all(|m| m.1 == archived), "{id}: {marks:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rewind_past_an_amend_brings_the_earlier_version_back() {
    let env = Env::new();
    let w = env.create("s1", None).await;
    let (w, _) = env.commit(w, vec![user("a", "one"), user("b", "two")]).await;
    let amend = rec(json!({"k":"amend","iid":"a","refs":[],"body":{"inline":{"role":"user","content":"changed"}}}));
    let (w, _) = env.commit(w, vec![amend]).await;
    assert_eq!(row_counts(&env, "s1").await, (2, "changed".into()));
    // The amend is frame 3; rewinding to it removes it and only it.
    let (_w, _) = env.commit(w, vec![rec(json!({"k":"rewind","to_ordinal":3,"reason":"edit"}))]).await;
    assert_eq!(row_counts(&env, "s1").await, (2, "one".into()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_grandchild_keeps_its_snapshot_across_a_rewind_of_the_base() {
    let env = Env::new();
    let base = env.create("b0", None).await;
    let (base, _) = env.commit(base, vec![user("b1", "one"), user("b2", "two"), user("b3", "three"), user("b4", "four")]).await;
    // c0 forks at 4 (b1..b3), g0 at the end of c0 (frames 4, 5).
    let child = env.create("c0", Some(("b0", 4))).await;
    let (_child, _) = env.commit(child, vec![user("c1", "own")]).await;
    let grand = env.create("g0", Some(("c0", 6))).await;
    let (_grand, _) = env.commit(grand, vec![user("g1", "leaf")]).await;
    assert_eq!(row_counts(&env, "c0").await, (4, "one".into()));
    assert_eq!(row_counts(&env, "g0").await, (5, "one".into()));
    let (_base, _) = env.commit(base, vec![rec(json!({"k":"rewind","to_ordinal":2,"reason":"edit"}))]).await;
    assert_eq!(row_counts(&env, "b0").await, (1, "one".into()));
    assert_eq!(row_counts(&env, "c0").await, (4, "one".into()), "the base's rewind does not reach the fork");
    assert_eq!(row_counts(&env, "g0").await, (5, "one".into()));
}

#[test]
fn an_early_amend_in_a_long_session_writes_a_bounded_number_of_rows() {
    let dir = tempfile::tempdir().unwrap();
    let mut conn = crate::sqlite::open_schema(
        &dir.path().join("i.sqlite"),
        crate::schema::sql::INDEX_DDL,
        crate::schema::sql::INDEX_APPLICATION_ID,
        crate::schema::sql::INDEX_USER_VERSION,
    )
    .unwrap();
    let tx = conn.transaction().unwrap();
    let message = |text: &str| crate::message_state::MessageRow::of(&json!({"role":"user","content":text}));
    for i in 0..2000_i64 {
        crate::message_index::add_item(&tx, "s", i + 1, (0, 0, 0), &format!("m{i}"), &message(&format!("text {i}"))).unwrap();
    }
    let before = tx.total_changes();
    crate::message_index::amend(&tx, "s", "m0", 2001, (0, 0, 0), &message("edited")).unwrap();
    let written = tx.total_changes() - before;
    assert!(written <= 8, "{written} rows written by one amend");
    let stats = crate::message_index::read_stats(&tx, "s", false).unwrap();
    assert_eq!((stats.count, stats.preview.as_str()), (2000, "edited"));
    // A rewind of a long suffix is bounded by its budget and resumes.
    let (used, complete) = crate::message_index::rewind(&tx, "s", 10, 2002, 100).unwrap();
    assert!(used <= 104 && !complete, "{used} {complete}");
}

/// An amend finds what it changes by the item's id: one of an item with no message row (a display item, amended in a long
/// session at every step of a turn) seeks the id indexes, and never walks the session's rows in their order.
#[test]
fn an_amend_finds_its_rows_by_the_items_id() {
    let dir = tempfile::tempdir().unwrap();
    let conn = crate::sqlite::open_schema(
        &dir.path().join("i.sqlite"),
        crate::schema::sql::INDEX_DDL,
        crate::schema::sql::INDEX_APPLICATION_ID,
        crate::schema::sql::INDEX_USER_VERSION,
    )
    .unwrap();
    for (sql, index) in [(crate::message_index::AMEND_ROW_SQL, "message_rows_iid"), (crate::sqlite::AMEND_TARGET_SQL, "history_iid")] {
        let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
        let args: Vec<rusqlite::types::Value> = (0..stmt.parameter_count()).map(|_| rusqlite::types::Value::Integer(1)).collect();
        let plan: Vec<String> = stmt.query_map(rusqlite::params_from_iter(args), |r| r.get::<_, String>(3)).unwrap().collect::<Result<_, _>>().unwrap();
        assert!(plan.iter().any(|s| s.contains(index) && s.contains("iid=?")), "{index}: {plan:?}");
        assert!(plan.iter().all(|s| !s.starts_with("SCAN") && !s.contains("TEMP B-TREE")), "{plan:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn coalesced_projections_write_the_newest_header() {
    let env = Env::new();
    let w = env.create("s1", None).await;
    let meta = |title: &str| rec(json!({"k":"meta","change":{"inline":{"set":{"title":title},"unset":[]}}}));
    let (w, first) = env.append(w, vec![meta("First"), user("a", "one")]).await;
    let (_w, second) = env.append(w, vec![meta("Second"), user("b", "two")]).await;
    let (first, second) = (first.unwrap().projection, second.unwrap().projection);
    let (one, two) = tokio::join!(env.store.project(first), env.store.project(second));
    one.unwrap();
    two.unwrap();
    let summary: serde_json::Value = serde_json::from_str(&env.store.summary("s1").await.unwrap().unwrap()).unwrap();
    assert_eq!((summary["title"].as_str(), summary["messageCount"].as_u64()), (Some("Second"), Some(2)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deep_fork_chain_costs_the_same_as_a_shallow_one() {
    let env = Env::new();
    let w = env.create("f0", None).await;
    let (_w, _) = env.commit(w, vec![user("a", "one"), user("b", "two"), user("c", "three")]).await;
    // f0 has frames 0..=3; each fork adds a session frame and one message.
    let mut end = 4;
    let depth = 40;
    for i in 1..=depth {
        let (id, base) = (format!("f{i}"), format!("f{}", i - 1));
        let w = env.create(&id, Some((&base, end))).await;
        let (_w, _) = env.commit(w, vec![user(&format!("m{i}"), "x")]).await;
        end += 2;
    }
    assert_eq!(row_counts(&env, &format!("f{depth}")).await, (3 + depth as u64, "one".into()));
    // The stats are seeks on the message indexes.
    let conn = rusqlite::Connection::open(env.data.join(INDEX_FILE)).unwrap();
    for (sql, index) in [
        (crate::message_index::PREVIEW_SQL, "message_rows_preview"),
        (crate::message_index::LAST_SQL, "message_rows_line"),
        (crate::message_index::INCOMING_SQL, "message_rows_incoming"),
    ] {
        let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
        let args: Vec<rusqlite::types::Value> = (0..stmt.parameter_count()).map(|_| rusqlite::types::Value::Integer(1)).collect();
        let plan: Vec<String> = stmt.query_map(rusqlite::params_from_iter(args), |r| r.get::<_, String>(3)).unwrap().collect::<Result<_, _>>().unwrap();
        assert!(plan.iter().any(|s| s.contains(index)), "{index}: {plan:?}");
        assert!(plan.iter().all(|s| !s.starts_with("SCAN") && !s.contains("TEMP B-TREE")), "{plan:?}");
    }
}

async fn row_counts(env: &Env, id: &str) -> (u64, String) {
    // A write after the projection is ordered behind the view steps and the rows they release.
    for _ in 0..2 {
        env.store.set_status(id, SessionStatus::Ok, None).await.unwrap();
    }
    let v: serde_json::Value = serde_json::from_str(&env.store.summary(id).await.unwrap().unwrap()).unwrap();
    (v["messageCount"].as_u64().unwrap(), v["preview"].as_str().unwrap().to_owned())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn forks_count_their_base_rows_through_the_lineage() {
    let env = Env::new();
    let base = env.create("b0", None).await;
    let (base, _) = env.commit(base, vec![user("b1", "one"), user("b2", "two"), user("b3", "three"), user("b4", "four")]).await;
    assert_eq!(row_counts(&env, "b0").await, (4, "one".into()));
    // A later rewind in the base does not reach the fork.
    let (_base, _) = env.commit(base, vec![rec(json!({"k":"rewind","to_ordinal":2,"reason":"edit"}))]).await;
    assert_eq!(row_counts(&env, "b0").await, (1, "one".into()));
    let child = env.create("c0", Some(("b0", 4))).await;
    let (child, _) = env.commit(child, vec![user("c1", "own")]).await;
    assert_eq!(row_counts(&env, "c0").await, (4, "one".into()), "base rows 1..3 and its own");
    // Rewound into the base: only the base rows below the cut remain.
    let (_child, _) = env.commit(child, vec![rec(json!({"k":"rewind","to_ordinal":2,"reason":"edit"}))]).await;
    assert_eq!(row_counts(&env, "c0").await, (1, "one".into()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_amend_reaches_a_compaction_replacement_entry() {
    let env = Env::new();
    let w = env.create("s1", None).await;
    let (w, _) = env.commit(w, vec![user("a", "before"), user("b", "second")]).await;
    let compacted = rec(json!({"k":"compacted","cid":"c1","replacement":{"inline":[
        {"iid":"r1","body":{"role":"user","content":"kept summary"}},
        {"iid":"r2","body":{"role":"assistant","content":"kept reply"}}]}}));
    let (w, _) = env.commit(w, vec![compacted, user("c", "after")]).await;
    assert_eq!(row_counts(&env, "s1").await, (3, "kept summary".into()));
    let amend = rec(json!({"k":"amend","iid":"r1","refs":[],"body":{"inline":{"role":"user","content":"edited summary"}}}));
    let (_w, _) = env.commit(w, vec![amend]).await;
    assert_eq!(row_counts(&env, "s1").await, (3, "edited summary".into()));
}

/// The `content` text of each message of `context_bodies`.
async fn model_context(env: &Env, levels: Vec<LineageLevel>, cut: Option<u64>, limit: usize) -> Vec<(String, String)> {
    let bodies = context_bodies(env, levels, cut, limit).await;
    bodies.into_iter().map(|(iid, body)| (iid, body["content"].as_str().unwrap_or_default().to_owned())).collect()
}

/// The whole model context of `levels`, read in pages of `limit` rows through the four
/// lane steps.
async fn context_bodies(env: &Env, levels: Vec<LineageLevel>, cut: Option<u64>, limit: usize) -> Vec<(String, serde_json::Value)> {
    use crate::context::*;
    let (io, cpu) = (tokens().interactive_io, tokens().cpu_interactive);
    let mut out = Vec::new();
    let mut cursor = None;
    loop {
        let (store, sessions, lv) = (env.store.clone(), env.data.join("sessions"), levels.clone());
        let page =
            io.submit(&CancellationToken::new(), move |l| store.context_page_on_lane(l, &sessions, &lv, cut, cursor, limit)).unwrap().await.unwrap().unwrap();
        let decoded = cpu.submit(&CancellationToken::new(), move |l| decode_context(l, page)).unwrap().await.unwrap().unwrap();
        let next = decoded.next;
        let (decoded, blobs) = if decoded.needs_blobs() {
            let store = BlobStore::new(&env.data);
            io.submit(&CancellationToken::new(), move |l| {
                let b = read_context_blobs(l, &store, &decoded).unwrap();
                (decoded, b)
            })
            .unwrap()
            .await
            .unwrap()
        } else {
            (decoded, ContextBlobs::default())
        };
        let messages = cpu.submit(&CancellationToken::new(), move |l| finish_context(l, decoded, blobs)).unwrap().await.unwrap().unwrap();
        out.extend(messages.into_iter().map(|m| (m.iid, m.body)));
        match next {
            Some(c) => cursor = Some(c),
            None => return out,
        }
    }
}

/// A deleted session is hidden at once but keeps its files while a fork reads them; the
/// mark is in the log, so a rebuild keeps it. Deleting the last fork removes the fork and
/// then the base in one purge, files and index rows alike.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deleted_base_keeps_its_files_until_its_last_fork_is_deleted() {
    let env = Env::new();
    let deleted = || rec(json!({"k":"meta","change":{"inline":{"set":{"deleted":true},"unset":[]}}}));
    let p = env.create("p0", None).await;
    let (p, _) = env.commit(p, vec![item("p1"), item("p2")]).await;
    let c = env.create("c0", Some(("p0", 3))).await;
    let (c, _) = env.commit(c, vec![item("c1")]).await;
    let (p, _) = env.commit(p, vec![deleted()]).await;
    drop(p);
    assert_eq!((env.store.summary("p0").await.unwrap(), env.store.title("p0").await.unwrap()), (None, None));
    assert_eq!((env.store.deleted("p0").await.unwrap(), env.store.deleted("c0").await.unwrap()), (Some(true), Some(false)));
    assert!(env.store.summary("c0").await.unwrap().is_some());
    let purge = || env.store.purge_deleted(tokens().maintenance_io, env.data.clone());
    assert!(purge().await.unwrap().is_empty(), "the fork reads the base");
    assert!(env.dir("p0").join(log_name(0)).is_file());
    let fork = lineage(&[("c0", None), ("p0", Some(3))]);
    assert_eq!(iids(&env.store.history_page(fork, None, None, 10).await.unwrap().0), ["c1", "p2", "p1"]);
    let other = tempfile::tempdir().unwrap();
    copy_tree(&env.data.join("sessions"), &other.path().join("sessions"));
    assert_eq!(open_index(other.path()).unwrap().deleted("p0").await.unwrap(), Some(true), "a rebuild keeps the mark");

    let (c, _) = env.commit(c, vec![deleted()]).await;
    drop(c);
    assert_eq!(purge().await.unwrap(), ["c0", "p0"]);
    assert!(!env.dir("p0").exists() && !env.dir("c0").exists());
    assert_eq!((env.store.deleted("p0").await.unwrap(), env.store.deleted("c0").await.unwrap()), (None, None));
    let db = rusqlite::Connection::open(env.data.join(INDEX_FILE)).unwrap();
    let left: i64 = db
        .query_row(
            "SELECT (SELECT count(*) FROM history WHERE session IN ('p0','c0'))
                  + (SELECT count(*) FROM message_rows WHERE session IN ('p0','c0'))
                  + (SELECT count(*) FROM fork_edges)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(left, 0);
    assert!(purge().await.unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn opening_the_store_removes_what_a_crash_left_before_any_thread_opens() {
    let env = Env::new();
    let deleted = || rec(json!({"k":"meta","change":{"inline":{"set":{"deleted":true},"unset":[]}}}));
    for id in ["d0", "x0"] {
        let w = env.create(id, None).await;
        let (w, _) = env.commit(w, vec![item("i1"), deleted()]).await;
        drop(w);
    }
    let kept = env.create("k0", None).await;
    drop(kept);
    // The purge's first step on d0, then the crash.
    std::fs::remove_file(env.dir("d0").join(log_name(0))).unwrap();
    std::fs::create_dir_all(env.dir("e0")).unwrap();
    std::fs::create_dir_all(env.dir("t0")).unwrap();
    std::fs::write(crate::fsio::tmp_path(&env.dir("t0").join(log_name(0))), b"half").unwrap();
    let folders = |data: &Path| -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(data.join("sessions")).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    };

    let other = tempfile::tempdir().unwrap();
    copy_tree(&env.data.join("sessions"), &other.path().join("sessions"));
    let rebuilt = open_index(other.path()).unwrap();
    assert_eq!(folders(other.path()), ["k0", "x0"], "gone when the open returns");
    // A deleted session the rebuild projects behind the open is held as deleted, and purged once the rebuild is done.
    assert_eq!(rebuilt.deleted("x0").await.unwrap(), Some(true));
    assert_eq!(rebuilt.purge_once_projected(tokens().maintenance_io, other.path().to_path_buf()).await.unwrap(), ["x0"]);
    assert_eq!(folders(other.path()), ["k0"]);
    for id in ["d0", "x0", "e0", "t0"] {
        assert_eq!(rebuilt.deleted(id).await.unwrap(), None, "{id}");
    }
    assert!(rebuilt.summary("k0").await.unwrap().is_some());

    // Without a rebuild the index still holds d0's and x0's rows: the open drops d0's with its half-purged folder. Its rows are
    // owed their repair (this Env's writers leave them dirty), so x0 is purged once that is done, in the same start.
    assert_eq!(env.store.deleted("d0").await.unwrap(), Some(true));
    let reopened = open_index(&env.data).unwrap();
    assert_eq!(folders(&env.data), ["k0", "x0"], "a deleted session is not purged while projections are owed");
    assert_eq!(reopened.purge_once_projected(tokens().maintenance_io, env.data.clone()).await.unwrap(), ["x0"]);
    assert_eq!(folders(&env.data), ["k0"]);
    for id in ["d0", "x0"] {
        assert_eq!(reopened.deleted(id).await.unwrap(), None, "{id}");
    }
    assert!(reopened.summary("k0").await.unwrap().is_some());
}

fn pairs(v: &[(&str, &str)]) -> Vec<(String, String)> {
    v.iter().map(|(a, b)| ((*a).to_owned(), (*b).to_owned())).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fork_transcript_shows_the_base_amends_as_of_the_fork() {
    let env = Env::new();
    let base = env.create("b0", None).await;
    let (base, _) = env.commit(base, vec![user("b1", "one"), user("b2", "two")]).await;
    let child = env.create("c0", Some(("b0", 3))).await;
    let (_child, _) = env.commit(child, vec![user("c1", "own")]).await;
    let amend = rec(json!({"k":"amend","iid":"b1","refs":[],"body":{"inline":{"role":"user","content":"one 2"}}}));
    let (_base, _) = env.commit(base, vec![amend]).await;
    let levels = lineage(&[("c0", None), ("b0", Some(3))]);
    let (rows, _) = env.store.history_page(levels.clone(), None, None, 10).await.unwrap();
    assert_eq!(iids(&rows), ["c1", "b2", "b1"]);
    assert!(rows.iter().all(|r| r.amend.is_none()), "{rows:?}");
    let (own, _) = env.store.history_page(lineage(&[("b0", None)]), None, None, 10).await.unwrap();
    assert!(own[1].amend.is_some());
}

#[test]
fn session_id_key_tolerates_ids_outside_the_alphabet() {
    for id in ["sess_abc.bak", "copy 1", "é"] {
        let key = crate::schema::sql::session_id_key(id);
        assert_eq!(key.len(), 2 * id.len() + 1);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_model_context_follows_the_fork_lineage_as_of_the_fork() {
    let env = Env::new();
    let base = env.create("b0", None).await;
    let (base, _) = env.commit(base, vec![user("b1", "one"), user("b2", "two"), user("b3", "three"), user("b4", "four")]).await;
    // c0 forks at 4 (b1..b3); later base amends and rewinds do not reach it.
    let child = env.create("c0", Some(("b0", 4))).await;
    let amend = rec(json!({"k":"amend","iid":"b1","refs":[],"body":{"inline":{"role":"user","content":"one 2"}}}));
    let (base, _) = env.commit(base, vec![amend]).await;
    let (_base, _) = env.commit(base, vec![rec(json!({"k":"rewind","to_ordinal":2,"reason":"edit"}))]).await;
    let (child, _) = env.commit(child, vec![user("c1", "own")]).await;
    let levels = lineage(&[("c0", None), ("b0", Some(4))]);
    let want = pairs(&[("b1", "one"), ("b2", "two"), ("b3", "three"), ("c1", "own")]);
    for limit in [1, 3, 10] {
        assert_eq!(model_context(&env, levels.clone(), None, limit).await, want, "pages of {limit}");
    }
    // A grandchild at the end of c0 (frames 4, 5) sees the whole chain.
    let grand = env.create("g0", Some(("c0", 6))).await;
    let (_grand, _) = env.commit(grand, vec![user("g1", "leaf")]).await;
    let deep = lineage(&[("g0", None), ("c0", Some(6)), ("b0", Some(4))]);
    assert_eq!(model_context(&env, deep, None, 2).await.len(), 5);
    // Rewound into the base: the base below the cut, then the child's new rows.
    let (child, _) = env.commit(child, vec![rec(json!({"k":"rewind","to_ordinal":2,"reason":"edit"}))]).await;
    let (child, _) = env.commit(child, vec![user("c2", "again")]).await;
    assert_eq!(model_context(&env, levels.clone(), Some(2), 10).await, pairs(&[("b1", "one"), ("c2", "again")]));
    // The child's own compaction starts its context: no base rows.
    let compacted = rec(json!({"k":"compacted","cid":"k1","replacement":{"inline":[
        {"iid":"sum","body":{"role":"user","content":"summary"}}]}}));
    let (_child, _) = env.commit(child, vec![compacted]).await;
    assert_eq!(model_context(&env, levels, Some(2), 10).await, pairs(&[("sum", "summary")]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_context_cursor_goes_stale_when_the_history_changes() {
    let env = Env::new();
    let w = env.create("s1", None).await;
    let (w, _) = env.commit(w, vec![user("a", "one"), user("b", "two")]).await;
    let (store, sessions) = (env.store.clone(), env.data.join("sessions"));
    let page = tokens()
        .interactive_io
        .submit(&CancellationToken::new(), move |l| store.context_page_on_lane(l, &sessions, &lineage(&[("s1", None)]), None, None, 1).unwrap())
        .unwrap()
        .await
        .unwrap();
    let cursor = page.next.expect("a second page");
    let (_w, _) = env.commit(w, vec![rec(json!({"k":"rewind","to_ordinal":2,"reason":"edit"}))]).await;
    let (store, sessions) = (env.store.clone(), env.data.join("sessions"));
    let again = tokens()
        .interactive_io
        .submit(&CancellationToken::new(), move |l| store.context_page_on_lane(l, &sessions, &lineage(&[("s1", None)]), None, Some(cursor), 1))
        .unwrap()
        .await
        .unwrap();
    assert!(matches!(again, Err(crate::context::ContextError::Db(DbError::CursorStale))));
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// Every row of every table, sorted per table.
fn dump(db: &Path) -> Vec<(String, Vec<String>)> {
    let conn = rusqlite::Connection::open(db).unwrap();
    let mut stmt = conn.prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name").unwrap();
    let tables: Vec<String> = stmt.query_map([], |r| r.get(0)).unwrap().collect::<Result<_, _>>().unwrap();
    tables
        .into_iter()
        .map(|table| {
            let mut stmt = conn.prepare(&format!("SELECT * FROM \"{table}\"")).unwrap();
            let width = stmt.column_count();
            let mut rows: Vec<String> = stmt
                .query_map([], |r| (0..width).map(|i| r.get::<_, rusqlite::types::Value>(i)).collect::<Result<Vec<_>, _>>())
                .unwrap()
                .map(|row| format!("{:?}", row.unwrap()))
                .collect();
            rows.sort();
            (table, rows)
        })
        .collect()
}

/// Every `history_alias` row of the index at `db`, whole and sorted.
fn aliases_in(db: &Path) -> Vec<(String, String, i64)> {
    let conn = rusqlite::Connection::open(db).unwrap();
    let mut stmt = conn.prepare("SELECT session, alias, ordinal FROM history_alias ORDER BY session, alias, ordinal").unwrap();
    stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().collect::<Result<_, _>>().unwrap()
}

/// The worker index revision: a load from a revision reads every session whose worker map or listing was committed since,
/// by this store's writer or another connection; a rolled-back write and a write that changes neither leave it as it was.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_worker_index_revision_follows_every_committed_write_of_any_connection() {
    let env = Env::new();
    let s = &env.store;
    let upsert = |h: CatalogHead| async move { s.upsert(h, DirtyMark::Clear).await.unwrap() };
    let generation = s.worker_index_since(None, Vec::new()).await.unwrap().generation;
    let since = |rev: u64| async move {
        let read = s.worker_index_since(Some((generation, rev)), Vec::new()).await.unwrap();
        assert!(!read.full);
        (read.revision, read.sessions.iter().map(|x| (x.session.clone(), x.worker.as_ref().map(|w| w["status"].clone()))).collect::<Vec<_>>())
    };
    upsert(worker_head("w1", 10, json!({"tag":"a","parentSessionId":"p1","status":"idle"}))).await;
    upsert(worker_head("w2", 20, json!({"tag":"b","parentSessionId":"p1","status":"idle"}))).await;
    upsert(head("plain", "task", "t")).await;
    let first = s.worker_index_since(None, Vec::new()).await.unwrap();
    assert!(first.full);
    let mut listed: Vec<&str> = first.sessions.iter().map(|x| x.session.as_str()).collect();
    listed.sort_unstable();
    assert_eq!(listed, ["w1", "w2"]);
    let r1 = first.revision;
    assert_eq!(since(r1).await, (r1, vec![]), "nothing written since");

    // This store's writer; a header write that changes no worker map leaves the revision.
    upsert(worker_head("w1", 10, json!({"tag":"a","parentSessionId":"p1","status":"running"}))).await;
    upsert(head("plain", "task", "t2")).await;
    let (r2, changed) = since(r1).await;
    assert_eq!(changed, [("w1".to_owned(), Some(json!("running")))]);

    // Another connection's commit.
    s.set_worker_elsewhere("w2", Some(json!({"tag":"b","parentSessionId":"p1","status":"failed"}).as_object().unwrap()));
    let (r3, changed) = since(r2).await;
    assert_eq!(changed, [("w2".to_owned(), Some(json!("failed")))]);

    // A write rolled back changes nothing.
    let other = rusqlite::Connection::open(env.data.join(INDEX_FILE)).unwrap();
    other.execute_batch("BEGIN IMMEDIATE; UPDATE sessions SET worker = '{\"tag\":\"x\"}', worker_tag = 'x' WHERE id = 'w1'; ROLLBACK;").unwrap();
    assert_eq!(since(r3).await, (r3, vec![]), "the rolled-back write left the revision");

    // A delete unlists the row; an id asked for is read whatever its revision.
    s.mark_deleted("w1").await.unwrap();
    let (r4, changed) = since(r3).await;
    assert_eq!(changed, [("w1".to_owned(), None)]);
    let read = s.worker_index_since(Some((generation, r4)), vec!["w2".into(), "absent".into()]).await.unwrap();
    let asked: Vec<(String, bool)> = read.sessions.iter().map(|x| (x.session.clone(), x.worker.is_some())).collect();
    assert_eq!(asked, [("w2".to_owned(), true), ("absent".to_owned(), false)]);
    // A revision the index never reached reads it whole.
    assert!(s.worker_index_since(Some((generation, r4 + 1)), Vec::new()).await.unwrap().full);
    // So does a revision of another generation.
    assert!(s.worker_index_since(Some((generation ^ 1, r4)), Vec::new()).await.unwrap().full);
}

/// A registry's view of the worker index, fed the way the agent registry is: the listed ids of what it loaded, advanced by
/// each read from the revision it holds.
#[derive(Default)]
struct IndexReader {
    held: Option<(u64, u64)>,
    listed: std::collections::BTreeSet<String>,
    fulls: usize,
}

impl IndexReader {
    async fn read(&mut self, s: &SqliteStore) {
        let read = s.worker_index_since(self.held, Vec::new()).await.unwrap();
        if read.full {
            self.listed.clear();
            self.fulls += 1;
        }
        for x in read.sessions {
            if x.worker.is_some() || x.agent.is_some() {
                self.listed.insert(x.session);
            } else {
                self.listed.remove(&x.session);
            }
        }
        self.held = Some((read.generation, read.revision));
    }

    /// What a reload in full lists.
    async fn whole(s: &SqliteStore) -> std::collections::BTreeSet<String> {
        let read = s.worker_index_since(None, Vec::new()).await.unwrap();
        read.sessions.into_iter().map(|x| x.session).collect()
    }
}

fn agent_head(id: &str, title: &str) -> CatalogHead {
    let mut h = head(id, "task", title);
    h.header.insert("visibility".into(), json!("agent-only"));
    h
}

async fn purge_all(env: &Env) {
    std::fs::create_dir_all(env.data.join("sessions")).unwrap();
    env.store.purge_deleted(tokens().maintenance_io, env.data.clone()).await.unwrap();
}

/// A purge of a session already marked deleted is a removal: a reader from before both commits is told.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_purge_after_the_delete_mark_reaches_a_reader_from_before_both() {
    let env = Env::new();
    env.store.upsert(agent_head("a1", "t"), DirtyMark::Clear).await.unwrap();
    let mut reader = IndexReader::default();
    reader.read(&env.store).await;
    assert_eq!(reader.listed.len(), 1);
    env.store.mark_deleted("a1").await.unwrap();
    purge_all(&env).await;
    reader.read(&env.store).await;
    assert_eq!(reader.listed, IndexReader::whole(&env.store).await);
    assert!(reader.listed.is_empty());
    assert_eq!(reader.fulls, 1, "the second read was a delta");
}

/// Writes that bring a rebuilt index's counter past the revision a reader holds do not make that revision current.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rebuilt_index_is_a_new_generation_whatever_its_counter() {
    let tmp = tempfile::tempdir().unwrap();
    let mut store = open_index(tmp.path()).unwrap();
    for id in ["a1", "a2", "a3"] {
        store.upsert(agent_head(id, "t"), DirtyMark::Clear).await.unwrap();
    }
    let mut reader = IndexReader::default();
    reader.read(&store).await;
    store.close();
    let conn = rusqlite::Connection::open(tmp.path().join(INDEX_FILE)).unwrap();
    conn.execute_batch("PRAGMA user_version = 1").unwrap();
    drop(conn);
    store = open_index(tmp.path()).unwrap();
    for id in ["b1", "b2", "b3", "b4", "b5"] {
        store.upsert(agent_head(id, "t"), DirtyMark::Clear).await.unwrap();
    }
    reader.read(&store).await;
    assert_eq!(reader.listed, IndexReader::whole(&store).await);
    assert_eq!(reader.fulls, 2, "the rebuilt index was read whole");
    store.close();
}

/// The migration's projection is the same bytes every time (generation 0); an index the runtime creates or rebuilds is
/// numbered afresh, never 0 (the migrated one's) and never the one it replaces.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_projected_index_has_a_fixed_generation_and_a_runtime_built_one_a_fresh_one() {
    let generation = |db: &Path| -> i64 { rusqlite::Connection::open(db).unwrap().query_row("SELECT gen FROM worker_revision", [], |r| r.get(0)).unwrap() };
    let tmp = tempfile::tempdir().unwrap();
    let (a, b) = (tmp.path().join("a.sqlite"), tmp.path().join("b.sqlite"));
    project_index(tmp.path(), &a, &[]).unwrap();
    project_index(tmp.path(), &b, &[]).unwrap();
    assert_eq!((generation(&a), generation(&b)), (0, 0));

    let store = open_index(tmp.path()).unwrap();
    store.close();
    let first = generation(&tmp.path().join(INDEX_FILE));
    assert_eq!(first & 1, 1, "a runtime-built index is numbered, not left at the migration's 0");
    let conn = rusqlite::Connection::open(tmp.path().join(INDEX_FILE)).unwrap();
    conn.execute_batch("PRAGMA user_version = 1").unwrap();
    drop(conn);
    open_index(tmp.path()).unwrap().close();
    let second = generation(&tmp.path().join(INDEX_FILE));
    assert!(second & 1 == 1 && second != first, "a rebuilt index is a new generation");
}

/// Removal history is bounded to the last 4096 revisions; a reader older than that is handed the whole index, never a
/// delta that lacks a removal.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reader_older_than_the_removal_history_is_handed_the_whole_index() {
    let env = Env::new();
    env.store.upsert(agent_head("gone", "t"), DirtyMark::Clear).await.unwrap();
    env.store.upsert(agent_head("busy", "t"), DirtyMark::Clear).await.unwrap();
    env.store.upsert(agent_head("other", "t"), DirtyMark::Clear).await.unwrap();
    let mut reader = IndexReader::default();
    reader.read(&env.store).await;
    env.store.mark_deleted("gone").await.unwrap();
    purge_all(&env).await;
    bump_elsewhere(&env.data, "busy", 4200);
    env.store.mark_deleted("other").await.unwrap();
    purge_all(&env).await;
    let removals: i64 =
        rusqlite::Connection::open(env.data.join(INDEX_FILE)).unwrap().query_row("SELECT count(*) FROM worker_removed", [], |r| r.get(0)).unwrap();
    assert_eq!(removals, 1, "the removal older than the bound was dropped");
    reader.read(&env.store).await;
    assert_eq!(reader.listed, IndexReader::whole(&env.store).await);
    assert_eq!(reader.fulls, 2, "the old reader was handed the whole index");
}

/// `n` committed writes of `session`'s list row by a connection of its own.
fn bump_elsewhere(data: &Path, session: &str, n: usize) {
    let mut conn = rusqlite::Connection::open(data.join(INDEX_FILE)).unwrap();
    let tx = conn.transaction().unwrap();
    for i in 0..n {
        tx.execute("UPDATE sessions SET summary = ?1 WHERE id = ?2", rusqlite::params![format!("s{i}"), session]).unwrap();
    }
    tx.commit().unwrap();
}

/// For every sequence of writes (this store's writer and another connection's: agent-only sessions and worker maps
/// created, changed, marked deleted, purged and created again under the same id; bursts of writes that pass a held revision
/// and prune the removal history; rebuilds of the index), a reader fed by changes lists what one that reloads in full lists.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn readers_fed_changes_list_what_a_full_reload_lists() {
    let mut env = Env::new();
    let mut readers: [(usize, IndexReader); 3] = [(1, IndexReader::default()), (4, IndexReader::default()), (23, IndexReader::default())];
    let mut state = 0x5eed_u64;
    let mut next = |n: usize| {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((state >> 33) as usize) % n
    };
    let mut ops = [0usize; 9];
    for step in 0..400 {
        let id = format!("s{}", next(6));
        let op = next(9);
        ops[op] += 1;
        match op {
            0 | 1 => env.store.upsert(agent_head(&id, &format!("t{step}")), DirtyMark::Clear).await.unwrap(),
            2 => env
                .store
                .upsert(worker_head(&id, step as u64, json!({"tag": format!("g{step}"), "parentSessionId": "p1", "status": "idle"})), DirtyMark::Clear)
                .await
                .unwrap(),
            3 => env.store.mark_deleted(&id).await.unwrap(),
            4 => purge_all(&env).await,
            5 => env.store.set_worker_elsewhere(&id, Some(json!({"tag": "e", "status": step}).as_object().unwrap())),
            6 => {
                env.store.mark_deleted(&id).await.unwrap();
                purge_all(&env).await;
                env.store.upsert(agent_head(&id, "again"), DirtyMark::Clear).await.unwrap();
            }
            7 if step % 5 == 0 => {
                env.store.upsert(agent_head("bump", "t"), DirtyMark::Clear).await.unwrap();
                bump_elsewhere(&env.data, "bump", 4100);
            }
            8 if step % 7 == 0 => {
                env.store.close();
                let conn = rusqlite::Connection::open(env.data.join(INDEX_FILE)).unwrap();
                conn.execute_batch("PRAGMA user_version = 1").unwrap();
                drop(conn);
                env.store = open_index(&env.data).unwrap();
            }
            _ => {}
        }
        let whole = IndexReader::whole(&env.store).await;
        for (every, reader) in readers.iter_mut() {
            if step % *every == 0 {
                reader.read(&env.store).await;
                assert_eq!(reader.listed, whole, "step {step}, op {op}, reader every {every}");
            }
        }
    }
    eprintln!("ops {ops:?}, full reads {:?}", readers.iter().map(|(_, r)| r.fulls).collect::<Vec<_>>());
    assert!(ops.iter().all(|n| *n > 0));
    assert!(readers[0].1.fulls < 50, "the reader every step was fed changes");
    env.store.close();
}

fn worker_head(id: &str, created: u64, worker: serde_json::Value) -> CatalogHead {
    let mut h = head(id, "task", "t");
    h.header.insert("createdAt".into(), json!(created));
    h.header.insert("worker".into(), worker);
    h
}

fn ids(rows: &[crate::worker::WorkerRow]) -> Vec<&str> {
    rows.iter().map(|r| r.session.as_str()).collect()
}

/// The worker index follows every header write of a session's `worker` map and answers
/// the registry's lookups by tag, owner and host pid, newest session first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn worker_rows_are_indexed_by_tag_owner_and_host_pid() {
    use crate::worker::WorkerScope::*;
    let env = Env::new();
    let s = &env.store;
    let upsert = |h: CatalogHead| async move { s.upsert(h, DirtyMark::Clear).await.unwrap() };
    upsert(worker_head("w1", 10, json!({"tag":" a ","parentSessionId":"p1","clientHostPid":"7","status":"idle"}))).await;
    upsert(worker_head("w2", 30, json!({"tag":"a","parentSessionId":"","ownerSessionId":"p1","clientHostPid":7.9}))).await;
    upsert(worker_head("w3", 20, json!({"tag":"b","parentSessionId":"p2","clientHostPid":8}))).await;
    upsert(worker_head("w4", 40, json!({"parentSessionId":"p2","reapedAt":"2026-01-01T00:00:00.000Z"}))).await;
    // A Lead pool row and a session without a map are not worker rows.
    upsert(worker_head("lead", 50, json!({"tag":"a","agent":"Lead","parentSessionId":"p1"}))).await;
    upsert(head("plain", "task", "t")).await;

    let rows = s.worker_rows(Some("a"), Owner("p1".into())).await.unwrap();
    assert_eq!(ids(&rows), ["w2", "w1"]);
    assert_eq!(rows[1].worker["status"], "idle");
    assert_eq!(serde_json::from_str::<serde_json::Value>(&rows[1].summary).unwrap()["id"], "w1");
    assert_eq!(ids(&s.worker_rows(None, Owner("p2".into())).await.unwrap()), ["w4", "w3"]);
    assert_eq!(ids(&s.worker_rows(None, HostPid(7)).await.unwrap()), ["w2", "w1"]);
    assert_eq!(ids(&s.worker_rows(Some("b"), HostPid(8)).await.unwrap()), ["w3"]);
    assert_eq!(ids(&s.worker_rows(Some(""), All).await.unwrap()), ["w4"]);
    assert_eq!(ids(&s.worker_rows(None, All).await.unwrap()), ["w4", "w2", "w3", "w1"]);
    // A header write moves the row; dropping the map or deleting the session removes it.
    upsert(worker_head("w2", 30, json!({"tag":"b","parentSessionId":"p2"}))).await;
    assert_eq!(ids(&s.worker_rows(Some("a"), All).await.unwrap()), ["w1"]);
    assert_eq!(ids(&s.worker_rows(Some("b"), Owner("p2".into())).await.unwrap()), ["w2", "w3"]);
    upsert(head("w3", "task", "t")).await;
    s.mark_deleted("w1").await.unwrap();
    assert_eq!(ids(&s.worker_rows(None, All).await.unwrap()), ["w4", "w2"]);

    // Every lookup seeks its own selective index, never scanning all non-deleted sessions.
    let conn = rusqlite::Connection::open(env.data.join(INDEX_FILE)).unwrap();
    let expected_plans: [(&str, &str, &[&str], bool); 11] = [
        ("ROWS_SQL[0][0]", crate::worker::ROWS_SQL[0][0], &["sessions_worker_owner"], false),
        ("ROWS_SQL[0][1]", crate::worker::ROWS_SQL[0][1], &["sessions_worker_pid"], false),
        ("ROWS_SQL[0][2]", crate::worker::ROWS_SQL[0][2], &["sessions_workers"], false),
        ("ROWS_SQL[1][0]", crate::worker::ROWS_SQL[1][0], &["sessions_worker_tag"], false),
        ("ROWS_SQL[1][1]", crate::worker::ROWS_SQL[1][1], &["sessions_worker_pid"], false),
        ("ROWS_SQL[1][2]", crate::worker::ROWS_SQL[1][2], &["sessions_worker_tag"], true),
        ("AGENT_ONLY_SQL", AGENT_ONLY_SQL, &["sessions_visibility_recent"], false),
        ("AGENT_ONLY_OPEN_SQL", AGENT_ONLY_OPEN_SQL, &["sessions_visibility_recent"], false),
        ("NEWEST_TAG_SQL", crate::worker::NEWEST_TAG_SQL, &["sessions_agent_tag"], false),
        ("INDEXED_ALL_SQL", crate::worker::INDEXED_ALL_SQL, &["sessions_workers", "sessions_visibility_recent"], false),
        ("INDEXED_SINCE_SQL", crate::worker::INDEXED_SINCE_SQL, &["sessions_worker_rev"], false),
    ];
    for (name, sql, indexes, allow_temp_sort) in expected_plans {
        let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
        let args: Vec<rusqlite::types::Value> = (0..stmt.parameter_count()).map(|_| rusqlite::types::Value::Integer(1)).collect();
        let plan: Vec<String> = stmt.query_map(rusqlite::params_from_iter(args), |r| r.get::<_, String>(3)).unwrap().collect::<Result<_, _>>().unwrap();
        for idx in indexes {
            assert!(plan.iter().any(|p| p.contains(idx)), "{name} must use {idx}: {plan:?}");
        }
        assert!(!plan.iter().any(|p| p.contains("sessions_recent")), "{name} must not scan sessions_recent: {plan:?}");
        assert!(allow_temp_sort || !plan.iter().any(|p| p.contains("TEMP B-TREE")), "{name} must not use TEMP B-TREE: {plan:?}");
        assert!(
            plan.iter().all(|p| !p.starts_with("SCAN sessions") || p.contains("USING INDEX sessions_workers")),
            "{name} must not full-scan sessions: {plan:?}"
        );
    }
}

/// Selective worker and agent-only queries stay O(matching) as ordinary sessions grow.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn worker_and_agent_only_queries_do_not_scale_with_ordinary_sessions() {
    let measure = |ordinary_count: usize| async move {
        let env = Env::new();
        for i in 0..ordinary_count {
            env.store.upsert(head(&format!("ord_{i:04}"), "task", "ordinary"), DirtyMark::Clear).await.unwrap();
        }
        // Two workers (one also agent-only, to verify UNION ALL disjointness) and one pure agent-only row.
        env.store.upsert(worker_head("w_only", 10, json!({"tag":"t1","parentSessionId":"p1"})), DirtyMark::Clear).await.unwrap();
        let mut both = worker_head("w_and_agent", 20, json!({"tag":"t1","parentSessionId":"p1"}));
        both.header.insert("visibility".into(), json!("agent-only"));
        both.header.insert("updatedAt".into(), json!(200));
        env.store.upsert(both, DirtyMark::Clear).await.unwrap();
        let mut agent_only = head("a_only", "task", "agent");
        agent_only.header.insert("visibility".into(), json!("agent-only"));
        agent_only.header.insert("updatedAt".into(), json!(100));
        env.store.upsert(agent_only, DirtyMark::Clear).await.unwrap();

        // Semantic check: UNION ALL returns each matching session exactly once with both fields intact.
        let indexed = env.store.worker_index_since(None, Vec::new()).await.unwrap();
        let mut ids: Vec<&str> = indexed.sessions.iter().map(|s| s.session.as_str()).collect();
        ids.sort();
        assert_eq!(ids, ["a_only", "w_and_agent", "w_only"]);
        let both_row = indexed.sessions.iter().find(|s| s.session == "w_and_agent").unwrap();
        assert!(both_row.worker.is_some() && both_row.agent.is_some());

        let conn = rusqlite::Connection::open(env.data.join(INDEX_FILE)).unwrap();
        let l = [LineageLevel { session: "worker_bench".into(), end: None }];
        let steps_of = |f: &dyn Fn(&rusqlite::Connection) -> usize| -> u64 {
            crate::read_count::take_steps("worker_bench");
            let count = crate::sqlite::counted(&conn, &l, f);
            assert!(count >= 2);
            crate::read_count::take_steps("worker_bench")
        };
        let s_agent = steps_of(&|c| c.prepare_cached(AGENT_ONLY_SQL).unwrap().query_map([], |r| r.get::<_, String>(0)).unwrap().count());
        let s_open = steps_of(&|c| c.prepare_cached(AGENT_ONLY_OPEN_SQL).unwrap().query_map([], |r| r.get::<_, String>(0)).unwrap().count());
        let s_tag = steps_of(&|c| c.prepare_cached(crate::worker::ROWS_SQL[1][2]).unwrap().query_map(["t1"], |r| r.get::<_, String>(0)).unwrap().count());
        let s_all = steps_of(&|c| c.prepare_cached(crate::worker::INDEXED_ALL_SQL).unwrap().query_map([], |r| r.get::<_, String>(0)).unwrap().count());
        env.store.close();
        (s_agent, s_open, s_tag, s_all)
    };
    let small = measure(20).await;
    let large = measure(600).await;
    for (name, s, l) in [
        ("AGENT_ONLY_SQL", small.0, large.0),
        ("AGENT_ONLY_OPEN_SQL", small.1, large.1),
        ("ROWS_SQL[1][2]", small.2, large.2),
        ("INDEXED_ALL_SQL", small.3, large.3),
    ] {
        let ratio = l as f64 / s.max(1) as f64;
        assert!(ratio < 1.5, "{name} scaled with ordinary sessions: small={s} steps, large={l} steps (ratio={ratio:.2}x)");
    }
}

/// An agent-only session header created at `created` (no `createdAt` when `None`), last
/// updated at `updated`, with `fields` on top.
fn tagged(id: &str, created: Option<u64>, updated: u64, fields: serde_json::Value) -> CatalogHead {
    let mut h = head(id, "task", "t");
    h.header.insert("visibility".into(), json!("agent-only"));
    h.header.insert("updatedAt".into(), json!(updated));
    if let Some(created) = created {
        h.header.insert("createdAt".into(), json!(created));
    }
    for (k, v) in fields.as_object().unwrap() {
        h.header.insert(k.clone(), v.clone());
    }
    h
}

/// The newest session per tag is 1.4.5 `lastTagSession` over the agent registry: an
/// agent-only (or legacy `owner: agent`) session's own `agentTag` and parent link, open or
/// closed, with or without a worker map, never a Lead pool session; newest `createdAt`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_newest_session_per_tag_follows_the_session_agent_tag() {
    let env = Env::new();
    let s = &env.store;
    for h in [
        tagged("t1", Some(10), 1, json!({"agentTag":" a ","parentSessionId":"p1"})),
        tagged("t2", Some(30), 1, json!({"agentTag":"a","ownerSessionId":"p1","closed":true,"worker":{"tag":"other"}})),
        tagged("t3", Some(40), 1, json!({"agentTag":"a","parentSessionId":"p2"})),
        tagged("t4", Some(50), 1, json!({"agentTag":"a","parentSessionId":"p1","agent":"lead"})),
        tagged("t5", Some(60), 1, json!({"parentSessionId":"p1","worker":{"tag":"a","parentSessionId":"p1"}})),
        // Not in the agent registry: an ordinary session, and a parent link to itself.
        tagged("t6", Some(70), 1, json!({"agentTag":"a","parentSessionId":"p1","visibility":"ordinary"})),
        tagged("t7", Some(80), 1, json!({"agentTag":"a","parentSessionId":"t7"})),
        tagged("t8", Some(90), 1, json!({"agentTag":"a","parentSessionId":"p1","sourceName":"lead"})),
    ] {
        s.upsert(h, DirtyMark::Clear).await.unwrap();
    }
    assert_eq!(s.newest_tag_session("a", "p1").await.unwrap().unwrap().session, "t2");
    assert_eq!(s.newest_tag_session("a", "p2").await.unwrap().unwrap().session, "t3");
    assert!(s.newest_tag_session("other", "p1").await.unwrap().is_none());
    // A legacy `owner: agent` child is in the registry.
    let legacy = json!({"agentTag":"a","parentSessionId":"p1","visibility":"","owner":"agent"});
    s.upsert(tagged("t9", Some(35), 1, legacy), DirtyMark::Clear).await.unwrap();
    assert_eq!(s.newest_tag_session("a", "p1").await.unwrap().unwrap().session, "t9");
    // A header write that retags the session moves it.
    s.upsert(tagged("t9", Some(35), 1, json!({"agentTag":"b","parentSessionId":"p1"})), DirtyMark::Clear).await.unwrap();
    s.upsert(tagged("t2", Some(30), 1, json!({"agentTag":"b","ownerSessionId":"p1"})), DirtyMark::Clear).await.unwrap();
    let newest = s.newest_tag_session("a", "p1").await.unwrap().unwrap();
    assert_eq!(newest.session, "t1");
    assert_eq!(serde_json::from_str::<serde_json::Value>(&newest.summary).unwrap()["id"], "t1");
}

/// Equal or missing `createdAt` (0 in 1.4.5, where a later session wins only when strictly
/// newer) goes to the session first in the registry walk: the newest `updatedAt`, then id.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_newest_session_per_tag_breaks_created_ties_by_the_registry_walk() {
    let env = Env::new();
    let s = &env.store;
    let tag = |t: &str| json!({"agentTag": t, "parentSessionId": "p1"});
    for h in [
        // Equal `createdAt`: the newer `updatedAt` is walked first.
        tagged("e1", Some(70), 9, tag("eq")),
        tagged("e2", Some(70), 5, tag("eq")),
        // Equal both: id order.
        tagged("f2", Some(70), 5, tag("both")),
        tagged("f1", Some(70), 5, tag("both")),
        // Missing `createdAt` ties at 0, and loses to any positive one.
        tagged("m1", None, 3, tag("missing")),
        tagged("m2", None, 8, tag("missing")),
        tagged("m3", Some(0), 9, tag("missing")),
        tagged("n1", None, 9, tag("some")),
        tagged("n2", Some(1), 1, tag("some")),
    ] {
        s.upsert(h, DirtyMark::Clear).await.unwrap();
    }
    let newest = |t: &'static str| async move { s.newest_tag_session(t, "p1").await.unwrap().unwrap().session };
    assert_eq!(newest("eq").await, "e1");
    assert_eq!(newest("both").await, "f1");
    assert_eq!(newest("missing").await, "m3");
    assert_eq!(newest("some").await, "n2");
}

/// The agent-only sessions (declared, or a legacy `owner: agent` child) are listed for
/// rehydration; a rebuild of an index without the worker columns fills them from the logs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn agent_only_sessions_are_listed_and_a_rebuild_fills_the_worker_index() {
    let env = Env::new();
    let mut child = head("c1", "task", "t");
    child.header.insert("visibility".into(), json!("agent-only"));
    env.store.upsert(child, DirtyMark::Clear).await.unwrap();
    let mut legacy = head("c2", "task", "t");
    legacy.header.insert("owner".into(), json!("agent"));
    legacy.header.insert("parentSessionId".into(), json!("p1"));
    env.store.upsert(legacy, DirtyMark::Clear).await.unwrap();
    env.store.upsert(head("o1", "task", "t"), DirtyMark::Clear).await.unwrap();
    let listed: Vec<String> = env
        .store
        .agent_only_sessions()
        .await
        .unwrap()
        .iter()
        .map(|s| serde_json::from_str::<serde_json::Value>(s).unwrap()["id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(listed, ["c1", "c2"]);

    let w = env.create("s1", None).await;
    let change = json!({"k":"meta","change":{"inline":{"set":{"worker":{"tag":"t1","parentSessionId":"p9"}},"unset":[]}}});
    let (w, _) = env.commit(w, vec![rec(change)]).await;
    drop(w);
    assert_eq!(ids(&env.store.worker_rows(Some("t1"), crate::worker::WorkerScope::Owner("p9".into())).await.unwrap()), ["s1"]);

    let other = tempfile::tempdir().unwrap();
    copy_tree(&env.data.join("sessions"), &other.path().join("sessions"));
    let db = other.path().join(INDEX_FILE);
    std::fs::create_dir_all(db.parent().unwrap()).unwrap();
    let old = rusqlite::Connection::open(&db).unwrap();
    old.execute_batch(crate::schema::sql::INDEX_DDL).unwrap();
    old.execute_batch(&format!(
        "DROP INDEX sessions_worker_tag; DROP INDEX sessions_worker_owner; DROP INDEX sessions_worker_pid;
         DROP INDEX sessions_workers; ALTER TABLE sessions DROP COLUMN worker_tag;
         PRAGMA user_version = {};",
        5 // before the worker index: rebuilt (only 17 is upgraded in place)
    ))
    .unwrap();
    drop(old);
    let store = open_index(other.path()).unwrap();
    let rows = store.worker_rows(Some("t1"), crate::worker::WorkerScope::Owner("p9".into())).await.unwrap();
    assert_eq!(ids(&rows), ["s1"]);
    assert_eq!(rows[0].worker, *json!({"tag":"t1","parentSessionId":"p9"}).as_object().unwrap());
}

/// The catalog keeps the header's raw `title` (1.4.5 `readStoredSessionMetadata`:
/// `session.title || null`) beside the cleaned list title, and the rebuild of an index of
/// the previous version (no `title` column) fills it from the logs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_raw_title_is_kept_and_an_index_without_it_is_rebuilt_with_it() {
    let env = Env::new();
    let raw = "  Fix\nthe   build  ";
    env.store.upsert(head("s1", "task", raw), DirtyMark::Clear).await.unwrap();
    env.store.upsert(head("s2", "task", ""), DirtyMark::Clear).await.unwrap();
    assert_eq!(env.store.title("s1").await.unwrap().as_deref(), Some(raw));
    assert_eq!(env.store.title("s2").await.unwrap(), None);
    assert_eq!(env.store.title("absent").await.unwrap(), None);
    let listed: serde_json::Value = serde_json::from_str(&env.store.summary("s1").await.unwrap().unwrap()).unwrap();
    assert_eq!(listed["title"], "Fix the build");

    let w = env.create("s3", None).await;
    drop(w);
    let other = tempfile::tempdir().unwrap();
    copy_tree(&env.data.join("sessions"), &other.path().join("sessions"));
    let db = other.path().join(INDEX_FILE);
    std::fs::create_dir_all(db.parent().unwrap()).unwrap();
    let old = rusqlite::Connection::open(&db).unwrap();
    old.execute_batch(crate::schema::sql::INDEX_DDL).unwrap();
    old.execute_batch(&format!(
        "ALTER TABLE sessions DROP COLUMN title; PRAGMA user_version = {};",
        3 // before `sessions.title`: rebuilt (only 17 is upgraded in place)
    ))
    .unwrap();
    drop(old);
    let store = open_index(other.path()).unwrap();
    // `session()` writes the header `{"title":"t"}`.
    assert_eq!(store.title("s3").await.unwrap().as_deref(), Some("t"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_sessions_whose_reference_set_names_a_session_are_one_index_read() {
    let env = Env::new();
    let rules = crate::offload_sources::RULES;
    let with = |id: &str, fields: serde_json::Value| {
        let mut head = head(id, "task", "t");
        for (key, value) in fields.as_object().unwrap().clone() {
            head.header.insert(key, value);
        }
        head
    };
    let known = |sources: serde_json::Value| json!({"offloadSources": sources, "offloadSourcesRules": rules});
    let mut marked = known(json!(["a"]));
    marked.as_object_mut().unwrap().extend([("offloadInheriting".to_owned(), json!("a")), ("offloadInheritingBoot".to_owned(), json!("this-boot"))]);
    env.store.upsert(with("c", known(json!(["a", "b"]))), DirtyMark::Clear).await.unwrap();
    env.store.upsert(with("h", marked), DirtyMark::Clear).await.unwrap();
    env.store.upsert(with("x", known(json!(["b"]))), DirtyMark::Clear).await.unwrap();
    env.store.upsert(with("e", known(json!([]))), DirtyMark::Clear).await.unwrap();
    let mut gone = known(json!(["a"]));
    gone.as_object_mut().unwrap().insert("deleted".to_owned(), json!(true));
    env.store.upsert(with("gone", gone), DirtyMark::Clear).await.unwrap();
    env.store.upsert(with("u", json!({})), DirtyMark::Clear).await.unwrap();
    env.store.upsert(with("o", json!({"offloadSources": ["b"]})), DirtyMark::Clear).await.unwrap();
    env.store.upsert(with("p", json!({"offloadSources": ["b"], "offloadSourcesRules": rules - 1})), DirtyMark::Clear).await.unwrap();
    let found = env.store.offload_referencers("a", "this-boot").await.unwrap();
    assert_eq!((found.sessions, found.copying), (vec!["c".to_owned(), "h".to_owned()], Some(("h".to_owned(), "a".to_owned()))));
    let unknown: Vec<&str> = found.unknown.iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(unknown, ["o", "p", "u"], "the sessions holding no set or one of earlier rules are unknown");
    let at = found.unknown[2].1;
    for (id, ordinal) in &found.unknown[..2] {
        env.store.record_offload_scan(id, *ordinal, Vec::new()).await.unwrap();
    }
    assert_eq!(env.store.offload_referencers("a", "an-earlier-boot").await.unwrap().copying, None, "a mark another boot left");
    env.store.record_offload_scan("u", at + 1, vec!["a".into()]).await.unwrap();
    assert_eq!(env.store.offload_referencers("a", "this-boot").await.unwrap().unknown, [("u".to_owned(), at)], "a scan at another ordinal");
    env.store.record_offload_scan("u", at, vec!["a".into()]).await.unwrap();
    let found = env.store.offload_referencers("a", "this-boot").await.unwrap();
    assert_eq!((found.sessions, found.unknown), (vec!["c".to_owned(), "h".to_owned(), "u".to_owned()], Vec::new()));
    env.store.upsert(with("h", known(json!(["b"]))), DirtyMark::Clear).await.unwrap();
    env.store.upsert(with("c", json!({})), DirtyMark::Clear).await.unwrap();
    let found = env.store.offload_referencers("a", "this-boot").await.unwrap();
    assert_eq!((found.sessions, found.copying), (vec!["c".to_owned(), "u".to_owned()], None));
    assert_eq!(found.unknown.into_iter().map(|(id, _)| id).collect::<Vec<_>>(), ["c"]);
    // The earlier-rules sets of `o` and `p`, scanned to nothing, still count.
    assert_eq!(env.store.offload_referencers("b", "this-boot").await.unwrap().sessions, ["c", "h", "o", "p", "x"]);
}

/// The index holds no user data (FORMAT.md §8): a `user_version` 8 index (no `user_name` column) is not refused or altered, it is
/// rebuilt from the logs, and the rebuilt row carries the name the user gave, which only the log header held.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_index_without_the_user_name_is_rebuilt_with_it() {
    let env = Env::new();
    let w = env.create("s1", None).await;
    let change = json!({"k":"meta","change":{"inline":{"set":{"title":"Mine","titleSource":"user"},"unset":[]}}});
    let (w, _) = env.commit(w, vec![rec(change)]).await;
    drop(w);
    let other = tempfile::tempdir().unwrap();
    copy_tree(&env.data.join("sessions"), &other.path().join("sessions"));
    let db = other.path().join(INDEX_FILE);
    std::fs::create_dir_all(db.parent().unwrap()).unwrap();
    let old = rusqlite::Connection::open(&db).unwrap();
    old.execute_batch(crate::schema::sql::INDEX_DDL).unwrap();
    old.execute_batch("ALTER TABLE sessions DROP COLUMN user_name; PRAGMA user_version = 8;").unwrap();
    drop(old);
    let store = open_index(other.path()).unwrap();
    // The rows are projected behind the open.
    store.reconciled().await.unwrap();
    let conn = rusqlite::Connection::open(&db).unwrap();
    let version: i32 = conn.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
    assert_eq!(version, crate::schema::sql::INDEX_USER_VERSION);
    let name: Option<String> = conn.query_row("SELECT user_name FROM sessions WHERE id = 's1'", [], |r| r.get(0)).unwrap();
    assert_eq!(name.as_deref(), Some("Mine"));
    drop(store);
}

/// An index of version 18 (its `listed` rows without `modelParameters`) is brought to 19 in place, not rebuilt: the member is
/// taken from the summary where only an object gives it, and a row whose summary does not tell (an array's, an absent member's)
/// is repaired from its log; every other table keeps its rows.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_index_of_version_18_is_brought_to_19_in_place() {
    let env = Env::new();
    for (id, parameters) in [("obj", Some(json!({"temperature": 0.2}))), ("empty", Some(json!({}))), ("arr", Some(json!([1, 2]))), ("none", None)] {
        let w = env.create(id, None).await;
        env.mark(id).await;
        let mut batch = vec![user(&format!("{id}u"), "ask"), answer(&format!("{id}a"))];
        if let Some(parameters) = parameters {
            batch.push(rec(json!({"k":"meta","change":{"inline":{"set":{"modelParameters": parameters},"unset":[]}}})));
        }
        let (w, _) = env.commit(w, batch).await;
        env.retire(w).await.unwrap();
    }
    env.store.close();
    let other = tempfile::tempdir().unwrap();
    copy_tree(&env.data.join("sessions"), &other.path().join("sessions"));
    let db = other.path().join(INDEX_FILE);
    std::fs::create_dir_all(db.parent().unwrap()).unwrap();
    for suffix in ["", "-wal"] {
        let from = PathBuf::from(format!("{}{suffix}", env.data.join(INDEX_FILE).display()));
        if from.exists() {
            std::fs::copy(&from, format!("{}{suffix}", db.display())).unwrap();
        }
    }
    let old = rusqlite::Connection::open(&db).unwrap();
    old.execute_batch("UPDATE sessions SET listed = json_remove(listed, '$.modelParameters'); PRAGMA user_version = 18;").unwrap();
    let rows_of = |c: &rusqlite::Connection| -> i64 {
        c.query_row("SELECT (SELECT count(*) FROM history) + (SELECT count(*) FROM message_rows)", [], |r| r.get(0)).unwrap()
    };
    let before = rows_of(&old);
    assert!(before > 0);
    drop(old);

    let store = open_index(other.path()).unwrap();
    assert!(!store.rebuilding(), "an index of version 18 is not rebuilt");
    assert_eq!(store.repairs().owed, 2, "only the rows whose summary does not tell are repaired");
    store.reconciled().await.unwrap();
    let conn = rusqlite::Connection::open(&db).unwrap();
    assert_eq!(conn.pragma_query_value(None, "user_version", |r| r.get::<_, i32>(0)).unwrap(), crate::schema::sql::INDEX_USER_VERSION);
    assert_eq!(rows_of(&conn), before, "the history and message rows are kept");
    let listed = |id: &str| -> serde_json::Value {
        let text: String = conn.query_row("SELECT listed FROM sessions WHERE id = ?1 AND dirty = 0", [id], |r| r.get(0)).unwrap();
        serde_json::from_str(&text).unwrap()
    };
    assert_eq!(listed("obj")["modelParameters"], json!({"temperature": 0.2}), "taken from the summary");
    assert_eq!(listed("empty")["modelParameters"], json!({}), "taken from the summary");
    assert_eq!(listed("arr")["modelParameters"], json!([1, 2]), "repaired from the log, as the header holds it");
    assert!(listed("none").get("modelParameters").is_none(), "repaired from the log: absent stays absent");
    drop(store);
}

/// A listing reads a session's listed header members from its catalog row (FORMAT.md §8.2 `sessions.listed`), so it opens
/// no log: the row holds those members and nothing else of the header, and a row behind its log is not an answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_catalog_row_holds_the_header_members_a_listing_reads() {
    let env = Env::new();
    let w = env.create("s1", None).await;
    let set = json!({"title":"Mine","agentTag":"t1","totalToolCalls":7,"archivedAt":5,"systemPrompt":"a long prompt"});
    let (w, _) = env.commit(w, vec![rec(json!({"k":"meta","change":{"inline":{"set":set,"unset":[]}}}))]).await;
    drop(w);
    let other = tempfile::tempdir().unwrap();
    copy_tree(&env.data.join("sessions"), &other.path().join("sessions"));
    let store = open_index(other.path()).unwrap();
    // Until its rows are projected behind the open, the session is its record's to answer.
    store.reconciled().await.unwrap();
    let row = store.listed("s1").await.unwrap().expect("a row level with its log answers").expect("a session with a record");
    let listed: serde_json::Value = serde_json::from_str(&row).unwrap();
    assert_eq!(listed["title"], json!("Mine"));
    assert_eq!(listed["agentTag"], json!("t1"));
    assert_eq!(listed["totalToolCalls"], json!(7));
    assert_eq!(listed["archivedAt"], json!(5));
    assert!(listed.get("systemPrompt").is_none(), "{listed}");
    assert_eq!(store.listed("s2").await.unwrap(), None);
    let conn = rusqlite::Connection::open(other.path().join(INDEX_FILE)).unwrap();
    conn.execute("UPDATE sessions SET dirty = 1 WHERE id = 's1'", []).unwrap();
    drop(conn);
    assert_eq!(store.listed("s1").await.unwrap(), None);
    drop(store);
}

/// An index written before `message_rows` carried frame locations (`user_version` 1) is
/// never opened as it is: the open rebuilds it from the logs, equal to a fresh projection.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_index_of_the_previous_shape_is_rebuilt_from_the_logs() {
    let env = Env::new();
    // A header without `updatedAt` takes the projection's clock (`Date.now()`), which two
    // projections never share.
    let dated = || rec(json!({"k":"meta","change":{"inline":{"set":{"updatedAt":1700000000000u64},"unset":[]}}}));
    let base = env.create("b0", None).await;
    let rewind = rec(json!({"k":"rewind","to_ordinal":3,"reason":"edit"}));
    let (base, _) = env.commit(base, vec![dated(), item("b1"), user("b2", "first ask"), rewind, item("b3")]).await;
    drop(base);
    let child = env.create("c0", Some(("b0", 4))).await;
    let (child, _) = env.commit(child, vec![dated()]).await;
    let (child, _) = env.commit(child, vec![user("c1", "second ask"), answer("c2")]).await;
    drop(child);
    let fresh = env.data.join("fresh.sqlite");
    project_index(&env.data, &fresh, &["b0".to_owned(), "c0".to_owned()]).unwrap();

    let other = tempfile::tempdir().unwrap();
    copy_tree(&env.data.join("sessions"), &other.path().join("sessions"));
    let db = other.path().join(INDEX_FILE);
    std::fs::create_dir_all(db.parent().unwrap()).unwrap();
    let old = rusqlite::Connection::open(&db).unwrap();
    old.execute_batch(crate::schema::sql::INDEX_DDL).unwrap();
    old.execute_batch(
        "ALTER TABLE message_rows DROP COLUMN file_no;
         ALTER TABLE message_rows DROP COLUMN frame_offset;
         ALTER TABLE message_rows DROP COLUMN frame_len;
         PRAGMA user_version = 1;",
    )
    .unwrap();
    drop(old);

    let store = open_index(other.path()).unwrap();
    // The rows are projected behind the open.
    store.reconciled().await.unwrap();
    let version: i32 = rusqlite::Connection::open(&db).unwrap().pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
    assert_eq!(version, crate::schema::sql::INDEX_USER_VERSION);
    let rebuilt = dump(&db);
    assert!(rebuilt.iter().any(|(t, rows)| t == "sessions" && rows.len() == 2));
    let want = dump(&fresh);
    // The rebuild projects the most recent session first, the projection in id order: the rows take other `sid`s, which the
    // title search index is keyed by. The rows are compared without them.
    let but_sid = |db: &Path| -> Vec<Vec<rusqlite::types::Value>> {
        let conn = rusqlite::Connection::open(db).unwrap();
        let mut stmt = conn.prepare("SELECT * FROM sessions ORDER BY id").unwrap();
        let width = stmt.column_count();
        stmt.query_map([], |r| (1..width).map(|i| r.get(i)).collect()).unwrap().collect::<Result<_, _>>().unwrap()
    };
    assert_eq!(but_sid(&db), but_sid(&fresh));
    for ((table, got), (_, want)) in rebuilt.iter().zip(&want) {
        if table == "sessions" || table.starts_with("session_search") {
            continue;
        }
        if table == "worker_revision" {
            // The runtime numbers an index it builds afresh, the projection of a migration leaves 0: the generation is what tells a rebuilt index from the one before.
            assert_ne!(got, want, "{table}");
            continue;
        }
        assert_eq!(got, want, "{table}");
    }
    assert_eq!(rebuilt.len(), want.len());
    drop(store);
}

/// A rebuild over one log without a readable `session` frame and one with a bad frame in
/// the middle indexes every other session; the first is unlisted, the second keeps the
/// rows before its damage, and both carry their damage.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rebuild_marks_unreadable_logs_damaged_and_indexes_the_rest() {
    let env = Env::new();
    let b = env.create("b0", None).await;
    let (b, _) = env.commit(b, vec![user("b1", "ask"), answer("b2")]).await;
    drop(b);
    let y = env.create("y0", None).await;
    // Two writes: the damaged record is a write of its own (a damaged group is damaged whole, FORMAT.md §3.6).
    let (y, _) = env.commit(y, vec![user("y1", "kept"), answer("y2")]).await;
    let (y, _) = env.commit(y, vec![user("y3", "lost")]).await;
    drop(y);
    let z = env.create("z0", Some(("y0", 4))).await;
    drop(z);

    let other = tempfile::tempdir().unwrap();
    let sessions = other.path().join("sessions");
    copy_tree(&env.data.join("sessions"), &sessions);
    std::fs::create_dir_all(sessions.join("x0")).unwrap();
    std::fs::write(sessions.join("x0").join(log_name(0)), b"not a log\n").unwrap();
    let y_log = sessions.join("y0").join(log_name(0));
    let mut bytes = std::fs::read(&y_log).unwrap();
    let at = bytes.windows(4).rposition(|w| w == b"lost").unwrap();
    bytes[at] = b'L';
    std::fs::write(&y_log, bytes).unwrap();

    let store = open_index(other.path()).unwrap();
    for id in ["b0", "y0", "z0"] {
        assert!(store.summary(id).await.unwrap().is_some(), "{id}");
    }
    assert_eq!(store.summary("x0").await.unwrap(), None);
    let conn = rusqlite::Connection::open(other.path().join(INDEX_FILE)).unwrap();
    let state = |id: &str| -> (String, Option<serde_json::Value>, i64) {
        conn.query_row("SELECT status, damage, row_count FROM sessions WHERE id = ?1", [id], |r| {
            Ok((r.get(0)?, r.get::<_, Option<String>>(1)?.map(|d| serde_json::from_str(&d).unwrap()), r.get(2)?))
        })
        .unwrap()
    };
    assert_eq!(state("b0"), ("ok".into(), None, 2));
    let (status, damage, rows) = state("x0");
    let damage = damage.unwrap();
    assert_eq!((status.as_str(), rows), ("damaged", 0));
    assert_eq!(damage["path"], sessions.join("x0").join(log_name(0)).to_string_lossy().as_ref());
    assert!(!damage["error"].as_str().unwrap().is_empty());
    let (status, damage, rows) = state("y0");
    let damage = damage.unwrap();
    assert_eq!((status.as_str(), rows), ("damaged", 2));
    assert_eq!((damage["file_no"].as_u64(), damage["ordinal"].as_u64()), (Some(0), Some(3)));
    assert_eq!(damage["path"], y_log.to_string_lossy().as_ref());
    drop(store);
}

/// The model ids of the boundaries on every divider of the lineage's display history.
async fn divider_switches(store: &SqliteStore, levels: Vec<LineageLevel>) -> Vec<(String, Vec<String>)> {
    let mut out = Vec::new();
    for level in 0..levels.len() {
        for d in store.dividers(levels.clone(), None, level, 0, u64::MAX).await.unwrap() {
            out.push((d.cid, d.model_switches.into_iter().map(|m| m.model_id).collect()));
        }
    }
    out
}

/// Each page row with the model ids of its boundaries.
fn switched(rows: &[HistoryRow]) -> Vec<(String, Vec<String>)> {
    rows.iter().map(|r| (r.iid.clone(), r.model_switches.iter().map(|m| m.model_id.as_str().to_owned()).collect())).collect()
}
/// `thread/list`'s `archived` and `cwd` filters apply before the page is cut.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lead_pages_filter_before_they_are_cut() {
    use crate::sqlite::lead::LeadFilter;
    let env = Env::new();
    for (id, updated, cwd, archived_at) in [("f1", 30, "C:/a", 5), ("f2", 20, "C:/b", 0), ("f3", 10, "C:/a", 0)] {
        let mut h = head(id, "task", "Title");
        h.header.insert("updatedAt".into(), updated.into());
        h.header.insert("cwd".into(), cwd.into());
        if archived_at > 0 {
            h.header.insert("archivedAt".into(), archived_at.into());
        }
        env.store.upsert(h, DirtyMark::Clear).await.unwrap();
    }
    let ids = |page: crate::sqlite::lead::LeadPage| page.rows.iter().map(|r| r.row["id"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
    let all = env.store.lead_page(None, LeadFilter::default(), 10).await.unwrap();
    assert_eq!(ids(all), ["f1", "f2", "f3"]);
    let live = env.store.lead_page(None, LeadFilter { archived: Some(false), cwd: None }, 10).await.unwrap();
    assert_eq!(ids(live), ["f2", "f3"]);
    let archived = env.store.lead_page(None, LeadFilter { archived: Some(true), cwd: None }, 10).await.unwrap();
    assert_eq!((ids(archived.clone()), archived.rows[0].archived), (vec!["f1".to_owned()], true));
    let here = env.store.lead_page(None, LeadFilter { archived: Some(false), cwd: Some("C:/a".into()) }, 1).await.unwrap();
    assert_eq!((ids(here.clone()), here.more), (vec!["f3".to_owned()], false));
    let cut = env.store.lead_page(None, LeadFilter { archived: None, cwd: Some("C:/a".into()) }, 1).await.unwrap();
    assert_eq!((ids(cut.clone()), cut.more), (vec!["f1".to_owned()], true));
}

/// The header of a session as the sweep and the heartbeat's catalog read it.
fn listed_head(id: &str, fields: serde_json::Value) -> CatalogHead {
    let mut header = fields.as_object().unwrap().clone();
    header.insert("id".into(), json!(id));
    CatalogHead { session: id.into(), log_id: LOG_ID.into(), base_session: None, header: header.into() }
}
/// The sweep's conversation count is Node's `conversationCountOf`: user and assistant messages only
/// (`message_rows.counted`, the rule `messageCount` is kept by), never tool or system ones.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_listed_message_count_is_the_user_and_assistant_messages() {
    let env = Env::new();
    let w = env.create("c1", None).await;
    let (_w, _) = env
        .commit(
            w,
            vec![
                message("u1", json!({"role":"user","content":"hi"})),
                message("t1", json!({"role":"assistant","content":"plan","toolCalls":[{"id":"c1"}]})),
                message("r1", json!({"role":"tool","content":"out","toolCallId":"c1"})),
                message("s1", json!({"role":"system","content":"note"})),
                message("a1", json!({"role":"assistant","content":"done"})),
            ],
        )
        .await;
    let swept = env.store.sweep_sessions(env.data.join("sessions")).await.unwrap();
    assert_eq!(swept[0].message_count, 3);
}

/// `context_len_on_lane` is the length of the context read, counted from the index alone: through a compaction, a rewind, a
/// fork's lineage and a context longer than one index page.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_context_length_is_the_length_of_the_context_read() {
    let env = Env::new();
    async fn same(env: &Env, levels: Vec<LineageLevel>, cut: Option<u64>) -> usize {
        let (store, lv) = (env.store.clone(), levels.clone());
        let len = tokens().interactive_io.submit(&CancellationToken::new(), move |l| store.context_len_on_lane(l, &lv, cut).unwrap()).unwrap().await.unwrap();
        assert_eq!(len, context_bodies(env, levels, cut, 500).await.len());
        len
    }
    let own = || lineage(&[("s1", None)]);
    let w = env.create("s1", None).await;
    let (w, _) = env.commit(w, vec![user("a", "one"), user("b", "two"), answer("c")]).await;
    assert_eq!(same(&env, own(), None).await, 3);
    let compacted = rec(json!({"k":"compacted","cid":"k1","replacement":{"inline":[
        {"iid":"sum","body":{"role":"user","content":"summary"}},
        {"iid":"c","body":{"role":"assistant","content":"c kept"}}]}}));
    let (w, _) = env.commit(w, vec![compacted, user("d", "three")]).await;
    assert_eq!(same(&env, own(), None).await, 3, "from the compaction");
    let (w, _) = env.commit(w, (0..4500).map(|n| user(&format!("p{n}"), "x")).collect()).await;
    assert_eq!(same(&env, own(), None).await, 4503, "past one index page");
    let (w, _) = env.commit(w, vec![rec(json!({"k":"rewind","to_ordinal":6,"reason":"edit"}))]).await;
    assert_eq!(same(&env, own(), None).await, 3, "rewound");
    let fork = env.create("f1", Some(("s1", 6))).await;
    let (_fork, _) = env.commit(fork, vec![user("f", "own")]).await;
    assert_eq!(same(&env, lineage(&[("f1", None), ("s1", Some(6))]), None).await, 4, "a fork's lineage");
    drop(w);
}

/// `context_page_from_on_lane` reads the context without its first `skip` rows: what is read is the whole read's tail, bodies and
/// order, and only those rows' frames are read (the page holds the rows left); through a compaction, a rewind, a fork's lineage
/// and a context longer than one index page.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_context_read_from_a_row_is_the_tail_of_the_whole_read() {
    use crate::context::*;
    let env = Env::new();
    async fn from(env: &Env, levels: Vec<LineageLevel>, cut: Option<u64>, skip: usize) -> (usize, Vec<(String, serde_json::Value)>) {
        let (io, cpu) = (tokens().interactive_io, tokens().cpu_interactive);
        let (store, sessions) = (env.store.clone(), env.data.join("sessions"));
        let page =
            io.submit(&CancellationToken::new(), move |l| store.context_page_from_on_lane(l, &sessions, &levels, cut, skip)).unwrap().await.unwrap().unwrap();
        let rows = page.rows.len();
        let decoded = cpu.submit(&CancellationToken::new(), move |l| decode_context(l, page)).unwrap().await.unwrap().unwrap();
        assert!(decoded.next.is_none());
        let blobs = if decoded.needs_blobs() {
            let store = BlobStore::new(&env.data);
            io.submit(&CancellationToken::new(), move |l| read_context_blobs(l, &store, &decoded).map(|b| (decoded, b)).unwrap()).unwrap().await.unwrap()
        } else {
            (decoded, ContextBlobs::default())
        };
        let messages = cpu.submit(&CancellationToken::new(), move |l| finish_context(l, blobs.0, blobs.1)).unwrap().await.unwrap().unwrap();
        (rows, messages.into_iter().map(|m| (m.iid, m.body)).collect())
    }
    async fn same(env: &Env, levels: Vec<LineageLevel>, cut: Option<u64>) {
        let whole = context_bodies(env, levels.clone(), cut, 500).await;
        for skip in [0, 1, 2, whole.len() / 2, whole.len().saturating_sub(1), whole.len(), whole.len() + 3] {
            let (rows, read) = from(env, levels.clone(), cut, skip).await;
            assert_eq!(read, whole[skip.min(whole.len())..], "from row {skip} of {}", whole.len());
            assert_eq!(rows, whole.len().saturating_sub(skip), "the frames of the rows left only, from row {skip}");
        }
    }
    let own = || lineage(&[("s1", None)]);
    let w = env.create("s1", None).await;
    let (w, _) = env.commit(w, vec![user("a", "one"), user("b", "two"), answer("c")]).await;
    same(&env, own(), None).await;
    let compacted = rec(json!({"k":"compacted","cid":"k1","replacement":{"inline":[
        {"iid":"sum","body":{"role":"user","content":"summary"}},
        {"iid":"c","body":{"role":"assistant","content":"c kept"}}]}}));
    let (w, _) = env.commit(w, vec![compacted, user("d", "three")]).await;
    same(&env, own(), None).await;
    let (w, _) = env.commit(w, (0..4500).map(|n| user(&format!("p{n}"), "x")).collect()).await;
    same(&env, own(), None).await;
    let (w, _) = env.commit(w, vec![rec(json!({"k":"rewind","to_ordinal":6,"reason":"edit"}))]).await;
    same(&env, own(), None).await;
    let fork = env.create("f1", Some(("s1", 6))).await;
    let (_fork, _) = env.commit(fork, vec![user("f", "own")]).await;
    same(&env, lineage(&[("f1", None), ("s1", Some(6))]), None).await;
    drop(w);
}

fn attachment(bytes: &[u8]) -> crate::encode::PendingBlob {
    crate::encode::PendingBlob { digest: crate::blobs::digest_of(bytes), bytes: bytes.to_vec() }
}
fn item_with_ref(iid: &str, blob: &crate::encode::PendingBlob) -> Encoded {
    let record = json!({"k":"item","iid":iid,"role":"user","form":"message","model":true,"visible":true,
        "refs":[blob.digest.as_str()],"body":{"inline":{"content":iid,"role":"user"}}});
    Encoded::new(serde_json::from_value(record).unwrap(), vec![blob.clone()]).unwrap()
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_blob_whose_frame_was_rolled_back_stays_published() {
    let env = Env::new();
    let blob = attachment(b"rolled back attachment");
    let w = env.create("s1", None).await;
    env.io.0.lock().unwrap().write = 1;
    let (w, r) = env.append(w, vec![item_with_ref("a", &blob)]).await;
    assert!(matches!(r, Err(AppendError::BarrierFailed(_))));
    drop(w);
    let path = BlobStore::new(&env.data).path(&blob.digest);
    assert!(path.is_file(), "published before the barrier");
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn open_reads_a_bounded_tail_and_rotation_starts_with_a_checkpoint() {
    use crate::schema::frame::*;
    let env = Env::new();
    let rotate_at = REVERSE_SCAN_MAX + 2 * CHECKPOINT_EVERY;
    let mut w = env.create("s1", None).await;
    w.set_rotate_at(rotate_at);
    // Write past REVERSE_SCAN_MAX in ~2 MiB batches so log.000000 exceeds the read bound before rotating.
    let (mut n, mut built, mut committed) = (0, std::time::Duration::ZERO, std::time::Duration::ZERO);
    let mut before_rotation_read = None;
    while env.dir("s1").join(log_name(1)).metadata().is_err() {
        let at = std::time::Instant::now();
        let batch = (0..10).map(|i| big_item(&format!("i{}", n + i))).collect();
        built += at.elapsed();
        n += 10;
        let at = std::time::Instant::now();
        w = env.commit(w, batch).await.0;
        committed += at.elapsed();
        if env.dir("s1").join(log_name(1)).metadata().is_err()
            && std::fs::metadata(env.dir("s1").join(log_name(0))).unwrap().len() > REVERSE_SCAN_MAX + MAX_FRAME_LEN as u64 + 1
        {
            before_rotation_read = Some((n, env.reopen("s1").await));
        }
    }
    eprintln!("{n} items: built in {built:?}, committed in {committed:?}");
    drop(w);
    let (before_n, before) = before_rotation_read.expect("log.000000 exceeded REVERSE_SCAN_MAX before rotating");
    assert_eq!((before.status, before.fold.rows), (LogStatus::Clean, before_n as u64));
    assert!(before.bytes_read <= REVERSE_SCAN_MAX + MAX_FRAME_LEN as u64 + 1, "{}", before.bytes_read);
    assert!(before.bytes_read <= 5 * 1024 * 1024 + MAX_FRAME_LEN as u64, "SM §11.8: ≤ 5 MiB + state");

    let files = list_logs(&env.dir("s1")).unwrap();
    assert_eq!(files, [0, 1]);
    assert!(std::fs::metadata(env.dir("s1").join(log_name(0))).unwrap().len() <= rotate_at);
    // The rotated file starts with a checkpoint frame (its header names the ordinal).
    let bytes = std::fs::read(env.dir("s1").join(log_name(1))).unwrap();
    let ordinal = u64::from_str_radix(std::str::from_utf8(&bytes[..ORDINAL_DIGITS]).unwrap(), 16).unwrap();
    let first = read_forward_unlaned(&env.dir("s1"), crate::schema::checkpoint::FramePos { ordinal, file_no: 1, offset: 0 }, 1).unwrap();
    assert!(matches!(first.frames[0].0, crate::schema::record::Record::Checkpoint(_)));

    let at = std::time::Instant::now();
    let opened = env.reopen("s1").await;
    eprintln!("reopened in {:?}", at.elapsed());
    assert_eq!((opened.status, opened.fold.rows), (LogStatus::Clean, n as u64));
    // Independent of history length: the reverse scan window plus the frame before it.
    assert!(opened.bytes_read <= REVERSE_SCAN_MAX + MAX_FRAME_LEN as u64 + 1, "{}", opened.bytes_read);
    assert!(opened.bytes_read <= 5 * 1024 * 1024 + MAX_FRAME_LEN as u64, "SM §11.8: ≤ 5 MiB + state");
}
#[test]
fn the_codec_moves_large_bodies_to_blobs_and_refs_them() {
    let small = crate::encode::encode_record(item("a").record().clone()).unwrap();
    assert!(small.blobs().is_empty());
    // Above INLINE_MAX (256 KiB): the size rule moves the body out of line.
    let mut over = big_item("b").record().clone();
    if let crate::schema::record::Record::Item(r) = &mut over {
        r.body = crate::schema::blob::Slot::Inline(json!({"content": "x".repeat(300 << 10)}));
    }
    let big = crate::encode::encode_record(over).unwrap();
    let Some(blob) = big.blobs().first() else { panic!("no blob") };
    let crate::schema::record::Record::Item(r) = big.record() else { panic!() };
    assert!(matches!(r.body, crate::schema::blob::Slot::Blob(_)));
    assert_eq!(r.refs.as_slice(), std::slice::from_ref(&blob.digest));
    let mut huge = big_item("c").record().clone();
    if let crate::schema::record::Record::Item(r) = &mut huge {
        r.body = crate::schema::blob::Slot::Inline(json!({"content": "x".repeat(easyhub_protocol::MAX_BLOB_BYTES as usize)}));
    }
    assert!(matches!(crate::encode::encode_record(huge), Err(crate::encode::EncodeError::ItemTooLarge { .. })));
}
/// A prompt over what the inline body leaves of `INLINE_MAX` moves to a blob of its own,
/// listed in `refs`; the log and the index give back the text.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_large_prompt_moves_to_a_blob_and_round_trips() {
    use crate::schema::blob::Slot;
    use crate::schema::record::Record;
    let with_prompt = |body: usize, prompt: &str| {
        let Record::Item(mut r) = user("u1", "x").record().clone() else { panic!() };
        r.body = Slot::Inline(json!({"content": "b".repeat(body), "role": "user"}));
        r.prompt = Some(Slot::Inline(prompt.to_owned()));
        crate::encode::encode_record(Record::Item(r)).unwrap()
    };
    // Each fits INLINE_MAX alone, together they do not: the prompt moves.
    let shared = with_prompt(200 << 10, &"q".repeat(100 << 10));
    let Record::Item(r) = shared.record() else { panic!() };
    assert!(matches!((&r.body, &r.prompt), (Slot::Inline(_), Some(Slot::Blob(_)))));
    assert!(shared.payload().len() <= crate::schema::frame::MAX_FRAME_PAYLOAD);

    let env = Env::new();
    let text = format!("ask {}", "p".repeat(300 << 10));
    let encoded = with_prompt(10, &text);
    let Record::Item(r) = encoded.record() else { panic!() };
    let Some(Slot::Blob(blob)) = &r.prompt else { panic!("inline prompt") };
    let digest = blob.descriptor().digest.clone();
    assert_eq!(r.refs.as_slice(), std::slice::from_ref(&digest));
    let w = env.create("s1", None).await;
    let (w, _) = env.commit(w, vec![encoded]).await;
    drop(w);
    assert_eq!(prompts(&env, "s1").await, vec![text.clone()]);

    let dir = env.dir("s1");
    let first = first_ordinal_unlaned(&dir).unwrap();
    let start = crate::schema::checkpoint::FramePos { ordinal: first, file_no: 0, offset: 0 };
    let read = read_forward_unlaned(&dir, start, 1 << 20).unwrap();
    let logged = read.frames.iter().find_map(|(record, ..)| match record {
        Record::Item(item) => item.prompt.clone(),
        _ => None,
    });
    let Some(Slot::Blob(logged)) = logged else { panic!("logged prompt") };
    let bytes = BlobStore::new(&env.data).read_unlaned(&logged.descriptor().digest).unwrap();
    assert_eq!(serde_json::from_slice::<String>(&bytes).unwrap(), text);
}
/// A process that ends after the boot reconcile projected a crash-cut tail but before it wrote
/// the session's row leaves the cursor at the log's end and the row stale: the next boot
/// still reconciles the session, and its row is the one a rebuild from the log writes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_boot_ended_between_the_projection_and_the_row_reconciles_again() {
    let env = Env::new();
    // A header with its own `updatedAt`: the row does not take the clock of its write.
    let header = json!({"k":"session","v":2,"id":"s1","log_id":LOG_ID,"header":{"inline":{"title":"t","updatedAt":5}}});
    let w = env.create_from("s1", rec(header)).await;
    let (w, _) = env.commit(w, vec![item("a")]).await;
    let (_w, acked) = env.append(w, vec![item("b"), item("c")]).await;
    let end = acked.unwrap().positions.last().unwrap().ordinal + 1;
    crate::sqlite::reconcile_seam::arm(&env.data);
    let ended = open_index(&env.data).unwrap();
    let outcome =
        easyhub_rt::time::timeout(std::time::Duration::from_secs(60), ended.reconciled()).await.expect("the reconcile the seam ended answered within 60 s");
    assert!(matches!(outcome, Err(DbError::Stopped)));
    drop(ended);
    let reopened = open_index(&env.data).unwrap();
    let projected =
        easyhub_rt::time::timeout(std::time::Duration::from_secs(60), reopened.projected("s1")).await.expect("the reconciled cursor answered within 60 s");
    assert_eq!(projected.unwrap().unwrap().ordinal, end);
    drop(reopened);
    let rebuilt = tempfile::tempdir().unwrap();
    copy_tree(&env.dir("s1"), &rebuilt.path().join("sessions").join("s1"));
    drop(open_built(rebuilt.path()));
    assert_eq!(session_rows(&env.data), session_rows(rebuilt.path()));
}

/// A boot reconcile whose index cursor stopped behind the log's newest checkpoint reads the log from the anchor before the
/// cursor, not from its first frame: a damaged frame before that anchor is never read, and the session reconciles to its end.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reconcile_behind_the_newest_checkpoint_reads_from_the_anchor_before_its_cursor() {
    let env = Env::new();
    let w = env.create("s1", None).await;
    let w = env.commit(w, vec![item("a")]).await.0;
    let w = env.commit(w, (0..6).map(|i| big_item(&format!("p{i}"))).collect()).await.0;
    let w = env.commit(w, vec![item("b")]).await.0;
    let cursor = env.store.projected("s1").await.unwrap().unwrap();
    let (w, unprojected) = env.append(w, (0..6).map(|i| big_item(&format!("q{i}"))).collect()).await;
    unprojected.unwrap();
    let (w, acked) = env.append(w, vec![item("c")]).await;
    let end = acked.unwrap().positions.last().unwrap().ordinal + 1;
    drop(w);
    let dir = env.dir("s1");
    let checkpoints = checkpoints_of(&dir);
    assert!(checkpoints.first().is_some_and(|&first| first < cursor.ordinal), "an anchor before the cursor: {checkpoints:?}, {cursor:?}");
    assert!(checkpoints.last().is_some_and(|&last| last >= cursor.ordinal), "the newest anchor past the cursor: {checkpoints:?}, {cursor:?}");
    let path = dir.join(log_name(0));
    let mut bytes = std::fs::read(&path).unwrap();
    let needle = br#""iid":"a""#;
    let at = bytes.windows(needle.len()).position(|window| window == needle).expect("the first item's frame");
    bytes[at + needle.len() - 2] = b'z';
    std::fs::write(&path, bytes).unwrap();
    let reopened = open_index(&env.data).unwrap();
    let reconciled = easyhub_rt::time::timeout(std::time::Duration::from_secs(60), reopened.reconciled()).await.expect("the reconcile answered within 60 s");
    assert!(reconciled.is_ok(), "{reconciled:?}");
    assert_eq!(reopened.projected("s1").await.unwrap().unwrap().ordinal, end);
    drop(reopened);
    let conn = rusqlite::Connection::open(env.data.join(INDEX_FILE)).unwrap();
    let (status, damage, rows): (String, Option<String>, i64) =
        conn.query_row("SELECT status, damage, row_count FROM sessions WHERE id = 's1'", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
    assert_eq!((status.as_str(), damage, rows), ("ok", None, 15));
}

/// Checkpoint A, the index cursor, a rewind to before A, checkpoint B: the reconcile restores the fold from A, and the rewind
/// reaches rows A's state does not hold. It is folded all the same, from the log's first frame: the session's rows, cursor and
/// status are those of a rebuild from the log, and no damage is recorded.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rewind_behind_the_anchor_before_the_cursor_reconciles_as_a_fold_from_the_first_frame() {
    let env = Env::new();
    let w = env.create_from("s1", stamped_session("s1")).await;
    let w = env.commit(w, vec![item("a"), item("b")]).await.0;
    let w = env.commit(w, (0..6).map(|i| big_item(&format!("p{i}"))).collect()).await.0;
    let w = env.commit(w, vec![item("c")]).await.0;
    let cursor = env.store.projected("s1").await.unwrap().unwrap();
    let (w, rewound) = env.append(w, vec![rec(json!({"k":"rewind","to_ordinal":2,"reason":"edit"}))]).await;
    rewound.unwrap();
    let (w, unprojected) = env.append(w, (0..6).map(|i| big_item(&format!("q{i}"))).collect()).await;
    unprojected.unwrap();
    let (w, acked) = env.append(w, vec![item("d")]).await;
    let end = acked.unwrap().positions.last().unwrap().ordinal + 1;
    drop(w);
    let dir = env.dir("s1");
    let checkpoints = checkpoints_of(&dir);
    let a = checkpoints.iter().copied().rfind(|&at| at < cursor.ordinal).expect("a checkpoint before the cursor");
    assert!(2 < a && checkpoints.last().is_some_and(|&b| b > cursor.ordinal), "the rewind's target, A, the cursor, B: {checkpoints:?}, {cursor:?}");
    let reopened = open_index(&env.data).unwrap();
    let reconciled = easyhub_rt::time::timeout(std::time::Duration::from_secs(60), reopened.reconciled()).await.expect("the reconcile answered within 60 s");
    assert!(reconciled.is_ok(), "{reconciled:?}");
    assert_eq!(reopened.projected("s1").await.unwrap().unwrap().ordinal, end);
    let (rows, _) = reopened.history_page(lineage(&[("s1", None)]), None, None, 20).await.unwrap();
    drop(reopened);
    let rebuilt = tempfile::tempdir().unwrap();
    copy_tree(&dir, &rebuilt.path().join("sessions").join("s1"));
    let fresh = open_index(rebuilt.path()).unwrap();
    let (expected, _) = fresh.history_page(lineage(&[("s1", None)]), None, None, 20).await.unwrap();
    drop(fresh);
    assert_eq!(iids(&rows), ["d", "q5", "q4", "q3", "q2", "q1", "q0", "a"]);
    assert_eq!(rows, expected);
    assert_eq!(session_rows(&env.data), session_rows(rebuilt.path()));
    let conn = rusqlite::Connection::open(env.data.join(INDEX_FILE)).unwrap();
    let (status, damage): (String, Option<String>) =
        conn.query_row("SELECT status, damage FROM sessions WHERE id = 's1'", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!((status.as_str(), damage), ("ok", None));
}

/// A session frame whose header carries its own `updatedAt`: the row does not take the clock of its write, so it compares
/// with a rebuild's.
fn stamped_session(id: &str) -> Encoded {
    rec(json!({"k":"session","v":2,"id":id,"log_id":LOG_ID,"header":{"inline":{"title":"t","updatedAt":5}}}))
}

/// The ordinals of the checkpoint frames of the log in `dir`.
fn checkpoints_of(dir: &Path) -> Vec<u64> {
    use crate::schema::record::Record;
    let mut checkpoints = Vec::new();
    let mut pos = crate::schema::checkpoint::FramePos { ordinal: first_ordinal_unlaned(dir).unwrap(), file_no: 0, offset: 0 };
    loop {
        let read = read_forward_unlaned(dir, pos, 1 << 20).unwrap();
        checkpoints.extend(read.frames.iter().filter(|(record, ..)| matches!(record, Record::Checkpoint(_))).map(|(_, at, _)| at.ordinal));
        match read.next {
            crate::log::ForwardEnd::More(next) => pos = next,
            crate::log::ForwardEnd::Done { torn: false, .. } => return checkpoints,
            other => panic!("the log reads to a clean end: {other:?}"),
        }
    }
}

/// [`open_index`] of `data` once the repairs owed at open ended: an index made anew holds its rows from then on.
fn open_built(data: &Path) -> SqliteStore {
    let store = open_index(data).unwrap();
    let repairs = store.reconciled();
    std::thread::spawn(move || tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(repairs)).join().unwrap().unwrap();
    store
}

/// The `sessions` rows of an index built from nothing but a copy of the log of `id`: what the log alone says.
fn rebuilt_rows(env: &Env, id: &str) -> Vec<Vec<rusqlite::types::Value>> {
    let rebuilt = tempfile::tempdir().unwrap();
    copy_tree(&env.dir(id), &rebuilt.path().join("sessions").join(id));
    drop(open_built(rebuilt.path()));
    session_rows(rebuilt.path())
}

impl Env {
    /// The close of `w` on the durability lane: what it projects last (the checkpoint it appended, or no frame) and its end.
    async fn close(&self, w: LogWriter) -> (crate::projection::Projection, Retirement) {
        let activation = self.activations.lock().unwrap().get(&w.fold().session).copied().unwrap_or(0);
        on_lane(move |l| {
            let mut w = w;
            let closed = w.close(l).unwrap();
            let retirement = Retirement { log_id: w.fold().log_id.clone(), end: w.end().expect("a closed writer is clean"), activation };
            let projection = closed.map_or_else(
                || crate::projection::Projection { session: w.fold().session.clone(), frames: Vec::new(), head: Arc::new(CatalogHead::of(w.fold())) },
                |ack| ack.projection,
            );
            (projection, retirement)
        })
        .await
    }

    /// The clean retirement of `w`: its close, then the index's answer to its last projection.
    async fn retire(&self, w: LogWriter) -> Result<(), DbError> {
        let (projection, retirement) = self.close(w).await;
        self.store.queue_retirement(projection, retirement).await?.await
    }

    /// The mark of a new activation of `id`'s writer, as the thread store sets it before the writer may append: the
    /// retirement of the writer closed next clears that mark and no other.
    async fn mark(&self, id: &str) -> u64 {
        let activation = new_activation();
        self.store.mark_dirty(id, LOG_ID, activation).await.unwrap();
        self.activations.lock().unwrap().insert(id.to_owned(), activation);
        activation
    }

    /// A writer over the log of `id` as it stands, marked first as an activation marks it.
    async fn activate(&self, id: &str) -> LogWriter {
        let opened = self.reopen(id).await;
        self.mark(id).await;
        let deps = self.deps();
        on_lane(move |l| LogWriter::open(l, opened, deps).unwrap()).await
    }

    /// The process ends here: this handle's writer stops, and the next start opens the index over what is on disk.
    async fn restart(&self) -> SqliteStore {
        self.store.close();
        let reopened = open_index(&self.data).unwrap();
        let reconciled =
            easyhub_rt::time::timeout(std::time::Duration::from_secs(60), reopened.reconciled()).await.expect("the reconcile answered within 60 s");
        assert!(reconciled.is_ok(), "{reconciled:?}");
        reopened
    }
}

/// A writer that closes clean clears its session's mark with the session's final row, whether the close appended a checkpoint
/// or no frame: the last write is listed on the same handle, no session is left for the next start to repair, and the rows
/// are those of a rebuild from the log.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_clean_close_clears_the_mark_with_the_final_row_with_and_without_a_checkpoint() {
    for with_checkpoint in [false, true] {
        let env = Env::new();
        let w = env.create_from("s1", stamped_session("s1")).await;
        env.mark("s1").await;
        // A log that ends with its `session` frame ends with an anchor: its close appends nothing.
        let w = if with_checkpoint { env.commit(w, vec![item("a")]).await.0 } else { w };
        assert_eq!(env.store.dirty_sessions().await.unwrap(), ["s1"], "marked while its writer is open");
        assert!(env.store.listed("s1").await.unwrap().is_none(), "a marked session is not answered from the index");
        env.retire(w).await.unwrap();
        assert_eq!(checkpoints_of(&env.dir("s1")).len(), usize::from(with_checkpoint));
        assert!(env.store.owed_repairs().await.unwrap().is_empty(), "the mark is cleared (checkpoint: {with_checkpoint})");
        assert!(env.store.listed("s1").await.unwrap().is_some(), "the last write is listed on the same handle");
        let (rows, _) = env.store.history_page(lineage(&[("s1", None)]), None, None, 10).await.unwrap();
        assert_eq!(iids(&rows).len(), usize::from(with_checkpoint));
        let retired = session_rows(&env.data);
        assert_eq!(retired, rebuilt_rows(&env, "s1"));
        let reopened = env.restart().await;
        assert!(reopened.owed_repairs().await.unwrap().is_empty());
        drop(reopened);
        assert_eq!(session_rows(&env.data), retired, "the next start changed nothing");
    }
}

/// A projection the index never took, then a later write that goes in: the later write is answered, its head is listed, and
/// the cursor stays at the first frame missing. The close is no clean retirement (the index does not hold the log through its
/// end), so the mark stays, and the next start projects the log from that cursor, in order: the rows of a rebuild.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_missed_projection_keeps_the_mark_and_the_cursor_at_the_first_frame_missing() {
    let env = Env::new();
    let w = env.create_from("s1", stamped_session("s1")).await;
    env.mark("s1").await;
    let w = env.commit(w, vec![item("a")]).await.0;
    let cursor = env.store.projected("s1").await.unwrap().unwrap();
    let (w, missed) = env.append(w, vec![item("b")]).await;
    missed.unwrap();
    let (w, _) = env.commit(w, vec![item("c")]).await;
    assert_eq!(env.store.projected("s1").await.unwrap().unwrap(), cursor, "the later write moved the cursor across the missing one");
    let refused = env.retire(w).await;
    assert!(matches!(&refused, Err(DbError::Write(why)) if why.contains("not to its end")), "{refused:?}");
    assert_eq!(env.store.owed_repairs().await.unwrap(), ["s1"], "a retirement over a hole left the mark");
    assert_eq!(env.store.projected("s1").await.unwrap().unwrap(), cursor);
    let reopened = env.restart().await;
    let (rows, _) = reopened.history_page(lineage(&[("s1", None)]), None, None, 10).await.unwrap();
    assert_eq!(iids(&rows), ["c", "b", "a"]);
    assert!(reopened.owed_repairs().await.unwrap().is_empty());
    drop(reopened);
    assert_eq!(session_rows(&env.data), rebuilt_rows(&env, "s1"));
}

/// A transaction the index writer cannot begin because a foreign connection holds the database's write lock is the failure
/// of nothing queued: the writer thread waits for the lock in SQLite, and the projection that waits meanwhile is not
/// dropped and goes in once the lock is gone. The index then holds the log through its end, so the writer retires clean
/// and the next start owes the session nothing. Dropped, it left the session's next projection past its cursor: a hole,
/// and a rebuild of its rows from the log's first frame.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_projection_queued_while_the_index_cannot_begin_a_transaction_is_not_lost() {
    let env = Env::new();
    let w = env.create_from("s1", stamped_session("s1")).await;
    env.mark("s1").await;
    let w = env.commit(w, vec![item("a")]).await.0;
    let locker = rusqlite::Connection::open(env.data.join(INDEX_FILE)).unwrap();
    locker.busy_timeout(std::time::Duration::from_secs(30)).unwrap();
    locker.execute_batch("BEGIN IMMEDIATE").unwrap();
    let (w, appended) = env.append(w, vec![item("b")]).await;
    let taken = env.store.queue_projection(appended.unwrap().projection).await.unwrap();
    // The writer's transaction with the projection met the lock and gave up its wait: seen, and not assumed of a delay.
    let met = |data: &Path| crate::sqlite::reconcile_seam::commits(data).iter().any(|(kind, ..)| *kind == "locked");
    easyhub_rt::time::timeout(std::time::Duration::from_secs(60), async {
        while !met(&env.data) {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the writer met the lock");
    locker.execute_batch("ROLLBACK").unwrap();
    drop(locker);
    easyhub_rt::time::timeout(std::time::Duration::from_secs(60), taken).await.expect("the projection is answered once the lock is gone").unwrap();
    let w = env.commit(w, vec![item("c")]).await.0;
    env.retire(w).await.unwrap();
    assert!(env.store.owed_repairs().await.unwrap().is_empty(), "the session is neither marked nor holed");
    let (rows, _) = env.store.history_page(lineage(&[("s1", None)]), None, None, 10).await.unwrap();
    assert_eq!(iids(&rows), ["c", "b", "a"]);
    assert_eq!(session_rows(&env.data), rebuilt_rows(&env, "s1"));
}

/// A session marked again (its next writer's activation) before the row of an earlier retirement is written is not cleared by
/// that retirement, and one whose writer retires after it is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retirement_does_not_clear_the_mark_of_a_writer_activated_after_it() {
    let env = Env::new();
    let w = env.create_from("s1", stamped_session("s1")).await;
    env.mark("s1").await;
    let w = env.commit(w, vec![item("a")]).await.0;
    let (projection, retirement) = env.close(w).await;
    // Queued in this order with no wait between them: the mark is taken (a small command) before the retirement's row.
    let retired = env.store.queue_retirement(projection, retirement).await.unwrap();
    let w = env.activate("s1").await;
    let _ = retired.await;
    assert_eq!(env.store.dirty_sessions().await.unwrap(), ["s1"], "the earlier retirement cleared the mark of the writer opened after it");
    let w = env.commit(w, vec![item("b")]).await.0;
    env.retire(w).await.unwrap();
    assert!(env.store.dirty_sessions().await.unwrap().is_empty());
    assert_eq!(session_rows(&env.data), rebuilt_rows(&env, "s1"));
}

/// The mark of an activation is refused when the index holds no row of the session for that log: nothing is marked.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mark_that_reaches_no_row_of_the_log_is_refused() {
    let env = Env::new();
    env.store.upsert(head("s1", "task", "Title"), DirtyMark::Clear).await.unwrap();
    for (session, log_id) in [("s2", LOG_ID), ("s1", "000000000000000000000000")] {
        let marked = env.store.mark_dirty(session, log_id, new_activation()).await;
        assert!(matches!(&marked, Err(DbError::Write(why)) if why.contains("to mark dirty")), "{session} {log_id}: {marked:?}");
    }
    assert!(env.store.dirty_sessions().await.unwrap().is_empty());
    env.store.mark_dirty("s1", LOG_ID, new_activation()).await.unwrap();
    assert_eq!(env.store.dirty_sessions().await.unwrap(), ["s1"]);
}

/// The process ends at each point of a writer's life after a clean retirement: once the activation is marked, once its
/// barrier is on disk, once the close's frames are projected but before the final row, and once the final row is committed.
/// The next start leaves the session's rows and cursor as a rebuild from the log writes them, and only the last point
/// leaves it nothing to repair.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_process_cut_at_each_point_of_a_retirement_recovers_the_rows_of_a_rebuild() {
    for cut in ["marked", "barrier", "projected", "committed"] {
        let env = Env::new();
        let w = env.create_from("s1", stamped_session("s1")).await;
        env.mark("s1").await;
        let w = env.commit(w, vec![item("a")]).await.0;
        env.retire(w).await.unwrap();
        let w = env.activate("s1").await;
        match cut {
            "marked" => drop(w),
            "barrier" => env.append(w, vec![item("b")]).await.1.map(drop).unwrap(),
            "projected" => {
                let w = env.commit(w, vec![item("b")]).await.0;
                let (projection, _) = env.close(w).await;
                env.store.project(projection).await.unwrap();
            }
            _ => {
                let w = env.commit(w, vec![item("b")]).await.0;
                env.retire(w).await.unwrap();
            }
        }
        let owed: &[&str] = if cut == "committed" { &[] } else { &["s1"] };
        assert_eq!(env.store.owed_repairs().await.unwrap(), owed, "{cut}");
        let before = session_rows(&env.data);
        let reopened = env.restart().await;
        assert!(reopened.owed_repairs().await.unwrap().is_empty(), "{cut}");
        let (rows, _) = reopened.history_page(lineage(&[("s1", None)]), None, None, 10).await.unwrap();
        assert_eq!(iids(&rows), if cut == "marked" { vec!["a"] } else { vec!["b", "a"] }, "{cut}");
        drop(reopened);
        let recovered = session_rows(&env.data);
        assert_eq!(recovered, rebuilt_rows(&env, "s1"), "{cut}");
        if cut == "committed" {
            assert_eq!(recovered, before, "nothing was left to repair");
        }
    }
}

/// Every column but `sid` of every `sessions` row under `data`, in id order: a rebuilt row takes a new `sid`.
fn session_rows_but_sid(data: &Path) -> Vec<Vec<rusqlite::types::Value>> {
    session_rows(data).into_iter().map(|row| row[1..].to_vec()).collect()
}

/// [`session_rows_but_sid`] of an index built from nothing but a copy of every log under `env`.
fn rebuilt_rows_of_all(env: &Env) -> Vec<Vec<rusqlite::types::Value>> {
    let rebuilt = tempfile::tempdir().unwrap();
    copy_tree(&env.data.join("sessions"), &rebuilt.path().join("sessions"));
    drop(open_built(rebuilt.path()));
    session_rows_but_sid(rebuilt.path())
}

/// `s1` with `a` projected, `b` in its log and never projected, `c` projected after it: a hole, its cursor before `b`.
async fn holed(env: &Env) -> crate::schema::checkpoint::FramePos {
    let w = env.create_from("s1", stamped_session("s1")).await;
    env.mark("s1").await;
    let w = env.commit(w, vec![item("a")]).await.0;
    let cursor = env.store.projected("s1").await.unwrap().unwrap();
    let (w, missed) = env.append(w, vec![item("b")]).await;
    missed.unwrap();
    drop(env.commit(w, vec![item("c")]).await);
    assert_eq!(env.store.projected("s1").await.unwrap().unwrap(), cursor);
    cursor
}

/// A rebuild of a holed session's rows cut off after its old row was purged, or after its new row was written (clean)
/// with its frames not yet in: neither state is a marked row, and the next start still finds the session, by its hole, and
/// finishes the rebuild.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hole_repair_cut_off_is_found_and_finished_by_the_next_start() {
    for cut in ["purged", "started"] {
        let env = Env::new();
        holed(&env).await;
        env.store.close();
        {
            let conn = rusqlite::Connection::open(env.data.join(INDEX_FILE)).unwrap();
            let left = if cut == "purged" { "DELETE FROM sessions WHERE id = 's1'" } else { "UPDATE sessions SET dirty = 0 WHERE id = 's1'" };
            assert_eq!(conn.execute(left, []).unwrap(), 1, "{cut}");
            let marked: i64 = conn.query_row("SELECT count(*) FROM sessions WHERE dirty = 1", [], |r| r.get(0)).unwrap();
            assert_eq!(marked, 0, "{cut}: no marked row names the session");
        }
        let reopened = env.restart().await;
        assert!(reopened.owed_repairs().await.unwrap().is_empty(), "{cut}");
        let (rows, _) = reopened.history_page(lineage(&[("s1", None)]), None, None, 10).await.unwrap();
        assert_eq!(iids(&rows), ["c", "b", "a"], "{cut}");
        drop(reopened);
        assert_eq!(session_rows_but_sid(&env.data), rebuilt_rows_of_all(&env), "{cut}");
    }
}

/// Checkpoint A, a rewind to before A, another counted message, then the index cursor: the reconcile restores the fold from A
/// and the rewind fails in the part before the cursor, which is folded only. The fold starts again from the first frame and
/// still projects nothing the index holds: the message after the rewind is counted once, as a rebuild counts it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rewind_behind_the_anchor_and_before_the_cursor_projects_nothing_twice() {
    let env = Env::new();
    let w = env.create_from("s1", stamped_session("s1")).await;
    let w = env.commit(w, vec![item("a"), item("b")]).await.0;
    let w = env.commit(w, (0..6).map(|i| big_item(&format!("p{i}"))).collect()).await.0;
    let w = env.commit(w, vec![item("c")]).await.0;
    let (w, rewind) = env.commit(w, vec![rec(json!({"k":"rewind","to_ordinal":2,"reason":"edit"}))]).await;
    let w = env.commit(w, vec![item("d")]).await.0;
    let cursor = env.store.projected("s1").await.unwrap().unwrap();
    drop(w);
    let anchor = checkpoints_of(&env.dir("s1")).into_iter().rfind(|&at| at < cursor.ordinal).expect("a checkpoint before the cursor");
    assert!(2 < anchor && anchor < rewind[0], "the rewind's target, A, the rewind: 2, {anchor}, {rewind:?}");
    let reopened = env.restart().await;
    let (rows, _) = reopened.history_page(lineage(&[("s1", None)]), None, None, 20).await.unwrap();
    assert_eq!(iids(&rows), ["d", "a"]);
    drop(reopened);
    assert_eq!(session_rows(&env.data), rebuilt_rows(&env, "s1"));
}

/// A writer that lost its ownership of the log since its last barrier does not close clean, even when its close has no frame
/// to append.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_close_with_no_frame_is_refused_once_ownership_is_lost() {
    let env = Env::new();
    let owned = Arc::new(MockOwnership::default());
    let deps = WriterDeps { ownership: owned.clone(), ..env.deps() };
    env.store.upsert(head("s1", "task", "Title"), DirtyMark::Set).await.unwrap();
    let dir = env.dir("s1");
    let w = on_lane(move |l| LogWriter::create(l, &dir, stamped_session("s1"), deps).unwrap().0).await;
    owned.lose(easyhub_core_api::domain::ownership::FenceReason::LockLost);
    let (w, closed) = on_lane(move |l| {
        let mut w = w;
        let closed = w.close(l).map(drop);
        (w, closed)
    })
    .await;
    assert!(matches!(closed, Err(AppendError::Fenced { .. })), "{closed:?}");
    assert!(w.end().is_none(), "a fenced writer names no end to retire at");
}

/// A writer that lost the log while a rollback of its own is pending: its close checks ownership before it does anything,
/// so the pending rollback (a truncate and a sync of a file that is no longer its) is not run.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_close_checks_ownership_before_it_runs_a_pending_rollback() {
    let env = Env::new();
    let owned = Arc::new(MockOwnership::default());
    let deps = WriterDeps { ownership: owned.clone(), ..env.deps() };
    env.store.upsert(head("s1", "task", "Title"), DirtyMark::Set).await.unwrap();
    let dir = env.dir("s1");
    let w = on_lane(move |l| LogWriter::create(l, &dir, stamped_session("s1"), deps).unwrap().0).await;
    let path = env.dir("s1").join(log_name(0));
    let acked = std::fs::metadata(&path).unwrap().len();
    {
        let mut faults = env.io.0.lock().unwrap();
        faults.sync = 1;
        faults.truncate = 2;
    }
    let (w, failed) = env.append(w, vec![item("a")]).await;
    assert!(matches!(failed, Err(AppendError::Indeterminate(_))), "{failed:?}");
    assert!(matches!(w.state(), WriterState::PendingRollback { target, .. } if *target == acked));
    let left = std::fs::metadata(&path).unwrap().len();
    assert!(left > acked, "the frame the rollback would cut is still in the file");
    owned.lose(easyhub_core_api::domain::ownership::FenceReason::LockLost);
    let (w, closed) = on_lane(move |l| {
        let mut w = w;
        let closed = w.close(l).map(drop);
        (w, closed)
    })
    .await;
    assert!(matches!(closed, Err(AppendError::Fenced { .. })), "{closed:?}");
    assert!(matches!(w.state(), WriterState::Fenced(_)));
    assert_eq!(std::fs::metadata(&path).unwrap().len(), left, "a writer that lost the log cut its file");
}

/// Another process marks the session after this one closed its writer and before this one's final row: the retirement
/// leaves that mark, so what the new owner appends and never projects is still recovered by the next start.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retirement_leaves_the_mark_another_process_set_after_the_close() {
    let env = Env::new();
    let w = env.create_from("s1", stamped_session("s1")).await;
    env.mark("s1").await;
    let w = env.commit(w, vec![item("a")]).await.0;
    let (projection, retirement) = env.close(w).await;
    // The other process: its own handle on the index, its own activation. Its writer ends before this one's final row: the
    // step it takes after its repair holds the index's write lock, which this one's busy timeout of zero does not wait for.
    let other = open_index(&env.data).unwrap();
    other.reconciled().await.unwrap();
    other.mark_dirty("s1", LOG_ID, new_activation()).await.unwrap();
    other.close();
    let refused = env.store.queue_retirement(projection, retirement).await.unwrap().await;
    assert!(matches!(&refused, Err(DbError::Write(why)) if why.contains("not this writer's activation")), "{refused:?}");
    assert_eq!(env.store.owed_repairs().await.unwrap(), ["s1"], "the first process cleared the second one's mark");
    let (opened, deps) = (env.reopen("s1").await, env.deps());
    let w = on_lane(move |l| LogWriter::open(l, opened, deps).unwrap()).await;
    env.append(w, vec![item("b")]).await.1.map(drop).unwrap();
    let reopened = env.restart().await;
    let (rows, _) = reopened.history_page(lineage(&[("s1", None)]), None, None, 10).await.unwrap();
    assert_eq!(iids(&rows), ["b", "a"]);
    assert!(reopened.owed_repairs().await.unwrap().is_empty());
    drop(reopened);
    assert_eq!(session_rows(&env.data), rebuilt_rows(&env, "s1"));
}

/// A fork taken at a holed base's pinned cursor, after a later message of the base was projected: the base's totals are not
/// its state at the fork point, so the fork takes no ready view from them. Its row waits for a view no step of this process
/// can compute, so its retirement is refused at once and both sessions stay owed; the next starts rebuild the base, compute the
/// fork's view from it, and leave the rows of a rebuild, the fork counting only what lies below its fork point.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fork_of_a_holed_base_takes_no_view_and_its_retirement_is_refused_at_once() {
    let env = Env::new();
    let cursor = holed(&env).await;
    let fork = rec(json!({"k":"session","v":2,"id":"s2","log_id":LOG_ID,"header":{"inline":{"title":"t","updatedAt":5}},
        "base":{"session":"s1","log_id":LOG_ID,"end_ordinal_exclusive":cursor.ordinal}}));
    // The row a creation writes before the log exists names the fork's base (`create_from` writes one that does not).
    env.store.upsert(CatalogHead { base_session: Some("s1".into()), ..head("s2", "task", "Title") }, DirtyMark::Set).await.unwrap();
    let w = env.create_from("s2", fork).await;
    env.mark("s2").await;
    {
        let conn = rusqlite::Connection::open(env.data.join(INDEX_FILE)).unwrap();
        let state: String = conn.query_row("SELECT state FROM message_views WHERE session = 's2'", [], |r| r.get(0)).unwrap();
        assert_eq!(state, "pending", "a fork of a holed base took the base's totals as its state at the fork point");
    }
    let refused = easyhub_rt::time::timeout(std::time::Duration::from_secs(60), env.retire(w)).await.expect("the retirement is answered, not kept waiting");
    assert!(matches!(&refused, Err(DbError::Write(why)) if why.contains("fork view")), "{refused:?}");
    assert_eq!(env.store.owed_repairs().await.unwrap(), ["s1", "s2"]);
    // The fork's row is re-derived by the start after the one that computes its view.
    let mut reopened = env.restart().await;
    for _ in 0..2 {
        if reopened.owed_repairs().await.unwrap().is_empty() {
            break;
        }
        reopened.close();
        reopened = open_index(&env.data).unwrap();
        reopened.reconciled().await.unwrap();
    }
    assert!(reopened.owed_repairs().await.unwrap().is_empty());
    let summary: serde_json::Value = serde_json::from_str(&reopened.summary("s2").await.unwrap().unwrap()).unwrap();
    assert_eq!(summary["messageCount"], json!(1), "the fork counts the base's message below its fork point, and no other");
    drop(reopened);
    assert_eq!(session_rows_but_sid(&env.data), rebuilt_rows_of_all(&env));
}

/// A repair that fails to write the index fails every way into its session with its reason: a read, a write, a read from
/// inside a read-lane job, and the wait for every repair. None answers from the rows the crash left, a listing takes the
/// session as not answerable, and the other sessions owed a repair are repaired and served.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_repair_fails_every_access_to_its_session_and_to_no_other() {
    let step = Arc::new(std::sync::Mutex::new("its start"));
    let reached = step.clone();
    let at = move |name: &'static str| *step.lock().unwrap() = name;
    let body = async move {
        let env = Env::new();
        at("its setup");
        let w = env.create("s1", None).await;
        let (w, _) = env.commit(w, vec![item("a")]).await;
        let (_w, acked) = env.append(w, vec![item("b")]).await;
        acked.unwrap();
        cut_off(&env, "s2").await;
        env.store.close();
        crate::sqlite::reconcile_seam::fail(&env.data);
        let failed = open_index(&env.data).unwrap();
        // An index recovery failure naming the session, never missing data.
        fn recovery_failed<T>(answer: &Result<T, DbError>) -> bool {
            matches!(answer, Err(DbError::Recovery { session, reason }) if session == "s1" && reason.contains("the test seam failed the index write"))
        }
        at("the read");
        let read = failed.history_page(lineage(&[("s1", None)]), None, None, 10).await;
        assert!(recovery_failed(&read), "{read:?}");
        at("the write");
        let write = failed.mark_dirty("s1", LOG_ID, new_activation()).await;
        assert!(recovery_failed(&write), "{write:?}");
        let laned = failed.clone();
        at("the lane read");
        let on_lane = tokens()
            .interactive_io
            .submit(&CancellationToken::new(), move |lane| laned.history_page_on_lane(lane, &lineage(&[("s1", None)]), None, None, 10).map(drop))
            .expect("lane");
        let on_lane = on_lane.await.expect("job ran");
        assert!(recovery_failed(&on_lane), "{on_lane:?}");
        at("the listing");
        assert_eq!(failed.listed("s1").await.unwrap(), None, "a session whose repair failed was answered from the rows the crash left");
        at("the listed row by id");
        let row = failed.lead_row("s1").await;
        assert!(recovery_failed(&row), "{row:?}");
        at("a lookup across every session");
        let parents = failed.archived_agent_parents("child").await;
        assert!(recovery_failed(&parents), "a lookup across the rows answered absence without the failed session: {parents:?}");
        let listing = failed.list_sessions(true, None, None).await;
        assert!(recovery_failed(&listing), "a listing answered short of the failed session: {:?}", listing.map(|rows| rows.len()));
        at("the other session");
        let (rows, _) = failed.history_page(lineage(&[("s2", None)]), None, None, 10).await.unwrap();
        assert_eq!(iids(&rows), ["b", "a"]);
        at("the repairs' outcome");
        let settled = failed.reconciled().await;
        assert!(recovery_failed(&settled), "{settled:?}");
        let report = failed.repairs();
        assert_eq!((report.owed, report.repaired, report.pending, report.failed.len()), (2, 1, 0, 1));
        assert!(report.failed[0].0 == "s1" && report.failed[0].1.contains("the test seam failed the index write"), "{:?}", report.failed);
    };
    // The whole body under one real-time deadline (a thread's, so it fires on a paused clock too), naming the step reached.
    let (done, waiting) = std::sync::mpsc::channel::<()>();
    let (expire, expired) = tokio::sync::oneshot::channel::<()>();
    std::thread::spawn(move || {
        if waiting.recv_timeout(std::time::Duration::from_secs(60)) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
            expire.send(()).ok();
        }
    });
    tokio::select! {
        biased;
        () = body => drop(done),
        _ = expired => panic!("a_failed_repair_fails_every_access_to_its_session_and_to_no_other, at {}: not within 60 s", reached.lock().unwrap()),
    }
}

/// A session the process ended in: `a` projected, `b` acked on disk and never projected, its row marked.
async fn cut_off(env: &Env, id: &str) {
    let w = env.create(id, None).await;
    let (w, _) = env.commit(w, vec![item("a")]).await;
    env.append(w, vec![item("b")]).await.1.map(drop).unwrap();
}

const REPAIR_BOUND: std::time::Duration = std::time::Duration::from_secs(60);

async fn page_of(store: &SqliteStore, id: &str) -> Vec<String> {
    let page = easyhub_rt::time::timeout(REPAIR_BOUND, store.history_page(lineage(&[(id, None)]), None, None, 10)).await;
    iids(&page.unwrap_or_else(|_| panic!("the page of {id} answered within 60 s")).unwrap().0)
}

/// With the repair of one session held: the withheld set commits, a clean session reads and writes, a session repaired
/// before the held one is answered from its repaired rows, an access to the held one waits for it alone, and a listing
/// takes it as not answerable. A session of the withheld set is answered without content by the index, is the record's
/// to answer (which refuses it), and nothing of its log is projected until it is released.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sessions_not_under_repair_are_served_while_the_repair_of_another_is_held() {
    let env = Env::new();
    cut_off(&env, "s1").await;
    let clean = env.create_from("s2", stamped_session("s2")).await;
    env.mark("s2").await;
    let clean = env.commit(clean, vec![item("a")]).await.0;
    env.retire(clean).await.unwrap();
    cut_off(&env, "s3").await;
    cut_off(&env, "s4").await;
    let cursor = env.store.projected("s4").await.unwrap().unwrap();
    env.store.close();
    let (release, arrived) = crate::sqlite::reconcile_seam::hold(&env.data, "s3");
    let reopened = open_index(&env.data).unwrap();
    assert_eq!(reopened.repairs().owed, 3);

    easyhub_rt::time::timeout(REPAIR_BOUND, reopened.withhold(vec!["s4".to_owned()])).await.expect("the withheld set committed before any repair").unwrap();
    assert_eq!(reopened.repairs().repaired, 0, "the withheld set waited for a repair");

    assert_eq!(page_of(&reopened, "s2").await, ["a"]);
    assert!(reopened.listed("s2").await.unwrap().is_some(), "a clean session is answered from the index");
    let (dir, blobs, index) = (env.dir("s2"), BlobStore::new(&env.data), reopened.clone());
    let opened = on_lane(move |l| open_log(l, &dir, &blobs, &index as &dyn LineageIndex).unwrap()).await;
    easyhub_rt::time::timeout(REPAIR_BOUND, reopened.mark_dirty("s2", LOG_ID, new_activation())).await.expect("a clean session is marked at once").unwrap();
    let deps = WriterDeps { index: Arc::new(reopened.clone()), ..env.deps() };
    let written = on_lane(move |l| LogWriter::open(l, opened, deps).unwrap().append_barrier(l, vec![item("c")]).unwrap()).await;
    easyhub_rt::time::timeout(REPAIR_BOUND, reopened.project(written.projection)).await.expect("a clean session is written at once").unwrap();
    assert_eq!(page_of(&reopened, "s2").await, ["c", "a"]);

    assert_eq!(page_of(&reopened, "s1").await, ["b", "a"], "a repaired session is answered while another's repair is held");
    arrived.recv_timeout(REPAIR_BOUND).expect("the repairs got to the held session");
    assert_eq!(reopened.repairs().pending, 2);

    let mut waiters = reopened.reconcile_waiters();
    let before = *waiters.borrow();
    let held = tokio::spawn({
        let reopened = reopened.clone();
        async move { page_of(&reopened, "s3").await }
    });
    easyhub_rt::time::timeout(REPAIR_BOUND, waiters.wait_for(|n| *n > before)).await.expect("the read of the held session waited").unwrap();
    assert!(!held.is_finished(), "a session under repair was answered before its repair ended");
    assert_eq!(reopened.listed("s3").await.unwrap(), None, "a session under repair is the record's to answer");

    assert!(reopened.is_withheld("s4").await.unwrap());
    // A listing rests on every session: it waits for the one under repair and the one held for its rewrite, and is never
    // answered short of them.
    let before = *waiters.borrow();
    let listing = tokio::spawn({
        let reopened = reopened.clone();
        async move { reopened.list_sessions(true, None, None).await }
    });
    easyhub_rt::time::timeout(REPAIR_BOUND, waiters.wait_for(|n| *n > before)).await.expect("the listing waited").unwrap();
    assert!(!listing.is_finished(), "a listing answered short of a session under repair");
    assert_eq!(reopened.listed("s4").await.unwrap(), None, "a withheld session is the record's to answer, which refuses it");

    release.send(()).unwrap();
    assert_eq!(easyhub_rt::time::timeout(REPAIR_BOUND, held).await.expect("the held session answered once released").unwrap(), ["b", "a"]);
    easyhub_rt::time::timeout(REPAIR_BOUND, reopened.repairs_idle()).await.expect("the repairs ended");
    let report = reopened.repairs();
    assert_eq!((report.owed, report.repaired, report.pending, report.left, report.failed), (3, 2, 0, vec!["s4".to_owned()], Vec::new()));
    assert!(!listing.is_finished(), "a listing answered short of a session held for its rewrite");
    {
        // Read off the file: a read through the store waits for the held session.
        let conn = rusqlite::Connection::open(env.data.join(INDEX_FILE)).unwrap();
        let at: (i64, i64, i64) = conn
            .query_row("SELECT projected_ordinal, projected_file_no, projected_offset FROM sessions WHERE id = 's4'", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .unwrap();
        assert_eq!(at, (cursor.ordinal as i64, i64::from(cursor.file_no), cursor.offset as i64), "a repair projected the log of a withheld session");
    }

    reopened.release_withheld("s4").await.unwrap();
    let listing = easyhub_rt::time::timeout(REPAIR_BOUND, listing).await.expect("the listing answered once every session was ready").unwrap().unwrap();
    let mut listed: Vec<String> = listing.iter().filter_map(|listed| listed.row["id"].as_str().map(str::to_owned)).collect();
    listed.sort();
    assert_eq!(listed, ["s1", "s2", "s3", "s4"], "the listing holds every session");
    assert_eq!(page_of(&reopened, "s4").await, ["b", "a"], "a released session is repaired first");
    assert!(reopened.repairs().left.is_empty() && !reopened.owed_repairs().await.unwrap().contains(&"s4".to_owned()));
}

/// The row changes the index tells.
#[derive(Default)]
struct ToldRows(Mutex<Vec<RowEdge>>);

impl ToldRows {
    /// `(summary before, summary after)` of each change told of `id`.
    fn summaries_of(&self, id: &str) -> Vec<(Option<String>, String)> {
        let edges = self.0.lock().unwrap();
        edges.iter().filter(|edge| edge.id == id).map(|edge| (edge.before.as_ref().map(|row| row.summary.clone()), edge.after.summary.clone())).collect()
    }
}

impl RowSink for ToldRows {
    fn written(&self, edge: RowEdge) {
        self.0.lock().unwrap().push(edge);
    }
}

/// A repair that changes a session's row tells the row sink, whether it continues the rows from the cursor or rebuilds
/// them from the log: a list that answered the row from before the repair learns of the one after it. A read of a
/// listed row by its id waits for that session's repair, and answers the repaired row.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_repair_that_changes_a_row_tells_the_row_sink() {
    let env = Env::new();
    holed(&env).await;
    cut_off(&env, "s2").await;
    env.store.close();
    let stale = |id: &str| {
        let conn = rusqlite::Connection::open(env.data.join(INDEX_FILE)).unwrap();
        conn.query_row("SELECT summary FROM sessions WHERE id = ?1", [id], |r| r.get::<_, String>(0)).unwrap()
    };
    let (holed_before, cut_before) = (stale("s1"), stale("s2"));
    let (release, arrived) = crate::sqlite::reconcile_seam::hold(&env.data, "s2");
    let reopened = open_index(&env.data).unwrap();
    let told = Arc::new(ToldRows::default());
    reopened.observe_rows(told.clone()).unwrap();
    let mut waiters = reopened.reconcile_waiters();
    let by_id = tokio::spawn({
        let reopened = reopened.clone();
        async move { easyhub_rt::time::timeout(REPAIR_BOUND, reopened.lead_row("s2")).await.expect("the row by id answered within 60 s") }
    });
    easyhub_rt::time::timeout(REPAIR_BOUND, waiters.wait_for(|n| *n == 1)).await.expect("the read of the row by id waited").unwrap();
    arrived.recv_timeout(REPAIR_BOUND).expect("the repairs got to the session asked for");
    assert!(!by_id.is_finished(), "the row of a session under repair was answered by id");
    release.send(()).unwrap();
    let row = by_id.await.unwrap().unwrap().expect("a listed session");
    easyhub_rt::time::timeout(REPAIR_BOUND, reopened.reconciled()).await.expect("the repairs ended").unwrap();
    let edges = told.0.lock().unwrap().clone();
    for (id, before) in [("s1", holed_before), ("s2", cut_before)] {
        let after = reopened.summary(id).await.unwrap().expect("listed");
        assert_ne!(after, before, "{id}: the repair changed its row");
        let edge = edges.iter().find(|edge| edge.id == id).unwrap_or_else(|| panic!("{id}: the repair's row change is told"));
        assert_eq!((edge.before.as_ref().map(|row| row.summary.as_str()), edge.after.summary.as_str()), (Some(before.as_str()), after.as_str()), "{id}");
    }
    assert_eq!(serde_json::Value::Object(row.row), serde_json::from_str::<serde_json::Value>(&reopened.summary("s2").await.unwrap().unwrap()).unwrap());
}

/// `s1` as a log of its `session` frame alone, owed a rebuild of its rows: the row the rebuild's replay writes first is
/// then the row it ends with. The row a reader holds from before the rebuild is returned: with `stale` another one, else
/// the row as the log's frame left it, which the rebuild ends with again.
async fn owed_a_rebuild_of_one_frame(env: &Env, stale: bool) -> String {
    drop(env.create_from("s1", stamped_session("s1")).await);
    env.store.close();
    let conn = rusqlite::Connection::open(env.data.join(INDEX_FILE)).unwrap();
    if stale {
        let other = r#"{"id":"s1","title":"from before the rebuild"}"#;
        assert_eq!(conn.execute("UPDATE sessions SET summary = ?1 WHERE id = 's1'", [other]).unwrap(), 1);
    }
    conn.execute("INSERT INTO meta (key, value) VALUES ('hole:s1', '1')", []).unwrap();
    conn.query_row("SELECT summary FROM sessions WHERE id = 's1'", [], |r| r.get(0)).unwrap()
}

/// A rebuild whose final row equals the row from before it (it repaired frames, not the summary) still tells that row,
/// as replacing the one from before: a list that read between the purge and the commit saw no row of the session.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rebuild_tells_its_final_row_against_the_row_from_before_it() {
    let env = Env::new();
    let before = owed_a_rebuild_of_one_frame(&env, false).await;
    let reopened = open_index(&env.data).unwrap();
    let told = Arc::new(ToldRows::default());
    reopened.observe_rows(told.clone()).unwrap();
    easyhub_rt::time::timeout(REPAIR_BOUND, reopened.reconciled()).await.expect("the repairs ended").unwrap();
    let after = reopened.summary("s1").await.unwrap().expect("listed");
    assert_eq!(after, before, "the rebuild ends with the row from before it");
    assert_eq!(told.summaries_of("s1"), [(Some(before), after)]);
}

/// A row sink set while a rebuild replays its log (the composition wires its publication after the repairs started) is
/// told of the rebuild's final row: the sink is the one there at the commit.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_row_sink_set_during_a_rebuild_is_told_of_its_final_row() {
    let env = Env::new();
    let before = owed_a_rebuild_of_one_frame(&env, true).await;
    let (release, arrived) = crate::sqlite::reconcile_seam::hold_rebuild(&env.data);
    let reopened = open_index(&env.data).unwrap();
    let repaired = tokio::spawn(reopened.reconciled());
    arrived.recv_timeout(REPAIR_BOUND).expect("the rebuild purged the rows and stopped before its replay");
    let told = Arc::new(ToldRows::default());
    reopened.observe_rows(told.clone()).unwrap();
    release.send(()).unwrap();
    easyhub_rt::time::timeout(REPAIR_BOUND, repaired).await.expect("the repairs ended").unwrap().unwrap();
    let after = reopened.summary("s1").await.unwrap().expect("listed");
    assert_eq!(told.summaries_of("s1"), [(Some(before), after)]);
}

/// The repairs start once the withheld set is committed, not at the open, and a session an access asks for is the next
/// repaired: it does not queue behind the others.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_an_access_asks_for_is_the_next_repaired() {
    let env = Env::new();
    for id in ["s1", "s2", "s3", "s4", "s5"] {
        cut_off(&env, id).await;
    }
    env.store.close();
    let (release, arrived) = crate::sqlite::reconcile_seam::hold(&env.data, "s1");
    let reopened = open_index(&env.data).unwrap();
    assert_eq!(reopened.owed_repairs().await.unwrap().len(), 5);
    assert!(arrived.try_recv().is_err(), "a repair started before the withheld set was committed");
    reopened.withhold(Vec::new()).await.unwrap();
    arrived.recv_timeout(REPAIR_BOUND).expect("the repairs started once the withheld set was committed");
    let mut waiters = reopened.reconcile_waiters();
    let asked = tokio::spawn({
        let reopened = reopened.clone();
        async move { page_of(&reopened, "s5").await }
    });
    easyhub_rt::time::timeout(REPAIR_BOUND, waiters.wait_for(|n| *n == 1)).await.expect("the read of the last session waited").unwrap();
    release.send(()).unwrap();
    assert_eq!(easyhub_rt::time::timeout(REPAIR_BOUND, asked).await.expect("the session asked for answered").unwrap(), ["b", "a"]);
    easyhub_rt::time::timeout(REPAIR_BOUND, reopened.reconciled()).await.expect("the repairs ended").unwrap();
    assert_eq!(reopened.repair_order(), ["s1", "s5", "s2", "s3", "s4"]);
    assert!(reopened.owed_repairs().await.unwrap().is_empty());
}

/// The open returns before the repairs it owes, and every access that names a session under repair (a read, a write, a
/// read from inside a read-lane job) waits for that session's repair, then answers from the repaired rows.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_store_opens_before_its_repairs_and_an_access_to_a_session_under_repair_waits_for_it() {
    const BOUND: std::time::Duration = std::time::Duration::from_secs(60);
    let (_exec, tokens) = easyhub_rt::exec::boot(easyhub_rt::exec::RtConfig::for_cores(4)).expect("production lanes");
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().to_path_buf();
    let open = |data: PathBuf| {
        let job = tokens
            .maintenance_io
            .submit(&CancellationToken::new(), move |lane| SqliteStore::open(lane, tokens.sqlite_writer_thread, tokens.interactive_io, &data));
        async move { job.expect("lane").await.expect("job ran") }
    };
    let durable = |f: Box<dyn FnOnce(&InLane<DurabilityIo>) + Send>| {
        let job = tokens.durability_io.submit(&CancellationToken::new(), move |lane| f(lane));
        async move { job.expect("lane").await.expect("job ran") }
    };
    let store = open(data.clone()).await.unwrap();
    store.upsert(head("s1", "task", "Title"), DirtyMark::Set).await.unwrap();
    let deps = WriterDeps { io: Arc::new(OsIo), blobs: BlobStore::new(&data), ownership: Arc::new(MockOwnership::default()), index: Arc::new(store.clone()) };
    let (dir, (tx, rx)) = (data.join("sessions").join("s1"), std::sync::mpsc::channel());
    durable(Box::new(move |lane| {
        let (mut w, created) = LogWriter::create(lane, &dir, session("s1", None), deps).unwrap();
        let first = w.append_barrier(lane, vec![item("a")]).unwrap();
        // Acked on disk, never projected: the process ended.
        w.append_barrier(lane, vec![item("b"), item("c")]).unwrap();
        tx.send((created.projection, first.projection)).unwrap();
    }))
    .await;
    let (created, first) = rx.recv().unwrap();
    store.project(created).await.unwrap();
    store.project(first).await.unwrap();
    drop(store);
    let (release, _arrived) = crate::sqlite::reconcile_seam::hold(&data, "s1");
    let reopened = easyhub_rt::time::timeout(BOUND, open(data.clone())).await.expect("the open returned within 60 s while its repair was held").unwrap();
    let events = Arc::new(Mutex::new(Vec::<&str>::new()));
    let note = |event: &'static str| {
        let events = events.clone();
        move || events.lock().unwrap().push(event)
    };
    let (reader, writer, laned) = (reopened.clone(), reopened.clone(), reopened.clone());
    let read = tokio::spawn({
        let noted = note("read");
        async move {
            let page = reader.history_page(lineage(&[("s1", None)]), None, None, 10).await;
            noted();
            page
        }
    });
    let write = tokio::spawn({
        let noted = note("write");
        async move {
            let written = writer.mark_dirty("s1", LOG_ID, new_activation()).await;
            noted();
            written
        }
    });
    let on_lane = tokens
        .interactive_io
        .submit(&CancellationToken::new(), {
            let noted = note("read on the lane");
            move |lane| {
                let page = laned.history_page_on_lane(lane, &lineage(&[("s1", None)]), None, None, 10);
                noted();
                page
            }
        })
        .expect("lane");
    let mut waiters = reopened.reconcile_waiters();
    easyhub_rt::time::timeout(BOUND, waiters.wait_for(|n| *n == 3))
        .await
        .expect("the read, the write and the lane read waited for the session's repair within 60 s")
        .unwrap();
    note("released")();
    release.send(()).unwrap();
    let ((rows, _), (laned_rows, _)) = easyhub_rt::time::timeout(BOUND, async {
        let read = read.await.unwrap().unwrap();
        write.await.unwrap().unwrap();
        (read, on_lane.await.expect("job ran").unwrap())
    })
    .await
    .expect("the read, the write and the lane read answered within 60 s of the release");
    assert_eq!(iids(&rows), ["c", "b", "a"]);
    assert_eq!(iids(&laned_rows), ["c", "b", "a"]);
    let events = events.lock().unwrap().clone();
    assert_eq!((events.len(), events[0]), (4, "released"), "{events:?}");
}

/// The log of `id` with `messages` messages, more than one transaction of a rebuild holds; `rewound`: then a rewind that
/// takes them all back (one frame whose updates are many rows) and one message after it.
async fn long_log(env: &Env, id: &str, start: Encoded, messages: usize, rewound: bool) {
    let mut w = env.create_from(id, start).await;
    for batch in 0..messages / 100 {
        w = env.commit(w, (0..100).map(|i| item(&format!("{id}-{batch}-{i}"))).collect()).await.0;
    }
    if rewound {
        w = env.commit(w, vec![rec(json!({"k":"rewind","to_ordinal":1,"reason":"edit"})), item("after")]).await.0;
    }
    drop(w);
}

/// The `sessions` row of `big` under `data`, without its `sid`.
fn rows_but_the_written(data: &Path) -> Vec<Vec<rusqlite::types::Value>> {
    let big = rusqlite::types::Value::Text("big".to_owned());
    let rows: Vec<_> = session_rows_but_sid(data).into_iter().filter(|row| row.contains(&big)).collect();
    assert_eq!(rows.len(), 1, "the large session has one row");
    rows
}

/// One poll of `write`: its request is in the writer's channel from then on, and it is not answered.
async fn queued<T: std::fmt::Debug>(write: &mut std::pin::Pin<Box<impl std::future::Future<Output = T>>>) {
    tokio::select! {
        biased;
        answered = write.as_mut() => panic!("the write was answered while the writer was held: {answered:?}"),
        () = std::future::ready(()) => {}
    }
}

/// With the writer stopped inside a transaction of the repair of `big`, a write to the ready `r1` is queued; once the
/// writer goes on, that write commits before the repair's next transaction. The kinds of the repair's transactions, from
/// the held one on.
async fn a_write_overtakes_the_repair(
    index: &SqliteStore,
    data: &Path,
    arrived: std::sync::mpsc::Receiver<()>,
    release: std::sync::mpsc::Sender<()>,
) -> Vec<String> {
    arrived.recv_timeout(REPAIR_BOUND).expect("the writer is inside a transaction of the large session's repair");
    let held = crate::sqlite::reconcile_seam::commits(data).len();
    let mut write = Box::pin(index.upsert(head("r1", "task", "Renamed meanwhile"), DirtyMark::Clear));
    queued(&mut write).await;
    release.send(()).unwrap();
    easyhub_rt::time::timeout(REPAIR_BOUND, write).await.expect("the write answered").unwrap();
    easyhub_rt::time::timeout(REPAIR_BOUND, index.reconciled()).await.expect("the repairs ended").unwrap();
    let commits = crate::sqlite::reconcile_seam::commits(data);
    for (kind, session, rows) in &commits {
        assert!(*rows <= APPEND_ROWS.max(STEP_ROWS), "a transaction ({kind} of {session}) took {rows} rows");
    }
    assert_eq!(commits[held].1, "big", "the held transaction is the large session's: {commits:?}");
    assert_eq!(commits[held + 1].0, "serving", "the queued write did not commit before the repair's next transaction: {:?}", &commits[held..]);
    assert!(index.summary("r1").await.unwrap().unwrap().contains("Renamed meanwhile"));
    commits[held..].iter().filter(|(_, session, _)| session == "big").map(|(kind, ..)| (*kind).to_owned()).collect()
}

/// A rebuild of a session longer than one transaction, the writer stopped inside its first: the write queued meanwhile
/// commits before the second, every transaction stays within its budget, and the index ends as one built from the logs
/// with nothing in between. Again with a frame whose updates alone are more than one transaction holds.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_serving_write_commits_before_the_second_transaction_of_a_rebuild() {
    for rewound in [false, true] {
        let env = Env::new();
        long_log(&env, "big", stamped_session("big"), 1500, rewound).await;
        let w = env.create_from("r1", stamped_session("r1")).await;
        drop(env.commit(w, vec![item("a")]).await);
        env.store.close();
        let fresh = tempfile::tempdir().unwrap();
        copy_tree(&env.data.join("sessions"), &fresh.path().join("sessions"));
        let data = fresh.path().to_path_buf();
        let (release, arrived) = crate::sqlite::reconcile_seam::hold_slice(&data, "big");
        let index = open_index(&data).unwrap();
        let ready = easyhub_rt::time::timeout(REPAIR_BOUND, index.summary("r1")).await.expect("the session asked for is built first").unwrap();
        assert!(ready.is_some(), "rewound {rewound}");
        let of_big = a_write_overtakes_the_repair(&index, &data, arrived, release).await;
        assert!(of_big.iter().filter(|kind| *kind == "part").count() >= 3, "rewound {rewound}: the large session took {of_big:?}");
        assert_eq!(of_big.last().map(String::as_str), Some("finish"), "rewound {rewound}: {of_big:?}");
        let page = page_of(&index, "big").await;
        index.close();
        let clean = tempfile::tempdir().unwrap();
        copy_tree(&env.data.join("sessions"), &clean.path().join("sessions"));
        let built = open_built(clean.path());
        assert_eq!(page, page_of(&built, "big").await, "rewound {rewound}");
        built.close();
        assert_eq!(rows_but_the_written(&data), rows_but_the_written(clean.path()), "rewound {rewound}");
    }
}

/// A refold of a holed fork, the writer stopped inside the first slice of its purge: the write queued meanwhile commits
/// before the next slice, the purge, the replay and the fork's row each go on a transaction at a time, and the index ends
/// as one built from the logs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_serving_write_commits_between_the_transactions_of_a_refold() {
    let env = Env::new();
    let w = env.create_from("base", stamped_session("base")).await;
    drop(env.commit(w, vec![item("a")]).await);
    let fork = rec(json!({"k":"session","v":2,"id":"big","log_id":LOG_ID,"header":{"inline":{"title":"t","updatedAt":5}},
        "base":{"session":"base","log_id":LOG_ID,"end_ordinal_exclusive":2}}));
    env.store.upsert(CatalogHead { base_session: Some("base".into()), ..head("big", "task", "Title") }, DirtyMark::Set).await.unwrap();
    long_log(&env, "big", fork, 1500, false).await;
    let w = env.create_from("r1", stamped_session("r1")).await;
    drop(env.commit(w, vec![item("a")]).await);
    env.store.close();
    {
        // As a start whose rebuild of the fork's rows was cut off: the fork is holed, and no other session is owed anything.
        let conn = rusqlite::Connection::open(env.data.join(INDEX_FILE)).unwrap();
        conn.execute("UPDATE sessions SET dirty = 0", []).unwrap();
        conn.execute("INSERT INTO meta (key, value) VALUES ('hole:big', '1')", []).unwrap();
    }
    let (release, arrived) = crate::sqlite::reconcile_seam::hold_slice(&env.data, "big");
    let index = open_index(&env.data).unwrap();
    assert_eq!(index.owed_repairs().await.unwrap(), ["big"]);
    // A read of the fork asks for its repair, which starts with the purge of its rows.
    let read = tokio::spawn({
        let index = index.clone();
        async move { page_of(&index, "big").await }
    });
    let of_big = a_write_overtakes_the_repair(&index, &env.data, arrived, release).await;
    assert_eq!(of_big.first().map(String::as_str), Some("purge"), "{of_big:?}");
    for kind in ["purge", "part"] {
        assert!(of_big.iter().filter(|of| *of == kind).count() >= 2, "the refold's {kind} went in one transaction: {of_big:?}");
    }
    assert_eq!(of_big.last().map(String::as_str), Some("finish"), "{of_big:?}");
    let page = easyhub_rt::time::timeout(REPAIR_BOUND, read).await.expect("the fork answered once refolded").unwrap();
    assert!(index.owed_repairs().await.unwrap().is_empty(), "the hole goes with the fork's complete row");
    index.close();
    let clean = tempfile::tempdir().unwrap();
    copy_tree(&env.data.join("sessions"), &clean.path().join("sessions"));
    let built = open_built(clean.path());
    assert_eq!(page, page_of(&built, "big").await);
    built.close();
    assert_eq!(rows_but_the_written(&env.data), rows_but_the_written(clean.path()));
}

// ---------------------------------------------------------------------------------------
// Catalog rows against Node's `_sessionSummary` on the migration corpus.

/// A 1.4.5 media reference part (`attachment-reference.mjs` `mediaPartToReference`: the
/// part carries the reference `info` object) and a plain text part (no key) keep Node's
/// `JSON.stringify` bytes through the log, a body blob and the model-context read.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn attachment_reference_parts_keep_their_stored_bytes() {
    let env = Env::new();
    let w = env.create("s1", None).await;
    let node = |pad: usize| {
        format!(
            concat!(
                r#"{{"role":"user","content":[{{"type":"text","text":"see{}"}},"#,
                r#"{{"type":"text","text":"[Attachment kept on disk]","attachmentReference":{{"attachmentRef":"{}","#,
                r#""kind":"pdf","filename":"a.pdf","mimeType":"application/pdf","sizeBytes":12,"pageCount":1,"textPages":1}}}}]}}"#
            ),
            "x".repeat(pad),
            "a".repeat(64)
        )
    };
    let (small, large) = (node(0), node(300 << 10));
    let item = |iid: &str, bytes: &str| {
        let body: serde_json::Value = serde_json::from_str(bytes).unwrap();
        let record = json!({"k":"item","iid":iid,"role":"user","form":"message","model":true,"visible":true,"refs":[],
            "body":{"inline":body}});
        crate::encode::encode_record(serde_json::from_value(record).unwrap()).unwrap()
    };
    let (inline, blob) = (item("a", &small), item("b", &large));
    assert_eq!((inline.blobs().len(), blob.blobs().len()), (0, 1), "the large body is a blob");
    assert_eq!(&blob.blobs()[0].bytes, large.as_bytes(), "the blob holds Node's bytes");
    let (_w, _) = env.commit(w, vec![inline, blob]).await;
    let log = std::fs::read(env.dir("s1").join(log_name(0))).unwrap();
    assert!(log.windows(small.len()).any(|w| w == small.as_bytes()), "the log holds Node's bytes");
    let got = context_bodies(&env, lineage(&[("s1", None)]), None, 10).await;
    let got: Vec<String> = got.iter().map(|(_, body)| serde_json::to_string(body).unwrap()).collect();
    assert_eq!(got, [small, large]);
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_model_context_starts_at_the_newest_compaction_with_amends_applied() {
    let env = Env::new();
    let own = || lineage(&[("s1", None)]);
    let w = env.create("s1", None).await;
    // A hidden model row (a skill row) is part of the context; a display row is not.
    let hidden = rec(json!({"k":"item","iid":"h","role":"user","form":"message","model":true,"visible":false,"refs":[],
        "body":{"inline":{"content":"skill","role":"user"}}}));
    let display = rec(json!({"k":"item","iid":"x","form":"display","model":false,"visible":true,"refs":[],
        "body":{"inline":{"content":"shown"}}}));
    let (w, _) = env.commit(w, vec![user("a", "one"), hidden, display, answer("b")]).await;
    assert_eq!(model_context(&env, own(), None, 10).await, pairs(&[("a", "one"), ("h", "skill"), ("b", "b")]));
    // Compaction at 5 keeps b; c follows. Amends reach a replacement entry and an item.
    let compacted = rec(json!({"k":"compacted","cid":"k1","replacement":{"inline":[
        {"iid":"sum","body":{"role":"user","content":"summary"}},
        {"iid":"b","body":{"role":"assistant","content":"b kept"}}]}}));
    let (w, _) = env.commit(w, vec![compacted, user("c", "two")]).await;
    let amend = |iid: &str, text: &str| rec(json!({"k":"amend","iid":iid,"refs":[],"body":{"inline":{"role":"user","content":text}}}));
    let (w, _) = env.commit(w, vec![amend("sum", "summary 2"), amend("c", "two 2")]).await;
    let want = pairs(&[("sum", "summary 2"), ("b", "b kept"), ("c", "two 2")]);
    for limit in [1, 2, 10] {
        assert_eq!(model_context(&env, own(), None, limit).await, want, "pages of {limit}");
    }
    // An out-of-line body is read from its blob.
    let mut big = user("d", "").record().clone();
    if let crate::schema::record::Record::Item(r) = &mut big {
        r.body = crate::schema::blob::Slot::Inline(json!({"role":"user","content":"y".repeat(300 << 10)}));
    }
    let (w, _) = env.commit(w, vec![crate::encode::encode_record(big).unwrap()]).await;
    let got = model_context(&env, own(), None, 10).await;
    assert_eq!((got.len(), got[3].0.as_str(), got[3].1.len()), (4, "d", 300 << 10));
    // A rewind before the amends (frame 7) restores the earlier versions; one before the
    // compaction (frame 5) restores the earlier context.
    let (w, _) = env.commit(w, vec![rec(json!({"k":"rewind","to_ordinal":7,"reason":"edit"}))]).await;
    assert_eq!(model_context(&env, own(), None, 10).await, pairs(&[("sum", "summary"), ("b", "b kept"), ("c", "two")]));
    let (_w, _) = env.commit(w, vec![rec(json!({"k":"rewind","to_ordinal":5,"reason":"edit"}))]).await;
    assert_eq!(model_context(&env, own(), None, 10).await, pairs(&[("a", "one"), ("h", "skill"), ("b", "b")]));
}
async fn alias_env() -> (Env, Vec<u64>, Vec<u64>) {
    let named = |kind: &str, iid: &str, submission: &str| {
        let body = json!({"content":iid,"role":"user","meta":{"transcript":{"clientSubmissionId":submission}}});
        match kind {
            "item" => rec(json!({"k":"item","iid":iid,"role":"user","form":"message","model":true,"visible":true,"refs":[],"body":{"inline":body}})),
            _ => rec(json!({"k":"amend","iid":iid,"refs":[],"body":{"inline":body}})),
        }
    };
    let shown = |iid: &str, id: &str, submission: &str| {
        rec(json!({"k":"item","iid":iid,"form":"display","model":false,"visible":true,"refs":[],
            "body":{"inline":{"kind":"user","id":id,"text":"t","clientSubmissionId":submission}}}))
    };
    let run = |phase: &str| rec(json!({"k":"run","rid":"r1","phase":phase,"at":1}));
    let approval = |phase: &str| rec(json!({"k":"approval","aid":"p1","rid":"r1","phase":phase,"at":1}));
    let meta = rec(json!({"k":"meta","change":{"inline":{"set":{"updatedAt":1700000000000u64},"unset":[]}}}));
    let env = Env::new();
    let w = env.create("s1", None).await;
    let (w, o) = env
        .commit(w, vec![named("item", "u1", "S1"), shown("d1", "bid", "cs"), run("started"), approval("requested"), answer("a1"), named("item", "u2", "S1")])
        .await;
    let compacted = rec(json!({"k":"compacted","cid":"k1","replacement":{"inline":[
        {"iid":"sum","body":{"role":"user","content":"summary"}},{"iid":"a1","body":{"role":"assistant","content":"kept"}}]}}));
    let (w, _) = env
        .commit(
            w,
            vec![
                named("amend", "u1", "S2"),
                named("amend", "u2", "S3"),
                named("amend", "ghost", "G"),
                compacted,
                model_switch("a1", o[4], "m1", 5),
                run("completed"),
                approval("decided"),
                meta,
            ],
        )
        .await;
    // The amends are over the rewind's reach; new rows reuse the ids they named.
    let (w, _) = env.commit(w, vec![rec(json!({"k":"rewind","to_ordinal":o[5],"reason":"edit"}))]).await;
    let (w, after) = env.commit(w, vec![named("item", "u3", "S2"), shown("d2", "bid", "cs"), named("amend", "u1", "S4"), named("amend", "u3", "S5")]).await;
    let end = after[3] + 1;
    let child = env.create("c1", Some(("s1", end))).await;
    let (child, _) = env.commit(child, vec![named("item", "c2", "S2"), named("amend", "c2", "S6"), named("amend", "u3", "S7")]).await;
    drop((w, child));
    (env, o, after)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_aliases_kept_incrementally_equal_those_of_a_rebuild_from_the_logs() {
    let (env, o, after) = alias_env().await;
    let live = aliases_in(&env.data.join(INDEX_FILE));
    let fresh = env.data.join("fresh.sqlite");
    project_index(&env.data, &fresh, &["s1".to_owned(), "c1".to_owned()]).unwrap();
    assert_eq!(live, aliases_in(&fresh));
    // Not vacuous: each row is reachable by every id its bodies name, the amended ones included.
    let has = |session: &str, alias: &str, ordinal: u64| live.contains(&(session.to_owned(), alias.to_owned(), ordinal as i64));
    for (session, alias, ordinal) in [
        ("s1", "S1", o[0]),
        ("s1", "S2", o[0]),
        ("s1", "S4", o[0]),
        ("s1", "S1", o[5]),
        ("s1", "S3", o[5]),
        ("s1", "S2", after[0]),
        ("s1", "S5", after[0]),
        ("s1", "bid", o[1]),
        ("s1", "cs", o[1]),
        ("s1", "bid", after[1]),
        ("c1", "S6", after[3] + 2),
    ] {
        assert!(has(session, alias, ordinal), "{session} {alias} {ordinal}: {live:?}");
    }
    assert!(!live.iter().any(|(_, alias, _)| alias == "G" || alias == "S7"), "an amend that reaches no row names nothing: {live:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_purge_takes_a_sessions_aliases_with_its_rows() {
    let (env, _, _) = alias_env().await;
    env.store.mark_deleted("c1").await.unwrap();
    env.store.purge_deleted(tokens().maintenance_io, env.data.clone()).await.unwrap();
    assert!(aliases_in(&env.data.join(INDEX_FILE)).iter().all(|(session, _, _)| session == "s1"));
}
/// Through the writer's codec, so a long entry moves to a blob.
fn model_switch(iid: &str, ordinal: u64, model: &str, at: i64) -> Encoded {
    let record = json!({"k":"model_switch","anchor":{"iid":iid,"ordinal":ordinal},
        "entry":{"inline":{"provider":"openai","modelId":model,"at":at}}});
    crate::encode::encode_record(serde_json::from_value(record).unwrap()).unwrap()
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn model_switches_anchor_on_a_compaction_entry_and_hold_any_model_id() {
    let env = Env::new();
    let w = env.create("s1", None).await;
    let (w, _) = env.commit(w, vec![user("a", "one"), user("b", "two")]).await;
    // The compaction at 3 replaces the context with a summary and an ack and keeps b.
    let compacted = rec(json!({"k":"compacted","cid":"k1","summary_iid":"sum","replacement":{"inline":[
        {"iid":"sum","body":{"role":"user","content":"summary"}},
        {"iid":"ack","body":{"role":"assistant","content":"."}},
        {"iid":"b","body":{"role":"user","content":"two"}}]}}));
    let (w, _) = env.commit(w, vec![compacted]).await;
    let long = "m".repeat(1000);
    let huge = "h".repeat(300 << 10);
    let big = model_switch("ack", 3, &huge, 80);
    assert_eq!(big.blobs().len(), 1, "a 300 KiB entry is a blob");
    let (w, _) = env
        .commit(
            w,
            vec![
                model_switch("ack", 3, "m1", 40),
                model_switch("sum", 3, "m2", 50),
                model_switch("zz", 3, "never", 60),
                model_switch("ack", 3, &long, 70),
                big,
            ],
        )
        .await;
    let base = || lineage(&[("s1", None)]);
    // The anchor ordinal of a replacement entry is its frame's; a plain row has none.
    let entry = |levels: Vec<LineageLevel>, iid: &str| {
        let (store, iid) = (env.store.clone(), iid.to_owned());
        async move { store.compaction_entry(levels, None, iid).await.unwrap().map(|e| (e.ordinal, e.cid)) }
    };
    let k1 = Some((3, "k1".to_owned()));
    assert_eq!(
        (entry(base(), "sum").await, entry(base(), "ack").await, entry(base(), "a").await, entry(base(), "zz").await),
        (k1.clone(), k1.clone(), None, None)
    );
    let all = |first: &[&str]| first.iter().map(|m| m.to_string()).chain([long.clone(), huge.clone()]).collect::<Vec<_>>();
    assert_eq!(divider_switches(&env.store, base()).await, [("k1".to_owned(), all(&["m2", "m1"]))]);
    // A replacement entry has no history row: no row carries these boundaries.
    let (rows, _) = env.store.history_page(base(), None, None, 50).await.unwrap();
    assert!(rows.iter().all(|r| r.model_switches.is_empty()));
    // A fork at 9 sees the base's up to its fork point, then its own; the base's later one
    // (9) is not the fork's.
    let (w, _) = env.commit(w, vec![model_switch("sum", 3, "m5", 90)]).await;
    let child = env.create("c0", Some(("s1", 9))).await;
    let (child, _) = env.commit(child, vec![model_switch("sum", 3, "m4", 100)]).await;
    let fork = || lineage(&[("c0", None), ("s1", Some(9))]);
    assert_eq!(divider_switches(&env.store, fork()).await, [("k1".to_owned(), all(&["m2", "m4", "m1"]))]);
    assert_eq!(entry(fork(), "sum").await, k1, "a fork finds its base's summary");
    assert_eq!(divider_switches(&env.store, base()).await, [("k1".to_owned(), all(&["m2", "m5", "m1"]))]);
    // A rebuild from the logs reads the same, the blob entry included.
    let expected = (divider_switches(&env.store, base()).await, divider_switches(&env.store, fork()).await);
    let other = tempfile::tempdir().unwrap();
    copy_tree(&env.data.join("sessions"), &other.path().join("sessions"));
    let blobs = crate::schema::blob::BLOB_DIR;
    copy_tree(&env.data.join(blobs), &other.path().join(blobs));
    let rebuilt = open_index(other.path()).unwrap();
    assert_eq!((divider_switches(&rebuilt, base()).await, divider_switches(&rebuilt, fork()).await), expected);
    // A rewind before the compaction removes its divider and its boundaries.
    let (w, _) = env.commit(w, vec![rec(json!({"k":"rewind","to_ordinal":3,"reason":"edit"}))]).await;
    assert!(divider_switches(&env.store, base()).await.is_empty());
    assert_eq!(entry(base(), "sum").await, None, "a rewound compaction holds no entry");
    drop((w, child));
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn model_switches_follow_their_anchor_row() {
    let env = Env::new();
    let page = |levels: Vec<LineageLevel>, cut: Option<u64>| {
        let store = env.store.clone();
        async move { switched(&store.history_page(levels, cut, None, 50).await.unwrap().0) }
    };
    let row = |iid: &str, models: &[&str]| (iid.to_owned(), models.iter().map(|m| m.to_string()).collect::<Vec<_>>());
    let base = || lineage(&[("b0", None)]);
    let w = env.create("b0", None).await;
    // a1 (1) answered; p1 (2) the trailing prompt: the switches (3, 4) anchor on a1.
    let (w, _) = env.commit(w, vec![item("a1"), item("p1")]).await;
    let (w, _) = env.commit(w, vec![model_switch("a1", 1, "m1", 10), model_switch("a1", 1, "m2", 20)]).await;
    let rows = env.store.history_page(base(), None, None, 50).await.unwrap().0;
    assert_eq!(
        serde_json::to_value(&rows[1].model_switches).unwrap(),
        json!([{"provider":"openai","modelId":"m1","at":10}, {"provider":"openai","modelId":"m2","at":20}])
    );
    // A retry rewinds the prompt (5) over the switch records; the anchor and its boundaries stay.
    let rewind = rec(json!({"k":"rewind","to_ordinal":2,"reason":"rewind"}));
    let (w, _) = env.commit(w, vec![rewind, item("p2")]).await;
    assert_eq!((w.fold().rows, w.fold().visible_rows), (2, 2));
    // 7 names an iid that is not row 6's: never shown. 8 anchors on p2.
    let (w, _) = env.commit(w, vec![model_switch("zz", 6, "m3", 30), model_switch("p2", 6, "m5", 50)]).await;
    assert_eq!(page(base(), None).await, [row("p2", &["m5"]), row("a1", &["m1", "m2"])]);
    // A fork at 9; the base's later switch (9) is not the fork's, the fork's own (11) not the base's.
    let (w, _) = env.commit(w, vec![model_switch("a1", 1, "m6", 60)]).await;
    let child = env.create("c0", Some(("b0", 9))).await;
    let (child, _) = env.commit(child, vec![item("c1"), model_switch("a1", 1, "m7", 70)]).await;
    let fork = || lineage(&[("c0", None), ("b0", Some(9))]);
    assert_eq!(page(fork(), None).await, [row("c1", &[]), row("p2", &["m5"]), row("a1", &["m1", "m2", "m7"])]);
    assert_eq!(page(base(), None).await, [row("p2", &["m5"]), row("a1", &["m1", "m2", "m6"])]);
    // The fork rewinds into the base range (12): p2 is cut, a1 keeps every boundary.
    let rewind = rec(json!({"k":"rewind","to_ordinal":6,"reason":"edit"}));
    let (child, _) = env.commit(child, vec![rewind]).await;
    let cut = child.fold().base_cut;
    assert_eq!(page(fork(), cut).await, [row("a1", &["m1", "m2", "m7"])]);
    // A rewind that removes the anchor removes its boundaries; a new row with its iid has none.
    let rewind = rec(json!({"k":"rewind","to_ordinal":1,"reason":"edit"}));
    let (w, _) = env.commit(w, vec![rewind, item("a1")]).await;
    assert_eq!(page(base(), None).await, [row("a1", &[])]);
    assert_eq!(page(fork(), cut).await, [row("a1", &["m1", "m2", "m7"])], "the fork's view is its own");
    // A boundary must anchor on an earlier row.
    let (w, refused) = env.append(w, vec![model_switch("a1", 12, "m8", 80)]).await;
    assert!(refused.is_err(), "anchor at its own ordinal");
    let expected = (page(base(), None).await, page(fork(), cut).await);
    drop((w, child));
    // A rebuild from the logs projects the same boundaries.
    let other = tempfile::tempdir().unwrap();
    copy_tree(&env.data.join("sessions"), &other.path().join("sessions"));
    let rebuilt = open_index(other.path()).unwrap();
    let pages =
        (switched(&rebuilt.history_page(base(), None, None, 50).await.unwrap().0), switched(&rebuilt.history_page(fork(), cut, None, 50).await.unwrap().0));
    assert_eq!(pages, expected);
}
/// One query lists every session with the fields the idle sweep decides from (its owner, status,
/// timestamps, activity baseline, message count) and its newest log file's mtime; the heartbeat's
/// catalog reads the same listing without the agent-only sessions, in pages.
async fn listing_env() -> Env {
    let env = Env::new();
    let w = env.create("l1", None).await;
    let (w, _) = env.commit(w, vec![user("a", "one"), answer("b")]).await;
    drop(w);
    drop(env.create("l2", None).await);
    drop(env.create("l3", None).await);
    env.store
        .upsert(
            listed_head(
                "l1",
                json!({"owner": "cli", "status": "running", "createdAt": 100, "updatedAt": 200, "lastHeartbeatAt": 300, "sourceName": "agent:mixy@run"}),
            ),
            DirtyMark::Keep,
        )
        .await
        .unwrap();
    env.store
        .upsert(listed_head("l2", json!({"owner": "agent", "visibility": "agent-only", "createdAt": 120, "updatedAt": 150})), DirtyMark::Keep)
        .await
        .unwrap();
    env.store.upsert(listed_head("l3", json!({"createdAt": 90, "updatedAt": 100, "closed": true})), DirtyMark::Keep).await.unwrap();
    let log = |id: &str| env.dir(id).join(log_name(0));
    std::fs::File::options().write(true).open(log("l1")).unwrap().set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(5000)).unwrap();
    std::fs::remove_file(log("l3")).unwrap();
    env
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_idle_sweep_lists_every_session_with_its_decision_fields_and_log_mtime() {
    use crate::sqlite::listing::RecordStamp;
    let env = listing_env().await;
    let swept = env.store.sweep_sessions(env.data.join("sessions")).await.unwrap();
    let by = |id: &str| swept.iter().find(|s| s.id == id).unwrap().clone();
    assert_eq!(swept.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["l1", "l2", "l3"], "agent-only sessions are swept too");
    let l1 = by("l1");
    assert_eq!(
        (l1.owner.as_str(), l1.status.as_str(), l1.closed, l1.created_at, l1.updated_at, l1.last_heartbeat_at, l1.activity, l1.message_count, l1.record),
        ("cli", "running", false, 100, 200, 300, 300, 2, RecordStamp::At(5_000_000)),
    );
    assert_eq!(by("l2").owner, "agent");
    let l3 = by("l3");
    assert_eq!(
        (l3.owner.as_str(), l3.status.as_str(), l3.closed, l3.record),
        ("user", "closed", true, RecordStamp::Absent),
        "no owner lists as the summary row's 'user'"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_heartbeat_catalog_reads_the_sweep_listing_without_agent_only_sessions_in_pages() {
    use crate::sqlite::lead::{decode_catalog_cursor, encode_catalog_cursor};
    let env = listing_env().await;
    let ids = |rows: Vec<crate::sqlite::listing::Listed>| rows.iter().map(|r| r.row["id"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
    let first = env.store.list_sessions(false, None, Some(1)).await.unwrap();
    assert_eq!(first[0].row["sourceName"], "agent:mixy@run");
    let cursor = encode_catalog_cursor(&first[0].row);
    assert_eq!(ids(first), ["l1"]);
    let rest = env.store.list_sessions(false, decode_catalog_cursor(Some(&cursor)).unwrap(), None).await.unwrap();
    assert_eq!(ids(rest), ["l3"], "agent-only l2 is left out of the catalog");
    assert_eq!(ids(env.store.list_sessions(true, None, None).await.unwrap()), ["l1", "l2", "l3"]);
}

/// The pages `listStoredSessionSummaryPage` answers: order, the limit rules, `nextCursor`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lead_pages_walk_by_activity_then_id_and_name_the_cursor_of_the_last_row() {
    use crate::sqlite::lead::LeadFilter;
    use crate::sqlite::lead::decode_catalog_cursor;
    use crate::sqlite::lead::encode_catalog_cursor;
    let env = Env::new();
    // A row is listed when it is the user's own (no owner, no source) and not previewless scratch: the list row's preview and
    // message count come from the session's messages, so a header with no messages needs a title to be more than scratch.
    // Activity is the last use, else the last update: e 40, then b and c at 30 (by id), d 20, a 10.
    for (id, updated, used) in [("a", 10, 0), ("b", 30, 0), ("c", 30, 0), ("d", 20, 0), ("e", 1, 40)] {
        let header = serde_json::json!({"id": id, "title": format!("title {id}"), "updatedAt": updated, "lastUsedAt": used});
        let header = header.as_object().unwrap().clone();
        env.store.upsert(CatalogHead { session: id.into(), log_id: "L".into(), base_session: None, header: header.into() }, DirtyMark::Clear).await.unwrap();
    }
    // The complements are never listed: an exec run, and a titleless session with no messages (scratch), however recent.
    for (id, extra) in [("x1", serde_json::json!({"sourceType": "exec", "title": "run"})), ("x2", serde_json::json!({}))] {
        let mut header = serde_json::json!({"id": id, "updatedAt": 99, "lastUsedAt": 99}).as_object().unwrap().clone();
        header.extend(extra.as_object().unwrap().clone());
        env.store.upsert(CatalogHead { session: id.into(), log_id: "L".into(), base_session: None, header: header.into() }, DirtyMark::Clear).await.unwrap();
    }
    let mut after = None;
    let mut pages = Vec::new();
    loop {
        let got = env.store.lead_page(after.clone(), LeadFilter::default(), 2).await.unwrap();
        pages.push(got.rows.iter().map(|r| r.row["id"].as_str().unwrap().to_owned()).collect::<Vec<_>>());
        if !got.more {
            break;
        }
        after = decode_catalog_cursor(Some(&encode_catalog_cursor(&got.rows.last().unwrap().row))).unwrap();
    }
    assert_eq!(pages, [vec!["e", "b"], vec!["c", "d"], vec!["a"]]);
}

/// A session log a 1.5.0 development build wrote before a header change could be nested and before a checkpoint kept header
/// values out of line: a build of commit 04b0508714 ran a conversation with tool results and a compaction under a profile
/// in `C:\easyhub-build\tmp`, and this is its log as that build closed it (groups, and the closing checkpoint).
const EARLIER_SESSION: &str = "sess_24468_1795314060915_1795314060915_0c98a09bb8f446c28fe31940371d0292";

/// The records of a log's bytes, group markers left out.
fn records_in(log: &[u8]) -> Vec<crate::schema::record::Record> {
    use crate::schema::frame::HEADER_LEN;
    log.split(|byte| *byte == b'\n')
        .filter(|line| line.len() > HEADER_LEN && line[HEADER_LEN] == b'{')
        .map(|line| serde_json::from_slice(&line[HEADER_LEN..]).expect("a record"))
        .collect()
}

/// The header the records of a log fold to, read from its first frame on.
fn header_of(records: &[crate::schema::record::Record]) -> crate::schema::record::Header {
    use crate::schema::blob::Slot;
    use crate::schema::record::Record;
    let mut header = crate::schema::record::Header::new();
    for record in records {
        match record {
            Record::Session(session) => match &session.header {
                Slot::Inline(first) => header = first.clone(),
                Slot::Blob(_) => panic!("the fixture's header is inline"),
            },
            Record::Meta(meta) => match &meta.change {
                Slot::Inline(change) => crate::header_patch::apply(&mut header, change),
                Slot::Blob(_) => panic!("the fixture's changes are inline"),
            },
            Record::WorkStop(_) => panic!("the fixture holds no Stop"),
            _ => {}
        }
    }
    header
}

/// A log and checkpoint an earlier development build wrote open as they are: the checkpoint's state is the header its frames
/// fold to. This build then appends to it, a nested header change and a checkpoint with its large header values out of
/// line, without touching a byte already there, and the log opens again to the header the whole value would have given.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_log_and_checkpoint_an_earlier_build_wrote_open_unchanged_and_take_the_nested_change_and_the_new_checkpoint() {
    use crate::schema::blob::Slot;
    use crate::schema::record::Record;
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/dev-1.5.0-04b0508714").join(EARLIER_SESSION).join(log_name(0));
    let written = std::fs::read(&fixture).expect("the fixture");
    let env = Env::new();
    let log = env.dir(EARLIER_SESSION).join(log_name(0));
    std::fs::create_dir_all(log.parent().unwrap()).unwrap();
    std::fs::write(&log, &written).unwrap();

    let earlier = records_in(&written);
    assert!(matches!(earlier.last(), Some(Record::Checkpoint(_))), "it was closed with a checkpoint");
    assert!(earlier.iter().any(|record| matches!(record, Record::Compacted(_))));
    let folded = header_of(&earlier);
    let opened = env.reopen(EARLIER_SESSION).await;
    assert_eq!(opened.status, LogStatus::Clean);
    assert_eq!(serde_json::to_string(&opened.fold.header).unwrap(), serde_json::to_string(&folded).unwrap(), "the checkpoint is the fold");
    assert_eq!(opened.fold.next_ordinal as usize, earlier.len(), "every record of it is folded");

    // One member of a map-valued key changes, as every send's telemetry does.
    let mut compaction = folded["compaction"].as_object().expect("the compaction telemetry").clone();
    assert!(serde_json::to_vec(&compaction).unwrap().len() > 1000);
    compaction.insert("lastCheckedAt".into(), json!(1795310900000i64));
    let change = rec(json!({ "k": "meta", "change": { "inline": { "set": { "compaction": compaction, "updatedAt": 1795310900000i64 }, "unset": [] } } }));
    let whole = change.payload.len();
    let deps = env.deps();
    let (w, ack) = on_lane(move |l| {
        let mut w = LogWriter::open(l, opened, deps).unwrap();
        let ack = w.append_barrier(l, vec![change]).unwrap();
        let closed = w.close(l).unwrap();
        (w, (ack, closed))
    })
    .await;
    drop((w, ack));
    let grown = std::fs::read(&log).unwrap();
    assert_eq!(grown[..written.len()], written[..], "nothing already written moved");
    let appended = records_in(&grown[written.len()..]);
    let [Record::Meta(meta), Record::Checkpoint(checkpoint)] = &appended[..] else { panic!("a header change and the closing checkpoint: {appended:?}") };
    let Slot::Inline(narrow) = &meta.change else { panic!("inline") };
    assert_eq!(narrow.set.keys().collect::<Vec<_>>(), ["updatedAt"]);
    assert_eq!(narrow.patch["compaction"].set, json!({ "lastCheckedAt": 1795310900000i64 }).as_object().unwrap().clone());
    assert!(serde_json::to_vec(&appended[0]).unwrap().len() * 5 < whole, "the change is written as what changed");

    let Slot::Inline(state) = &checkpoint.state else { panic!("the state is inline once its large values are out of line") };
    assert!(state.header_blobs.contains_key("deferredToolCatalog") && state.header_blobs.contains_key("tools"), "{:?}", state.header_blobs.keys());
    assert!(state.header_blobs.keys().all(|key| state.header[key].is_null()), "each keeps its place");
    assert_eq!(state.header.keys().collect::<Vec<_>>(), header_of(&records_in(&grown)).keys().collect::<Vec<_>>());
    let Some(Record::Checkpoint(before)) = earlier.last() else { unreachable!() };
    assert!(serde_json::to_vec(checkpoint).unwrap().len() * 3 < serde_json::to_vec(before).unwrap().len(), "the checkpoint holds what is the session's own");

    let reopened = env.reopen(EARLIER_SESSION).await;
    assert_eq!(reopened.status, LogStatus::Clean);
    assert_eq!(
        serde_json::to_string(&reopened.fold.header).unwrap(),
        serde_json::to_string(&header_of(&records_in(&grown))).unwrap(),
        "the header from the new checkpoint is the header the frames fold to"
    );
    assert_eq!(reopened.fold.header.get("tools"), folded.get("tools"));
    assert_eq!(reopened.fold.header.get("compaction").and_then(|c| c.get("lastCheckedAt")), Some(&json!(1795310900000i64)));
}

/// A reply of turn `turn`.
fn reply(iid: &str, turn: &str) -> Encoded {
    rec(json!({"k":"item","iid":iid,"turn":turn,"role":"assistant","form":"message","model":true,"visible":true,"refs":[],
        "body":{"inline":{"content":iid,"role":"assistant"}}}))
}

/// A compaction that lists a divider (or none, `silent`).
fn boundary(cid: &str, silent: bool) -> Encoded {
    let mut v = json!({"k":"compacted","cid":cid,"at":1792567960000_i64,"dropped_count":0,
        "replacement":{"inline":[{"iid":format!("sum-{cid}"),"body":{"role":"user","content":"summary"}}]}});
    if silent {
        v["silent"] = json!(true);
    }
    rec(v)
}

/// The occurrences of a page as `(ordinal, name)`: a row by its `iid`, a boundary by `divider:<cid>`.
fn occurrences(units: &[UnitRow]) -> Vec<(u64, String)> {
    units
        .iter()
        .map(|unit| match unit {
            UnitRow::Item(row) => (row.ordinal, row.iid.clone()),
            UnitRow::Boundary(divider) => (divider.pos.ordinal, format!("divider:{}", divider.cid)),
        })
        .collect()
}

/// Every occurrence of `levels`, oldest first, read back from the newest in pages of `size`.
async fn walked_back(env: &Env, levels: &[LineageLevel], size: usize) -> Vec<(u64, String)> {
    let (mut all, mut cursor) = (Vec::new(), None);
    loop {
        let (units, next) = env.store.unit_page(levels.to_vec(), None, cursor, size).await.unwrap();
        assert!(units.len() <= size);
        all.extend(occurrences(&units));
        match next {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    all.reverse();
    all
}

/// Every occurrence of `levels`, oldest first, read on from the oldest in pages of `size`.
async fn walked_on(env: &Env, levels: &[LineageLevel], size: usize) -> Vec<(u64, String)> {
    let (mut all, mut cursor) = (Vec::new(), None);
    loop {
        let (units, next) = env.store.unit_page_after(levels.to_vec(), None, cursor, size).await.unwrap();
        assert!(units.len() <= size);
        all.extend(occurrences(&units));
        match next {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    all
}

/// A compaction's boundary is an occurrence of a page at the compaction's own ordinal, read back and read on alike, in
/// pages of every size: as the first occurrence of the log, as the last, and directly after another boundary. A silent
/// compaction has none. Its position is a cursor in both directions.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_compaction_boundary_is_an_occurrence_of_its_own_in_both_directions() {
    let env = Env::new();
    let w = env.create("s1", None).await;
    let written = [
        ("divider:k0", boundary("k0", false)),
        ("a", item("a")),
        ("b", item("b")),
        ("divider:k1", boundary("k1", false)),
        ("divider:k2", boundary("k2", false)),
        ("", boundary("k3", true)),
        ("c", item("c")),
        ("divider:k4", boundary("k4", false)),
    ];
    let names: Vec<&str> = written.iter().map(|(name, _)| *name).collect();
    let (w, ordinals) = env.commit(w, written.into_iter().map(|(_, record)| record).collect()).await;
    // What the log holds that a page lists, in its order: every row and every boundary but the silent one.
    let logged: Vec<(u64, String)> =
        ordinals.iter().zip(&names).filter(|(_, name)| !name.is_empty()).map(|(ordinal, name)| (*ordinal, (*name).to_owned())).collect();
    assert_eq!(logged.first().map(|o| o.1.as_str()), Some("divider:k0"));
    assert_eq!(logged.last().map(|o| o.1.as_str()), Some("divider:k4"));
    let levels = lineage(&[("s1", None)]);
    for size in 1..=logged.len() + 1 {
        assert_eq!(walked_back(&env, &levels, size).await, logged, "read back in pages of {size}");
        assert_eq!(walked_on(&env, &levels, size).await, logged, "read on in pages of {size}");
    }
    // The rows alone are the rows a page without boundaries lists.
    let (rows, _) = env.store.history_page(levels.clone(), None, None, 10).await.unwrap();
    assert_eq!(iids(&rows), ["c", "b", "a"]);
    // Each occurrence is found by its name, and is the first of a page read back from it and of one read on from it.
    for (at, (ordinal, name)) in logged.iter().enumerate() {
        let cid = name.strip_prefix("divider:").map(str::to_owned);
        let anchor = env.store.unit_anchor(levels.clone(), None, vec![name.clone()], cid).await.unwrap().unwrap_or_else(|| panic!("{name} is an occurrence"));
        assert_eq!((anchor.cursor.level, anchor.cursor.before, anchor.named), (0, ordinal + 1, 1), "{name}");
        let (back, _) = env.store.unit_page(levels.clone(), None, Some(anchor.cursor), logged.len()).await.unwrap();
        let mut older = logged[..=at].to_vec();
        older.reverse();
        assert_eq!(occurrences(&back), older, "back from {name}");
        let from = AfterCursor { history_rev: anchor.cursor.history_rev, level: anchor.cursor.level, from: anchor.cursor.before - 1 };
        let (on, _) = env.store.unit_page_after(levels.clone(), None, Some(from), logged.len()).await.unwrap();
        assert_eq!(occurrences(&on), logged[at..], "on from {name}");
    }
    assert_eq!(
        env.store.unit_anchor(levels.clone(), None, vec!["divider:k3".into()], Some("k3".into())).await.unwrap(),
        None,
        "a silent compaction has no boundary"
    );
    assert_eq!(env.store.unit_anchor(levels.clone(), None, vec!["divider:nope".into()], Some("nope".into())).await.unwrap(), None);
    // A rewind before a compaction takes its boundary with its rows.
    let to = logged.iter().find(|(_, name)| name == "divider:k1").map(|(ordinal, _)| *ordinal).unwrap();
    let (_w, _) = env.commit(w, vec![rec(json!({"k":"rewind","to_ordinal":to,"reason":"edit"}))]).await;
    let kept: Vec<(u64, String)> = logged.iter().filter(|(ordinal, _)| *ordinal < to).cloned().collect();
    assert_eq!(walked_back(&env, &levels, 2).await, kept);
    assert_eq!(walked_on(&env, &levels, 2).await, kept);
}

/// A fork lists the boundaries of the compactions it inherited where they stand among the inherited rows, then its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_forks_occurrences_are_its_bases_then_its_own() {
    let env = Env::new();
    let base = env.create("b0", None).await;
    let (_base, at) = env.commit(base, vec![item("a"), boundary("k1", false), item("b"), boundary("late", false)]).await;
    // The fork continues the base before `late`.
    let fork = env.create("c0", Some(("b0", at[3]))).await;
    let (_fork, own) = env.commit(fork, vec![boundary("k2", false), item("c")]).await;
    let levels = lineage(&[("c0", None), ("b0", Some(at[3]))]);
    let logged =
        vec![(at[0], "a".to_owned()), (at[1], "divider:k1".to_owned()), (at[2], "b".to_owned()), (own[0], "divider:k2".to_owned()), (own[1], "c".to_owned())];
    for size in 1..=logged.len() + 1 {
        assert_eq!(walked_back(&env, &levels, size).await, logged, "read back in pages of {size}");
        assert_eq!(walked_on(&env, &levels, size).await, logged, "read on in pages of {size}");
    }
    let inherited = env.store.unit_anchor(levels.clone(), None, vec!["divider:k1".into()], Some("k1".into())).await.unwrap().expect("the base's boundary");
    assert_eq!((inherited.cursor.level, inherited.cursor.before), (1, at[1] + 1));
    assert_eq!(env.store.unit_anchor(levels, None, vec!["divider:late".into()], Some("late".into())).await.unwrap(), None, "past the fork point");
}

/// A model message of `turn` (or of none) with `body`.
fn message_of(iid: &str, turn: Option<&str>, body: serde_json::Value) -> Encoded {
    let mut v = json!({"k":"item","iid":iid,"role":body["role"],"form":"message","model":true,"visible":true,"refs":[],"body":{"inline":body}});
    if let Some(turn) = turn {
        v["turn"] = json!(turn);
    }
    rec(v)
}

fn call_of(iid: &str, turn: Option<&str>, call: &str) -> Encoded {
    message_of(iid, turn, json!({"role":"assistant","content":"","toolCalls":[{"id":call,"name":"read","arguments":{}}]}))
}

fn result_of(iid: &str, turn: Option<&str>, call: &str) -> Encoded {
    message_of(iid, turn, json!({"role":"tool","content":iid,"toolCallId":call}))
}

async fn call_results(env: &Env, levels: &[LineageLevel], cut: Option<u64>, calls: &[(u64, &str)]) -> Vec<String> {
    let (store, levels) = (env.store.clone(), levels.to_vec());
    let calls: Vec<(u64, String)> = calls.iter().map(|(at, call)| (*at, (*call).to_owned())).collect();
    let rows = tokens()
        .interactive_io
        .submit(&CancellationToken::new(), move |l| store.call_results_on_lane(l, &levels, cut, &calls).unwrap())
        .unwrap()
        .await
        .unwrap();
    iids(&rows)
}

/// A call's stored result is found from the record that shows the call, whatever lies between them: the rows of other
/// turns, a call of the same turn answered later, a call of no turn. A call nothing answers has none, and neither has
/// an ordinal that holds no row.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_calls_result_is_read_from_its_turn_at_any_distance() {
    let env = Env::new();
    let w = env.create("s1", None).await;
    let mut batch = vec![call_of("c1", Some("t1"), "far"), call_of("c2", Some("t1"), "never"), call_of("c3", None, "loose"), result_of("r3", None, "loose")];
    batch.extend((0..120).map(|n| reply(&format!("m{n}"), "t2")));
    batch.push(result_of("r1", Some("t1"), "far"));
    // A result of another turn that names the same call id answers nothing of this one.
    batch.push(result_of("other", Some("t2"), "never"));
    let (_w, at) = env.commit(w, batch).await;
    let levels = lineage(&[("s1", None)]);
    assert_eq!(call_results(&env, &levels, None, &[(at[0], "far"), (at[1], "never"), (at[2], "loose")]).await, ["r3", "r1"], "oldest first");
    assert_eq!(call_results(&env, &levels, None, &[(at[1], "never")]).await, Vec::<String>::new());
    assert_eq!(call_results(&env, &levels, None, &[(at[0] + 10_000, "far")]).await, Vec::<String>::new(), "no row there");
    // A result stored before the record that shows the call is not that call's.
    assert_eq!(call_results(&env, &levels, None, &[(*at.last().unwrap(), "far")]).await, Vec::<String>::new());
}

/// A fork reads the result of a call it inherited from its base when the base stored it before the fork point, from its
/// own log when the fork stored it, and never from what the base wrote past the fork point.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fork_reads_a_calls_result_through_its_lineage() {
    let env = Env::new();
    let base = env.create("b0", None).await;
    let (_base, at) = env
        .commit(
            base,
            vec![
                call_of("c1", Some("t1"), "kept"),
                call_of("c2", Some("t1"), "split"),
                call_of("c3", Some("t1"), "lost"),
                result_of("r1", Some("t1"), "kept"),
                // Past the fork point: the base's own continuation.
                result_of("base-split", Some("t1"), "split"),
                result_of("base-lost", Some("t1"), "lost"),
            ],
        )
        .await;
    let fork = env.create("c0", Some(("b0", at[4]))).await;
    let (_fork, _) = env.commit(fork, vec![reply("x", "t9"), result_of("fork-split", Some("t1"), "split")]).await;
    let asked = [(at[0], "kept"), (at[1], "split"), (at[2], "lost")];
    let levels = lineage(&[("c0", None), ("b0", Some(at[4]))]);
    assert_eq!(call_results(&env, &levels, None, &asked).await, ["r1", "fork-split"], "the base's rows, then the fork's");
    assert_eq!(call_results(&env, &lineage(&[("b0", None)]), None, &asked).await, ["r1", "base-split", "base-lost"], "the base's own lineage");
    // A fork rewound into its base, below the base's result, holds none of it.
    assert_eq!(call_results(&env, &levels, Some(at[3]), &[(at[0], "kept")]).await, Vec::<String>::new());
}

/// A call of no turn that nothing answers costs its run of turn-less rows, which the first row of a turn ends: the
/// same however long the thread runs on after it, and a result past that row is not the call's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unanswered_turnless_call_costs_its_own_run() {
    let env = Env::new();
    let mut steps = Vec::new();
    for (id, later) in [("short", 10), ("long", 600)] {
        let w = env.create(id, None).await;
        let mut batch = vec![call_of("c", None, "open"), message_of("n1", None, json!({"role":"user","content":"n1"}))];
        batch.extend((0..later).map(|n| reply(&format!("m{n}"), "t1")));
        // Turn-less rows after the run ended: another run.
        batch.extend((0..later).map(|n| message_of(&format!("l{n}"), None, json!({"role":"user","content":"l"}))));
        batch.push(result_of("late", None, "open"));
        let (_w, at) = env.commit(w, batch).await;
        let levels = lineage(&[(id, None)]);
        crate::read_count::take_steps(id);
        assert_eq!(call_results(&env, &levels, None, &[(at[0], "open")]).await, Vec::<String>::new());
        steps.push(crate::read_count::take_steps(id));
    }
    assert_eq!(steps[0], steps[1], "the walk ends with the run");
    let conn = rusqlite::Connection::open(env.data.join(INDEX_FILE)).unwrap();
    for sql in [crate::sqlite::TURNLESS_RUN_END_SQL, crate::sqlite::CALL_RESULTS_SQL] {
        let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
        let args: Vec<rusqlite::types::Value> = (0..stmt.parameter_count()).map(|_| rusqlite::types::Value::Integer(1)).collect();
        let plan: Vec<String> = stmt.query_map(rusqlite::params_from_iter(args), |r| r.get::<_, String>(3)).unwrap().collect::<Result<_, _>>().unwrap();
        assert!(plan.iter().all(|s| !s.starts_with("SCAN") && !s.contains("TEMP B-TREE")), "{plan:?}");
    }
}

/// A row holds where its turn stores its end: a turn whose `started` record names a display end marks its rows, the
/// input row written before that record too, and a turn without the mark, earlier or later in the same log, marks none.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_row_holds_the_end_form_of_its_turn() {
    use crate::schema::record::TurnEndForm;
    let env = Env::new();
    let w = env.create("s1", None).await;
    let started = |rid: &str, display: bool| {
        let mut v = json!({"k":"run","rid":rid,"phase":"started","at":1});
        if display {
            v["end"] = json!("display");
        }
        rec(v)
    };
    let end = rec(json!({"k":"item","iid":"e2","turn":"t2","form":"display","model":false,"visible":true,"refs":[],
        "body":{"inline":{"kind":"turndone","id":"e2","status":"done","elapsedMs":5}}}));
    let batch = vec![
        started("t1", false),
        reply("r1", "t1"),
        prompt_of("u2", "t2", "sub2"),
        started("t2", true),
        reply("r2", "t2"),
        end,
        started("t3", false),
        reply("r3", "t3"),
    ];
    let (_w, _) = env.commit(w, batch).await;
    let forms = |rows: Vec<HistoryRow>| rows.into_iter().map(|row| (row.iid, row.end)).collect::<Vec<_>>();
    let want = [
        ("r3".to_owned(), None),
        ("e2".to_owned(), Some(TurnEndForm::Display)),
        ("r2".to_owned(), Some(TurnEndForm::Display)),
        ("u2".to_owned(), Some(TurnEndForm::Display)),
        ("r1".to_owned(), None),
    ];
    let (rows, _) = env.store.history_page(lineage(&[("s1", None)]), None, None, 10).await.unwrap();
    assert_eq!(forms(rows), want);
    // An index rebuilt from the log holds the same.
    env.store.close();
    let fresh = tempfile::tempdir().unwrap();
    copy_tree(&env.data.join("sessions"), &fresh.path().join("sessions"));
    let rebuilt = open_index(fresh.path()).unwrap();
    rebuilt.reconciled().await.unwrap();
    let (rows, _) = rebuilt.history_page(lineage(&[("s1", None)]), None, None, 10).await.unwrap();
    assert_eq!(forms(rows), want);
    rebuilt.close();
}

/// An index of version 20 is brought to this version in place: its rows stay, and its compactions are listed as
/// boundaries.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_index_of_version_20_gains_the_boundary_columns_in_place() {
    let env = Env::new();
    let w = env.create("s1", None).await;
    drop(env.commit(w, vec![item("a"), boundary("k1", false), item("b")]).await);
    env.store.close();
    {
        let old = rusqlite::Connection::open(env.data.join(INDEX_FILE)).unwrap();
        old.execute_batch(
            "DROP INDEX compactions_cid;
             ALTER TABLE history DROP COLUMN end_form;
             ALTER TABLE turns DROP COLUMN end_form;
             PRAGMA user_version = 20;",
        )
        .unwrap();
    }
    let reopened = open_index(&env.data).unwrap();
    assert!(reopened.boot_steps().iter().any(|(step, _)| *step == "upgraded-in-place"), "{:?}", reopened.boot_steps().iter().map(|s| s.0).collect::<Vec<_>>());
    assert!(!reopened.rebuilding(), "the index is brought up in place, not rebuilt");
    let version: i64 = rusqlite::Connection::open(env.data.join(INDEX_FILE)).unwrap().pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
    assert_eq!(version, i64::from(crate::schema::sql::INDEX_USER_VERSION));
    let (units, _) = reopened.unit_page(lineage(&[("s1", None)]), None, None, 10).await.unwrap();
    assert_eq!(occurrences(&units).into_iter().map(|o| o.1).collect::<Vec<_>>(), ["b", "divider:k1", "a"]);
    assert!(reopened.unit_anchor(lineage(&[("s1", None)]), None, vec!["divider:k1".into()], Some("k1".into())).await.unwrap().is_some());
    reopened.close();
}

/// An index of version 21 drops its six unused indexes and narrows `sessions_worker_rev` in place at open.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_index_of_version_21_drops_unused_indexes_in_place() {
    let env = Env::new();
    let w = env.create("s1", None).await;
    drop(env.commit(w, vec![item("a")]).await);
    env.store.upsert(worker_head("w1", 10, json!({"tag":"t1","parentSessionId":"p1"})), DirtyMark::Clear).await.unwrap();
    env.store.close();
    {
        let old = rusqlite::Connection::open(env.data.join(INDEX_FILE)).unwrap();
        old.execute_batch(
            "CREATE INDEX history_page ON history(session, ordinal) WHERE visible = 1 AND superseded_rev IS NULL;
             CREATE INDEX history_model ON history(session, ordinal) WHERE model = 1 AND superseded_rev IS NULL;
             CREATE INDEX sessions_created ON sessions(deleted, created_at DESC, id);
             CREATE INDEX sessions_owner ON sessions(owner_session_id) WHERE owner_session_id IS NOT NULL;
             CREATE INDEX sessions_parent ON sessions(parent_session_id) WHERE parent_session_id IS NOT NULL;
             CREATE INDEX sessions_cwd_recent ON sessions(cwd, activity DESC, id);
             DROP INDEX sessions_worker_rev;
             CREATE INDEX sessions_worker_rev ON sessions(worker_rev);
             PRAGMA user_version = 21;",
        )
        .unwrap();
    }
    let reopened = open_index(&env.data).unwrap();
    assert!(reopened.boot_steps().iter().any(|(step, _)| *step == "upgraded-in-place"), "{:?}", reopened.boot_steps().iter().map(|s| s.0).collect::<Vec<_>>());
    assert!(!reopened.rebuilding(), "the index is brought up in place, not rebuilt");
    let conn = rusqlite::Connection::open(env.data.join(INDEX_FILE)).unwrap();
    let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
    assert_eq!(version, i64::from(crate::schema::sql::INDEX_USER_VERSION));
    for dropped in ["history_page", "history_model", "sessions_created", "sessions_owner", "sessions_parent", "sessions_cwd_recent"] {
        let present: bool = conn.query_row("SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'index' AND name = ?1)", [dropped], |r| r.get(0)).unwrap();
        assert!(!present, "upgrade_from_21 must drop {dropped}");
    }
    let rev_sql: String = conn.query_row("SELECT sql FROM sqlite_master WHERE type = 'index' AND name = 'sessions_worker_rev'", [], |r| r.get(0)).unwrap();
    assert!(rev_sql.contains("WHERE worker_rev > 0"), "sessions_worker_rev must be narrowed: {rev_sql}");
    let (rows, _) = reopened.history_page(lineage(&[("s1", None)]), None, None, 10).await.unwrap();
    assert_eq!(rows.len(), 1);
    let idx = reopened.worker_index_since(None, Vec::new()).await.unwrap();
    assert_eq!(idx.sessions.len(), 1);
    let delta = reopened.worker_index_since(Some((idx.generation, 0)), Vec::new()).await.unwrap();
    assert!(!delta.full);
    assert_eq!(delta.sessions.len(), 1);
    reopened.close();
}

/// A writer in a pending rollback that lost the log refuses `append` and `retry_storage` before it cuts the file.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_append_and_a_retry_check_ownership_before_they_run_a_pending_rollback() {
    let env = Env::new();
    let owned = Arc::new(MockOwnership::default());
    let deps = WriterDeps { ownership: owned.clone(), ..env.deps() };
    env.store.upsert(head("s1", "task", "Title"), DirtyMark::Set).await.unwrap();
    let dir = env.dir("s1");
    let w = on_lane(move |l| LogWriter::create(l, &dir, stamped_session("s1"), deps).unwrap().0).await;
    let path = env.dir("s1").join(log_name(0));
    {
        let mut faults = env.io.0.lock().unwrap();
        faults.sync = 1;
        faults.truncate = 2;
    }
    let (w, failed) = env.append(w, vec![item("a")]).await;
    assert!(matches!(failed, Err(AppendError::Indeterminate(_))), "{failed:?}");
    assert!(matches!(w.state(), WriterState::PendingRollback { .. }));
    let left = std::fs::metadata(&path).unwrap().len();
    owned.lose(easyhub_core_api::domain::ownership::FenceReason::LockLost);
    let (w, retried) = on_lane(move |l| {
        let mut w = w;
        let retried = w.retry_storage(l);
        (w, retried)
    })
    .await;
    assert!(matches!(retried, Err(AppendError::Fenced { .. })), "{retried:?}");
    assert!(matches!(w.state(), WriterState::Fenced(_)));
    assert_eq!(std::fs::metadata(&path).unwrap().len(), left, "a writer that lost the log cut its file");
}

#[test]
fn history_and_rewind_amend_subqueries_seek_amends_target_index() {
    let dir = tempfile::tempdir().unwrap();
    let conn = crate::sqlite::open_schema(
        &dir.path().join("i.sqlite"),
        crate::schema::sql::INDEX_DDL,
        crate::schema::sql::INDEX_APPLICATION_ID,
        crate::schema::sql::INDEX_USER_VERSION,
    )
    .unwrap();
    for (name, sql) in [
        ("PAGE_SQL", crate::sqlite::PAGE_SQL),
        ("PAGE_AFTER_SQL", crate::sqlite::PAGE_AFTER_SQL),
        ("CALL_RESULTS_SQL", crate::sqlite::CALL_RESULTS_SQL),
        ("ABANDONED_ROWS_SQL", crate::sqlite::rewind::ABANDONED_ROWS_SQL),
        ("REWIND_AMEND_FALLBACK_SQL", crate::sqlite::REWIND_AMEND_FALLBACK_SQL),
    ] {
        let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
        let args: Vec<rusqlite::types::Value> = (0..stmt.parameter_count()).map(|_| rusqlite::types::Value::Integer(1)).collect();
        let plan: Vec<String> = stmt.query_map(rusqlite::params_from_iter(args), |r| r.get::<_, String>(3)).unwrap().collect::<Result<_, _>>().unwrap();
        assert!(
            plan.iter().any(|step| step.contains("amends_target") && step.contains("target_ordinal=?")),
            "{name} must seek amends_target by target_ordinal: {plan:?}"
        );
        assert!(plan.iter().all(|step| !step.starts_with("SCAN") && !step.contains("TEMP B-TREE")), "{name}: {plan:?}");
    }
    // Runtime check on REWIND_AMEND_FALLBACK_SQL: rewinding past the newest amend falls back
    // `history.amend_ordinal` to the newest surviving amend, and to NULL when all amends are superseded.
    conn.execute_batch(
        "INSERT INTO history (session, ordinal, iid, turn, form, model, visible, file_no, frame_offset, frame_len, amend_ordinal, superseded_rev)
         VALUES ('s', 1, 'i1', NULL, 0, 1, 1, 0, 0, 10, 8, NULL);
         INSERT INTO amends (session, ordinal, target_ordinal, file_no, frame_offset, frame_len, superseded_rev)
         VALUES ('s', 4, 1, 0, 10, 10, NULL), ('s', 8, 1, 0, 20, 10, 9);",
    )
    .unwrap();
    conn.execute(crate::sqlite::REWIND_AMEND_FALLBACK_SQL, rusqlite::params!["s", 6_i64, 10_i64]).unwrap();
    let fallback: Option<i64> = conn.query_row("SELECT amend_ordinal FROM history WHERE session = 's' AND ordinal = 1", [], |r| r.get(0)).unwrap();
    assert_eq!(fallback, Some(4), "rewind fallback must select the newest surviving amend");
    conn.execute("UPDATE amends SET superseded_rev = 10 WHERE session = 's' AND ordinal = 4", []).unwrap();
    conn.execute(crate::sqlite::REWIND_AMEND_FALLBACK_SQL, rusqlite::params!["s", 2_i64, 10_i64]).unwrap();
    let cleared: Option<i64> = conn.query_row("SELECT amend_ordinal FROM history WHERE session = 's' AND ordinal = 1", [], |r| r.get(0)).unwrap();
    assert_eq!(cleared, None, "rewind fallback must clear amend_ordinal when no live amend remains");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn history_page_cost_does_not_scale_with_unrelated_session_amends() {
    let env = Env::new();
    let mut steps = Vec::new();
    for (id, amend_count) in [("few_amends", 2usize), ("many_amends", 400usize)] {
        let w = env.create(id, None).await;
        let mut batch = vec![item("old_target")];
        for n in 0..amend_count {
            batch.push(rec(json!({"k":"amend","iid":"old_target","refs":[],"body":{"inline":{"role":"user","content":format!("v{n}")}}})));
        }
        // 20 unamended tail rows that the newest page reads.
        for n in 0..20 {
            batch.push(item(&format!("tail_{n}")));
        }
        let (_w, _) = env.commit(w, batch).await;
        let levels = lineage(&[(id, None)]);
        crate::read_count::take_steps(id);
        let store = env.store.clone();
        let (rows, _) = easyhub_rt::testing::tokens()
            .interactive_io
            .submit(&CancellationToken::new(), move |l| store.history_page_on_lane(l, &levels, None, None, 20).unwrap())
            .unwrap()
            .await
            .unwrap();
        assert_eq!(rows.len(), 20);
        steps.push(crate::read_count::take_steps(id));
    }
    // Without `INDEXED BY amends_target`, 400 amends * 20 rows adds ~40,000+ VM steps;
    // with the index seek, both pages cost essentially the same O(page * log(amends)) steps.
    let ratio = steps[1] as f64 / steps[0].max(1) as f64;
    assert!(ratio < 1.5, "page cost scaled with unrelated amends: few={} steps, many={} steps (ratio={ratio:.2}x)", steps[0], steps[1]);
}

#[test]
fn cursor_pagination_queries_push_activity_bound_into_btree_seek() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch(crate::schema::sql::INDEX_DDL).unwrap();
    conn.execute_batch(crate::sqlite::WITHHELD_DDL).unwrap();
    for (name, sql, index) in [
        ("SCAN_AFTER_SQL", crate::sqlite::lead::SCAN_AFTER_SQL, "sessions_recent"),
        ("LIST_AFTER_SQL", crate::sqlite::listing::LIST_AFTER_SQL, "sessions_recent"),
        ("SEARCH_EMPTY_AFTER_SQL", crate::sqlite::SEARCH_EMPTY_AFTER_SQL, "sessions_search_order"),
        ("SEARCH_SHORT_AFTER_PARTITION_SQL", crate::sqlite::SEARCH_SHORT_AFTER_PARTITION_SQL, "sessions_search_order"),
    ] {
        let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
        let args: Vec<rusqlite::types::Value> = (0..stmt.parameter_count()).map(|_| rusqlite::types::Value::Integer(1)).collect();
        let plan: Vec<String> = stmt.query_map(rusqlite::params_from_iter(args), |r| r.get::<_, String>(3)).unwrap().collect::<Result<_, _>>().unwrap();
        assert!(plan.iter().any(|step| step.contains(index) && step.contains("activity<")), "{name} must seek {index} by activity bound: {plan:?}");
        assert!(plan.iter().all(|step| !step.starts_with("SCAN") && !step.contains("TEMP B-TREE")), "{name}: {plan:?}");
    }
    let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {}", crate::sqlite::SEARCH_SHORT_ARCHIVED_SQL)).unwrap();
    let args: Vec<rusqlite::types::Value> = (0..stmt.parameter_count()).map(|_| rusqlite::types::Value::Integer(1)).collect();
    let plan: Vec<String> = stmt.query_map(rusqlite::params_from_iter(args), |r| r.get::<_, String>(3)).unwrap().collect::<Result<_, _>>().unwrap();
    assert!(
        plan.iter().any(|step| step.contains("sessions_search_order") && step.contains("archived=?")),
        "SEARCH_SHORT_ARCHIVED_SQL must seek sessions_search_order by archived=?: {plan:?}"
    );
    assert!(plan.iter().all(|step| !step.starts_with("SCAN") && !step.contains("TEMP B-TREE")), "SEARCH_SHORT_ARCHIVED_SQL: {plan:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cursor_pagination_handles_activity_ties_archived_boundary_and_constant_deep_page_cost() {
    let env = Env::new();
    // Seed 600 sessions including explicit ties at activity=5000 and 200 archived matches so
    // pagination exercises unarchived->unarchived, unarchived->archived, and archived->archived cursors.
    let mut tied_ids = Vec::new();
    let mut archived_ids = std::collections::HashSet::new();
    for i in 0..600_usize {
        let id = format!("sess_{i:04}");
        let mut h = head(&id, "task", &format!("ab item {i}"));
        let activity = if (295..305).contains(&i) {
            tied_ids.push(id.clone());
            5000.0
        } else {
            ((i + 1) as f64) * 10.0
        };
        h.header.insert("updatedAt".into(), json!(activity));
        if i % 3 == 0 {
            h.header.insert("archivedAt".into(), json!(activity));
            archived_ids.insert(id.clone());
        }
        env.store.upsert(h, DirtyMark::Clear).await.unwrap();
    }

    // 1. `lead_page` walks all 600 rows across small pages without duplicates or drops, preserving tie order.
    let mut seen_lead = Vec::new();
    let mut cursor = None;
    loop {
        let page = env.store.lead_page(cursor, crate::sqlite::lead::LeadFilter::default(), 75).await.unwrap();
        for row in &page.rows {
            seen_lead.push(row.row["id"].as_str().unwrap().to_owned());
        }
        if !page.more {
            break;
        }
        let last = page.rows.last().unwrap();
        cursor =
            Some(crate::sqlite::lead::CatalogCursor { activity: crate::sqlite::lead::activity_of(&last.row), id: last.row["id"].as_str().unwrap().to_owned() });
    }
    assert_eq!(seen_lead.len(), 600);
    let tied_positions: Vec<usize> = tied_ids.iter().map(|id| seen_lead.iter().position(|x| x == id).unwrap()).collect();
    assert!(tied_positions.windows(2).all(|w| w[0] + 1 == w[1]), "tied activity rows must remain contiguous and sorted by id: {tied_positions:?}");

    // 2. `list_sessions` matches the exact same order across cursor pages.
    let mut seen_list = Vec::new();
    let mut list_cursor = None;
    loop {
        let page = env.store.list_sessions(true, list_cursor, Some(75)).await.unwrap();
        if page.is_empty() {
            break;
        }
        for row in &page {
            seen_list.push(row.row["id"].as_str().unwrap().to_owned());
        }
        if page.len() < 75 {
            break;
        }
        let last = page.last().unwrap();
        list_cursor =
            Some(crate::sqlite::lead::CatalogCursor { activity: crate::sqlite::lead::activity_of(&last.row), id: last.row["id"].as_str().unwrap().to_owned() });
    }
    assert_eq!(seen_list, seen_lead);

    // 3. Short-query `search("ab")` paginates cleanly across unarchived -> archived -> archived pages.
    let mut seen_search = Vec::new();
    let mut sc = None;
    loop {
        let page = env.store.search("ab", 120, sc).await.unwrap();
        if page.is_empty() {
            break;
        }
        for raw in &page {
            let v: serde_json::Value = serde_json::from_str(raw).unwrap();
            let id = v["id"].as_str().unwrap().to_owned();
            let is_archived = archived_ids.contains(&id);
            seen_search.push((id, is_archived));
        }
        if page.len() < 120 {
            break;
        }
        let last: serde_json::Value = serde_json::from_str(page.last().unwrap()).unwrap();
        let last_id = last["id"].as_str().unwrap();
        sc = Some(crate::sqlite::SearchCursor {
            archived: archived_ids.contains(last_id),
            activity: last["updatedAt"].as_f64().unwrap_or(0.0),
            id_key: crate::schema::sql::session_id_key(last_id),
        });
    }
    assert_eq!(seen_search.len(), 600);
    let archived_start = seen_search.iter().position(|(_, a)| *a).unwrap();
    assert_eq!(archived_start, 400);
    assert!(seen_search[archived_start..].iter().all(|(_, a)| *a), "archived rows must all follow unarchived rows");

    // 3b. Exact unarchived-tail boundary: cursor on the last unarchived row returns archived rows directly.
    let (last_unarchived_id, _) = &seen_search[archived_start - 1];
    let exact_boundary_cursor = crate::sqlite::SearchCursor {
        archived: false,
        activity: 20.0, // sess_0001 is the oldest unarchived row (i=1, activity=20)
        id_key: crate::schema::sql::session_id_key(last_unarchived_id),
    };
    let boundary_page = env.store.search("ab", 10, Some(exact_boundary_cursor.clone())).await.unwrap();
    let boundary_ids: Vec<String> =
        boundary_page.iter().map(|raw| serde_json::from_str::<serde_json::Value>(raw).unwrap()["id"].as_str().unwrap().to_owned()).collect();
    let expected_first_archived: Vec<String> = seen_search[archived_start..archived_start + 10].iter().map(|(id, _)| id.clone()).collect();
    assert_eq!(boundary_ids, expected_first_archived, "cursor at exact end of unarchived rows must start at first archived row");

    // 3c. Trigram search ("item", len >= 3) paginates identically across ties and archived boundary.
    let mut seen_trigram = Vec::new();
    let mut tc = None;
    loop {
        let page = env.store.search("item", 120, tc).await.unwrap();
        if page.is_empty() {
            break;
        }
        for raw in &page {
            let v: serde_json::Value = serde_json::from_str(raw).unwrap();
            let id = v["id"].as_str().unwrap().to_owned();
            let is_archived = archived_ids.contains(&id);
            seen_trigram.push((id, is_archived));
        }
        if page.len() < 120 {
            break;
        }
        let last: serde_json::Value = serde_json::from_str(page.last().unwrap()).unwrap();
        let last_id = last["id"].as_str().unwrap();
        tc = Some(crate::sqlite::SearchCursor {
            archived: archived_ids.contains(last_id),
            activity: last["updatedAt"].as_f64().unwrap_or(0.0),
            id_key: crate::schema::sql::session_id_key(last_id),
        });
    }
    assert_eq!(seen_trigram, seen_search, "trigram search cursor pagination must match short search order");

    // 3d. limit == 0 returns empty across empty, short, and trigram queries (including cursor forms).
    assert!(env.store.search("", 0, None).await.unwrap().is_empty());
    assert!(env.store.search("ab", 0, Some(exact_boundary_cursor.clone())).await.unwrap().is_empty());
    assert!(env.store.search("item", 0, Some(exact_boundary_cursor)).await.unwrap().is_empty());

    // Empty query with an unarchived cursor returns remaining recent unarchived rows; with an archived cursor returns empty.
    let empty_first = env.store.search("", 4, None).await.unwrap();
    assert_eq!(empty_first.len(), 4);
    let last_empty: serde_json::Value = serde_json::from_str(empty_first.last().unwrap()).unwrap();
    let last_empty_id = last_empty["id"].as_str().unwrap();
    let empty_second = env
        .store
        .search(
            "",
            4,
            Some(crate::sqlite::SearchCursor {
                archived: false,
                activity: last_empty["updatedAt"].as_f64().unwrap(),
                id_key: crate::schema::sql::session_id_key(last_empty_id),
            }),
        )
        .await
        .unwrap();
    assert_eq!(empty_second.len(), 4);
    assert!(!empty_second.iter().any(|r| empty_first.contains(r)), "second empty-query page must not repeat rows");
    assert!(env.store.search("", 10, Some(crate::sqlite::SearchCursor { archived: true, activity: 999999.0, id_key: vec![] })).await.unwrap().is_empty());

    // 4. Deep cursor seek costs O(page) VM steps, not O(offset) — verify across SCAN_AFTER_SQL,
    // LIST_AFTER_SQL, SEARCH_EMPTY_AFTER_SQL, and SEARCH_SHORT_AFTER_PARTITION_SQL.
    let conn = rusqlite::Connection::open(env.data.join(INDEX_FILE)).unwrap();
    let l = [LineageLevel { session: "cursor_bench".into(), end: None }];
    let measure = |run: &dyn Fn(&rusqlite::Connection) -> usize| -> u64 {
        crate::read_count::take_steps("cursor_bench");
        let n = crate::sqlite::counted(&conn, &l, run);
        assert_eq!(n, 25);
        crate::read_count::take_steps("cursor_bench")
    };
    let top_scan = measure(&|c| {
        c.prepare_cached(crate::sqlite::lead::SCAN_AFTER_SQL)
            .unwrap()
            .query_map(rusqlite::params![5950.0, "sess_0595", 25_i64], |r| r.get::<_, String>(2))
            .unwrap()
            .count()
    });
    let bot_scan = measure(&|c| {
        c.prepare_cached(crate::sqlite::lead::SCAN_AFTER_SQL)
            .unwrap()
            .query_map(rusqlite::params![450.0, "sess_0045", 25_i64], |r| r.get::<_, String>(2))
            .unwrap()
            .count()
    });
    let top_list = measure(&|c| {
        c.prepare_cached(crate::sqlite::listing::LIST_AFTER_SQL)
            .unwrap()
            .query_map(rusqlite::params![true, 5950.0, "sess_0595", 25_i64], |r| r.get::<_, String>(0))
            .unwrap()
            .count()
    });
    let bot_list = measure(&|c| {
        c.prepare_cached(crate::sqlite::listing::LIST_AFTER_SQL)
            .unwrap()
            .query_map(rusqlite::params![true, 450.0, "sess_0045", 25_i64], |r| r.get::<_, String>(0))
            .unwrap()
            .count()
    });
    let top_key = crate::schema::sql::session_id_key("sess_0595");
    let bot_key = crate::schema::sql::session_id_key("sess_0045");
    let top_empty = measure(&|c| {
        c.prepare_cached(crate::sqlite::SEARCH_EMPTY_AFTER_SQL)
            .unwrap()
            .query_map(rusqlite::params![25_i64, 5950.0, top_key.as_slice()], |r| r.get::<_, String>(0))
            .unwrap()
            .count()
    });
    let bot_empty = measure(&|c| {
        c.prepare_cached(crate::sqlite::SEARCH_EMPTY_AFTER_SQL)
            .unwrap()
            .query_map(rusqlite::params![25_i64, 450.0, bot_key.as_slice()], |r| r.get::<_, String>(0))
            .unwrap()
            .count()
    });
    let top_short = measure(&|c| {
        c.prepare_cached(crate::sqlite::SEARCH_SHORT_AFTER_PARTITION_SQL)
            .unwrap()
            .query_map(rusqlite::params!["ab", 25_i64, false, 5950.0, top_key.as_slice()], |r| r.get::<_, String>(0))
            .unwrap()
            .count()
    });
    let bot_short = measure(&|c| {
        c.prepare_cached(crate::sqlite::SEARCH_SHORT_AFTER_PARTITION_SQL)
            .unwrap()
            .query_map(rusqlite::params!["ab", 25_i64, false, 450.0, bot_key.as_slice()], |r| r.get::<_, String>(0))
            .unwrap()
            .count()
    });
    for (name, top, bot) in [
        ("SCAN_AFTER_SQL", top_scan, bot_scan),
        ("LIST_AFTER_SQL", top_list, bot_list),
        ("SEARCH_EMPTY_AFTER_SQL", top_empty, bot_empty),
        ("SEARCH_SHORT_AFTER_PARTITION_SQL", top_short, bot_short),
    ] {
        let ratio = bot as f64 / top.max(1) as f64;
        assert!(ratio < 1.5, "{name} deep cursor scanned earlier rows: top={top} steps, bottom={bot} steps (ratio={ratio:.2}x)");
    }
}

#[test]
fn batched_history_page_queries_use_selective_indexes() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch(crate::schema::sql::INDEX_DDL).unwrap();
    conn.execute_batch(crate::sqlite::WITHHELD_DDL).unwrap();
    for (name, sql, expected_fragment) in [
        ("PAGE_LIVE_SQL", crate::sqlite::PAGE_LIVE_SQL, "USING PRIMARY KEY (session=? AND ordinal<?)"),
        ("PAGE_AFTER_LIVE_SQL", crate::sqlite::PAGE_AFTER_LIVE_SQL, "USING PRIMARY KEY (session=? AND ordinal>? AND ordinal<?)"),
        ("HAS_COMPACTION_AFTER_SQL", crate::sqlite::HAS_COMPACTION_AFTER_SQL, "USING PRIMARY KEY (session=? AND ordinal>? AND ordinal<?)"),
        ("KEPT_BATCH_SQL", crate::sqlite::KEPT_BATCH_SQL, "USING INDEX message_rows_iid (session=? AND iid=? AND ordinal>? AND ordinal<?)"),
        (
            "MODEL_SWITCHES_RANGE_SQL",
            crate::sqlite::MODEL_SWITCHES_RANGE_SQL,
            "USING INDEX model_switches_anchor (session=? AND anchor_ordinal>? AND anchor_ordinal<?)",
        ),
        ("ROW_AMENDS_BATCH_SQL", crate::sqlite::ROW_AMENDS_BATCH_SQL, "USING INDEX amends_target (session=? AND target_ordinal=? AND ordinal<?)"),
        ("KEPT_ENTRIES_BATCH_SQL", crate::archive_index::KEPT_ENTRIES_BATCH_SQL, "COVERING INDEX message_rows_iid (session=? AND iid=? AND ordinal=?)"),
        ("COMPACTION_DROPPED_BATCH_SQL", crate::archive_index::COMPACTION_DROPPED_BATCH_SQL, "USING PRIMARY KEY (session=? AND kind=? AND id=?)"),
    ] {
        let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
        let args: Vec<rusqlite::types::Value> = (0..stmt.parameter_count()).map(|_| rusqlite::types::Value::Integer(1)).collect();
        let plan: Vec<String> = stmt.query_map(rusqlite::params_from_iter(args), |r| r.get::<_, String>(3)).unwrap().collect::<Result<_, _>>().unwrap();
        assert!(plan.iter().any(|step| step.contains(expected_fragment)), "{name} must match {expected_fragment}: {plan:?}");
        assert!(
            plan.iter().all(|step| !step.starts_with("SCAN ") || step.contains("VIRTUAL TABLE INDEX") || step == "SCAN CONSTANT ROW"),
            "{name} must not full-scan tables: {plan:?}"
        );
        assert!(!plan.iter().any(|step| step.contains("TEMP B-TREE")), "{name} must not use TEMP B-TREE: {plan:?}");
    }
    // PAGE_LIVE_SQL has no correlated subquery on amends.
    let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {}", crate::sqlite::PAGE_LIVE_SQL)).unwrap();
    let plan: Vec<String> = stmt.query_map(rusqlite::params!["s", 100_i64, 50_i64], |r| r.get::<_, String>(3)).unwrap().collect::<Result<_, _>>().unwrap();
    assert!(!plan.iter().any(|step| step.contains("CORRELATED")), "PAGE_LIVE_SQL must not run correlated subquery: {plan:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn batched_history_page_preserves_exact_rows_and_cuts_query_count() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    unsafe extern "C" fn count_stmt(_t: u32, ctx: *mut std::ffi::c_void, _p: *mut std::ffi::c_void, _x: *mut std::ffi::c_void) -> std::ffi::c_int {
        // SAFETY: ctx points to an AtomicUsize that outlives the trace registration.
        unsafe { &*ctx.cast::<AtomicUsize>() }.fetch_add(1, Ordering::Relaxed);
        0
    }
    let env = Env::new();
    // 1. Plain 50-row session: verify batched page uses O(1) SQLite statements (~5 vs ~150+ unbatched).
    let w = env.create("plain50", None).await;
    let batch: Vec<_> = (0..50).map(|n| reply(&format!("m{n}"), "t1")).collect();
    let (_w, _) = env.commit(w, batch).await;
    let conn = rusqlite::Connection::open(env.data.join(INDEX_FILE)).unwrap();
    let levels = lineage(&[("plain50", None)]);
    let stmt_count = AtomicUsize::new(0);
    // SAFETY: conn is open and exclusively owned on this thread; trace is cleared before stmt_count drops.
    unsafe {
        rusqlite::ffi::sqlite3_trace_v2(conn.handle(), rusqlite::ffi::SQLITE_TRACE_STMT, Some(count_stmt), std::ptr::from_ref(&stmt_count).cast_mut().cast());
    }
    let (page_desc, _) = crate::sqlite::page_on(&conn, &levels, None, None, 50).unwrap();
    let desc_stmts = stmt_count.swap(0, Ordering::Relaxed);
    let (page_asc, _) = crate::sqlite::page_after_on(&conn, &levels, None, None, 50).unwrap();
    let asc_stmts = stmt_count.swap(0, Ordering::Relaxed);
    // SAFETY: deregistering the trace handler on this thread's open connection.
    unsafe {
        rusqlite::ffi::sqlite3_trace_v2(conn.handle(), 0, None, std::ptr::null_mut());
    }
    assert_eq!(page_desc.len(), 50);
    assert_eq!(page_asc.len(), 50);
    // Unbatched ran ~152 statements (1 rev + 1 page + 50 compactions + 50 kept + 50 switches); batched runs 5.
    assert!(desc_stmts <= 6, "batched 50-row desc page ran too many statements: {desc_stmts}");
    assert!(asc_stmts <= 6, "batched 50-row asc page ran too many statements: {asc_stmts}");

    // 2. Complex forked session with amends (pre-fork & post-fork), DropMode::All/Ids/Nothing
    // compactions, kept copies, and model switches across base + fork levels.
    let base = env.create("b_mix", None).await;
    let m1 = reply("m1", "t1");
    let m2 = call_of("m2", Some("t1"), "c1");
    let m3 = reply("m3", "t1");
    let a1 = rec(json!({"k":"amend","iid":"m1","refs":[],"body":{"inline":{"role":"assistant","content":"m1-v2"}}}));
    let a2 = rec(json!({"k":"amend","iid":"m1","refs":[],"body":{"inline":{"role":"assistant","content":"m1-v3"}}}));
    let a_m3 = rec(json!({"k":"amend","iid":"m3","refs":[],"body":{"inline":{"role":"assistant","content":"m3-v2"}}}));
    let comp_nothing = rec(json!({
        "k":"compacted","cid":"c_nothing","dropped_count":0,
        "replacement":{"inline":[{"iid":"m1","body":{"role":"assistant","content":"m1-v3"}}]}
    }));
    let comp_ids = rec(json!({
        "k":"compacted","cid":"c_ids","dropped":{"messageIds":["m1"],"callIds":["c1"]},
        "replacement":{"inline":[{"iid":"m3","body":{"role":"assistant","content":"m3-v2"}}]}
    }));
    let (base, at) = env.commit(base, vec![m1, m2, m3, a1, a2, a_m3, comp_nothing, comp_ids]).await;
    let sw_base = rec(json!({"k":"model_switch","anchor":{"iid":"m1","ordinal":at[0]},"entry":{"inline":{"provider":"p1","modelId":"mod1","at":10}}}));
    let a3_post = rec(json!({"k":"amend","iid":"m1","refs":[],"body":{"inline":{"role":"assistant","content":"m1-post-fork"}}}));
    let (_base, at2) = env.commit(base, vec![sw_base, a3_post]).await;
    let fork_end = at2[0] + 1; // includes sw_base, excludes a3_post

    let fork = env.create("f_mix", Some(("b_mix", fork_end))).await;
    let sw_fork = rec(json!({"k":"model_switch","anchor":{"iid":"m1","ordinal":at[0]},"entry":{"inline":{"provider":"p2","modelId":"mod2","at":20}}}));
    let f_msg = reply("f1", "t2");
    let comp_all = rec(json!({
        "k":"compacted","cid":"c_all",
        "replacement":{"inline":[{"iid":"m3","body":{"role":"assistant","content":"m3"}},{"iid":"f1","body":{"role":"assistant","content":"f1"}}]}
    }));
    let (_fork, _) = env.commit(fork, vec![sw_fork, f_msg, comp_all]).await;

    let fork_lineage = lineage(&[("f_mix", None), ("b_mix", Some(fork_end))]);
    let (desc_rows, _) = env.store.history_page(fork_lineage.clone(), None, None, 20).await.unwrap();
    let (asc_rows, _) = easyhub_rt::testing::tokens()
        .interactive_io
        .submit(&CancellationToken::new(), {
            let store = env.store.clone();
            let lin = fork_lineage.clone();
            move |l| store.history_page_after_on_lane(l, &lin, None, None, 20).unwrap()
        })
        .unwrap()
        .await
        .unwrap();
    let mut rev_asc = asc_rows.clone();
    rev_asc.reverse();
    assert_eq!(desc_rows, rev_asc, "batched desc and asc pages must return identical HistoryRows");

    let row_m1 = desc_rows.iter().find(|r| r.iid == "m1").unwrap();
    assert_eq!(row_m1.amends.len(), 2, "fork sees only the 2 pre-fork amends of m1");
    assert_eq!(row_m1.amend.unwrap().0.ordinal, at[4]);
    assert!(row_m1.archived && row_m1.dropped_text, "m1 dropped by c_ids and c_all");
    assert_eq!(row_m1.kept.len(), 1, "m1 kept copy from DropMode::Nothing compaction must survive");
    assert_eq!(row_m1.model_switches.len(), 2, "m1 carries both base and fork model switches in order");
    assert_eq!(row_m1.model_switches[0].model_id, "mod1");
    assert_eq!(row_m1.model_switches[1].model_id, "mod2");

    let row_m2 = desc_rows.iter().find(|r| r.iid == "m2").unwrap();
    assert!(row_m2.archived && row_m2.dropped_calls == vec!["c1".to_owned()]);

    let row_m3 = desc_rows.iter().find(|r| r.iid == "m3").unwrap();
    assert!(!row_m3.archived, "m3 kept by both c_ids and c_all");
    assert_eq!(row_m3.kept.len(), 1, "m3 kept in base c_ids");
    assert_eq!(row_m3.amends.len(), 1, "batched ROW_AMENDS_BATCH_SQL must return m3's amend alongside m1's");
    assert_eq!(row_m3.amend.unwrap().0.ordinal, at[5]);

    let row_f1 = desc_rows.iter().find(|r| r.iid == "f1").unwrap();
    assert!(!row_f1.archived, "f1 kept by c_all");
    assert_eq!(row_f1.kept.len(), 1);

    // 3. Unit pages with interleaved compaction boundaries match exactly in both directions.
    let (unit_desc, _) = easyhub_rt::testing::tokens()
        .interactive_io
        .submit(&CancellationToken::new(), {
            let store = env.store.clone();
            let lin = fork_lineage.clone();
            move |l| store.unit_page_on_lane(l, &lin, None, None, 20, true).unwrap()
        })
        .unwrap()
        .await
        .unwrap();
    let (unit_asc, _) = easyhub_rt::testing::tokens()
        .interactive_io
        .submit(&CancellationToken::new(), {
            let store = env.store.clone();
            let lin = fork_lineage.clone();
            move |l| store.unit_page_after_on_lane(l, &lin, None, None, 20, true).unwrap()
        })
        .unwrap()
        .await
        .unwrap();
    let mut rev_unit_asc = unit_asc.clone();
    rev_unit_asc.reverse();
    assert_eq!(unit_desc, rev_unit_asc, "batched unit pages with boundaries must match in desc and asc order");
    assert!(unit_desc.iter().any(|u| matches!(u, UnitRow::Boundary(_))), "unit page must include compaction boundaries");

    // 4. Live non-fork page (PAGE_LIVE_SQL / PAGE_AFTER_LIVE_SQL) after rewind fallback on two amended rows.
    let live = env.create("live_rewound", None).await;
    let (live, lat) = env
        .commit(
            live,
            vec![
                reply("l1", "t1"),
                reply("l2", "t1"),
                rec(json!({"k":"amend","iid":"l1","refs":[],"body":{"inline":{"role":"assistant","content":"l1-v2"}}})),
                rec(json!({"k":"amend","iid":"l2","refs":[],"body":{"inline":{"role":"assistant","content":"l2-v2"}}})),
                rec(json!({"k":"amend","iid":"l1","refs":[],"body":{"inline":{"role":"assistant","content":"l1-v3"}}})),
            ],
        )
        .await;
    let (_live, _) = env.commit(live, vec![rec(json!({"k":"rewind","to_ordinal":lat[4],"reason":"rewind"}))]).await;
    let live_lineage = lineage(&[("live_rewound", None)]);
    let (live_desc, _) = env.store.history_page(live_lineage.clone(), None, None, 10).await.unwrap();
    let (live_asc, _) = easyhub_rt::testing::tokens()
        .interactive_io
        .submit(&CancellationToken::new(), {
            let store = env.store.clone();
            let lin = live_lineage.clone();
            move |l| store.history_page_after_on_lane(l, &lin, None, None, 10).unwrap()
        })
        .unwrap()
        .await
        .unwrap();
    let mut rev_live_asc = live_asc.clone();
    rev_live_asc.reverse();
    assert_eq!(live_desc, rev_live_asc);
    let l1 = live_desc.iter().find(|r| r.iid == "l1").unwrap();
    let l2 = live_desc.iter().find(|r| r.iid == "l2").unwrap();
    assert_eq!(l1.amend.unwrap().0.ordinal, lat[2], "PAGE_LIVE_SQL must read rewound fallback amend_ordinal");
    assert_eq!(l1.amends.len(), 1);
    assert_eq!(l2.amend.unwrap().0.ordinal, lat[3], "second amended row read via ROW_AMENDS_BATCH_SQL");
    assert_eq!(l2.amends.len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lead_rows_batches_lookups_with_exact_lead_row_parity() {
    let env = Env::new();
    let mut active = head("l_active", "task", "Active");
    active.header.insert("updatedAt".into(), json!(100));
    let mut archived = head("l_archived", "task", "Archived");
    archived.header.insert("updatedAt".into(), json!(90));
    archived.header.insert("archivedAt".into(), json!(95));
    let mut exec_hidden = head("l_exec", "task", "Exec");
    exec_hidden.header.insert("sourceType".into(), json!("exec"));
    let deleted = head("l_deleted", "task", "Deleted");
    for h in [active, archived, exec_hidden, deleted] {
        env.store.upsert(h, DirtyMark::Clear).await.unwrap();
    }
    env.store.mark_deleted("l_deleted").await.unwrap();

    // EXPLAIN QUERY PLAN check: seeks sessions unique id index via json_each CROSS JOIN, no table scan.
    let conn = rusqlite::Connection::open(env.data.join(INDEX_FILE)).unwrap();
    let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {}", crate::sqlite::lead::LEAD_ROWS_SQL)).unwrap();
    let plan: Vec<String> = stmt.query_map(["[\"l_active\"]"], |r| r.get::<_, String>(3)).unwrap().collect::<Result<_, _>>().unwrap();
    assert!(plan.iter().any(|s| s.contains("SEARCH s USING INDEX") && s.contains("id=?")), "{plan:?}");
    assert!(plan.iter().all(|s| !s.contains("sessions_recent") && !s.starts_with("SCAN s")), "{plan:?}");

    assert!(env.store.lead_rows(&[]).await.unwrap().is_empty());
    let query_ids: Vec<String> = ["l_missing", "l_active", "l_exec", "l_deleted", "l_archived", "l_active"].into_iter().map(str::to_owned).collect();
    let batched = env.store.lead_rows(&query_ids).await.unwrap();
    assert_eq!(batched.len(), query_ids.len());
    for (id, got) in query_ids.iter().zip(batched) {
        let single = env.store.lead_row(id).await.unwrap();
        assert_eq!(got, single, "lead_rows mismatch for {id}");
    }
}

#[test]
fn q10_open_connection_and_read_pool_harden_pragmas_and_enforce_read_only() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("store.sqlite");
    let writer =
        crate::sqlite::open_schema(&db, crate::schema::sql::INDEX_DDL, crate::schema::sql::INDEX_APPLICATION_ID, crate::schema::sql::INDEX_USER_VERSION)
            .unwrap();
    let mode: String = writer.pragma_query_value(None, "journal_mode", |r| r.get(0)).unwrap();
    let auto_vacuum: i64 = writer.pragma_query_value(None, "auto_vacuum", |r| r.get(0)).unwrap();
    let temp_store: i64 = writer.pragma_query_value(None, "temp_store", |r| r.get(0)).unwrap();
    let page_size: i64 = writer.pragma_query_value(None, "page_size", |r| r.get(0)).unwrap();
    let journal_limit: i64 = writer.pragma_query_value(None, "journal_size_limit", |r| r.get(0)).unwrap();
    let mmap_size: i64 = writer.pragma_query_value(None, "mmap_size", |r| r.get(0)).unwrap();
    assert_eq!(mode.to_ascii_lowercase(), "wal");
    assert_eq!(auto_vacuum, 2, "auto_vacuum must be INCREMENTAL (2)");
    assert_eq!(temp_store, 2, "temp_store must be MEMORY (2)");
    assert_eq!(journal_limit, i64::from(crate::sqlite::WAL_CHECKPOINT_PAGES) * page_size);
    assert_eq!(mmap_size, crate::sqlite::MMAP_BYTES);

    let tokens = easyhub_rt::testing::tokens();
    let pool = crate::sqlite::ReadPool::new(&db, tokens.interactive_io);
    pool.with(|reader| {
        let query_only: i64 = reader.pragma_query_value(None, "query_only", |r| r.get(0))?;
        let r_temp: i64 = reader.pragma_query_value(None, "temp_store", |r| r.get(0))?;
        let r_mmap: i64 = reader.pragma_query_value(None, "mmap_size", |r| r.get(0))?;
        assert_eq!(query_only, 1, "ReadPool connection must enforce query_only=1");
        assert_eq!(r_temp, 2, "ReadPool connection must use temp_store=MEMORY");
        assert_eq!(r_mmap, crate::sqlite::MMAP_BYTES);
        let write_err = reader.execute("INSERT INTO meta (key, value) VALUES ('x', 'y')", []).unwrap_err();
        assert!(matches!(write_err.sqlite_error_code(), Some(rusqlite::ErrorCode::ReadOnly)), "ReadPool must reject writes with ReadOnly, got {write_err:?}");
        Ok(())
    })
    .unwrap();
    pool.close();
}

#[test]
fn q10_incremental_vacuum_reclaims_freed_pages_bounded_after_purge() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("store.sqlite");
    let conn = crate::sqlite::open_schema(&db, crate::schema::sql::INDEX_DDL, crate::schema::sql::INDEX_APPLICATION_ID, crate::schema::sql::INDEX_USER_VERSION)
        .unwrap();
    let big = "x".repeat(4000);
    for i in 0..80_i64 {
        conn.execute("INSERT INTO meta (key, value) VALUES (?1, ?2)", rusqlite::params![format!("pad:{i}"), &big]).unwrap();
    }
    conn.execute("DELETE FROM meta WHERE key LIKE 'pad:%'", []).unwrap();
    let free_before: i64 = conn.pragma_query_value(None, "freelist_count", |r| r.get(0)).unwrap();
    assert!(free_before > 10, "expected freed pages after delete, got {free_before}");
    assert_eq!(crate::sqlite::incremental_vacuum(&conn, 0).unwrap(), 0);
    let reclaimed_two = crate::sqlite::incremental_vacuum(&conn, 2).unwrap();
    assert!(reclaimed_two > 0 && reclaimed_two <= 2, "bounded vacuum must reclaim <= 2 pages, got {reclaimed_two}");
    let reclaimed_bound = crate::sqlite::incremental_vacuum(&conn, crate::sqlite::INCREMENTAL_VACUUM_PAGES).unwrap();
    assert!(
        reclaimed_bound > 0 && reclaimed_bound <= crate::sqlite::INCREMENTAL_VACUUM_PAGES,
        "bounded pass must reclaim <= {} pages, got {reclaimed_bound}",
        crate::sqlite::INCREMENTAL_VACUUM_PAGES
    );
    // Draining the rest in bounded passes reaches 0 freelist pages.
    while conn.pragma_query_value::<i64, _>(None, "freelist_count", |r| r.get(0)).unwrap() > 0 {
        assert!(crate::sqlite::incremental_vacuum(&conn, crate::sqlite::INCREMENTAL_VACUUM_PAGES).unwrap() > 0);
    }
    assert_eq!(crate::sqlite::incremental_vacuum(&conn, crate::sqlite::INCREMENTAL_VACUUM_PAGES).unwrap(), 0);

    // Legacy DBs created with `auto_vacuum = NONE (0)` skip incremental vacuum cleanly even with freed pages.
    let legacy_path = dir.path().join("legacy.sqlite");
    let legacy = rusqlite::Connection::open(&legacy_path).unwrap();
    legacy.execute_batch("PRAGMA auto_vacuum = NONE; CREATE TABLE t (k TEXT PRIMARY KEY, v TEXT);").unwrap();
    for i in 0..30_i64 {
        legacy.execute("INSERT INTO t (k, v) VALUES (?1, ?2)", rusqlite::params![format!("k:{i}"), &big]).unwrap();
    }
    legacy.execute("DELETE FROM t", []).unwrap();
    let legacy_free: i64 = legacy.pragma_query_value(None, "freelist_count", |r| r.get(0)).unwrap();
    assert!(legacy_free > 0);
    assert_eq!(crate::sqlite::incremental_vacuum(&legacy, crate::sqlite::INCREMENTAL_VACUUM_PAGES).unwrap(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn q11_anchor_on_single_id_fast_path_caches_statement_and_matches_multi_id() {
    let env = Env::new();
    let w = env.create("b0", None).await;
    let (_w, at) = env.commit(w, vec![item("m1"), item("m2"), item("m3")]).await;
    let fork = env.create("c0", Some(("b0", at[2]))).await;
    let (_fork, _) = env.commit(fork, vec![item("m4")]).await;

    let conn = crate::sqlite::open_reader(&env.data.join(INDEX_FILE)).unwrap();
    // EXPLAIN QUERY PLAN check for the static 1-id fast path.
    let mut plan_stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {}", crate::sqlite::ANCHOR_BY_IID_ONE_SQL)).unwrap();
    let plan: Vec<String> =
        plan_stmt.query_map(rusqlite::params!["b0", 100_i64, 100_i64, "m2"], |r| r.get::<_, String>(3)).unwrap().collect::<Result<_, _>>().unwrap();
    assert!(plan.iter().any(|s| s.contains("SEARCH") && s.contains("history_iid")), "{plan:?}");
    assert!(plan.iter().all(|s| !s.starts_with("SCAN") && !s.contains("TEMP B-TREE")), "{plan:?}");

    let count_cached_stmts = |c: &rusqlite::Connection| -> usize {
        let mut n = 0;
        let mut stmt = std::ptr::null_mut();
        loop {
            // SAFETY: `c` is an open connection owned by this thread; `sqlite3_next_stmt` walks its active/cached stmts.
            stmt = unsafe { rusqlite::ffi::sqlite3_next_stmt(c.handle(), stmt) };
            if stmt.is_null() {
                break;
            }
            n += 1;
        }
        n
    };

    let lin = lineage(&[("c0", None), ("b0", Some(at[2]))]);
    let first = crate::sqlite::anchor_on(&conn, &lin, None, &["m2".to_owned()], "m2").unwrap().unwrap();
    let cached_after_first = count_cached_stmts(&conn);
    let second = crate::sqlite::anchor_on(&conn, &lin, None, &["m2".to_owned()], "m2").unwrap().unwrap();
    let cached_after_second = count_cached_stmts(&conn);
    assert_eq!(first, second);
    assert_eq!(first.cursor.level, 1);
    assert_eq!(first.cursor.before, at[1] + 1);
    assert_eq!(first.named, 1);
    assert!(cached_after_first >= 3, "expected rev/alias/single-id statements cached, got {cached_after_first}");
    assert_eq!(cached_after_first, cached_after_second, "repeated single-id anchor_on must reuse cached statements");

    // Parity with multi-id path and empty input edge case.
    let multi = crate::sqlite::anchor_on(&conn, &lin, None, &["m2".to_owned(), "m4".to_owned()], "m2").unwrap().unwrap();
    assert_eq!(multi.cursor.level, 1);
    assert_eq!(multi.cursor.before, at[1] + 1);
    assert_eq!(multi.named, 2);
    assert_eq!(crate::sqlite::anchor_on(&conn, &lin, None, &[], "").unwrap(), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn q12_project_into_batches_final_upserts_preserving_healthy_and_damaged_sessions() {
    let env = Env::new();
    let mut ids = Vec::with_capacity(140);
    for i in 0..140_usize {
        let id = format!("sess_{i:03}");
        let w = env.create(&id, None).await;
        drop(env.commit(w, vec![item("hello")]).await);
        ids.push(id);
    }
    // Corrupt one session's log tail so the batched upsert also exercises `set_status_on(..., Damaged, ...)`.
    let damaged_log = env.dir("sess_135").join(log_name(0));
    let mut bytes = std::fs::read(&damaged_log).unwrap();
    bytes.extend_from_slice(b"corrupt-tail-bytes");
    std::fs::write(&damaged_log, bytes).unwrap();
    env.store.close();

    let rebuilt_db = env.data.join("index/rebuilt_batch.sqlite");
    crate::sqlite::project_index(&env.data, &rebuilt_db, &ids).unwrap();
    let conn = rusqlite::Connection::open(&rebuilt_db).unwrap();
    let total: i64 = conn.query_row("SELECT count(*) FROM sessions WHERE dirty = 0", [], |r| r.get(0)).unwrap();
    assert_eq!(total, 140, "all 140 sessions across 2 batches (128 + 12) must be projected clean");
    let status: String = conn.query_row("SELECT status FROM sessions WHERE id = 'sess_135'", [], |r| r.get(0)).unwrap();
    assert_eq!(status, "damaged", "damaged status must be preserved inside batched upsert transaction");
    let healthy: i64 = conn.query_row("SELECT count(*) FROM sessions WHERE status = 'ok'", [], |r| r.get(0)).unwrap();
    assert_eq!(healthy, 139);
}

/// An index of version 22 gains `sessions_unreadable` in place at open without rebuilding.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_index_of_version_22_adds_sessions_unreadable_in_place() {
    let env = Env::new();
    let w = env.create("s1", None).await;
    drop(env.commit(w, vec![item("a")]).await);
    env.store.set_status("s1", SessionStatus::Damaged, Some("{\"error\":\"boom\"}".to_owned())).await.unwrap();
    env.store.close();
    {
        let old = rusqlite::Connection::open(env.data.join(INDEX_FILE)).unwrap();
        old.execute_batch("DROP INDEX sessions_unreadable; PRAGMA user_version = 22;").unwrap();
    }
    let reopened = open_index(&env.data).unwrap();
    assert!(reopened.boot_steps().iter().any(|(step, _)| *step == "upgraded-in-place"));
    assert!(!reopened.rebuilding(), "v22 index must upgrade in place, not rebuild");
    let conn = rusqlite::Connection::open(env.data.join(INDEX_FILE)).unwrap();
    let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
    assert_eq!(version, i64::from(crate::schema::sql::INDEX_USER_VERSION));
    let idx_sql: String = conn.query_row("SELECT sql FROM sqlite_master WHERE type = 'index' AND name = 'sessions_unreadable'", [], |r| r.get(0)).unwrap();
    assert!(idx_sql.contains("WHERE deleted = 0 AND status <> 'ok'"), "{idx_sql}");
    let plan: Vec<String> = conn
        .prepare("EXPLAIN QUERY PLAN SELECT id FROM sessions WHERE deleted = 0 AND status <> 'ok' ORDER BY id LIMIT 1")
        .unwrap()
        .query_map([], |r| r.get::<_, String>(3))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(plan.iter().any(|s| s.contains("sessions_unreadable")), "{plan:?}");
    assert!(plan.iter().all(|s| !s.contains("TEMP B-TREE")), "{plan:?}");
    let refs = reopened.offload_referencers("other", "boot-1").await.unwrap();
    assert_eq!(refs.unreadable.as_deref(), Some("s1"));
    reopened.close();
}
