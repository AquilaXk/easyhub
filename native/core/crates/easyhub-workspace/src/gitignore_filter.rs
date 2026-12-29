//! Cached gitignore + `.git/index` tracked-file filter and submodule discovery for [`crate::watcher`].
//!
//! Suppresses untracked gitignored build/dependency churn (e.g. `node_modules/`, `target/`, `dist/`)
//! so watcher subscribers do not trigger git-status rescans or drop default file-search indexes,
//! while still delivering events for tracked-but-ignored files, `.git/info/attributes`, and Git
//! submodule worktrees/git-dirs.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use easyhub_fsio::Unlaned;
use ignore::gitignore::{Gitignore, GitignoreBuilder};

use crate::pathguard::{comparable, is_within, lexical};

// WHY: bounds `.gitmodules` reads so untrusted or corrupt repository files cannot exhaust memory.
const MAX_GITMODULES_BYTES: u64 = 1_048_576;
// WHY: caps submodule entries discovered per workspace watch to prevent pathological traversal.
const MAX_SUBMODULES: usize = 256;
// WHY: bounds `.gitignore` / `.git/info/exclude` reads when compiling watcher churn matchers.
const MAX_GITIGNORE_BYTES: u64 = 1_048_576;
// WHY: bounds `.git/index` reads so corrupt or huge indexes fail closed without OOM.
const MAX_GIT_INDEX_BYTES: u64 = 64 * 1024 * 1024;
// WHY: caps parsed `.git/index` entry count against malformed headers claiming billions of entries.
const MAX_GIT_INDEX_ENTRIES: usize = 500_000;

/// Discovers submodule worktree paths declared in `<checkout>/.gitmodules` (bounded, fail-closed).
pub(crate) fn discover_submodule_worktrees(checkout: &Path) -> Vec<PathBuf> {
    let gitmodules = checkout.join(".gitmodules");
    let Ok(meta) = easyhub_fsio::metadata(&Unlaned, &gitmodules) else {
        return Vec::new();
    };
    if !meta.is_file() || meta.len() > MAX_GITMODULES_BYTES {
        return Vec::new();
    }
    let Ok(text) = easyhub_fsio::read_to_string(&Unlaned, &gitmodules) else {
        return Vec::new();
    };
    parse_gitmodules_paths(&text).into_iter().take(MAX_SUBMODULES).map(|rel| lexical(&checkout.join(rel))).collect()
}

/// Extracts `path = ...` entries from a `.gitmodules` file under `[submodule "..."]` sections.
pub(crate) fn parse_gitmodules_paths(content: &str) -> Vec<String> {
    let mut in_submodule = false;
    let mut paths = Vec::new();
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let header = line[1..line.len() - 1].trim();
            in_submodule = header.to_ascii_lowercase().starts_with("submodule");
            continue;
        }
        if !in_submodule {
            continue;
        }
        if let Some((key, val)) = line.split_once('=')
            && key.trim().eq_ignore_ascii_case("path")
        {
            let trimmed = val.trim().trim_matches('"').trim();
            if !trimmed.is_empty() && !trimmed.contains('\0') {
                paths.push(trimmed.to_owned());
            }
        }
    }
    paths
}

/// Resolves the git dir (and optional `commondir`) of a directory whose `.git` may be a directory
/// or a `gitdir:` pointer file (used for linked worktrees and submodules).
pub(crate) fn resolve_dot_git(worktree: &Path) -> Vec<PathBuf> {
    let dot_git = worktree.join(".git");
    let mut dirs = Vec::new();
    if easyhub_fsio::is_dir(&Unlaned, &dot_git) {
        dirs.push(dot_git);
    } else if let Ok(text) = easyhub_fsio::read_to_string(&Unlaned, &dot_git)
        && let Some(target) = text.trim().strip_prefix("gitdir:")
    {
        let git_dir = lexical(&worktree.join(target.trim()));
        if let Ok(common) = easyhub_fsio::read_to_string(&Unlaned, git_dir.join("commondir")) {
            let common_dir = lexical(&git_dir.join(common.trim()));
            if easyhub_fsio::is_dir(&Unlaned, &common_dir) {
                dirs.push(common_dir);
            }
        }
        if easyhub_fsio::is_dir(&Unlaned, &git_dir) {
            dirs.push(git_dir);
        }
    }
    dirs
}

