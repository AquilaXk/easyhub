//! Unified project trust boundary shared by project hooks (`.easyhub/hooks.json`, including
//! executable, HTTP, MCP, and context/prompt handlers) and project instruction files
//! (`AGENTS.md` / `CLAUDE.md` when global `instruction_files_mode` is enabled).
//!
//! Decisions follow an explicit `ask` / `always` / `never` model. Headless/non-interactive
//! callers fail closed (`Ask` -> `Deny`).

use std::collections::HashMap;
use std::collections::HashSet;
use std::path::Component;
use std::path::Path;
use std::path::PathBuf;

use easyhub_fsio::ReadProof;
use easyhub_js::js_trim;
use serde::Deserialize;
use serde::Serialize;
use serde_json::Value;

// WHY: Bounds config file reads when loading project trust lists to fail closed on oversized/corrupt files.
pub const MAX_TRUST_CONFIG_BYTES: usize = 1024 * 1024;
// WHY: Caps total stored project trust entries against unbounded memory growth.
pub const MAX_TRUST_ENTRIES: usize = 4_096;
// WHY: Caps git repository root parent walks consistently with PromptFiles.
const MAX_REPO_ROOT_DEPTH: usize = 64;
// WHY: Caps ancestor traversal depth when checking explicit `Never` overrides.
const MAX_ANCESTOR_WALK: usize = 256;

/// Explicit per-project trust decision (`ask` / `always` / `never`).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProjectTrustDecision {
    /// Prompt interactively when a UI is attached; fail-closed deny in headless mode.
    #[default]
    Ask,
    /// Project is trusted for project hooks and project instruction files.
    Always,
    /// Project is explicitly untrusted; block all project hooks and project instruction files.
    Never,
}

impl ProjectTrustDecision {
    pub fn parse(raw: &str) -> Option<Self> {
        match js_trim(raw).to_ascii_lowercase().as_str() {
            "ask" => Some(Self::Ask),
            "always" | "allow" | "trust" => Some(Self::Always),
            "never" | "deny" | "untrusted" => Some(Self::Never),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::Always => "always",
            Self::Never => "never",
        }
    }
}

/// Which repository-controlled surface is requesting trust evaluation.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ProjectTrustSurface {
    /// Project `.easyhub/hooks.json` handlers (command, http, mcp_tool, and context/prompt hooks).
    ProjectHooks,
    /// Repository-local `AGENTS.md` / `CLAUDE.md` instruction files.
    InstructionFiles,
}

/// Evaluation context for a trust check.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ProjectTrustContext {
    /// True when no interactive approval prompt can be shown (daemon, background worker, CI).
    /// When headless, `Ask` resolves fail-closed to `Deny`.
    pub headless: bool,
}

impl ProjectTrustContext {
    pub const HEADLESS: Self = Self { headless: true };
    pub const INTERACTIVE: Self = Self { headless: false };
}

/// Outcome of evaluating project trust for a path and context.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ProjectTrustVerdict {
    Allow,
    PromptRequired,
    Deny,
}

/// Strips the Windows verbatim prefix (`\\?\C:\...` -> `C:\...`, `\\?\UNC\server\share` ->
/// `\\server\share`) that `std::fs::canonicalize` produces on Windows; other paths stay intact.
pub fn strip_verbatim_prefix(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if text.len() >= 8 && text[..8].eq_ignore_ascii_case(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{}", &text[8..]));
    }
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        let bytes = rest.as_bytes();
        if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
            return PathBuf::from(rest);
        }
    }
    path.to_path_buf()
}

/// Canonicalizes `path` through `easyhub_fsio` and strips any Windows `\\?\` verbatim prefix.
pub fn canonicalize_plain<P: ReadProof>(proof: &P, path: &Path) -> Option<PathBuf> {
    easyhub_fsio::canonicalize(proof, path).ok().map(|p| strip_verbatim_prefix(&p))
}

/// Lexically normalizes an absolute path by stripping any Windows verbatim prefix and collapsing
/// `.` and `..` components without touching the filesystem.
fn normalize_absolute_path(path: &Path) -> Option<PathBuf> {
    let plain = strip_verbatim_prefix(path);
    let absolute = std::path::absolute(&plain).ok()?;
    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::Prefix(prefix) => normalized.push(prefix.as_os_str()),
            Component::RootDir => normalized.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                // Only pop normal directory segments; never pop past prefix or root.
                if matches!(normalized.components().next_back(), Some(Component::Normal(_))) {
                    normalized.pop();
                }
            }
            Component::Normal(seg) => normalized.push(seg),
        }
    }
    Some(normalized)
}

fn key_from_normalized(normalized: &Path) -> String {
    let raw = normalized.to_string_lossy();
    let trimmed = if raw.len() > 1 { raw.trim_end_matches(['/', '\\']) } else { raw.as_ref() };
    let key = if trimmed.is_empty() { raw.as_ref() } else { trimmed };
    if cfg!(windows) { key.to_lowercase() } else { key.to_owned() }
}

