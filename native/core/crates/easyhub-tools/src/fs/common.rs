//! Shared pieces of the file tools: path resolution and display,
//! text decoding, output markers, cancellation/deadline guards.

use std::cmp::Ordering;
use std::future::Future;
use std::path::Component;
use std::path::Path;
use std::path::PathBuf;

use crate::git::path_locks::PathLocks;
use crate::git::path_locks::lock_paths;

use easyhub_core_api::domain::common::AbsPath;
use easyhub_core_api::domain::common::EventSource;
use easyhub_core_api::domain::fs::FsError;
use easyhub_core_api::domain::fs::FsErrorKind;
use easyhub_core_api::domain::tool::ToolContext;
use easyhub_core_api::domain::tool::ToolError;
use easyhub_core_api::domain::tool::ToolErrorCode;
use easyhub_core_api::domain::tool::ToolOutput;
use easyhub_core_api::domain::tool::ToolPart;
use easyhub_protocol::JsonValue;
use easyhub_rt::LaneToken;

pub(crate) use super::path_admit::Access;

/// Model-facing byte cap of one tool result (`TOOL_OUTPUT_MAX_BYTES`, `EASYHUB_TOOL_OUTPUT_MAX_BYTES`).
pub(crate) fn output_max_bytes() -> usize {
    static MAX: std::sync::LazyLock<usize> =
        std::sync::LazyLock::new(|| crate::github::positive_env_int(std::env::var("EASYHUB_TOOL_OUTPUT_MAX_BYTES").ok().as_deref(), 50 * 1024));
    *MAX
}

/// Model-facing byte cap of locator tools: find, glob, list (`LOCATOR_OUTPUT_MAX_BYTES`, `EASYHUB_LOCATOR_OUTPUT_MAX_BYTES`).
pub(crate) fn locator_max_bytes() -> usize {
    static MAX: std::sync::LazyLock<usize> =
        std::sync::LazyLock::new(|| crate::github::positive_env_int(std::env::var("EASYHUB_LOCATOR_OUTPUT_MAX_BYTES").ok().as_deref(), 20 * 1024));
    *MAX
}

/// Model-facing byte cap of grep (`GREP_OUTPUT_MAX_BYTES`, `EASYHUB_GREP_OUTPUT_MAX_BYTES`).
pub(crate) fn grep_max_bytes() -> usize {
    static MAX: std::sync::LazyLock<usize> =
        std::sync::LazyLock::new(|| crate::github::positive_env_int(std::env::var("EASYHUB_GREP_OUTPUT_MAX_BYTES").ok().as_deref(), 5 * 1024));
    *MAX
}

/// Directory names pruned unless `include_noise` is set.
pub(crate) const NOISE_DIRS: &[&str] =
    &["node_modules", ".git", ".next", ".nuxt", ".svelte-kit", ".cache", ".parcel-cache", ".turbo", "venv", ".venv", "__pycache__", ".pytest_cache", ".gradle"];

/// [`NOISE_DIRS`] as a walk's `Descent::bare`: each noise folder listed, never entered.
pub(crate) fn noise_bare() -> Vec<String> {
    NOISE_DIRS.iter().map(|n| (*n).to_owned()).collect()
}

/// The stats a listing or a ranking of walked files has asked for and not yet taken: they run on the interactive lane,
/// whose threads bound how many run at once; this bounds what is queued for them.
pub(crate) const STATS_AHEAD: usize = 64;

/// The result's `meta` keys the run's trace row reads (Node's `resultTelemetry` and `localSearchTelemetry` objects of
/// the call, `agent-trace-format.mjs` `traceAgentTool`); never model text.
pub const RESULT_TELEMETRY_META: &str = "resultTelemetry";
pub const LOCAL_SEARCH_META: &str = "localSearchTelemetry";

pub(crate) fn text_output(text: impl Into<String>) -> ToolOutput {
    ToolOutput { parts: vec![ToolPart::Text(text.into())], ..ToolOutput::default() }
}

/// An error whose model text is `message` (callers include the `Error: ` prefix).
pub(crate) fn fail(code: ToolErrorCode, message: impl Into<String>) -> ToolError {
    ToolError::new(code, message)
}

pub(crate) fn invalid(field: &str, reason: &str, message: impl Into<String>) -> ToolError {
    fail(ToolErrorCode::InvalidArgs { field: field.to_owned(), reason: reason.to_owned() }, message)
}

/// The optional scope `key` of list, find or glob as Node's argument guard leaves it (arg-guard.mjs
/// `validateBuiltinArgs`): null and a blank string are absent (the cwd); an array is flattened one level with null and
/// blank entries dropped, and is absent when that left nothing of a non-empty array; any other value, an array included,
/// is refused with `refusal(<type>)`.
#[allow(clippy::result_large_err, reason = "preserve the canonical ToolError/FsError payload and exact filesystem-tool error contract without API boxing")]
pub(crate) fn optional_path_arg<'a>(args: &'a JsonValue, key: &str, refusal: impl Fn(&str) -> String) -> Result<Option<&'a str>, ToolError> {
    let blank = |v: &JsonValue| v.is_null() || v.as_str().is_some_and(|s| easyhub_js::js_trim(s).is_empty());
    match args.get(key) {
        None | Some(JsonValue::Null) => Ok(None),
        Some(JsonValue::String(s)) => Ok((!easyhub_js::js_trim(s).is_empty()).then_some(s.as_str())),
        Some(JsonValue::Array(items))
            if !items.is_empty() && items.iter().flat_map(|item| item.as_array().map_or(std::slice::from_ref(item), Vec::as_slice)).all(blank) =>
        {
            Ok(None)
        }
        Some(other) => Err(invalid(key, "type", refusal(super::read_legacy::describe_type(other)))),
    }
}

pub(crate) fn cancelled() -> ToolError {
    fail(ToolErrorCode::Cancelled, "Error: tool call cancelled")
}

pub(crate) fn deadline_exceeded(name: &str, partial: bool) -> ToolError {
    fail(ToolErrorCode::DeadlineExceeded { partial }, format!("Error: read-only I/O tool \"{name}\" exceeded its deadline."))
}

