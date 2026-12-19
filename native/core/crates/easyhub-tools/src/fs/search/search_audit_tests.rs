use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use easyhub_core_api::domain::common::{AbsPath, EventSource};
use easyhub_core_api::domain::fs::{
    DirEntry, EntryKind, FileBytes, FileService, FileStat, FsError, LocatorStat, ReadRange, SearchMatch, SearchRequest, WalkRequest, WriteRequest,
};
use easyhub_core_api::domain::tool::{Tool, ToolErrorCode};
use easyhub_rt::{DurabilityIo, InteractiveIo, MaintenanceIo};
use easyhub_workspace::localfs::LocalFileService;
use serde_json::json;
use tokio::sync::Notify;

use super::super::read::ReadTool;
use super::super::tests::{context_seeded, small_dir, text_of};
use super::{FindTool, GlobTool};

#[cfg(windows)]
#[tokio::test]
async fn glob_matches_case_insensitively_on_windows() {
    let (_dir, root) = small_dir();
    let ctx =
        context_seeded(&root, Arc::new(LocalFileService::new()), vec![("a.json".to_owned(), b"{}\n".to_vec()), ("sub/b.json".to_owned(), b"{}\n".to_vec())])
            .await;
    let glob = GlobTool::new();
    let (is_error, text) = text_of(glob.call(&ctx, json!({ "pattern": "*.JSON", "sort": "natural" })).await);
    assert!(!is_error, "{text}");
    assert_eq!(text, "a.json\nsub/b.json");

    let (is_error, sub) = text_of(glob.call(&ctx, json!({ "pattern": "SUB/*.JSON", "sort": "natural" })).await);
    assert!(!is_error, "{sub}");
    assert_eq!(sub, "sub/b.json");
}

#[tokio::test]
async fn glob_dot_slash_and_windows_leading_slash_stay_base_anchored() {
    let (_dir, root) = small_dir();
    let ctx = context_seeded(
        &root,
        Arc::new(LocalFileService::new()),
        vec![("top.json".to_owned(), b"{}\n".to_vec()), ("specs/nested.json".to_owned(), b"{}\n".to_vec())],
    )
    .await;
    let glob = GlobTool::new();
    let (is_error, base_only) = text_of(glob.call(&ctx, json!({ "pattern": "./*.json", "sort": "natural" })).await);
    assert!(!is_error, "{base_only}");
    assert_eq!(base_only, "top.json");

    #[cfg(windows)]
    {
        let (is_error, anchored) = text_of(glob.call(&ctx, json!({ "path": "specs", "pattern": "/*.json", "sort": "natural" })).await);
        assert!(!is_error, "{anchored}");
        assert_eq!(anchored, "specs/nested.json");
    }
}

struct StallingWalk {
    items: std::collections::VecDeque<DirEntry>,
    stalled: Arc<Notify>,
}

#[async_trait]
impl EventSource<Result<DirEntry, FsError>> for StallingWalk {
    async fn next(&mut self) -> Option<Result<DirEntry, FsError>> {
        if let Some(entry) = self.items.pop_front() {
            return Some(Ok(entry));
        }
        self.stalled.notify_one();
        std::future::pending().await
    }

    async fn close(&mut self) {}
}

struct StallingFileService {
    inner: Arc<dyn FileService>,
    entries: Vec<DirEntry>,
    stalled: Arc<Notify>,
}

#[async_trait]
impl FileService for StallingFileService {
    async fn stat(&self, lane: InteractiveIo, path: AbsPath) -> Result<FileStat, FsError> {
        self.inner.stat(lane, path).await
    }

    async fn stat_for_locator(&self, lane: InteractiveIo, path: AbsPath) -> Result<LocatorStat, FsError> {
        self.inner.stat_for_locator(lane, path).await
    }

    async fn lstat_for_locator(&self, lane: InteractiveIo, path: AbsPath) -> Result<LocatorStat, FsError> {
        self.inner.lstat_for_locator(lane, path).await
    }

    async fn read(&self, lane: InteractiveIo, path: AbsPath, range: ReadRange) -> Result<FileBytes, FsError> {
        self.inner.read(lane, path, range).await
    }

    async fn list_dir(&self, lane: InteractiveIo, path: AbsPath) -> Result<Vec<DirEntry>, FsError> {
        self.inner.list_dir(lane, path).await
    }

    async fn write(&self, lane: DurabilityIo, request: WriteRequest) -> Result<FileStat, FsError> {
        self.inner.write(lane, request).await
    }

    async fn write_batch(&self, lane: DurabilityIo, requests: Vec<WriteRequest>) -> Result<Vec<FileStat>, FsError> {
        self.inner.write_batch(lane, requests).await
    }

    async fn create_dir(&self, lane: DurabilityIo, path: AbsPath, recursive: bool) -> Result<(), FsError> {
        self.inner.create_dir(lane, path, recursive).await
    }

    async fn rename(&self, lane: DurabilityIo, from: AbsPath, to: AbsPath, overwrite: bool) -> Result<(), FsError> {
        self.inner.rename(lane, from, to, overwrite).await
    }

    async fn copy(&self, lane: DurabilityIo, from: AbsPath, to: AbsPath, overwrite: bool) -> Result<(), FsError> {
        self.inner.copy(lane, from, to, overwrite).await
    }

    async fn remove(&self, lane: DurabilityIo, path: AbsPath, recursive: bool) -> Result<(), FsError> {
        self.inner.remove(lane, path, recursive).await
    }

