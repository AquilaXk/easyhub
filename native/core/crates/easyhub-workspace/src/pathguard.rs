//! Traversal- and symlink-guarded project paths (port of `projectEntryPathIn`).

use std::io;
use std::path::Component;
use std::path::Path;
use std::path::PathBuf;

use easyhub_fsio::ReadProof;

use crate::error::WsError;
use crate::error::WsResult;

/// Case-folded on Windows, where paths compare case-insensitively.
pub fn comparable(path: &Path) -> PathBuf {
    if cfg!(windows) { PathBuf::from(path.to_string_lossy().to_lowercase()) } else { path.to_path_buf() }
}

/// `path` is `root` or under it, component-wise.
pub fn is_within(root: &Path, path: &Path) -> bool {
    comparable(path).starts_with(comparable(root))
}

/// Resolves `.` and `..` without touching the disk.
pub fn lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// `path` with its nearest existing ancestor resolved ([`canonical`]) and the rest appended; `path` itself when nothing resolves.
/// macOS' file events name resolved paths (`/private/var/…` for a watch on `/var/…`).
pub fn resolved<P: ReadProof>(lane: &P, path: &Path) -> PathBuf {
    path.ancestors()
        .find_map(|ancestor| {
            let real = canonical(lane, ancestor).ok()?;
            let rest = path.strip_prefix(ancestor).ok()?;
            Some(if rest.as_os_str().is_empty() { real } else { real.join(rest) })
        })
        .unwrap_or_else(|| path.to_path_buf())
}

/// The folder `path` names as the OS resolves it ([`canonical`]): what a file watcher's backend is given to open a watch and
/// again to close it, with no link, `.` or `..` in it. One folder has one such spelling however it is named.
///
/// `..` after a component that does not exist is the OS's answer, never a lexical one, so a watch opens exactly where the path
/// leads: on Unix the path does not resolve and this is its error (`/b/core/../js` without `core` is no folder, though `/b/js`
/// is one); Windows applies `.` and `..` to the text of a path before it looks anything up, and resolves it.
///
/// notify 8.2.1's FSEvents backend walks a path it cannot reach up to its first reachable ancestor one component at a time
/// (`fsevent::path_to_cfstring_ref`, in every watch and unwatch), and CoreFoundation answers the parent of `..` or `.` by
/// appending `../`: once the folder before them is gone no longer spelling is reachable either, and the walk never ends while
/// its URL grows. Without them it ends at the root.
pub fn dotless<P: ReadProof>(lane: &P, path: &Path) -> io::Result<PathBuf> {
    let plain: PathBuf = path.components().collect();
    match canonical(lane, &plain) {
        // A Windows volume whose driver does not name the final path of a folder that is there: the text, as Windows reads it.
        Err(_) if cfg!(windows) && easyhub_fsio::metadata(lane, &plain).is_ok() => std::path::absolute(&plain),
        answer => answer,
    }
}

/// Whether a step of `path`, as it is written, is `.` or `..`.
pub fn has_dot_step(path: &Path) -> bool {
    path.to_string_lossy().split(std::path::is_separator).any(|step| step == "." || step == "..")
}

/// `path` as a file watcher's backend is given it, to open a watch and again to close it: itself when it has no `.` or `..` step,
/// else as the OS resolves it ([`dotless`]).
pub fn without_dot_steps<P: ReadProof>(lane: &P, path: &Path) -> io::Result<PathBuf> {
    if has_dot_step(path) { dotless(lane, path) } else { Ok(path.to_path_buf()) }
}

/// `fs::canonicalize` without the Windows verbatim prefix.
pub fn canonical<P: ReadProof>(lane: &P, path: &Path) -> io::Result<PathBuf> {
    let real = easyhub_fsio::canonicalize(lane, path)?;
    Ok(strip_verbatim(real))
}