/// Maps a file-service failure to the typed error plus its model text.
pub(crate) fn fs_failure(err: &FsError, shown: &str) -> ToolError {
    match &err.kind {
        FsErrorKind::NotFound => fail(ToolErrorCode::NotFound { target: shown.to_owned() }, format!("Error: ENOENT: no such file or directory: {shown}")),
        FsErrorKind::PermissionDenied => fail(ToolErrorCode::PermissionDenied, format!("Error: EACCES: permission denied: {shown}")),
        FsErrorKind::OutcomeUnknown => {
            let mut e = fail(ToolErrorCode::OutcomeUnknown, format!("Error: {shown}: write outcome unknown; re-read before retrying"));
            e.outcome_unknown = true;
            e
        }
        FsErrorKind::IsADirectory => fail(ToolErrorCode::Io { os_code: None }, format!("Error: {shown} is a directory")),
        FsErrorKind::NotADirectory => fail(ToolErrorCode::Io { os_code: None }, format!("Error: not a directory — {shown}")),
        // The OS error by libuv's name, as Node's message starts with it; one the name table does not
        // know keeps the plain I/O text rather than claiming an unknown error.
        FsErrorKind::Io { .. } | FsErrorKind::AlreadyExists => {
            let os_code = if let FsErrorKind::Io { os_code } = &err.kind { *os_code } else { None };
            let text = match super::os_error::cause(&err.kind) {
                Some(cause) => format!("Error: {cause}: {shown}"),
                None => format!("Error: I/O failure on {shown}"),
            };
            fail(ToolErrorCode::Io { os_code }, text)
        }
        other => fail(ToolErrorCode::Io { os_code: None }, format!("Error: {other:?} on {shown}")),
    }
}

/// [`fs_failure`]'s typed error for `err`, with Node's wording of the failed call as its text.
pub(crate) fn fs_failure_worded(err: &FsError, shown: &str, text: String) -> ToolError {
    ToolError { message_for_model: text, ..fs_failure(err, shown) }
}

/// Runs `fut` until it ends, the call is cancelled, or the deadline passes.
#[allow(clippy::result_large_err, reason = "preserve the canonical ToolError/FsError payload and exact filesystem-tool error contract without API boxing")]
pub(crate) async fn guarded<F: Future>(ctx: &ToolContext, name: &str, fut: F) -> Result<F::Output, ToolError> {
    let deadline = async {
        match ctx.deadline {
            Some(at) => easyhub_rt::time::sleep_until(tokio::time::Instant::from_std(at)).await,
            None => std::future::pending().await,
        }
    };
    tokio::select! {
        out = fut => Ok(out),
        () = ctx.cancel.cancelled() => Err(cancelled()),
        () = deadline => Err(deadline_exceeded(name, false)),
    }
}

/// A step that changes the disk: the call's cancellation is checked before it starts and never raced against it, so a
/// step that ran is answered as it ended. The wait is bounded by the deadline only, and a step still running then may
/// yet publish, so the deadline answers an unknown outcome. A step that should give up part way takes the token itself.
#[allow(clippy::result_large_err, reason = "preserve the canonical ToolError/FsError payload and exact filesystem-tool error contract without API boxing")]
pub(crate) async fn publish_guarded<F: Future>(ctx: &ToolContext, name: &str, fut: F) -> Result<F::Output, ToolError> {
    if ctx.cancel.is_cancelled() {
        return Err(cancelled());
    }
    let deadline = async {
        match ctx.deadline {
            Some(at) => easyhub_rt::time::sleep_until(tokio::time::Instant::from_std(at)).await,
            None => std::future::pending().await,
        }
    };
    tokio::select! {
        out = fut => Ok(out),
        () = deadline => {
            let mut e = fail(
                ToolErrorCode::OutcomeUnknown,
                format!("Error: \"{name}\" exceeded its deadline while writing; the write may still complete; re-read before retrying"),
            );
            e.outcome_unknown = true;
            Err(e)
        }
    }
}

/// The answer of a write the call's cancellation stopped before it was published: a plain cancel, or one that names
/// what its cleanup could not remove and is still on disk.
pub(crate) fn cancelled_write(left: &[AbsPath]) -> ToolError {
    if left.is_empty() {
        return cancelled();
    }
    let names: Vec<String> = left.iter().map(|p| super::patch_guard::normalize_output_path(&p.as_path().to_string_lossy())).collect();
    fail(
        ToolErrorCode::Cancelled,
        format!("Error: tool call cancelled before the write was published, but its cleanup failed; still on disk: {}", names.join(", ")),
    )
}

/// One file write that honours the call's cancellation where it matters: the job checks it immediately before it
/// publishes, so a cancelled call never replaces the file, while one that arrives after the rename finds the write done
/// and answers it so.
#[allow(clippy::result_large_err, reason = "preserve the canonical ToolError/FsError payload and exact filesystem-tool error contract without API boxing")]
pub(crate) async fn write_guarded(
    ctx: &ToolContext,
    name: &str,
    request: easyhub_core_api::domain::fs::WriteRequest,
) -> Result<Result<easyhub_core_api::domain::fs::FileStat, FsError>, ToolError> {
    match publish_guarded(ctx, name, ctx.files.write_cancellable(ctx.io.durability, request, ctx.cancel.clone())).await? {
        Err(FsError { kind: FsErrorKind::Cancelled { left }, .. }) => Err(cancelled_write(&left)),
        other => Ok(other),
    }
}

/// What a write tool holds for its whole read-modify-write: the shared per-path locks (the ones a
/// mutating git call holds on its work tree) and Node's cross-process advisory lock. The advisory
/// lock is released first.
#[must_use = "the paths stay locked while the guard lives"]
pub(crate) struct WriteLocks {
    _advisory: super::advisory::Advisory,
    _paths: PathLocks,
}

/// Node `withBuiltinPathLocks(lockPaths, () => withAdvisoryLocks(lockPaths, …))` of `apply_patch`.
/// Each target's real location joins the in-process set, the key `edit` holds, so two routes to
/// one file (a junction and its referent) queue here and never poll the advisory file.
#[allow(clippy::result_large_err, reason = "preserve the canonical ToolError/FsError payload and exact filesystem-tool error contract without API boxing")]
pub(crate) async fn lock_patch_targets(ctx: &ToolContext, targets: &[AbsPath]) -> Result<WriteLocks, ToolError> {
    let mut keys: Vec<PathBuf> = targets.iter().map(|t| t.as_path().to_path_buf()).collect();
    for target in targets {
        keys.extend(real_target_on_lane(ctx, target.as_path()).await?);
    }
    let refs: Vec<&Path> = keys.iter().map(PathBuf::as_path).collect();
    let paths = lock_paths(&refs, &ctx.cancel).await.ok_or_else(cancelled)?;
    let given: Vec<&Path> = targets.iter().map(AbsPath::as_path).collect();
    let advisory = super::advisory::lock(ctx, &given).await?;
    if ctx.cancel.is_cancelled() {
        return Err(cancelled());
    }
    Ok(WriteLocks { _advisory: advisory, _paths: paths })
}