    fn walk(&self, _lane: MaintenanceIo, _request: WalkRequest) -> Box<dyn EventSource<Result<DirEntry, FsError>>> {
        Box::new(StallingWalk { items: self.entries.clone().into(), stalled: self.stalled.clone() })
    }

    fn search_text(&self, lane: MaintenanceIo, request: SearchRequest) -> Box<dyn EventSource<Result<SearchMatch, FsError>>> {
        self.inner.search_text(lane, request)
    }

    fn search_summary(&self, lane: MaintenanceIo, request: SearchRequest) -> Box<dyn EventSource<Result<SearchMatch, FsError>>> {
        self.inner.search_summary(lane, request)
    }
}

#[tokio::test(start_paused = true)]
async fn find_stalled_walk_returns_ranked_partial_results_at_deadline() {
    let (_dir, root) = small_dir();
    let entries = [
        DirEntry { path: root.join("z/n-e-e-d-l-e.txt"), kind: EntryKind::File },
        DirEntry { path: root.join("b/needle.txt"), kind: EntryKind::File },
        DirEntry { path: root.join("a/needle.txt"), kind: EntryKind::File },
        DirEntry { path: root.join("m/other.txt"), kind: EntryKind::File },
    ]
    .to_vec();
    let stalled = Arc::new(Notify::new());
    let service = Arc::new(StallingFileService { inner: Arc::new(LocalFileService::new()), entries, stalled: stalled.clone() });
    let ctx = context_seeded(&root, service, Vec::new()).await;

    let find = FindTool::new();
    let mut call = Box::pin(find.call(&ctx, json!({ "query": "needle", "limit": 2 })));
    tokio::select! {
        biased;
        () = stalled.notified() => {}
        out = &mut call => panic!("find finished before walk stalled: {out:?}"),
    }
    tokio::time::advance(Duration::from_secs(17)).await;
    let out = call.await.unwrap();
    assert_eq!(out.meta.as_ref().unwrap()["complete"], json!(false));
    let (_, text) = text_of(Ok(out));
    assert_eq!(text, "a/needle.txt\nb/needle.txt\n[top 2 of 3 matches; narrow query or raise limit]\n... [search deadline reached; partial results shown]");
}

#[tokio::test]
async fn find_omitted_footer_reports_total_match_count() {
    let (_dir, root) = small_dir();
    let seeds: Vec<(String, Vec<u8>)> = (1..=5).map(|i| (format!("f{i}_needle.rs"), Vec::new())).collect();
    let ctx = context_seeded(&root, Arc::new(LocalFileService::new()), seeds).await;
    let (is_error, text) = text_of(FindTool::new().call(&ctx, json!({ "query": "needle", "limit": 2 })).await);
    assert!(!is_error, "{text}");
    assert!(text.ends_with("[top 2 of 5 matches; narrow query or raise limit]"), "{text}");
}

#[tokio::test]
async fn find_rows_are_project_relative_readable_and_mark_directories() {
    let (_dir, root) = small_dir();
    let ctx = context_seeded(
        &root,
        Arc::new(LocalFileService::new()),
        vec![("sub/nested/target.txt".to_owned(), b"hello\n".to_vec()), ("sub/app/[variants]/page.ts".to_owned(), b"export {};\n".to_vec())],
    )
    .await;
    let find = FindTool::new();
    let (is_error, file_text) = text_of(find.call(&ctx, json!({ "path": "sub", "query": "target" })).await);
    assert!(!is_error, "{file_text}");
    assert_eq!(file_text, "sub/nested/target.txt");

    let (read_err, read_text) = text_of(ReadTool::new(None, None).call(&ctx, json!({ "file_path": file_text })).await);
    assert!(!read_err, "{read_text}");
    assert!(read_text.contains("hello"), "{read_text}");

    let (is_error, dir_text) = text_of(find.call(&ctx, json!({ "path": "sub", "query": "variants" })).await);
    assert!(!is_error, "{dir_text}");
    assert!(dir_text.lines().any(|line| line == "sub/app/[variants]/"), "{dir_text}");
}

#[tokio::test]
async fn find_ignores_gitignore_outside_git_repo() {
    let (_dir, root) = small_dir();
    let ctx = context_seeded(
        &root,
        Arc::new(LocalFileService::new()),
        vec![(".gitignore".to_owned(), b"ignored.txt\n".to_vec()), ("ignored.txt".to_owned(), b"present\n".to_vec())],
    )
    .await;
    let (is_error, text) = text_of(FindTool::new().call(&ctx, json!({ "query": "ignored.txt" })).await);
    assert!(!is_error, "{text}");
    assert!(text.lines().any(|line| line == "ignored.txt"), "{text}");
}

#[tokio::test]
async fn glob_enforces_max_ten_patterns() {
    let (_dir, root) = small_dir();
    let ctx = context_seeded(&root, Arc::new(LocalFileService::new()), Vec::new()).await;
    let patterns: Vec<String> = (0..11).map(|i| format!("*.ext{i}")).collect();
    let err = GlobTool::new().call(&ctx, json!({ "pattern": patterns })).await.unwrap_err();
    assert!(matches!(err.code, ToolErrorCode::InvalidArgs { ref field, ref reason } if field == "pattern" && reason == "maxItems"), "{err:?}");
    assert!(err.message_for_model.contains("10"), "{}", err.message_for_model);
}
