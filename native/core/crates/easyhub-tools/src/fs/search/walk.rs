use super::common::*;
use super::gate::*;
use super::*;

// shared walk helpers

/// Node `rootScanIgnoreGlobs`: a scan rooted at a POSIX filesystem root never enters the
/// kernel-virtual trees mounted there (procfs re-enumerates every pid, `/proc/kcore` reads as a
/// huge file). A scan rooted at or inside one of them, or anywhere else, keeps them.
pub(in crate::fs) fn root_scan_prunes(root: &AbsPath, posix: bool) -> Vec<AbsPath> {
    if !posix || root.as_path().parent().is_some() {
        return Vec::new();
    }
    ["proc", "sys", "dev"].iter().filter_map(|name| AbsPath::new(root.as_path().join(name))).collect()
}

/// What a walk collected: the kept files, `complete` (false when the deadline passed first) and
/// `capped` (a kept file past the cap existed and was dropped).
pub(in crate::fs) struct Walked {
    pub entries: Vec<DirEntry>,
    pub complete: bool,
    pub capped: bool,
}
#[cfg(test)]
pub(in crate::fs) async fn walk_entries_pruned(
    ctx: &ToolContext,
    root: &AbsPath,
    respect_ignore: bool,
    keep: impl Fn(&DirEntry) -> bool,
    prune: Vec<AbsPath>,
    cap: Option<usize>,
    server: Option<(SearchClass, u64)>,
) -> Result<Walked, ToolError> {
    walk_descending(ctx, root, respect_ignore, keep, prune, Descent::default(), cap, server).await
}
/// [`walk_entries_pruned`] that stops at `descent`: a folder it names is listed but not entered, so nothing under it is
/// read. A caller names only folders whose every entry its `keep` drops: the kept entries are those of the full walk.
#[cfg(test)]
#[allow(clippy::too_many_arguments, reason = "the walk request's fields, each a caller's choice")]
async fn walk_descending(
    ctx: &ToolContext,
    root: &AbsPath,
    respect_ignore: bool,
    keep: impl Fn(&DirEntry) -> bool,
    prune: Vec<AbsPath>,
    descent: Descent,
    cap: Option<usize>,
    server: Option<(SearchClass, u64)>,
) -> Result<Walked, ToolError> {
    let budget_ms = server.map_or(u64::MAX, |(_, budget)| budget);
    let server = server.map(|(class, _)| class);
    let request = WalkRequest {
        root: root.clone(),
        recursive: true,
        include_hidden: true,
        respect_ignore,
        require_git: true,
        include_dirs: false,
        prune,
        descent,
        server,
    };
    walk_kept(ctx, request, keep, cap, budget_ms).await
}
/// Files and directories under `root` (nothing ignored or hidden skipped; the kernel trees of a
/// filesystem root pruned), at most `cap` kept entries.
pub(in crate::fs) async fn walk_inventory(
    ctx: &ToolContext,
    root: &AbsPath,
    descent: Descent,
    keep: impl Fn(&DirEntry) -> bool,
    cap: usize,
) -> Result<Walked, ToolError> {
    let prune = root_scan_prunes(root, cfg!(not(windows)));
    let request = WalkRequest {
        root: root.clone(),
        recursive: true,
        include_hidden: true,
        respect_ignore: false,
        require_git: true,
        include_dirs: true,
        prune,
        descent,
        server: None,
    };
    walk_kept(ctx, request, keep, Some(cap), u64::MAX).await
}
/// A deep `list`'s inventory (`tryNativeDeepListRows`): files and directories under `root`, nothing ignored, at most `cap`
/// kept, as one `--files --directories` request to the search server, which is a broad search (`isBroadSearchRequest`: its
/// args hold `--files`) and takes its turn on the broad-search gate within the search's budget. It is refused or ends past
/// its budget as a glob's inventory does (`BROAD_REFUSALS`). The walk itself stops at `descent` (`--max-depth`, the
/// noise folders and, unless hidden, dotted folders listed but not entered), so nothing `keep` would drop is read.
pub(in crate::fs) async fn broad_listing(
    ctx: &ToolContext,
    root: &AbsPath,
    descent: Descent,
    keep: impl Fn(&DirEntry) -> bool,
    cap: usize,
) -> Result<Walked, ToolError> {
    let request = WalkRequest {
        root: root.clone(),
        recursive: true,
        include_hidden: true,
        respect_ignore: false,
        require_git: true,
        include_dirs: true,
        prune: Vec::new(),
        descent,
        server: Some(SearchClass::Bulk),
    };
    broad_search(ctx, BROAD_REFUSALS[1], |budget| walk_kept(ctx, request, keep, Some(cap), budget)).await
}
async fn walk_kept(ctx: &ToolContext, request: WalkRequest, keep: impl Fn(&DirEntry) -> bool, cap: Option<usize>, budget_ms: u64) -> Result<Walked, ToolError> {
    let mut entries = Vec::new();
    let (complete, capped) = visit_walk(ctx, request, keep, cap, budget_ms, |entry| {
        entries.push(entry);
        true
    })
    .await?;
    Ok(Walked { entries, complete, capped })
}

pub(super) async fn visit_walk(
    ctx: &ToolContext,
    request: WalkRequest,
    mut keep: impl FnMut(&DirEntry) -> bool,
    cap: Option<usize>,
    budget_ms: u64,
    mut visit: impl FnMut(DirEntry) -> bool,
) -> Result<(bool, bool), ToolError> {
    let include_dirs = request.include_dirs;
    // A walk the search server runs answers what it found at its soft deadline, before the client's hard timeout would refuse the
    // search (`softDeadlineMs`, native-search-client.mjs): the served partial. Admission has already spent part of that
    // total budget; restarting it here would put the partial beyond the enclosing hard deadline.
    let soft = request.server.map(|_| SearchDeadlines::within(ctx, budget_ms).soft);
    let mut walk = ctx.files.walk(ctx.io.maintenance, request);
    let mut kept = 0usize;
    let mut capped = false;
    let mut refused = None;
    let mut missed_entry = false;
    let timer = async move {
        match soft {
            Some(at) => easyhub_rt::time::sleep_until(at).await,
            None => std::future::pending().await,
        }
    };
    let end = pull_until(ctx, walk.as_mut(), timer, |item| {
        match item {
            Ok(entry) => {
                if (include_dirs || entry.kind != EntryKind::Dir) && keep(&entry) {
                    // Exactly `cap` files is a complete list; the next one is what was cut.
                    if cap.is_some_and(|cap| kept >= cap) {
                        capped = true;
                        return false;
                    }
                    kept += 1;
                    if !visit(entry) {
                        return false;
                    }
                }
            }
            Err(FsError { kind, .. }) => {
                missed_entry = true;
                refused = refused.take().or_else(|| refusal_reason(&kind));
            }
        }
        true
    })
    .await;
    let complete = match end {
        PullEnd::Cancelled => return Err(cancelled()),
        PullEnd::Deadline | PullEnd::Timer => false,
        PullEnd::Exhausted => !missed_entry,
    };
    if let Some(reason) = refused {
        return Err(refusal(reason));
    }
    Ok((complete, capped))
}
pub(super) fn path_in_noise_dir(path: &Path, root: &Path) -> bool {
    let rel = path.strip_prefix(root).unwrap_or(path);
    rel.components().any(|c| super::super::list::is_noise(&c.as_os_str().to_string_lossy()))
}