/// The nearest existing ancestor of `full` (itself included), as Node's `realpathNearestExisting` probes it.
#[allow(clippy::disallowed_methods, reason = "runs only as an interactive-lane job body (real_target_on_lane, resolve_write_target)")]
fn existing_probe(full: &Path) -> Option<&Path> {
    let mut probe = full;
    while !probe.exists() {
        probe = probe.parent().filter(|p| *p != probe)?;
    }
    Some(probe)
}

/// Node `realpathNearestExisting`: the nearest existing ancestor of `full` (itself included) and
/// its real path. `None` when nothing on the path exists or cannot be resolved.
fn nearest_existing(full: &Path) -> Option<(&Path, PathBuf)> {
    let probe = existing_probe(full)?;
    // Node's `realpathSync` has no `\\?\` prefix, and the lock key must read like the other tools'. A folder that cannot
    // be opened (a protected system folder) still resolves through Node's component walk, which only lstats.
    let real = easyhub_workspace::pathguard::canonical(probe).ok().or_else(|| easyhub_workspace::pathguard::node_realpath(probe).ok())?;
    Some((probe, real))
}

/// [`nearest_existing`] joined back to the missing tail: the target with its nearest existing
/// ancestor resolved through symlinks and junctions.
fn real_target(full: &Path) -> Option<PathBuf> {
    let (probe, real) = nearest_existing(full)?;
    Some(real.join(full.strip_prefix(probe).ok()?))
}

/// Node `guardRealTarget`: when the nearest existing ancestor of the target (the target itself when it exists) is not
/// its own real path (a link lies on the way), the real path meets `guardWritePath`; a special file is refused.
#[allow(clippy::disallowed_methods, reason = "runs only as an interactive-lane job body (admit)")]
fn guard_real_target(roots: &[String], full: &Path) -> Option<String> {
    if let Some(probe) = existing_probe(full)
        && let Ok(real) = easyhub_workspace::pathguard::node_realpath(probe)
        && real != probe
        && let Some(refusal) = super::path_admit::string_refusal(roots, &real.to_string_lossy(), Access::Write)
    {
        return Some(format!("{refusal} (symlink target of {})", super::patch_guard::normalize_output_path(&probe.to_string_lossy())));
    }
    let special = std::fs::metadata(full).is_ok_and(|meta| easyhub_js::device_paths::is_special_file(&meta));
    special.then(|| {
        format!(
            "Error: cannot write special file (FIFO / character / block device / socket): {}",
            super::patch_guard::normalize_output_path(&full.to_string_lossy())
        )
    })
}

// WHY: cap per-walk ancestor cache memory on unusually wide directory trees while covering typical workspace counts.
const MAX_CACHED_ANCESTORS: usize = 4_096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AncestorState {
    Clean,
    Missing,
}

/// Bounded per-walk cache of verified ancestor directories and resolved root forms, so large globs
/// and directory walks stat each parent directory once instead of once per walked entry.
/// Scoped to a single tool invocation so directory swaps between calls are never served stale.
pub(crate) struct FollowCache {
    roots: Vec<String>,
    lane_roots: std::sync::OnceLock<Vec<String>>,
    ancestors: std::sync::Mutex<std::collections::HashMap<PathBuf, AncestorState>>,
}

impl FollowCache {
    pub(crate) fn new(base: &AbsPath) -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            roots: super::path_admit::roots_of(base.as_path()),
            lane_roots: std::sync::OnceLock::new(),
            ancestors: std::sync::Mutex::new(std::collections::HashMap::new()),
        })
    }

    fn get(&self, path: &Path) -> Option<AncestorState> {
        self.ancestors.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(path).copied()
    }

    fn insert(&self, path: &Path, state: AncestorState) {
        let mut map = self.ancestors.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if map.len() < MAX_CACHED_ANCESTORS || map.contains_key(path) {
            map.insert(path.to_path_buf(), state);
        }
    }

    fn lane_roots(&self, root: &Path) -> &[String] {
        self.lane_roots.get_or_init(|| super::path_admit::lane_roots(root)).as_slice()
    }
}

/// The one entry of every file tool's path: `raw`, resolved against `base` (the root the call runs in), is judged before
/// the OS sees it. The spelling given and its resolution are judged as strings against the root, every link on the way
/// is read with `lstat` (nothing is opened or stat'ed through one), and a write target then proves reachable and meets
/// Node's `guardRealTarget`. `Ok(Err(text))` is the refusal.
#[allow(clippy::result_large_err, reason = "preserve the canonical ToolError/FsError payload and exact filesystem-tool error contract without API boxing")]
pub(crate) async fn admit(ctx: &ToolContext, base: &AbsPath, raw: &str, access: Access) -> Result<Result<AbsPath, String>, ToolError> {
    admit_with_cache(ctx, base, raw, access, None).await
}

#[allow(clippy::result_large_err, reason = "preserve the canonical ToolError/FsError payload and exact filesystem-tool error contract without API boxing")]
async fn admit_with_cache(
    ctx: &ToolContext,
    base: &AbsPath,
    raw: &str,
    access: Access,
    cache: Option<std::sync::Arc<FollowCache>>,
) -> Result<Result<AbsPath, String>, ToolError> {
    let owned_roots;
    let roots: &[String] = match cache.as_deref() {
        Some(cache) => &cache.roots,
        None => {
            owned_roots = super::path_admit::roots_of(base.as_path());
            &owned_roots
        }
    };
    let spelled = if access == Access::Write { super::normalize_input_path(raw) } else { raw.to_owned() };
    if let Some(text) = super::path_admit::string_refusal(roots, &spelled, access) {
        return Ok(Err(text));
    }
    let abs = lexical_path(base, raw)?;
    if let Some(text) = super::path_admit::string_refusal(roots, &abs.as_path().to_string_lossy(), access) {
        return Ok(Err(text));
    }
    let (full, root, shown) = (abs.as_path().to_path_buf(), base.as_path().to_path_buf(), raw.to_owned());
    let linked = on_interactive(ctx, move || match cache.as_deref() {
        Some(cache) => symlink_target_refusal_cached(cache.lane_roots(&root), &full, &shown, Some(cache)),
        None => symlink_target_refusal(&super::path_admit::lane_roots(&root), &full, &shown),
    })
    .await?;
    if let Some(text) = linked {
        return Ok(Err(if access == Access::Write { text.replacen("Error: cannot read ", "Error: cannot write ", 1) } else { text }));
    }
    if access == Access::Write {
        assert_reachable(ctx, &abs).await?;
        let (full, root) = (abs.as_path().to_path_buf(), base.as_path().to_path_buf());
        if let Some(text) = on_interactive(ctx, move || guard_real_target(&super::path_admit::lane_roots(&root), &full)).await? {
            return Ok(Err(text));
        }
    }
    Ok(Ok(abs))
}