fn strip_verbatim(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = text.strip_prefix(r"\\?\")
        && rest.as_bytes().get(1) == Some(&b':')
    {
        return PathBuf::from(rest);
    }
    path
}

/// The canonical form of `path` through its nearest existing ancestor.
pub fn canonical_through_existing<P: ReadProof>(lane: &P, path: &Path) -> io::Result<PathBuf> {
    let mut existing = path.to_path_buf();
    let mut missing: Vec<std::ffi::OsString> = Vec::new();
    while !easyhub_fsio::exists(lane, &existing).unwrap_or(false) {
        let Some(parent) = existing.parent().map(Path::to_path_buf) else { break };
        let Some(name) = existing.file_name().map(|n| n.to_os_string()) else { break };
        missing.push(name);
        existing = parent;
    }
    let mut real = canonical(lane, &existing)?;
    for name in missing.into_iter().rev() {
        real.push(name);
    }
    Ok(real)
}

/// Node's `path.resolve`: absolute against the process folder, separators and `.`/`..` settled
/// lexically (a `..` at the root stays at the root), without touching the disk.
pub fn resolve(path: &Path) -> PathBuf {
    let path = if path.as_os_str().is_empty() { Path::new(".") } else { path };
    let full = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut out = PathBuf::new();
    for component in full.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Node's `canonicalPath` (`src/runtime/shared/worktrees/paths.mjs`): `resolve`, then the real path of
/// the nearest existing ancestor with the missing tail kept; the resolved path itself when no ancestor
/// can be read.
pub fn canonical_path<P: ReadProof>(lane: &P, path: &Path) -> PathBuf {
    let full = resolve(path);
    let mut head = full.as_path();
    while !easyhub_fsio::exists(lane, head).unwrap_or(false) {
        match head.parent() {
            Some(parent) => head = parent,
            None => return full,
        }
    }
    let Ok(real) = canonical(lane, head) else { return full };
    match full.strip_prefix(head) {
        Ok(rest) if !rest.as_os_str().is_empty() => real.join(rest),
        _ => real,
    }
}

/// Pure, cross-platform Windows mapped-drive-to-UNC table used to preserve mapped drive letters
/// (`Z:\...`) in displayed/stored paths while unifying UNC share paths (`\\server\share\...`) and
/// mapped drive paths (`Z:\...`) into a single canonical workspace identity.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MappedDriveTable {
    /// Uppercase ASCII drive letter (`'A'..='Z'`) -> normalized UNC root (`//server/share`).
    drives: std::collections::BTreeMap<char, String>,
}

impl MappedDriveTable {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a drive letter (e.g. `'Z'`) mapped to a UNC share (e.g. `\\fileserver\projects` or
    /// `\\?\UNC\fileserver\projects\`).
    pub fn insert(&mut self, drive_letter: char, unc_share: &str) {
        if !drive_letter.is_ascii_alphabetic() {
            return;
        }
        if let Some(norm) = normalize_unc_prefix(unc_share) {
            self.drives.insert(drive_letter.to_ascii_uppercase(), norm);
        }
    }

    /// Resolves the canonical workspace identity for `raw`:
    /// - Strips `\\?\UNC\` and `\\?\` extended-length prefixes.
    /// - Normalizes backslashes to `/` and trims trailing slashes (except root).
    /// - If `raw` begins with a mapped drive letter present in `self`, expands it to the mapped
    ///   UNC share root so `Z:\repo\sub` and `\\fileserver\share\repo\sub` produce the EXACT same
    ///   case-folded identity (`//fileserver/share/repo/sub`).
    /// - Otherwise returns a case-folded Windows key for drive/UNC paths, or normalized POSIX path.
    pub fn canonical_workspace_identity(&self, raw: &str) -> String {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return String::new();
        }
        if let Some(unc) = normalize_unc_prefix(trimmed) {
            return unc.to_ascii_lowercase();
        }
        if let Some((letter, rest)) = split_windows_drive(trimmed) {
            let clean_rest = clean_windows_relative(rest);
            if let Some(unc_root) = self.drives.get(&letter) {
                let unified = if clean_rest.is_empty() { unc_root.clone() } else { format!("{unc_root}/{clean_rest}") };
                return unified.to_ascii_lowercase();
            }
            let local =
                if clean_rest.is_empty() { format!("{}:", letter.to_ascii_lowercase()) } else { format!("{}:/{clean_rest}", letter.to_ascii_lowercase()) };
            return local.to_ascii_lowercase();
        }
        let slash = trimmed.replace('\\', "/");
        let stripped = slash.trim_end_matches('/');
        if stripped.is_empty() && slash.starts_with('/') { "/".to_owned() } else { stripped.to_owned() }
    }

    /// Preserves a mapped drive letter for user-visible / stored Windows paths instead of rewriting
    /// `Z:\repo` to `\\server\share\repo`, while still stripping `\\?\` prefixes and cleaning
    /// redundant separators.
    pub fn preserve_mapped_drive_display(&self, raw: &str) -> String {
        let trimmed = raw.trim();
        if let Some(stripped) = trimmed.strip_prefix(r"\\?\UNC\").or_else(|| trimmed.strip_prefix(r"\\?\unc\")) {
            let unc = format!(r"\\{}", stripped.trim_start_matches(['\\', '/']));
            if let Some(mapped) = self.unc_to_drive_display(&unc) {
                return mapped;
            }
            return clean_windows_display_slashes(&unc);
        }
        if let Some(stripped) = trimmed.strip_prefix(r"\\?\") {
            return clean_windows_display_slashes(stripped);
        }
        if let Some((letter, rest)) = split_windows_drive(trimmed) {
            let clean_rest = clean_windows_relative(rest).replace('/', r"\");
            return if clean_rest.is_empty() { format!("{letter}:\\") } else { format!("{letter}:\\{clean_rest}") };
        }
        trimmed.to_owned()
    }

    fn unc_to_drive_display(&self, unc: &str) -> Option<String> {
        let norm_lower = normalize_unc_prefix(unc)?.to_ascii_lowercase();
        for (letter, share) in &self.drives {
            let share_lower = share.to_ascii_lowercase();
            if norm_lower == share_lower {
                return Some(format!("{letter}:\\"));
            }
            if let Some(tail) = norm_lower.strip_prefix(&format!("{share_lower}/")) {
                let original_norm = normalize_unc_prefix(unc)?;
                let original_tail = &original_norm[original_norm.len().saturating_sub(tail.len())..];
                return Some(format!("{letter}:\\{}", original_tail.replace('/', r"\")));
            }
        }
        None
    }

    /// Returns `true` when `left` and `right` refer to the same canonical workspace identity
    /// (including matching a mapped drive path against its underlying UNC share path).
    pub fn same_workspace_identity(&self, left: &str, right: &str) -> bool {
        let a = self.canonical_workspace_identity(left);
        let b = self.canonical_workspace_identity(right);
        !a.is_empty() && a == b
    }
}

fn split_windows_drive(raw: &str) -> Option<(char, &str)> {
    let stripped = raw.strip_prefix(r"\\?\").unwrap_or(raw);
    let mut chars = stripped.chars();
    let letter = chars.next()?;
    if !letter.is_ascii_alphabetic() || chars.next() != Some(':') {
        return None;
    }
    let rest = chars.as_str();
    if rest.is_empty() || rest.starts_with(['\\', '/']) { Some((letter.to_ascii_uppercase(), rest)) } else { None }
}

fn normalize_unc_prefix(raw: &str) -> Option<String> {
    let body = if let Some(rest) = raw.strip_prefix(r"\\?\UNC\").or_else(|| raw.strip_prefix(r"\\?\unc\")) {
        rest
    } else if let Some(rest) = raw.strip_prefix(r"\\").filter(|r| !r.starts_with('?') && !r.starts_with('.')) {
        rest
    } else {
        raw.strip_prefix("//")?
    };
    let clean = clean_windows_relative(body);
    let mut segs = clean.split('/');
    let server = segs.next().filter(|s| !s.is_empty())?;
    let share = segs.next().filter(|s| !s.is_empty())?;
    let rest: Vec<&str> = segs.collect();
    if rest.is_empty() { Some(format!("//{server}/{share}")) } else { Some(format!("//{server}/{share}/{}", rest.join("/"))) }
}

fn clean_windows_relative(rest: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for seg in rest.split(['\\', '/']) {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

fn clean_windows_display_slashes(raw: &str) -> String {
    if let Some(unc) = normalize_unc_prefix(raw) {
        return format!(r"\\{}", unc.trim_start_matches('/').replace('/', r"\"));
    }
    if let Some((letter, rest)) = split_windows_drive(raw) {
        let clean_rest = clean_windows_relative(rest).replace('/', r"\");
        return if clean_rest.is_empty() { format!("{letter}:\\") } else { format!("{letter}:\\{clean_rest}") };
    }
    raw.to_owned()
}

/// Absolute path of a project-relative entry; neither `..` nor a link may
/// leave the project.
pub fn project_entry_path<P: ReadProof>(lane: &P, root: &Path, rel: &str) -> WsResult<PathBuf> {
    if !root.is_absolute() {
        return Err(WsError::invalid("Project root must be absolute."));
    }
    let root = lexical(root);
    let rel = rel.replace('\\', "/");
    let target = lexical(&root.join(rel));
    if !is_within(&root, &target) {
        return Err(WsError::denied(OUTSIDE_PROJECT));
    }
    let canonical_root = node_realpath(lane, &root).map_err(|error| error.node())?;
    let canonical_target = node_realpath_through_existing(lane, &target).map_err(|error| error.node())?;
    if !is_within(&canonical_root, &canonical_target) {
        return Err(WsError::denied(RESOLVES_OUTSIDE_PROJECT));
    }
    Ok(target)
}

/// Node's `fs.realpathSync` (the JS walk, not `.native`) failing: the call that failed (`lstat`, or `stat` and `readlink` of a link), its cause, and
/// the path it was made on, as the walk had built it.
#[derive(Debug)]
pub struct RealpathError {
    pub cause: io::Error,
    pub syscall: &'static str,
    pub at: PathBuf,
}

impl RealpathError {
    /// The error Node threw: its libuv name and `<name>: <description>, <syscall> '<path>'` text.
    pub fn node(&self) -> WsError {
        crate::nodeerr::io_error(&self.cause, self.syscall, &self.at)
    }
}

/// Node's `fs.realpathSync` (the JS walk, not `.native`): the path's components are taken one by one and a link is replaced by its target;
/// nothing else is rewritten, so a mapped drive letter stays a drive letter and an 8.3 name stays as given (the OS's canonical form names
/// the share, and spells the long name).
pub fn node_realpath<P: ReadProof>(lane: &P, path: &Path) -> Result<PathBuf, RealpathError> {
    const MAX_LINKS: usize = 40;
    let fail = |cause: io::Error, syscall: &'static str, at: &Path| RealpathError { cause, syscall, at: at.to_path_buf() };
    let split = |full: &Path| {
        let mut root = PathBuf::new();
        let mut names = std::collections::VecDeque::new();
        for component in full.components() {
            match component {
                Component::Prefix(_) | Component::RootDir => root.push(component.as_os_str()),
                other => names.push_back(other.as_os_str().to_os_string()),
            }
        }
        (root, names)
    };
    let (mut resolved, mut names) = split(&resolve(path));
    if cfg!(windows) {
        easyhub_fsio::symlink_metadata(lane, &resolved).map_err(|cause| fail(cause, "lstat", &resolved))?;
    }
    let mut links = 0;
    while let Some(name) = names.pop_front() {
        let next = resolved.join(&name);
        let meta = easyhub_fsio::symlink_metadata(lane, &next).map_err(|cause| fail(cause, "lstat", &next))?;
        if !meta.file_type().is_symlink() {
            resolved = next;
            continue;
        }
        links += 1;
        if links > MAX_LINKS {
            return Err(fail(io::Error::other("too many symbolic links"), "lstat", &next));
        }
        // Node `stat`s the link (following it) before it reads it, so a dangling link fails as that `stat`.
        easyhub_fsio::metadata(lane, &next).map_err(|cause| fail(cause, "stat", &next))?;
        let target = strip_verbatim(easyhub_fsio::read_link(lane, &next).map_err(|cause| fail(cause, "readlink", &next))?);
        let (root, mut head) = split(&resolve(&resolved.join(target)));
        head.extend(names);
        (resolved, names) = (root, head);
    }
    Ok(resolved)
}

/// The real path of `path` through its nearest existing ancestor, as the guard reads it: `existsSync` of each ancestor, then
/// `resolve(realpathSync(existing), ...missing)`.
fn node_realpath_through_existing<P: ReadProof>(lane: &P, path: &Path) -> Result<PathBuf, RealpathError> {
    let mut existing = path;
    let mut missing: Vec<&std::ffi::OsStr> = Vec::new();
    while !easyhub_fsio::exists(lane, existing).unwrap_or(false) {
        let (Some(parent), Some(name)) = (existing.parent(), existing.file_name()) else { break };
        missing.push(name);
        existing = parent;
    }
    let mut real = node_realpath(lane, existing)?;
    real.extend(missing.into_iter().rev());
    Ok(real)
}

pub const OUTSIDE_PROJECT: &str = "Path is outside the project.";
pub const RESOLVES_OUTSIDE_PROJECT: &str = "Path resolves outside the project.";

#[cfg(test)]
mod tests {
    use super::*;

    /// Node's `realpathSync` walk: a link's relative target is taken from the link's own folder, a component that is missing past it
    /// fails as `lstat` of the path the walk had built (the link replaced by its target), not of the spelling given, and a dangling link
    /// fails as the `stat` of the link itself.
    #[test]
    fn node_realpath_replaces_a_link_by_its_target_and_names_the_missing_component() {
        let dir = tempfile::tempdir().unwrap();
        let lane = &easyhub_fsio::Unlaned;
        let root = canonical(lane, dir.path()).unwrap();
        std::fs::create_dir_all(root.join("a").join("real")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("real", root.join("a").join("link")).unwrap();
        #[cfg(windows)]
        if std::os::windows::fs::symlink_dir("real", root.join("a").join("link")).is_err() {
            return;
        }
        assert_eq!(node_realpath(lane, &root.join("a").join("link")).unwrap(), root.join("a").join("real"));
        let err = node_realpath(lane, &root.join("a").join("link").join("gone")).unwrap_err();
        assert_eq!((err.syscall, err.at), ("lstat", root.join("a").join("real").join("gone")));
        #[cfg(unix)]
        std::os::unix::fs::symlink("nowhere", root.join("a").join("dangling")).unwrap();
        #[cfg(windows)]
        std::os::windows::fs::symlink_dir("nowhere", root.join("a").join("dangling")).unwrap();
        let err = node_realpath(lane, &root.join("a").join("dangling")).unwrap_err();
        assert_eq!((err.syscall, err.at), ("stat", root.join("a").join("dangling")));
    }

    #[test]
    fn outside_and_symlink_escape_refused() {
        let dir = tempfile::tempdir().unwrap();
        let lane = &easyhub_fsio::Unlaned;
        let root = canonical(lane, dir.path()).unwrap();
        std::fs::create_dir(root.join("in")).unwrap();
        assert_eq!(project_entry_path(lane, &root, "in/new.txt").unwrap(), root.join("in").join("new.txt"));
        let err = project_entry_path(lane, &root, "../escape.txt").unwrap_err();
        assert_eq!((err.reason.clone(), err.message.as_str()), (crate::error::Reason::PermissionDenied, "Path is outside the project."));
        let outside = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(outside.path(), root.join("link")).unwrap();
        #[cfg(windows)]
        if std::os::windows::fs::symlink_dir(outside.path(), root.join("link")).is_err() {
            return;
        }
        let err = project_entry_path(lane, &root, "link/x.txt").unwrap_err();
        assert_eq!(err.message, "Path resolves outside the project.");
    }
    /// A root that is gone fails as Node's `realpathSync` did: `lstat` of its first missing component.
    #[test]
    fn missing_root_fails_with_node_realpath_sync_text() {
        let dir = tempfile::tempdir().unwrap();
        let lane = &easyhub_fsio::Unlaned;
        let root = canonical(lane, dir.path()).unwrap();
        let err = project_entry_path(lane, &root.join("gone").join("deeper"), "a.ts").unwrap_err();
        assert_eq!(err.reason, crate::error::Reason::Coded("ENOENT"));
        assert_eq!(err.message, format!("ENOENT: no such file or directory, lstat '{}'", root.join("gone").display()));
    }

    /// `absoluteLocalPath` under the Windows rules, with the working directory's drive standing in for `{drive}` in a rooted path
    /// (`path.resolve` puts it on that drive). Non-string inputs are answered by the service's param check (tests/it/service.rs), not by
    /// this helper.
    #[cfg(windows)]
    #[test]
    fn absolute_local_path_follows_the_windows_rules() {
        let drive: String = std::env::current_dir().unwrap().to_string_lossy().chars().next().unwrap().to_ascii_uppercase().to_string();
        let cases: [(&str, Result<&str, &str>); 34] = [
            ("relative/dir", Err("path must be absolute.")),
            (".", Err("path must be absolute.")),
            ("..", Err("path must be absolute.")),
            ("./x", Err("path must be absolute.")),
            ("..\\x", Err("path must be absolute.")),
            ("C:foo", Err("path must be absolute.")),
            ("D:foo", Err("path must be absolute.")),
            ("C:", Err("path must be absolute.")),
            ("/dir", Ok("{drive}\\dir")),
            ("\\dir", Ok("{drive}\\dir")),
            ("/dir/../x/", Ok("{drive}\\x")),
            ("/", Ok("{drive}\\")),
            ("\\", Ok("{drive}\\")),
            ("//server", Ok("{drive}\\server")),
            ("\\\\server", Ok("{drive}\\server")),
            ("C:\\a\\b\\..\\c", Ok("C:\\a\\c")),
            ("c:/A/B/", Ok("c:\\A\\B")),
            ("C:\\a\\", Ok("C:\\a")),
            ("C:\\", Ok("C:\\")),
            ("C:\\..", Ok("C:\\")),
            ("//server/share", Ok("\\\\server\\share\\")),
            ("\\\\server\\share\\a\\..\\b\\", Ok("\\\\server\\share\\b")),
            ("//tmp/Mixed/", Ok("\\\\tmp\\Mixed\\")),
            ("\\\\?\\C:\\x\\y", Ok("\\\\?\\C:\\x\\y")),
            ("\\\\.\\C:\\x", Ok("\\\\.\\C:\\x")),
            ("\\\\?\\UNC\\srv\\sh\\a", Ok("\\\\?\\UNC\\srv\\sh\\a")),
            ("//?/C:/x", Ok("\\\\?\\C:\\x")),
            (" D:\\x ", Ok("D:\\x")),
            ("\tD:\\x\n", Ok("D:\\x")),
            ("\u{a0}\u{feff}D:\\x\u{a0}\u{feff}", Ok("D:\\x")),
            ("", Err("path is invalid.")),
            ("   ", Err("path is invalid.")),
            ("a\u{0}b", Err("path is invalid.")),
            ("C:\\a\u{0}", Err("path is invalid.")),
        ];
        for (text, want) in cases {
            let got = absolute_local_path(text).map(|path| path.to_string_lossy().into_owned()).map_err(|error| error.message);
            let want = want.map(|path| path.replace("{drive}", &format!("{drive}:"))).map_err(str::to_owned);
            assert_eq!(got, want, "{text:?}");
        }
        // The limit is 16384 UTF-16 units.
        let longest = format!("C:\\{}", "a".repeat(16_381));
        assert_eq!(absolute_local_path(&longest).unwrap().to_string_lossy(), longest);
        assert_eq!(absolute_local_path(&format!("{longest}a")).unwrap_err().message, "path is invalid.");
    }
    /// The same function under the POSIX rules: the criterion holds on both kinds of host.
    #[test]
    fn absolute_local_path_follows_the_posix_rules() {
        let cases: [(&str, Result<&str, &str>); 21] = [
            ("/a/b", Ok("/a/b")),
            ("/dir/../x/", Ok("/x")),
            ("/../..", Ok("/")),
            ("/", Ok("/")),
            ("//a//b", Ok("/a/b")),
            ("//server", Ok("/server")),
            ("relative/dir", Err("path must be absolute.")),
            (".", Err("path must be absolute.")),
            ("..", Err("path must be absolute.")),
            ("\\a\\b", Err("path must be absolute.")),
            ("C:\\x", Err("path must be absolute.")),
            ("C:/x", Err("path must be absolute.")),
            (" /a/b ", Ok("/a/b")),
            ("\t/a/b\n", Ok("/a/b")),
            ("\u{a0}\u{feff}/a/b\u{a0}\u{feff}", Ok("/a/b")),
            ("/a b/c", Ok("/a b/c")),
            ("/Mixed/CASE/", Ok("/Mixed/CASE")),
            ("/a/./b/./", Ok("/a/b")),
            ("", Err("path is invalid.")),
            ("   ", Err("path is invalid.")),
            ("/a\u{0}b", Err("path is invalid.")),
        ];
        for (text, want) in cases {
            let got =
                absolute_local_path_in(easyhub_js::nodepath::Style::Posix, text).map(|path| path.to_string_lossy().into_owned()).map_err(|error| error.message);
            assert_eq!(got, want.map(str::to_owned).map_err(str::to_owned), "{text:?}");
        }
        // The limit is 16384 UTF-16 units.
        let longest = format!("/{}", "a".repeat(16_383));
        assert_eq!(absolute_local_path_in(easyhub_js::nodepath::Style::Posix, &longest).unwrap().to_string_lossy(), longest);
        assert_eq!(absolute_local_path_in(easyhub_js::nodepath::Style::Posix, &format!("{longest}a")).unwrap_err().message, "path is invalid.");
    }
    /// A project path under the POSIX rules with `/home/user/work` as the working directory: the rule every project-path read of the
    /// workspace takes.
    #[test]
    fn project_path_follows_the_posix_rules() {
        let cases: [(&str, &str); 20] = [
            ("/home/user/proj", "/home/user/proj"),
            ("/home/user/proj/", "/home/user/proj"),
            ("//home//user/proj", "/home/user/proj"),
            ("/home/user/proj/sub/..", "/home/user/proj"),
            ("/../../proj", "/proj"),
            ("  /home/user/proj  ", "/home/user/proj"),
            ("\t/home/user/proj\n", "/home/user/proj"),
            ("/Home/User/PROJ", "/Home/User/PROJ"),
            ("proj", "/home/user/work/proj"),
            ("./proj", "/home/user/work/proj"),
            ("../work/proj", "/home/user/work/proj"),
            ("made/deep", "/home/user/work/made/deep"),
            ("../../../../x", "/x"),
            ("a\\b", "/home/user/work/a\\b"),
            ("C:\\proj", "/home/user/work/C:\\proj"),
            ("C:/proj", "/home/user/work/C:/proj"),
            ("/", "/"),
            ("", ""),
            ("   ", ""),
            ("/home/user/pr\u{0}oj", "/home/user/pr\u{0}oj"),
        ];
        for (text, want) in cases {
            assert_eq!(project_path_in(easyhub_js::nodepath::Style::Posix, "/home/user/work", text).unwrap_or_default(), want, "{text:?}");
        }
    }
}

/// The refusal of [`project_entry_path`] for a path beyond the project. Every caller gets the permission refusal; the phone's calls (which
/// ask for `nodeErrors`) are answered with Node's plain `Error` of the same text (service.rs `map_error`).
pub fn is_beyond_project(error: &WsError) -> bool {
    matches!(error.reason, crate::error::Reason::PermissionDenied) && (error.message == OUTSIDE_PROJECT || error.message == RESOLVES_OUTSIDE_PROJECT)
}
/// Node's `absoluteLocalPath` (local-files.ts): the string trimmed, shape-checked, required to be absolute by the host's
/// `path.isAbsolute` (on Windows that includes a rooted `\dir`, which `path.resolve` then puts on the working directory's drive), and
/// resolved by the host's `path.resolve`.
pub fn absolute_local_path(value: &str) -> WsResult<PathBuf> {
    absolute_local_path_in(easyhub_js::nodepath::Style::host(), value)
}
/// [`absolute_local_path`] under the path rules of `style` (Node's `path` is `path.win32` on a Windows host and `path.posix` elsewhere).
pub fn absolute_local_path_in(style: easyhub_js::nodepath::Style, value: &str) -> WsResult<PathBuf> {
    let text = easyhub_js::js_trim(value);
    if text.is_empty() || easyhub_js::utf16_len(text) > 16_384 || text.contains('\0') {
        return Err(WsError::invalid("path is invalid."));
    }
    if !easyhub_js::nodepath::is_absolute(style, text) {
        return Err(WsError::invalid("path must be absolute."));
    }
    Ok(PathBuf::from(easyhub_js::nodepath::resolve(style, &[text])))
}
/// How Node's project registry reads a path (`resolveProjectPath`, projects.mjs:251, behind `knownPath`, `ensureDir` and the catalog): the
/// string trimmed and, unless empty, resolved by the host's `path.resolve` against the working directory. Nothing else is checked and a
/// relative path is not refused, unlike `absoluteLocalPath` (local-files.ts:7), which the local-file operations use.
pub fn project_path(value: &str) -> Option<PathBuf> {
    let cwd = std::env::current_dir().map(|dir| dir.to_string_lossy().into_owned()).unwrap_or_default();
    project_path_in(easyhub_js::nodepath::Style::host(), &cwd, value).map(PathBuf::from)
}
/// [`project_path`] under the path rules of `style` with `cwd` as the working directory: Node's `toAbsolute` (projects.mjs:21),
/// `isAbsolute(text) ? resolve(text) : resolve(process.cwd(), text)`.
pub fn project_path_in(style: easyhub_js::nodepath::Style, cwd: &str, value: &str) -> Option<String> {
    use easyhub_js::nodepath::{is_absolute, resolve};
    let text = easyhub_js::js_trim(value);
    if text.is_empty() {
        return None;
    }
    Some(if is_absolute(style, text) { resolve(style, &[text]) } else { resolve(style, &[cwd, text]) })
}