/// Discovers git directories for submodules under `checkout` (both `.git` directories and
/// `gitdir:` pointers into `.git/modules/<name>`).
pub(crate) fn discover_submodule_git_dirs(checkout: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for worktree in discover_submodule_worktrees(checkout) {
        out.extend(resolve_dot_git(&worktree));
    }
    out
}

/// Reads tracked relative paths (POSIX `/` separated) from a Git index file (`DIRC` v2/v3/v4).
///
/// - Missing index file (`NotFound`) -> `Some(empty set)` (fresh repo with no tracked files yet).
/// - Oversized or malformed index -> `None` (fail-closed: callers treat events conservatively as
///   non-suppressed so tracked files are never dropped).
pub(crate) fn read_tracked_paths(git_dir: &Path) -> Option<HashSet<String>> {
    let index_path = git_dir.join("index");
    let meta = match easyhub_fsio::metadata(&Unlaned, &index_path) {
        Ok(m) => m,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Some(HashSet::new()),
        Err(_) => return None,
    };
    if !meta.is_file() || meta.len() > MAX_GIT_INDEX_BYTES {
        return None;
    }
    let bytes = easyhub_fsio::read(&Unlaned, &index_path).ok()?;
    parse_git_index(&bytes)
}

/// Pure bounded parser for Git index (`DIRC`) binary format versions 2, 3, and 4.
pub(crate) fn parse_git_index(bytes: &[u8]) -> Option<HashSet<String>> {
    if bytes.len() < 12 || &bytes[..4] != b"DIRC" {
        return None;
    }
    let version = u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    if !matches!(version, 2..=4) {
        return None;
    }
    let count = u32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
    if count > MAX_GIT_INDEX_ENTRIES {
        return None;
    }
    let mut tracked = HashSet::with_capacity(count.min(4096));
    let mut pos: usize = 12;
    let mut prev_path: Vec<u8> = Vec::new();
    for _ in 0..count {
        let entry_start = pos;
        let flags_bytes = bytes.get(entry_start + 60..entry_start + 62)?;
        let flags = u16::from_be_bytes([flags_bytes[0], flags_bytes[1]]);
        let extended = (flags & 0x4000) != 0;
        let header_len: usize = if extended && version >= 3 { 64 } else { 62 };
        pos = entry_start.checked_add(header_len)?;
        if pos >= bytes.len() {
            return None;
        }
        let path_bytes = if version == 4 {
            let (strip_len, next_pos) = read_git_varint(bytes, pos)?;
            pos = next_pos;
            let nul_rel = bytes.get(pos..)?.iter().position(|&b| b == 0)?;
            let suffix = &bytes[pos..pos + nul_rel];
            pos = pos.checked_add(nul_rel)?.checked_add(1)?;
            let keep = prev_path.len().checked_sub(strip_len)?;
            let mut full = Vec::with_capacity(keep + suffix.len());
            full.extend_from_slice(&prev_path[..keep]);
            full.extend_from_slice(suffix);
            prev_path = full.clone();
            full
        } else {
            let nul_rel = bytes.get(pos..)?.iter().position(|&b| b == 0)?;
            let name = bytes[pos..pos + nul_rel].to_vec();
            let raw_len = header_len.checked_add(nul_rel)?;
            // Git index v2/v3 pads each entry with 1..=8 NUL bytes to an 8-byte boundary.
            let padded_len = (raw_len.checked_add(8)?) & !7;
            pos = entry_start.checked_add(padded_len)?;
            if pos > bytes.len() {
                return None;
            }
            name
        };
        let rel = normalize_rel_path(&String::from_utf8_lossy(&path_bytes));
        if !rel.is_empty() {
            tracked.insert(rel);
        }
    }
    Some(tracked)
}

fn read_git_varint(bytes: &[u8], mut pos: usize) -> Option<(usize, usize)> {
    let mut byte = *bytes.get(pos)?;
    pos = pos.checked_add(1)?;
    let mut val = usize::from(byte & 0x7f);
    while (byte & 0x80) != 0 {
        byte = *bytes.get(pos)?;
        pos = pos.checked_add(1)?;
        val = val.checked_add(1)?.checked_shl(7)? | usize::from(byte & 0x7f);
    }
    Some((val, pos))
}

fn normalize_rel_path(raw: &str) -> String {
    let normalized = raw.replace('\\', "/");
    let trimmed = normalized.trim_start_matches("./").trim_start_matches('/').trim_end_matches('/');
    if cfg!(any(windows, target_os = "macos")) { trimmed.to_lowercase() } else { trimmed.to_owned() }
}