/// Whether the OS may be asked to follow `path`, a path the caller did not name (a walked entry, a joined candidate):
/// the same judgement as [`admit`], and a refused one is left out as an entry that cannot be read is.
pub(crate) async fn followable(ctx: &ToolContext, path: &AbsPath) -> bool {
    matches!(admit(ctx, &ctx.cwd, &path.as_path().to_string_lossy(), Access::Read).await, Ok(Ok(_)))
}

/// [`followable`] sharing a per-walk [`FollowCache`] so repeated ancestor directories are stat'd once per walk.
pub(crate) async fn followable_cached(ctx: &ToolContext, cache: &std::sync::Arc<FollowCache>, path: &AbsPath) -> bool {
    matches!(admit_with_cache(ctx, &ctx.cwd, &path.as_path().to_string_lossy(), Access::Read, Some(std::sync::Arc::clone(cache))).await, Ok(Ok(_)))
}

/// Node `resolveTargetPath` of the edit adapter: [`admit`] for a write, a refusal rather than malformed arguments (Node's
/// `_isToolArgShapeFailure` does not count it). A blank spelling is the cwd.
#[allow(clippy::result_large_err, reason = "preserve the canonical ToolError/FsError payload and exact filesystem-tool error contract without API boxing")]
pub(crate) async fn resolve_write_target(ctx: &ToolContext, raw: &str) -> Result<AbsPath, ToolError> {
    let refuse = |text: String| crate::orch::util::refused("write-path-guard", text);
    // `urlAsPathMessage`: a URL is no path, and the guards would word it as a trailing-dot or stream refusal.
    if url_as_path(raw) {
        return Err(refuse(URL_AS_PATH.to_owned()));
    }
    let raw = if easyhub_js::js_trim(raw).is_empty() { "." } else { raw };
    admit(ctx, &ctx.cwd, raw, Access::Write).await?.map_err(refuse)
}

fn link_spelling(target: &Path) -> String {
    let spelling = fwd(target);
    if !cfg!(windows) {
        return spelling;
    }
    if let Some(share) = spelling.strip_prefix("//?/UNC/") {
        format!("//{share}")
    } else if let Some(drive) = spelling.strip_prefix("//?/")
        && drive.as_bytes().get(1) == Some(&b':')
    {
        drive.to_owned()
    } else {
        spelling
    }
}

fn refused_link_target(roots: &[String], path: &Path, refusal: &str, shown: &str) -> Option<String> {
    target_refusal(roots, path, shown).or_else(|| Some(format!("Error: {refusal}: {shown} → {}", fwd(path))))
}

/// Node `symlinkTargetGuard` (read-single-guards.mjs): where `full` really lives, when that is a UNC share, a Windows
/// device namespace, a blocked device file or a special file. Reaching such a target through a link would authenticate
/// to a remote host or hang on a device, whatever the spelling of the link. Only a link is resolved, and with the OS's
/// own resolver as Node's `fsPromises.realpath` does: a file on a mapped drive is then the share it lives on. The
/// refusal names the link and its target.
#[allow(clippy::disallowed_methods, reason = "runs only as an interactive-lane job body (symlink_refusal)")]
fn symlink_target_refusal(roots: &[String], full: &Path, shown: &str) -> Option<String> {
    symlink_target_refusal_cached(roots, full, shown, None)
}

#[allow(clippy::disallowed_methods, reason = "runs only as an interactive-lane job body (symlink_refusal)")]
fn symlink_target_refusal_cached(roots: &[String], full: &Path, shown: &str, cache: Option<&FollowCache>) -> Option<String> {
    symlink_target_refusal_with(roots, full, shown, cache, |path| std::fs::symlink_metadata(path).map(|meta| meta.file_type().is_symlink()))
}

#[allow(clippy::disallowed_methods, reason = "runs only as an interactive-lane job body (symlink_refusal)")]
fn resolve_link_hop(
    roots: &[String],
    link_path: &Path,
    full: &Path,
    shown: &str,
    judge: &impl Fn(&str) -> Option<&'static str>,
) -> Result<Option<PathBuf>, String> {
    let Ok(target) = std::fs::read_link(link_path) else {
        return Err(format!("Error: cannot verify symbolic link for read: {shown}"));
    };
    let spelling = link_spelling(&target);
    if let Some(refusal) = judge(&spelling) {
        return Err(refused_link_target(roots, Path::new(&spelling), refusal, shown).unwrap_or_else(|| format!("Error: {refusal}: {shown}")));
    }
    let target = link_path.parent().unwrap_or(link_path).join(if cfg!(windows) { PathBuf::from(spelling) } else { target });
    let target = easyhub_workspace::pathguard::lexical(&target);
    if let Some(refusal) = judge(&fwd(&target)) {
        return Err(refused_link_target(roots, &target, refusal, shown).unwrap_or_else(|| format!("Error: {refusal}: {shown}")));
    }
    Ok(full.strip_prefix(link_path).ok().map(|tail| target.join(tail)))
}