fn key_is_same_or_descendant(path_key: &str, ancestor_key: &str) -> bool {
    if path_key == ancestor_key {
        return true;
    }
    if ancestor_key.ends_with('/') || ancestor_key.ends_with('\\') {
        path_key.starts_with(ancestor_key)
    } else {
        path_key.strip_prefix(ancestor_key).is_some_and(|rest| rest.starts_with('/') || rest.starts_with('\\'))
    }
}

/// Normalizes a project directory path into a canonical lookup key.
/// Strips Windows verbatim prefixes, collapses `.` and `..` components, strips trailing path
/// separators (preserving filesystem roots), and folds case on Windows.
pub fn normalize_project_key(path: &Path) -> Option<String> {
    normalize_absolute_path(path).map(|p| key_from_normalized(&p))
}

/// Returns `true` when `path` is equal to or a descendant of `root` after lexical normalization
/// (with Windows verbatim prefix stripping and case folding).
pub fn is_path_within_root(path: &Path, root: &Path) -> bool {
    let (Some(path_key), Some(root_key)) = (normalize_project_key(path), normalize_project_key(root)) else {
        return false;
    };
    key_is_same_or_descendant(&path_key, &root_key)
}

/// Finds the enclosing git repository root for `start` by walking ancestors for a `.git` marker,
/// bounded by [`MAX_REPO_ROOT_DEPTH`].
pub fn find_git_repo_root<P: ReadProof>(proof: &P, start: &Path) -> Option<PathBuf> {
    let seed = if start.as_os_str().is_empty() { Path::new(".") } else { start };
    let mut current = std::path::absolute(seed).ok()?;
    for _ in 0..MAX_REPO_ROOT_DEPTH {
        if easyhub_fsio::metadata(proof, current.join(".git")).is_ok() {
            return Some(current);
        }
        current = current.parent()?.to_path_buf();
    }
    None
}

/// Pre-resolved canonical paths (with Windows `\\?\` prefix stripped) for symlink-aware trust
/// evaluation when callers have already read canonical paths on an I/O lane (such as `PromptFiles`).
#[derive(Clone, Copy, Debug)]
pub struct ResolvedTrustPaths<'a> {
    pub real_cwd: Option<&'a Path>,
    pub real_repo_root: Option<&'a Path>,
}

fn merge_decisions(existing: ProjectTrustDecision, incoming: ProjectTrustDecision) -> ProjectTrustDecision {
    // Commutative fail-closed precedence: Never > Ask > Always.
    match (existing, incoming) {
        (ProjectTrustDecision::Never, _) | (_, ProjectTrustDecision::Never) => ProjectTrustDecision::Never,
        (ProjectTrustDecision::Ask, _) | (_, ProjectTrustDecision::Ask) => ProjectTrustDecision::Ask,
        (ProjectTrustDecision::Always, ProjectTrustDecision::Always) => ProjectTrustDecision::Always,
    }
}

fn verdict_for(decision: ProjectTrustDecision, context: ProjectTrustContext) -> ProjectTrustVerdict {
    match decision {
        ProjectTrustDecision::Always => ProjectTrustVerdict::Allow,
        ProjectTrustDecision::Never => ProjectTrustVerdict::Deny,
        ProjectTrustDecision::Ask => {
            if context.headless {
                ProjectTrustVerdict::Deny
            } else {
                ProjectTrustVerdict::PromptRequired
            }
        }
    }
}

/// In-memory map of normalized project path -> [`ProjectTrustDecision`].
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct ProjectTrustStore {
    decisions: HashMap<String, ProjectTrustDecision>,
    canonical_decisions: HashMap<String, ProjectTrustDecision>,
}