fn add_ignore_file_bounded(builder: &mut GitignoreBuilder, file: &Path) {
    let Ok(meta) = easyhub_fsio::metadata(&Unlaned, file) else {
        return;
    };
    if !meta.is_file() || meta.len() > MAX_GITIGNORE_BYTES {
        return;
    }
    let _ = builder.add(file);
}

/// Cached per-watch-root gitignore and tracked-path filter.
pub(crate) struct IgnoreFilter {
    checkout_root: PathBuf,
    matcher: Gitignore,
    tracked: Option<HashSet<String>>,
    submodules: Vec<PathBuf>,
}

impl IgnoreFilter {
    /// Builds a cached filter for `watch_root`. Returns `None` if no gitignore/exclude rules exist
    /// (so there is zero overhead for projects without ignore rules).
    pub(crate) fn load(watch_root: &Path, git_dirs: &[PathBuf]) -> Option<Self> {
        let checkout_root = watch_root
            .ancestors()
            .find(|folder| easyhub_fsio::exists(&Unlaned, folder.join(".git")).unwrap_or(false))
            .map(Path::to_path_buf)
            .unwrap_or_else(|| watch_root.to_path_buf());
        let mut builder = GitignoreBuilder::new(&checkout_root);
        let mut has_rules = false;
        let root_ignore = checkout_root.join(".gitignore");
        if easyhub_fsio::is_file(&Unlaned, &root_ignore) {
            add_ignore_file_bounded(&mut builder, &root_ignore);
            has_rules = true;
        }
        if comparable(&checkout_root) != comparable(watch_root) {
            let sub_ignore = watch_root.join(".gitignore");
            if easyhub_fsio::is_file(&Unlaned, &sub_ignore) {
                add_ignore_file_bounded(&mut builder, &sub_ignore);
                has_rules = true;
            }
        }
        // Checkout's own git dir is first in `resolve_dot_git(&checkout_root)`.
        let checkout_git_dirs = resolve_dot_git(&checkout_root);
        for git_dir in checkout_git_dirs.iter().chain(git_dirs.iter()) {
            let exclude = git_dir.join("info").join("exclude");
            if easyhub_fsio::is_file(&Unlaned, &exclude) {
                add_ignore_file_bounded(&mut builder, &exclude);
                has_rules = true;
            }
        }
        if !has_rules {
            return None;
        }
        let matcher = builder.build().ok()?;
        // Locate the checkout's own index file (linked worktrees keep their index in the worktree gitdir, not commondir).
        let index_git_dir = checkout_git_dirs.iter().rev().find(|d| easyhub_fsio::is_file(&Unlaned, d.join("index"))).or_else(|| checkout_git_dirs.last());
        let tracked = match index_git_dir {
            Some(git_dir) => read_tracked_paths(git_dir),
            None => Some(HashSet::new()),
        };
        let submodules = discover_submodule_worktrees(&checkout_root);
        Some(Self { checkout_root, matcher, tracked, submodules })
    }

    /// Returns `true` when an event at `path` is untracked gitignored churn that should be
    /// suppressed from watcher feeds and default file-search index invalidation.
    ///
    /// Never suppresses:
    /// - `.git` metadata, `.gitignore`, `.gitmodules`
    /// - paths inside Git submodule worktrees
    /// - tracked-but-ignored files present in `.git/index`
    /// - any path when `.git/index` failed validation (fail-closed)
    pub(crate) fn should_suppress(&self, path: &Path) -> bool {
        if let Some(name) = path.file_name().and_then(|n| n.to_str())
            && matches!(name, ".git" | ".gitignore" | ".gitmodules")
        {
            return false;
        }
        if self.submodules.iter().any(|sub| is_within(sub, path)) {
            return false;
        }
        let is_dir = easyhub_fsio::is_dir(&Unlaned, path);
        if !self.matcher.matched_path_or_any_parents(path, is_dir).is_ignore() {
            return false;
        }
        let Some(tracked) = &self.tracked else {
            // Fail-closed: corrupt/oversized index -> do not suppress events.
            return false;
        };
        if let Ok(rel) = path.strip_prefix(&self.checkout_root) {
            let key = normalize_rel_path(&rel.to_string_lossy());
            if tracked.contains(&key) {
                return false;
            }
            if is_dir && !key.is_empty() {
                let prefix = format!("{key}/");
                if tracked.iter().any(|entry| entry.starts_with(&prefix)) {
                    return false;
                }
            }
        }
        true
    }
}