#[allow(clippy::disallowed_methods, reason = "runs only as an interactive-lane job body (symlink_refusal)")]
fn symlink_target_refusal_with(
    roots: &[String],
    full: &Path,
    shown: &str,
    cache: Option<&FollowCache>,
    mut is_symlink: impl FnMut(&Path) -> std::io::Result<bool>,
) -> Option<String> {
    let judge = |text: &str| super::path_admit::judge(roots, text, Access::Read);
    // Inspect ancestors before the leaf; probing through a refused directory link already crosses it.
    let mut full = full.to_path_buf();
    let mut followed = false;
    for _ in 0..40 {
        let mut next_link = None;
        let cached_parent = if !followed { cache.and_then(|c| full.parent().and_then(|parent| c.get(parent))) } else { None };
        match cached_parent {
            Some(AncestorState::Missing) => {
                // Every existing ancestor above parent was already verified non-symlink, and parent itself is NotFound.
            }
            Some(AncestorState::Clean) => {
                // Parent and all its ancestors are verified non-symlinks; only the leaf needs lstat.
                if let Ok(true) = is_symlink(&full) {
                    match resolve_link_hop(roots, &full, &full, shown, &judge) {
                        Ok(Some(next)) => next_link = Some(next),
                        Ok(None) => return None,
                        Err(refusal) => return Some(refusal),
                    }
                }
            }
            None => {
                let ancestors: Vec<_> = full.ancestors().collect();
                let ancestors_clean = !followed;
                for path in ancestors.into_iter().rev() {
                    // Skip Windows' bare drive prefix (`C:`); `C:\` is the first actual ancestor.
                    if cfg!(windows) && !path.has_root() {
                        continue;
                    }
                    let is_leaf = path == full.as_path();
                    if !is_leaf
                        && ancestors_clean
                        && let Some(c) = cache
                    {
                        match c.get(path) {
                            Some(AncestorState::Clean) => continue,
                            Some(AncestorState::Missing) => {
                                if let Some(parent) = full.parent() {
                                    c.insert(parent, AncestorState::Missing);
                                }
                                break;
                            }
                            None => {}
                        }
                    }
                    match is_symlink(path) {
                        Ok(true) => {
                            match resolve_link_hop(roots, path, &full, shown, &judge) {
                                Ok(Some(next)) => next_link = Some(next),
                                Ok(None) => return None,
                                Err(refusal) => return Some(refusal),
                            }
                            break;
                        }
                        Ok(false) => {
                            if !is_leaf
                                && ancestors_clean
                                && let Some(c) = cache
                            {
                                c.insert(path, AncestorState::Clean);
                            }
                        }
                        Err(err) => {
                            if !is_leaf
                                && ancestors_clean
                                && err.kind() == std::io::ErrorKind::NotFound
                                && let Some(c) = cache
                            {
                                c.insert(path, AncestorState::Missing);
                                if let Some(parent) = full.parent() {
                                    c.insert(parent, AncestorState::Missing);
                                }
                            }
                            break;
                        }
                    }
                }
            }
        }
        match next_link {
            Some(path) => {
                followed = true;
                full = path;
            }
            None => {
                if let Some(reason) = judge(&fwd(&full)) {
                    return refused_link_target(roots, &full, reason, shown);
                }
                // Native canonicalization also identifies a mapped share when the path was reached through a link.
                if followed && let Ok(real) = easyhub_workspace::pathguard::canonical(&full) {
                    return target_refusal(roots, &real, shown);
                }
                return None;
            }
        }
    }
    Some(format!("Error: cannot resolve read path (too many symbolic links): {shown}"))
}

/// The refusal a link's real path `real` earns, in Node's order: blocked device, UNC, Windows device, special file.
#[allow(clippy::disallowed_methods, reason = "runs only as an interactive-lane job body (symlink_refusal)")]
pub(super) fn target_refusal(roots: &[String], real: &Path, shown: &str) -> Option<String> {
    let target = real.to_string_lossy().into_owned();
    // What a link's target adds below the root is no share: a root may itself be one.
    let added = super::path_admit::judged(roots, &target);
    let what = if super::read_paths::is_blocked_device_path(&target) {
        "device file via symlink (would block or produce infinite output)"
    } else if super::read_paths::is_unc_path(&added) {
        "UNC / SMB path via symlink (network credential leak risk)"
    } else if super::read_paths::is_windows_device_path(&added) {
        "Windows device path via symlink (reserved name or raw-device namespace)"
    } else if std::fs::metadata(real).is_ok_and(|meta| easyhub_js::device_paths::is_special_file(&meta)) {
        "special file via symlink (FIFO / character / block device / socket)"
    } else {
        return None;
    };
    Some(format!("Error: cannot read {what}: {} → {}", super::patch_guard::normalize_output_path(shown), super::patch_guard::normalize_output_path(&target)))
}

/// Runs a step of the call as a job on the interactive lane. A busy lane is waited for, in order. A step that did not run
/// answers the call's cancellation when that is why, else what the lane said.
#[allow(clippy::result_large_err, reason = "preserve the canonical ToolError/FsError payload and exact filesystem-tool error contract without API boxing")]
pub(crate) async fn on_interactive<R: Send + 'static>(ctx: &ToolContext, work: impl FnOnce() -> R + Send + 'static) -> Result<R, ToolError> {
    let unrun = |said: String| {
        if ctx.cancel.is_cancelled() { cancelled() } else { fail(ToolErrorCode::Io { os_code: None }, format!("Error: the file step did not run: {said}")) }
    };
    let job = ctx.io.interactive.submit_wait(&ctx.cancel, move |_| work()).await.map_err(|refused| unrun(refused.to_string()))?;
    job.await.map_err(|dropped| unrun(dropped.to_string()))
}

/// `urlAsPathMessage`'s answer, as the tool words it.
pub(crate) const URL_AS_PATH: &str = "Error: this is a URL; use web_fetch";

/// `urlAsPathMessage`: the text starts with `http://` or `https://` (after any white space).
pub(crate) fn url_as_path(raw: &str) -> bool {
    let text = easyhub_js::js_trim_start(raw).as_bytes();
    [&b"http://"[..], b"https://"].iter().any(|scheme| text.len() >= scheme.len() && text[..scheme.len()].eq_ignore_ascii_case(scheme))
}

/// Node `FS_REACHABILITY_EXTENDED_MS`: how long a path's stat is awaited before the path is called unreachable.
const REACHABILITY_DEADLINE: std::time::Duration = std::time::Duration::from_millis(15_000);

/// Node `assertPathsReachable` of one path: the stat alone is awaited, and only a stat that never answers is refused
/// (a missing or denied path answered, so the tool words its own error).
#[allow(clippy::result_large_err, reason = "preserve the canonical ToolError/FsError payload and exact filesystem-tool error contract without API boxing")]
pub(crate) async fn assert_reachable(ctx: &ToolContext, path: &AbsPath) -> Result<(), ToolError> {
    let probe = ctx.files.stat(ctx.io.interactive, path.clone());
    match guarded(ctx, "edit", easyhub_rt::time::timeout(REACHABILITY_DEADLINE, probe)).await? {
        Ok(_) => Ok(()),
        Err(_) => Err(fail(
            ToolErrorCode::Io { os_code: None },
            format!(
                "Error: path unreachable: stat exceeded {}ms (possible dead mount / hung filesystem): {}",
                REACHABILITY_DEADLINE.as_millis(),
                path.as_path().display()
            ),
        )),
    }
}

/// [`real_target`] as a job on the interactive lane.
#[allow(clippy::result_large_err, reason = "preserve the canonical ToolError/FsError payload and exact filesystem-tool error contract without API boxing")]
async fn real_target_on_lane(ctx: &ToolContext, full: &Path) -> Result<Option<PathBuf>, ToolError> {
    let target = full.to_path_buf();
    on_interactive(ctx, move || real_target(&target)).await
}