impl ProjectTrustStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Inserts or merges a decision for `path`. `Never` dominates `Ask` which dominates `Always`
    /// (commutative fail-closed precedence) when combining multiple config sources. Updating an
    /// already-present entry always succeeds even when at `MAX_TRUST_ENTRIES`.
    pub fn set_decision(&mut self, path: &Path, decision: ProjectTrustDecision) {
        let Some(key) = normalize_project_key(path) else { return };
        Self::merge_into(&mut self.decisions, key, decision);
    }

    fn merge_into(map: &mut HashMap<String, ProjectTrustDecision>, key: String, decision: ProjectTrustDecision) {
        if let Some(existing) = map.get_mut(&key) {
            *existing = merge_decisions(*existing, decision);
        } else if map.len() < MAX_TRUST_ENTRIES || (decision == ProjectTrustDecision::Never && map.len() < MAX_TRUST_ENTRIES * 2) {
            // Never entries are allowed past MAX_TRUST_ENTRIES (up to a bounded extra cap) so
            // legacy `trustedProjects` entries can never crowd out an explicit `Never` override.
            map.insert(key, decision);
        }
    }

    /// Resolves canonical filesystem aliases (e.g. macOS `/tmp` -> `/private/tmp`) for stored
    /// entries so symlinked configured paths match real evaluated paths under fail-closed
    /// `Never > Ask > Always` precedence, and propagates stricter canonical decisions (including
    /// canonical ancestor `Never`) back to the lexical entries.
    pub fn resolve_canonical_aliases<P: ReadProof>(&mut self, proof: &P) {
        let snapshot: Vec<(String, ProjectTrustDecision)> = self.decisions.iter().map(|(k, v)| (k.clone(), *v)).collect();
        let mut resolved_pairs: Vec<(String, PathBuf, String)> = Vec::with_capacity(snapshot.len());
        for (key, decision) in snapshot {
            if let Some(real) = canonicalize_plain(proof, Path::new(&key))
                && let Some(real_norm) = normalize_absolute_path(&real)
            {
                let canon_key = key_from_normalized(&real_norm);
                Self::merge_into(&mut self.canonical_decisions, canon_key.clone(), decision);
                resolved_pairs.push((key, real_norm, canon_key));
            }
        }
        for (key, real_norm, canon_key) in resolved_pairs {
            if self.has_ancestor_never(&real_norm) {
                Self::merge_into(&mut self.decisions, key, ProjectTrustDecision::Never);
            } else if let Some(canon_decision) = self.combined_decision(&canon_key) {
                Self::merge_into(&mut self.decisions, key, canon_decision);
            }
        }
    }

    fn combined_decision(&self, key: &str) -> Option<ProjectTrustDecision> {
        match (self.decisions.get(key).copied(), self.canonical_decisions.get(key).copied()) {
            (Some(a), Some(b)) => Some(merge_decisions(a, b)),
            (Some(a), None) | (None, Some(a)) => Some(a),
            (None, None) => None,
        }
    }

    /// Parses trust settings from a single JSON config object (`config.json` or `settings.json`).
    /// Supports both legacy `trustedProjects` / `hooks.trustedProjects` arrays and explicit
    /// `projectTrust` / `hooks.projectTrust` maps (`{ "<path>": "ask" | "always" | "never" }`).
    pub fn merge_json(&mut self, parsed: &Value) {
        let legacy_list = parsed.get("trustedProjects").filter(|v| !v.is_null()).or_else(|| parsed.pointer("/hooks/trustedProjects"));
        for item in legacy_list.and_then(Value::as_array).into_iter().flatten() {
            if let Some(raw) = item.as_str() {
                let raw = js_trim(raw);
                if !raw.is_empty()
                    && let Some(key) = normalize_project_key(Path::new(raw))
                {
                    Self::merge_into(&mut self.decisions, key, ProjectTrustDecision::Always);
                }
            } else if let Some(obj) = item.as_object() {
                let raw_path = obj.get("path").and_then(Value::as_str).map(js_trim).unwrap_or_default();
                let decision = obj.get("decision").and_then(Value::as_str).and_then(ProjectTrustDecision::parse);
                if !raw_path.is_empty()
                    && let Some(decision) = decision
                    && let Some(key) = normalize_project_key(Path::new(raw_path))
                {
                    Self::merge_into(&mut self.decisions, key, decision);
                }
            }
        }

        let trust_map = parsed.get("projectTrust").filter(|v| !v.is_null()).or_else(|| parsed.pointer("/hooks/projectTrust"));
        if let Some(map) = trust_map.and_then(Value::as_object) {
            for (raw_path, val) in map {
                let raw_path = js_trim(raw_path);
                let Some(decision) = val.as_str().and_then(ProjectTrustDecision::parse) else { continue };
                if !raw_path.is_empty()
                    && let Some(key) = normalize_project_key(Path::new(raw_path))
                {
                    Self::merge_into(&mut self.decisions, key, decision);
                }
            }
        }
    }

    /// Stored decision for `project_dir`, defaulting to [`ProjectTrustDecision::Ask`].
    pub fn decision_for(&self, project_dir: &Path) -> ProjectTrustDecision {
        normalize_project_key(project_dir).and_then(|key| self.combined_decision(&key)).unwrap_or(ProjectTrustDecision::Ask)
    }

    /// Evaluates trust for `project_dir` under `context`, blocking if any ancestor is explicitly
    /// marked [`ProjectTrustDecision::Never`]. When `context.headless` is `true`, `Ask` resolves
    /// fail-closed to `Deny`.
    pub fn evaluate(&self, project_dir: &Path, context: ProjectTrustContext) -> ProjectTrustVerdict {
        self.evaluate_with_repo_root(project_dir, None, context)
    }

    /// Evaluates trust for a directory inside an optional git repository root (lexical paths only):
    /// - Any explicit `Never` on `cwd` or any ancestor up to the filesystem root immediately denies.
    /// - Otherwise, trust inheritance walks `cwd..=repo_root` (or `cwd` alone when `repo_root` is
    ///   `None` or does not contain `cwd`), taking the most specific explicit decision.
    pub fn evaluate_with_repo_root(&self, cwd: &Path, repo_root: Option<&Path>, context: ProjectTrustContext) -> ProjectTrustVerdict {
        self.evaluate_inner(cwd, repo_root, None, context)
    }

    /// Symlink-aware trust evaluation using pre-resolved canonical paths:
    /// - Any explicit `Never` on any ancestor of either the lexical `cwd` or canonical `real_cwd`
    ///   immediately denies.
    /// - If `real_cwd` cannot be resolved (dangling symlink / missing directory), fails closed.
    /// - Trust inheritance from `repo_root` is blocked unless both lexical `cwd` lies within
    ///   lexical `repo_root` AND canonical `real_cwd` lies within canonical `real_repo_root`.
    pub fn evaluate_resolved(
        &self,
        cwd: &Path,
        repo_root: Option<&Path>,
        resolved: ResolvedTrustPaths<'_>,
        context: ProjectTrustContext,
    ) -> ProjectTrustVerdict {
        self.evaluate_inner(cwd, repo_root, Some(resolved), context)
    }

    /// Symlink-aware trust evaluation that canonicalizes `cwd` and `repo_root` via `easyhub_fsio`.
    pub fn evaluate_with_proof<P: ReadProof>(&self, proof: &P, cwd: &Path, repo_root: Option<&Path>, context: ProjectTrustContext) -> ProjectTrustVerdict {
        let real_cwd = canonicalize_plain(proof, cwd);
        let real_repo_root = repo_root.and_then(|root| canonicalize_plain(proof, root));
        self.evaluate_resolved(cwd, repo_root, ResolvedTrustPaths { real_cwd: real_cwd.as_deref(), real_repo_root: real_repo_root.as_deref() }, context)
    }

    /// Returns `true` if `path` or any ancestor up to the filesystem root is explicitly marked
    /// [`ProjectTrustDecision::Never`].
    pub fn has_ancestor_never_path(&self, path: &Path) -> bool {
        normalize_absolute_path(path).is_some_and(|norm| self.has_ancestor_never(&norm))
    }

    fn has_ancestor_never(&self, norm_dir: &Path) -> bool {
        let mut cursor = Some(norm_dir);
        for _ in 0..MAX_ANCESTOR_WALK {
            let Some(dir) = cursor else { break };
            if self.combined_decision(&key_from_normalized(dir)) == Some(ProjectTrustDecision::Never) {
                return true;
            }
            cursor = dir.parent();
        }
        false
    }

    fn decision_in_scope(&self, norm_dir: &Path, scope_root_key: Option<&str>) -> Option<ProjectTrustDecision> {
        let mut cursor = Some(norm_dir);
        for _ in 0..MAX_ANCESTOR_WALK {
            let Some(dir) = cursor else { break };
            let key = key_from_normalized(dir);
            if let Some(decision) = self.combined_decision(&key) {
                return Some(decision);
            }
            match scope_root_key {
                Some(rk) if key != rk => cursor = dir.parent(),
                _ => break,
            }
        }
        None
    }

    fn evaluate_inner(
        &self,
        cwd: &Path,
        repo_root: Option<&Path>,
        resolved: Option<ResolvedTrustPaths<'_>>,
        context: ProjectTrustContext,
    ) -> ProjectTrustVerdict {
        let Some(norm_cwd) = normalize_absolute_path(cwd) else {
            return verdict_for(ProjectTrustDecision::Ask, context);
        };
        let norm_real_cwd = resolved.and_then(|r| r.real_cwd).and_then(normalize_absolute_path);

        // 1. Any explicit Never on any ancestor of either lexical or canonical cwd denies immediately.
        if self.has_ancestor_never(&norm_cwd) || norm_real_cwd.as_deref().is_some_and(|rc| self.has_ancestor_never(rc)) {
            return ProjectTrustVerdict::Deny;
        }

        // 2. When filesystem resolution was requested, an unresolvable/dangling cwd fails closed.
        if resolved.is_some() && norm_real_cwd.is_none() {
            return verdict_for(ProjectTrustDecision::Ask, context);
        }

        let lex_cwd_key = key_from_normalized(&norm_cwd);
        let lex_repo_key =
            repo_root.and_then(normalize_absolute_path).map(|root| key_from_normalized(&root)).filter(|rk| key_is_same_or_descendant(&lex_cwd_key, rk));

        let decision = if let Some(res) = resolved {
            let real_cwd_ref = norm_real_cwd.as_deref().expect("checked non-None above");
            let real_cwd_key = key_from_normalized(real_cwd_ref);
            let real_repo_key = res
                .real_repo_root
                .and_then(normalize_absolute_path)
                .map(|root| key_from_normalized(&root))
                .filter(|rk| key_is_same_or_descendant(&real_cwd_key, rk));

            // Block repo_root inheritance unless BOTH lexical and canonical cwd stay inside repo_root.
            let inheritance_valid = lex_repo_key.is_some() && real_repo_key.is_some();
            let lex_scope = if inheritance_valid { lex_repo_key.as_deref() } else { None };
            let real_scope = if inheritance_valid { real_repo_key.as_deref() } else { None };

            let lex_decision = self.decision_in_scope(&norm_cwd, lex_scope);
            let real_decision = self.decision_in_scope(real_cwd_ref, real_scope);
            match (lex_decision, real_decision) {
                (Some(ProjectTrustDecision::Never), _) | (_, Some(ProjectTrustDecision::Never)) => ProjectTrustDecision::Never,
                (Some(ProjectTrustDecision::Ask), _) | (_, Some(ProjectTrustDecision::Ask)) => ProjectTrustDecision::Ask,
                (Some(ProjectTrustDecision::Always), _) | (_, Some(ProjectTrustDecision::Always)) => ProjectTrustDecision::Always,
                (None, None) => ProjectTrustDecision::Ask,
            }
        } else {
            self.decision_in_scope(&norm_cwd, lex_repo_key.as_deref()).unwrap_or(ProjectTrustDecision::Ask)
        };

        verdict_for(decision, context)
    }

    /// Returns all normalized project keys whose effective decision is [`ProjectTrustDecision::Always`]
    /// and that are not blocked by any canonical override or ancestor `Never`.
    pub fn trusted_keys(&self) -> HashSet<String> {
        self.decisions
            .iter()
            .filter(|(k, v)| {
                **v == ProjectTrustDecision::Always
                    && self.combined_decision(k) == Some(ProjectTrustDecision::Always)
                    && !self.has_ancestor_never(Path::new(k.as_str()))
            })
            .map(|(k, _)| k.clone())
            .collect()
    }
}