/// Whether a filesystem event on `path` may have changed ignore rules, tracked index, or submodules.
pub(crate) fn invalidates_ignore_cache(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if matches!(name, ".gitignore" | ".gitmodules" | "index") {
        return true;
    }
    name == "exclude" && path.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()) == Some("info")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_index_v2(paths: &[&str]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"DIRC");
        out.extend_from_slice(&2u32.to_be_bytes());
        out.extend_from_slice(&(paths.len() as u32).to_be_bytes());
        for path in paths {
            let start = out.len();
            out.extend_from_slice(&[0u8; 60]);
            let flags = (path.len().min(0x0fff)) as u16;
            out.extend_from_slice(&flags.to_be_bytes());
            out.extend_from_slice(path.as_bytes());
            let raw_len = out.len() - start;
            let padded_len = (raw_len + 8) & !7;
            out.resize(start + padded_len, 0);
        }
        out
    }

    #[test]
    fn parses_git_index_v2_and_rejects_corrupt_headers() {
        let bytes = build_index_v2(&["src/main.rs", "dist/tracked-bundle.js"]);
        let tracked = parse_git_index(&bytes).expect("valid index v2");
        assert!(tracked.contains("src/main.rs"));
        assert!(tracked.contains("dist/tracked-bundle.js"));
        assert!(!tracked.contains("dist/untracked.js"));

        // Corrupt magic and truncated payloads fail closed with None.
        assert!(parse_git_index(b"NOPE").is_none());
        let mut bad_count = Vec::from(&b"DIRC"[..]);
        bad_count.extend_from_slice(&2u32.to_be_bytes());
        bad_count.extend_from_slice(&u32::MAX.to_be_bytes());
        assert!(parse_git_index(&bad_count).is_none());
    }

    #[test]
    fn suppresses_untracked_ignored_churn_while_delivering_tracked_ignored_and_submodules() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join(".git/info")).unwrap();
        std::fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        std::fs::create_dir_all(root.join("dist")).unwrap();
        std::fs::create_dir_all(root.join("deps/submod")).unwrap();
        std::fs::write(root.join(".gitignore"), "node_modules/\ndist/\n*.log\n").unwrap();
        std::fs::write(root.join(".gitmodules"), "[submodule \"submod\"]\n\tpath = deps/submod\n\turl = https://example.com/sub.git\n").unwrap();
        std::fs::write(root.join(".git/index"), build_index_v2(&["dist/tracked.js", "src/app.ts"])).unwrap();
        std::fs::write(root.join("node_modules/pkg/index.js"), "churn").unwrap();
        std::fs::write(root.join("dist/tracked.js"), "tracked-but-ignored").unwrap();
        std::fs::write(root.join("dist/untracked.js"), "ignored").unwrap();

        let filter = IgnoreFilter::load(root, &[root.join(".git")]).expect("filter loaded");
        assert!(filter.should_suppress(&root.join("node_modules/pkg/index.js")), "untracked node_modules churn suppressed");
        assert!(filter.should_suppress(&root.join("dist/untracked.js")), "untracked dist churn suppressed");
        assert!(filter.should_suppress(&root.join("build.log")), "untracked log churn suppressed");
        assert!(!filter.should_suppress(&root.join("dist/tracked.js")), "tracked-but-ignored file MUST be delivered");
        assert!(!filter.should_suppress(&root.join("src/app.ts")), "normal source file delivered");
        assert!(!filter.should_suppress(&root.join(".gitignore")), ".gitignore changes delivered");
        assert!(!filter.should_suppress(&root.join("deps/submod/file.log")), "submodule worktree files delivered");
    }

    #[test]
    fn parses_gitmodules_and_resolves_submodule_gitdirs() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mod_git = root.join(".git/modules/vendor");
        std::fs::create_dir_all(&mod_git).unwrap();
        std::fs::create_dir_all(root.join("libs/vendor")).unwrap();
        std::fs::write(root.join(".gitmodules"), "[submodule \"vendor\"]\n  path = libs/vendor\n  url = ../vendor.git\n").unwrap();
        std::fs::write(root.join("libs/vendor/.git"), "gitdir: ../../.git/modules/vendor\n").unwrap();

        let git_dirs = discover_submodule_git_dirs(root);
        assert_eq!(git_dirs, vec![lexical(&mod_git)]);
    }
}