/// The locks `edit` takes: the target and where it really lives, so two routes to one file (a
/// symlink and its referent) serialize. Once held, the real location is resolved again; a target
/// that moved while the locks were awaited is refused, as in Node's `withEditTargetLock`.
#[allow(clippy::result_large_err, reason = "preserve the canonical ToolError/FsError payload and exact filesystem-tool error contract without API boxing")]
pub(crate) async fn lock_edit_target(ctx: &ToolContext, target: &AbsPath) -> Result<WriteLocks, ToolError> {
    let unresolved = || invalid("file_path", "unresolvable", "Error: cannot resolve edit target for locking");
    let real = real_target_on_lane(ctx, target.as_path()).await?.ok_or_else(unresolved)?;
    let paths = lock_paths(&[target.as_path(), real.as_path()], &ctx.cancel).await.ok_or_else(cancelled)?;
    let advisory = super::advisory::lock(ctx, &[real.as_path()]).await?;
    if ctx.cancel.is_cancelled() {
        return Err(cancelled());
    }
    let locks = WriteLocks { _advisory: advisory, _paths: paths };
    if real_target_on_lane(ctx, target.as_path()).await?.as_deref() != Some(real.as_path()) {
        return Err(fail(
            ToolErrorCode::Stale { expected: real.display().to_string(), actual: "moved".to_owned() },
            "Error: edit target changed while acquiring its lock",
        ));
    }
    Ok(locks)
}

/// How a bounded pull ended.
pub(crate) enum PullEnd {
    Exhausted,
    Cancelled,
    Deadline,
    /// The pull's own timer passed first ([`pull_until`]).
    Timer,
}

/// [`pull_all`], ended also by `timer`.
pub(crate) async fn pull_until<T: Send>(
    ctx: &ToolContext,
    source: &mut dyn EventSource<T>,
    timer: impl Future<Output = ()>,
    mut sink: impl FnMut(T) -> bool,
) -> PullEnd {
    let mut timer = std::pin::pin!(timer);
    // One wait for the cancel and one for the deadline serve every item, as [`guarded`] would for each.
    let mut cancelled = std::pin::pin!(ctx.cancel.cancelled());
    let mut deadline = std::pin::pin!(async {
        match ctx.deadline {
            Some(at) => easyhub_rt::time::sleep_until(tokio::time::Instant::from_std(at)).await,
            None => std::future::pending().await,
        }
    });
    let end = loop {
        let next = tokio::select! {
            biased;
            next = async {
                tokio::select! {
                    out = source.next() => Ok(out),
                    () = &mut cancelled => Err(PullEnd::Cancelled),
                    () = &mut deadline => Err(PullEnd::Deadline),
                }
            } => next,
            () = &mut timer => break PullEnd::Timer,
        };
        match next {
            Ok(Some(item)) => {
                if !sink(item) {
                    break PullEnd::Exhausted;
                }
            }
            Ok(None) => break PullEnd::Exhausted,
            Err(end) => break end,
        }
    };
    let _ = guarded(ctx, "close", source.close()).await;
    end
}

/// Pulls `source` into `sink` until it ends, `sink` returns `false`, the call
/// is cancelled or the deadline passes, then closes it within the same
/// deadline and cancellation, as Node ends its search child. The source's
/// `close` says what has ended when it returns; one the deadline or the
/// cancellation cuts short is dropped, which stops its producer without
/// waiting for it.
pub(crate) async fn pull_all<T: Send>(ctx: &ToolContext, source: &mut dyn EventSource<T>, sink: impl FnMut(T) -> bool) -> PullEnd {
    pull_until(ctx, source, std::future::pending(), sink).await
}

// ---- paths ----

/// Resolves a model-supplied path against the root `cwd`, lexically, and refuses what it adds to that root as a share or
/// a device ([`admit`] is the entry of a path that is then opened: it also reads the links on the way).
#[allow(clippy::result_large_err, reason = "preserve the canonical ToolError/FsError payload and exact filesystem-tool error contract without API boxing")]
pub(crate) fn resolve_path(cwd: &AbsPath, raw: &str) -> Result<AbsPath, ToolError> {
    let abs = lexical_path(cwd, raw)?;
    match super::path_admit::string_refusal(&super::path_admit::roots_of(cwd.as_path()), &abs.as_path().to_string_lossy(), Access::Read) {
        Some(text) => Err(crate::orch::util::refused("path-guard", text)),
        None => Ok(abs),
    }
}

#[allow(clippy::result_large_err, reason = "preserve the canonical ToolError/FsError payload and exact filesystem-tool error contract without API boxing")]
pub(super) fn lexical_path(cwd: &AbsPath, raw: &str) -> Result<AbsPath, ToolError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(invalid("path", "empty", "Error: path must not be empty"));
    }
    let joined = if Path::new(trimmed).is_absolute() { PathBuf::from(trimmed) } else { cwd.as_path().join(trimmed) };
    let mut out = PathBuf::new();
    for comp in joined.components() {
        match comp {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    AbsPath::new(out).ok_or_else(|| invalid("path", "not absolute", format!("Error: cannot resolve path {trimmed}")))
}

pub(crate) fn fwd(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// Path shown to the model: relative to the cwd when inside it.
pub(crate) fn display_path(path: &Path, cwd: &AbsPath) -> String {
    match path.strip_prefix(cwd.as_path()) {
        Ok(rel) if !rel.as_os_str().is_empty() => fwd(rel),
        _ => fwd(path),
    }
}

/// Path relative to `root`; the absolute form when it escapes `root`.
pub(crate) fn display_under(path: &Path, root: &Path) -> String {
    match path.strip_prefix(root) {
        Ok(rel) if !rel.as_os_str().is_empty() => fwd(rel),
        _ => fwd(path),
    }
}

pub(crate) fn has_glob_magic(s: &str) -> bool {
    s.contains(['*', '?', '[', '{'])
}

/// Node `extractGlobBaseDirectory`: the directory written before the first wildcard (none when the
/// pattern starts in its first segment) and the rest of the pattern, without leading slashes.
pub(crate) fn extract_glob_base_directory(pattern: &str) -> (Option<String>, String) {
    let wild = pattern.find(['*', '?', '[', '{']).unwrap_or(pattern.len());
    let Some(sep) = pattern[..wild].rfind(['/', '\\']) else {
        return (None, pattern.to_owned());
    };
    let mut base = pattern[..sep].to_owned();
    if cfg!(windows) && base.len() == 2 && base.as_bytes()[0].is_ascii_alphabetic() && base.as_bytes()[1] == b':' {
        base.push('\\');
    }
    let rest = pattern[sep + 1..].trim_start_matches('/').to_owned();
    ((!base.is_empty()).then_some(base), rest)
}

/// Directory entry order of `list`: case-insensitive, lowercase first on ties.
pub(crate) fn compare_names(a: &str, b: &str) -> Ordering {
    a.to_lowercase().cmp(&b.to_lowercase()).then_with(|| b.cmp(a))
}

// ---- text ----

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Encoding {
    Utf8,
    Utf16Le,
    Utf16Be,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Codec {
    pub encoding: Encoding,
    pub bom: bool,
}

/// Strict decode: a BOM-declared UTF-16 body, or UTF-8 without NUL bytes.
/// `Err(reason)` is the typed `not_text` reason.
pub(crate) fn decode_text(bytes: &[u8]) -> Result<(String, Codec), String> {
    let utf16 = |body: &[u8], le: bool| -> Result<String, String> {
        if !body.len().is_multiple_of(2) {
            return Err("utf16 body has an odd trailing byte".to_owned());
        }
        let units: Vec<u16> =
            body.as_chunks::<2>().0.iter().map(|p| if le { u16::from_le_bytes([p[0], p[1]]) } else { u16::from_be_bytes([p[0], p[1]]) }).collect();
        String::from_utf16(&units).map_err(|_| "invalid utf16".to_owned())
    };
    if let Some(body) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let codec = Codec { encoding: Encoding::Utf16Le, bom: true };
        return utf16(body, true).map(|s| (s, codec));
    }
    if let Some(body) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        let codec = Codec { encoding: Encoding::Utf16Be, bom: true };
        return utf16(body, false).map(|s| (s, codec));
    }
    let (body, bom) = match bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        Some(rest) => (rest, true),
        None => (bytes, false),
    };
    if body.contains(&0) {
        return Err("nul_without_utf16_bom".to_owned());
    }
    match std::str::from_utf8(body) {
        Ok(s) => Ok((s.to_owned(), Codec { encoding: Encoding::Utf8, bom })),
        Err(e) => Err(format!("invalid_utf8@{}", e.valid_up_to())),
    }
}