/// Reads project trust configuration from `config.json` and `settings.json` inside `data_dir`.
/// Malformed or oversized files fail closed (contribute nothing, keeping projects untrusted).
pub fn read_project_trust<P: ReadProof>(proof: &P, data_dir: &Path) -> ProjectTrustStore {
    let mut store = ProjectTrustStore::new();
    for name in ["config.json", "settings.json"] {
        let path = data_dir.join(name);
        let Ok(meta) = easyhub_fsio::metadata(proof, &path) else { continue };
        if meta.len() > MAX_TRUST_CONFIG_BYTES as u64 {
            continue;
        }
        let Ok(text) = easyhub_fsio::read_to_string(proof, &path) else { continue };
        if text.len() > MAX_TRUST_CONFIG_BYTES {
            continue;
        }
        let Ok(parsed) = serde_json::from_str::<Value>(&text) else { continue };
        store.merge_json(&parsed);
    }
    store.resolve_canonical_aliases(proof);
    store
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn ask_always_never_model_fails_closed_when_headless() {
        let mut store = ProjectTrustStore::new();
        store.merge_json(&json!({
            "trustedProjects": ["/repo/trusted"],
            "projectTrust": {
                "/repo/denied": "never",
                "/repo/prompt": "ask"
            }
        }));

        assert_eq!(store.evaluate(Path::new("/repo/trusted"), ProjectTrustContext::HEADLESS), ProjectTrustVerdict::Allow);
        assert_eq!(store.evaluate(Path::new("/repo/trusted"), ProjectTrustContext::INTERACTIVE), ProjectTrustVerdict::Allow);

        assert_eq!(store.evaluate(Path::new("/repo/denied"), ProjectTrustContext::HEADLESS), ProjectTrustVerdict::Deny);
        assert_eq!(store.evaluate(Path::new("/repo/denied"), ProjectTrustContext::INTERACTIVE), ProjectTrustVerdict::Deny);

        // Ask -> PromptRequired interactively, Deny fail-closed in headless mode.
        assert_eq!(store.evaluate(Path::new("/repo/prompt"), ProjectTrustContext::INTERACTIVE), ProjectTrustVerdict::PromptRequired);
        assert_eq!(store.evaluate(Path::new("/repo/prompt"), ProjectTrustContext::HEADLESS), ProjectTrustVerdict::Deny);

        // Unknown repo defaults to Ask -> Deny in headless mode.
        assert_eq!(store.evaluate(Path::new("/repo/unknown"), ProjectTrustContext::INTERACTIVE), ProjectTrustVerdict::PromptRequired);
        assert_eq!(store.evaluate(Path::new("/repo/unknown"), ProjectTrustContext::HEADLESS), ProjectTrustVerdict::Deny);
    }

    #[test]
    fn never_overrides_legacy_trusted_projects_fail_closed() {
        let mut store = ProjectTrustStore::new();
        store.merge_json(&json!({
            "trustedProjects": ["/repo/conflict"],
            "projectTrust": { "/repo/conflict": "never" }
        }));
        assert_eq!(store.decision_for(Path::new("/repo/conflict")), ProjectTrustDecision::Never);
        assert!(store.trusted_keys().is_empty());
    }

    #[test]
    fn subdir_inherits_trusted_repo_root_unless_explicitly_denied() {
        let mut store = ProjectTrustStore::new();
        store.merge_json(&json!({
            "trustedProjects": ["/work/repo"],
            "projectTrust": { "/work/repo/untrusted_sub": "never" }
        }));
        assert_eq!(
            store.evaluate_with_repo_root(Path::new("/work/repo/crates/a"), Some(Path::new("/work/repo")), ProjectTrustContext::HEADLESS),
            ProjectTrustVerdict::Allow
        );
        assert_eq!(
            store.evaluate_with_repo_root(Path::new("/work/repo/untrusted_sub"), Some(Path::new("/work/repo")), ProjectTrustContext::HEADLESS),
            ProjectTrustVerdict::Deny
        );
        // Unrelated sibling repo must never match via prefix collision ("/work/repo2" != "/work/repo").
        assert_eq!(
            store.evaluate_with_repo_root(Path::new("/work/repo2"), Some(Path::new("/work/repo")), ProjectTrustContext::HEADLESS),
            ProjectTrustVerdict::Deny
        );
        // Lexical `..` traversal escaping repo root must never inherit trust from repo root.
        assert_eq!(
            store.evaluate_with_repo_root(Path::new("/work/repo/../evil"), Some(Path::new("/work/repo")), ProjectTrustContext::HEADLESS),
            ProjectTrustVerdict::Deny
        );
        // Descendant of an explicitly denied intermediate directory must also be denied.
        assert_eq!(
            store.evaluate_with_repo_root(Path::new("/work/repo/untrusted_sub/deep/child"), Some(Path::new("/work/repo")), ProjectTrustContext::HEADLESS),
            ProjectTrustVerdict::Deny
        );
    }

    #[test]
    fn explicit_ask_is_not_upgraded_by_other_files_legacy_trusted_projects() {
        let mut store = ProjectTrustStore::new();
        // Order A: explicit Ask first (config.json), legacy Always second (settings.json).
        store.merge_json(&json!({ "projectTrust": { "/repo/a": "ask" } }));
        store.merge_json(&json!({ "trustedProjects": ["/repo/a"] }));
        assert_eq!(store.decision_for(Path::new("/repo/a")), ProjectTrustDecision::Ask);
        assert_eq!(store.evaluate(Path::new("/repo/a"), ProjectTrustContext::HEADLESS), ProjectTrustVerdict::Deny);

        // Order B: legacy Always first, explicit Ask second -> identical fail-closed result.
        let mut store_rev = ProjectTrustStore::new();
        store_rev.merge_json(&json!({ "trustedProjects": ["/repo/a"] }));
        store_rev.merge_json(&json!({ "projectTrust": { "/repo/a": "ask" } }));
        assert_eq!(store_rev.decision_for(Path::new("/repo/a")), ProjectTrustDecision::Ask);
    }

    #[test]
    fn never_override_still_applies_to_existing_entry_at_max_trust_entries() {
        let mut store = ProjectTrustStore::new();
        let list: Vec<String> = (0..MAX_TRUST_ENTRIES).map(|i| format!("/repo/p{i}")).collect();
        store.merge_json(&json!({
            "trustedProjects": list,
            "projectTrust": {
                "/repo/p0": "never",
                "/repo": "never"
            }
        }));
        assert_eq!(store.decision_for(Path::new("/repo/p0")), ProjectTrustDecision::Never);
        assert_eq!(store.decision_for(Path::new("/repo")), ProjectTrustDecision::Never);
        // Ancestor `Never` added after MAX_TRUST_ENTRIES must never be dropped and must block descendants.
        assert_eq!(store.evaluate(Path::new("/repo/p1"), ProjectTrustContext::HEADLESS), ProjectTrustVerdict::Deny);
        assert!(store.trusted_keys().is_empty(), "ancestor Never must filter out all descendant keys");
        store.set_decision(Path::new("/repo/p1"), ProjectTrustDecision::Never);
        assert_eq!(store.decision_for(Path::new("/repo/p1")), ProjectTrustDecision::Never);
    }

    #[test]
    fn posix_root_repo_root_matches_descendants_without_double_slash() {
        assert!(key_is_same_or_descendant("/work/repo", "/"));
        assert!(key_is_same_or_descendant("/", "/"));
        assert!(!key_is_same_or_descendant("/work/repo2", "/work/repo"));

        let mut store = ProjectTrustStore::new();
        store.set_decision(Path::new("/"), ProjectTrustDecision::Always);
        assert_eq!(store.evaluate_with_repo_root(Path::new("/work/repo"), Some(Path::new("/")), ProjectTrustContext::HEADLESS), ProjectTrustVerdict::Allow);
    }

    #[test]
    fn ancestor_never_blocks_descendant_always_with_or_without_repo_root() {
        let mut store = ProjectTrustStore::new();
        store.merge_json(&json!({
            "projectTrust": {
                "/work/repo": "never",
                "/work/repo/sub": "always"
            }
        }));
        // Without repo_root (e.g. direct evaluate or non-git folder).
        assert_eq!(store.evaluate(Path::new("/work/repo/sub"), ProjectTrustContext::HEADLESS), ProjectTrustVerdict::Deny);
        assert_eq!(store.evaluate(Path::new("/work/repo/sub"), ProjectTrustContext::INTERACTIVE), ProjectTrustVerdict::Deny);
        assert_eq!(store.evaluate_with_repo_root(Path::new("/work/repo/sub"), None, ProjectTrustContext::HEADLESS), ProjectTrustVerdict::Deny);
        // With repo_root at /work/repo or even a nested repo at /work/repo/sub.
        assert_eq!(
            store.evaluate_with_repo_root(Path::new("/work/repo/sub"), Some(Path::new("/work/repo")), ProjectTrustContext::HEADLESS),
            ProjectTrustVerdict::Deny
        );
        assert_eq!(
            store.evaluate_with_repo_root(Path::new("/work/repo/sub/deep"), Some(Path::new("/work/repo/sub")), ProjectTrustContext::HEADLESS),
            ProjectTrustVerdict::Deny
        );
    }

    #[test]
    fn strips_windows_verbatim_prefixes() {
        assert_eq!(strip_verbatim_prefix(Path::new(r"\\?\C:\work\repo")), PathBuf::from(r"C:\work\repo"));
        assert_eq!(strip_verbatim_prefix(Path::new(r"\\?\UNC\server\share\repo")), PathBuf::from(r"\\server\share\repo"));
        assert_eq!(strip_verbatim_prefix(Path::new(r"\\?\unc\server\share\repo")), PathBuf::from(r"\\server\share\repo"));
        assert_eq!(strip_verbatim_prefix(Path::new(r"\\?\Volume{1}\repo")), PathBuf::from(r"\\?\Volume{1}\repo"));
        assert_eq!(strip_verbatim_prefix(Path::new("/work/repo")), PathBuf::from("/work/repo"));
    }

    #[test]
    fn resolved_evaluation_blocks_symlink_escape_and_never_aliases_while_allowing_macos_tmp_alias() {
        let mut store = ProjectTrustStore::new();
        store.merge_json(&json!({
            "trustedProjects": ["/work/trusted", "/private/tmp/repo"],
            "projectTrust": {
                "/work/evil": "never",
                "/work/denied_link": "never"
            }
        }));

        // 1. Symlink subdir escaping trusted repo to unregistered /work/other must NOT inherit trust.
        assert_eq!(
            store.evaluate_resolved(
                Path::new("/work/trusted/sub"),
                Some(Path::new("/work/trusted")),
                ResolvedTrustPaths { real_cwd: Some(Path::new("/work/other")), real_repo_root: Some(Path::new("/work/trusted")) },
                ProjectTrustContext::HEADLESS,
            ),
            ProjectTrustVerdict::Deny
        );
        assert_eq!(
            store.evaluate_resolved(
                Path::new("/work/trusted/sub"),
                Some(Path::new("/work/trusted")),
                ResolvedTrustPaths { real_cwd: Some(Path::new("/work/other")), real_repo_root: Some(Path::new("/work/trusted")) },
                ProjectTrustContext::INTERACTIVE,
            ),
            ProjectTrustVerdict::PromptRequired
        );

        // 2. Symlink subdir pointing to explicitly Never /work/evil denies even interactively.
        assert_eq!(
            store.evaluate_resolved(
                Path::new("/work/trusted/sub"),
                Some(Path::new("/work/trusted")),
                ResolvedTrustPaths { real_cwd: Some(Path::new("/work/evil")), real_repo_root: Some(Path::new("/work/trusted")) },
                ProjectTrustContext::INTERACTIVE,
            ),
            ProjectTrustVerdict::Deny
        );

        // 3. Lexical Never symlink pointing to trusted real dir still denies fail-closed.
        assert_eq!(
            store.evaluate_resolved(
                Path::new("/work/denied_link"),
                None,
                ResolvedTrustPaths { real_cwd: Some(Path::new("/work/trusted")), real_repo_root: None },
                ProjectTrustContext::INTERACTIVE,
            ),
            ProjectTrustVerdict::Deny
        );

        // 4. Dangling/unresolvable real_cwd fails closed even under a trusted repo_root.
        assert_eq!(
            store.evaluate_resolved(
                Path::new("/work/trusted/dangling"),
                Some(Path::new("/work/trusted")),
                ResolvedTrustPaths { real_cwd: None, real_repo_root: Some(Path::new("/work/trusted")) },
                ProjectTrustContext::HEADLESS,
            ),
            ProjectTrustVerdict::Deny
        );

        // 5. Legitimate symlinked ancestor (/tmp -> /private/tmp) where real_cwd stays inside real_repo_root is allowed.
        assert_eq!(
            store.evaluate_resolved(
                Path::new("/tmp/repo/crates/a"),
                Some(Path::new("/tmp/repo")),
                ResolvedTrustPaths { real_cwd: Some(Path::new("/private/tmp/repo/crates/a")), real_repo_root: Some(Path::new("/private/tmp/repo")) },
                ProjectTrustContext::HEADLESS,
            ),
            ProjectTrustVerdict::Allow
        );
    }

    #[cfg(unix)]
    #[test]
    fn read_project_trust_canonicalizes_aliases_and_blocks_real_symlink_escapes() {
        let base = easyhub_testkit::target_tmpdir().join(format!("project-trust-symlink-{}", std::process::id()));
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = easyhub_fsio::remove_dir_all(&easyhub_fsio::Unlaned, &self.0);
            }
        }
        let _ = easyhub_fsio::remove_dir_all(&easyhub_fsio::Unlaned, &base);
        easyhub_fsio::create_dir_all(&easyhub_fsio::Unlaned, &base).unwrap();
        let _cleanup = Cleanup(base.clone());

        let data = base.join("data");
        let real_root = base.join("real");
        let alias_root = base.join("alias");
        let trusted = real_root.join("trusted");
        let evil = real_root.join("evil");
        easyhub_fsio::create_dir_all(&easyhub_fsio::Unlaned, &data).unwrap();
        easyhub_fsio::create_dir_all(&easyhub_fsio::Unlaned, trusted.join(".git")).unwrap();
        easyhub_fsio::create_dir_all(&easyhub_fsio::Unlaned, trusted.join("inner")).unwrap();
        easyhub_fsio::create_dir_all(&easyhub_fsio::Unlaned, &evil).unwrap();
        easyhub_fsio::symlink_dir(&easyhub_fsio::Unlaned, &real_root, &alias_root).unwrap();
        easyhub_fsio::symlink_dir(&easyhub_fsio::Unlaned, &evil, trusted.join("escape_sub")).unwrap();

        // Configure trusted via the symlink alias (analogous to macOS /tmp/trusted) and evil via alias as never.
        easyhub_fsio::write(
            &easyhub_fsio::Unlaned,
            data.join("config.json"),
            json!({
                "trustedProjects": [alias_root.join("trusted").to_string_lossy()],
                "projectTrust": { alias_root.join("evil").to_string_lossy().as_ref(): "never" }
            })
            .to_string(),
        )
        .unwrap();

        let store = read_project_trust(&easyhub_fsio::Unlaned, &data);
        // Real path matches canonical alias of trusted project.
        assert_eq!(
            store.evaluate_with_proof(&easyhub_fsio::Unlaned, &trusted.join("inner"), Some(&trusted), ProjectTrustContext::HEADLESS),
            ProjectTrustVerdict::Allow
        );
        // Symlink alias path also works when staying inside repo.
        assert_eq!(
            store.evaluate_with_proof(
                &easyhub_fsio::Unlaned,
                &alias_root.join("trusted/inner"),
                Some(&alias_root.join("trusted")),
                ProjectTrustContext::HEADLESS
            ),
            ProjectTrustVerdict::Allow
        );
        // Symlink subdir escaping trusted repo into evil is denied even interactively.
        assert_eq!(
            store.evaluate_with_proof(&easyhub_fsio::Unlaned, &trusted.join("escape_sub"), Some(&trusted), ProjectTrustContext::INTERACTIVE),
            ProjectTrustVerdict::Deny
        );

        // Canonical Never on real path or canonical ancestor must propagate back to lexical aliases
        // so lexical `decision_for`, `evaluate`, and `trusted_keys()` also fail closed.
        let denied_real = real_root.join("denied_target");
        let denied_child = denied_real.join("child");
        easyhub_fsio::create_dir_all(&easyhub_fsio::Unlaned, &denied_child).unwrap();
        let data2 = base.join("data2");
        easyhub_fsio::create_dir_all(&easyhub_fsio::Unlaned, &data2).unwrap();
        easyhub_fsio::write(
            &easyhub_fsio::Unlaned,
            data2.join("config.json"),
            json!({
                "trustedProjects": [
                    alias_root.join("denied_target").to_string_lossy(),
                    alias_root.join("denied_target/child").to_string_lossy()
                ],
                "projectTrust": {
                    denied_real.to_string_lossy().as_ref(): "never"
                }
            })
            .to_string(),
        )
        .unwrap();
        let store2 = read_project_trust(&easyhub_fsio::Unlaned, &data2);
        assert_eq!(store2.decision_for(&alias_root.join("denied_target")), ProjectTrustDecision::Never);
        assert_eq!(store2.decision_for(&alias_root.join("denied_target/child")), ProjectTrustDecision::Never);
        assert_eq!(store2.evaluate(&alias_root.join("denied_target"), ProjectTrustContext::HEADLESS), ProjectTrustVerdict::Deny);
        assert!(store2.trusted_keys().is_empty(), "canonical Never must remove aliased keys from trusted_keys");
    }
}