pub(crate) fn encode_text(text: &str, codec: Codec) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() + 3);
    match codec.encoding {
        Encoding::Utf8 => {
            if codec.bom {
                out.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
            }
            out.extend_from_slice(text.as_bytes());
        }
        Encoding::Utf16Le => {
            if codec.bom {
                out.extend_from_slice(&[0xFF, 0xFE]);
            }
            for u in text.encode_utf16() {
                out.extend_from_slice(&u.to_le_bytes());
            }
        }
        Encoding::Utf16Be => {
            if codec.bom {
                out.extend_from_slice(&[0xFE, 0xFF]);
            }
            for u in text.encode_utf16() {
                out.extend_from_slice(&u.to_be_bytes());
            }
        }
    }
    out
}

/// Longest prefix of `s` that fits in `max` bytes on a char boundary.
pub(crate) fn byte_prefix(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

// ---- markers ----

pub(crate) fn format_cap_size(bytes: usize) -> String {
    if bytes < 1024 {
        return format!("{bytes} bytes");
    }
    let kb = bytes as f64 / 1024.0;
    if kb.fract() == 0.0 { format!("{} KB", kb as u64) } else { format!("{kb:.1} KB") }
}

/// `[lines a-b of N; output capped at X; offset:K for more]`.
pub(crate) fn window_marker(unit: &str, from: u64, to: u64, total: Option<u64>, next_offset: Option<u64>, cap_bytes: Option<usize>) -> String {
    let of = total.map(|t| format!(" of {t}")).unwrap_or_default();
    let cap = cap_bytes.map(|c| format!("; output capped at {}", format_cap_size(c))).unwrap_or_default();
    let more = next_offset.map(|n| format!("; offset:{n} for more")).unwrap_or_default();
    format!("[{unit} {from}-{to}{of}{cap}{more}]")
}

/// `[output capped at X; shown; offset:N for more | narrow: ...]`.
pub(crate) fn cap_marker(limit: &str, shown: &str, next_offset: Option<u64>, narrow: &str) -> String {
    let mut parts = vec![format!("output capped at {limit}")];
    if !shown.is_empty() {
        parts.push(shown.to_owned());
    }
    if let Some(n) = next_offset {
        parts.push(format!("offset:{n} for more"));
    }
    if !narrow.is_empty() || next_offset.is_none() {
        let n = if narrow.is_empty() { "restrict the path, pattern or scope" } else { narrow };
        parts.push(format!("narrow: {n}"));
    }
    format!("[{}]", parts.join("; "))
}

/// Keeps whole lines of `text` within `max` bytes; the second value is the
/// number of lines dropped.
pub(crate) fn cap_lines(text: &str, max: usize) -> (String, usize) {
    if text.len() <= max {
        return (text.to_owned(), 0);
    }
    let mut kept = 0usize;
    let mut used = 0usize;
    let total = text.split('\n').count();
    for line in text.split('\n') {
        let add = line.len() + usize::from(kept > 0);
        if used + add > max {
            break;
        }
        used += add;
        kept += 1;
    }
    (text.split('\n').take(kept).collect::<Vec<_>>().join("\n"), total - kept)
}

// ---- args ----

pub(crate) fn arg_str<'a>(args: &'a JsonValue, key: &str) -> Option<&'a str> {
    args.get(key).and_then(JsonValue::as_str)
}

pub(crate) fn arg_u64(args: &JsonValue, key: &str) -> Option<u64> {
    args.get(key).and_then(JsonValue::as_u64)
}

/// Node's `_*DefaultHeadLimit`: the positive integer `parseInt` reads from the A/B override `name`, else `fallback`.
pub(crate) fn env_default_limit(name: &str, fallback: usize) -> usize {
    let value = std::env::var(name).unwrap_or_default();
    let digits: String = value.trim_start().strip_prefix('+').unwrap_or(value.trim_start()).chars().take_while(char::is_ascii_digit).collect();
    digits.parse::<usize>().ok().filter(|n| *n > 0).unwrap_or(fallback)
}

pub(crate) fn arg_bool(args: &JsonValue, key: &str) -> bool {
    args.get(key).and_then(JsonValue::as_bool).unwrap_or(false)
}

/// A string or array-of-strings argument.
pub(crate) fn arg_strings(args: &JsonValue, key: &str) -> Vec<String> {
    match args.get(key) {
        Some(JsonValue::String(s)) => vec![s.clone()],
        Some(JsonValue::Array(a)) => a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    #[test]
    fn follow_cache_stats_each_verified_ancestor_directory_once_across_walked_entries() {
        let dir = tempfile::tempdir().unwrap();
        let root = easyhub_workspace::pathguard::canonical(dir.path()).unwrap();
        let nested_a = root.join("a/b/c");
        let nested_b = root.join("a/b/d");
        std::fs::create_dir_all(&nested_a).unwrap();
        std::fs::create_dir_all(&nested_b).unwrap();
        for i in 0..20 {
            std::fs::write(nested_a.join(format!("f{i}.txt")), b"ok").unwrap();
        }
        std::fs::write(nested_b.join("g0.txt"), b"ok").unwrap();

        let base = AbsPath::new(root.clone()).unwrap();
        let cache = FollowCache::new(&base);
        let roots = cache.lane_roots(&root).to_vec();
        let mut counts: HashMap<PathBuf, usize> = HashMap::new();
        let mut stat = |path: &Path| {
            *counts.entry(path.to_path_buf()).or_default() += 1;
            std::fs::symlink_metadata(path).map(|meta| meta.file_type().is_symlink())
        };

        for i in 0..20 {
            let file = nested_a.join(format!("f{i}.txt"));
            assert_eq!(symlink_target_refusal_with(&roots, &file, "f.txt", Some(&cache), &mut stat), None);
        }
        let sibling = nested_b.join("g0.txt");
        assert_eq!(symlink_target_refusal_with(&roots, &sibling, "g0.txt", Some(&cache), &mut stat), None);

        // Shared ancestor directories are lstat'd once; each leaf file is still lstat'd once.
        assert_eq!(counts.get(&root), Some(&1));
        assert_eq!(counts.get(&root.join("a")), Some(&1));
        assert_eq!(counts.get(&root.join("a/b")), Some(&1));
        assert_eq!(counts.get(&nested_a), Some(&1));
        assert_eq!(counts.get(&nested_b), Some(&1));
        assert_eq!(counts.get(&nested_a.join("f0.txt")), Some(&1));
        assert_eq!(counts.get(&nested_a.join("f19.txt")), Some(&1));
        assert_eq!(counts.get(&sibling), Some(&1));
    }

    #[test]
    fn follow_cache_short_circuits_missing_ancestor_trees_without_caching_non_not_found_errors() {
        let dir = tempfile::tempdir().unwrap();
        let root = easyhub_workspace::pathguard::canonical(dir.path()).unwrap();
        let base = AbsPath::new(root.clone()).unwrap();
        let cache = FollowCache::new(&base);
        let roots = cache.lane_roots(&root).to_vec();
        let missing_parent = root.join("absent/deep/dir");

        let total_stats = std::cell::Cell::new(0usize);
        let mut stat = |path: &Path| {
            total_stats.set(total_stats.get() + 1);
            std::fs::symlink_metadata(path).map(|meta| meta.file_type().is_symlink())
        };
        assert_eq!(symlink_target_refusal_with(&roots, &missing_parent.join("0.txt"), "0.txt", Some(&cache), &mut stat), None);
        let after_first = total_stats.get();
        assert!(after_first > 0);
        for i in 1..25 {
            assert_eq!(symlink_target_refusal_with(&roots, &missing_parent.join(format!("{i}.txt")), "x.txt", Some(&cache), &mut stat), None);
        }
        assert_eq!(total_stats.get(), after_first, "entries under a cached NotFound ancestor need zero additional lstat calls");

        // A transient PermissionDenied error on an ancestor must not be cached as Missing.
        let denied_dir = root.join("denied/sub");
        let mut denied_probes = 0usize;
        for i in 0..2 {
            let mut probe = |path: &Path| {
                if path == root.join("denied") {
                    denied_probes += 1;
                    return Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
                }
                std::fs::symlink_metadata(path).map(|meta| meta.file_type().is_symlink())
            };
            assert_eq!(symlink_target_refusal_with(&roots, &denied_dir.join(format!("{i}.txt")), "d.txt", Some(&cache), &mut probe), None);
        }
        assert_eq!(denied_probes, 2, "PermissionDenied ancestor must be re-probed, never cached as Missing");
    }

    #[test]
    fn follow_cache_respects_ancestor_entry_bound() {
        let dir = tempfile::tempdir().unwrap();
        let root = easyhub_workspace::pathguard::canonical(dir.path()).unwrap();
        let base = AbsPath::new(root.clone()).unwrap();
        let cache = FollowCache::new(&base);
        for i in 0..(MAX_CACHED_ANCESTORS + 32) {
            cache.insert(&root.join(format!("dir-{i}")), AncestorState::Clean);
        }
        assert_eq!(cache.ancestors.lock().unwrap().len(), MAX_CACHED_ANCESTORS);
        assert_eq!(cache.get(&root.join(format!("dir-{}", MAX_CACHED_ANCESTORS + 1))), None);
    }

    #[cfg(unix)]
    #[test]
    fn follow_cache_still_refuses_symlink_leaf_in_cached_parent_and_symlink_ancestor_dir() {
        let dir = tempfile::tempdir().unwrap();
        let root = easyhub_workspace::pathguard::canonical(dir.path()).unwrap();
        let clean_dir = root.join("clean");
        std::fs::create_dir_all(&clean_dir).unwrap();
        std::fs::write(clean_dir.join("safe.txt"), b"ok").unwrap();
        let bad_leaf = clean_dir.join("evil-leaf");
        std::os::unix::fs::symlink("/dev/zero", &bad_leaf).unwrap();
        let bad_dir = root.join("evil-dir");
        std::os::unix::fs::symlink("/dev", &bad_dir).unwrap();

        let base = AbsPath::new(root.clone()).unwrap();
        let cache = FollowCache::new(&base);
        let roots = cache.lane_roots(&root).to_vec();

        // Warm the cache on clean_dir via safe.txt.
        assert_eq!(symlink_target_refusal_cached(&roots, &clean_dir.join("safe.txt"), "clean/safe.txt", Some(&cache)), None);
        assert_eq!(cache.get(&clean_dir), Some(AncestorState::Clean));
        // A symlink leaf inside the cached Clean parent must still be refused.
        let leaf_refusal = symlink_target_refusal_cached(&roots, &bad_leaf, "clean/evil-leaf", Some(&cache));
        assert!(leaf_refusal.is_some(), "symlink leaf inside cached parent must still be refused");
        // A symlink ancestor directory must never be cached as Clean and must still be refused.
        let dir_refusal = symlink_target_refusal_cached(&roots, &bad_dir.join("zero"), "evil-dir/zero", Some(&cache));
        assert!(dir_refusal.is_some(), "symlink ancestor directory must still be refused");
        assert_eq!(cache.get(&bad_dir), None, "symlink ancestor must never enter the Clean cache");
    }
}
