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

/// Lexically normalizes an absolute path by collapsing `.` and `..` components without
/// touching the filesystem.
fn normalize_absolute_path(path: &Path) -> Option<PathBuf> {
    let absolute = std::path::absolute(path).ok()?;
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

/// Normalizes a project directory path into a canonical lookup key.
/// Collapses `.` and `..` components, strips trailing path separators (preserving filesystem roots),
/// and folds case on Windows.
pub fn normalize_project_key(path: &Path) -> Option<String> {
    normalize_absolute_path(path).map(|p| key_from_normalized(&p))
}

/// In-memory map of normalized project path -> [`ProjectTrustDecision`].
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct ProjectTrustStore {
    decisions: HashMap<String, ProjectTrustDecision>,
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
        self.merge_key(key, decision);
    }

    fn merge_key(&mut self, key: String, decision: ProjectTrustDecision) {
        if let Some(existing) = self.decisions.get_mut(&key) {
            // Commutative fail-closed precedence: Never > Ask > Always.
            *existing = match (*existing, decision) {
                (ProjectTrustDecision::Never, _) | (_, ProjectTrustDecision::Never) => ProjectTrustDecision::Never,
                (ProjectTrustDecision::Ask, _) | (_, ProjectTrustDecision::Ask) => ProjectTrustDecision::Ask,
                (ProjectTrustDecision::Always, ProjectTrustDecision::Always) => ProjectTrustDecision::Always,
            };
        } else if self.decisions.len() < MAX_TRUST_ENTRIES {
            self.decisions.insert(key, decision);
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
                    self.merge_key(key, ProjectTrustDecision::Always);
                }
            } else if let Some(obj) = item.as_object() {
                let raw_path = obj.get("path").and_then(Value::as_str).map(js_trim).unwrap_or_default();
                let decision = obj.get("decision").and_then(Value::as_str).and_then(ProjectTrustDecision::parse);
                if !raw_path.is_empty()
                    && let Some(decision) = decision
                    && let Some(key) = normalize_project_key(Path::new(raw_path))
                {
                    self.merge_key(key, decision);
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
                    self.merge_key(key, decision);
                }
            }
        }
    }

    /// Stored decision for `project_dir`, defaulting to [`ProjectTrustDecision::Ask`].
    pub fn decision_for(&self, project_dir: &Path) -> ProjectTrustDecision {
        normalize_project_key(project_dir).and_then(|key| self.decisions.get(&key).copied()).unwrap_or(ProjectTrustDecision::Ask)
    }

    /// Evaluates trust for `project_dir` under `context`.
    /// When `context.headless` is `true`, `Ask` resolves fail-closed to `Deny`.
    pub fn evaluate(&self, project_dir: &Path, context: ProjectTrustContext) -> ProjectTrustVerdict {
        match self.decision_for(project_dir) {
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

    /// Evaluates trust for a directory inside an optional git repository root.
    /// Walks lexically normalized ancestors from `cwd` up to `repo_root` (inclusive):
    /// - Any explicit `Never` along `cwd..=repo_root` immediately denies (fail-closed).
    /// - Otherwise the most specific explicit decision (`Ask` or `Always`) applies.
    pub fn evaluate_with_repo_root(&self, cwd: &Path, repo_root: Option<&Path>, context: ProjectTrustContext) -> ProjectTrustVerdict {
        let Some(norm_cwd) = normalize_absolute_path(cwd) else {
            return if context.headless { ProjectTrustVerdict::Deny } else { ProjectTrustVerdict::PromptRequired };
        };
        let cwd_key = key_from_normalized(&norm_cwd);
        let root_key = repo_root
            .and_then(normalize_absolute_path)
            .map(|root| key_from_normalized(&root))
            .filter(|rk| cwd_key == *rk || cwd_key.starts_with(&format!("{rk}/")) || cwd_key.starts_with(&format!("{rk}\\")));

        let mut nearest: Option<ProjectTrustDecision> = None;
        let mut cursor = Some(norm_cwd.as_path());
        while let Some(dir) = cursor {
            let key = key_from_normalized(dir);
            if let Some(decision) = self.decisions.get(&key).copied() {
                if decision == ProjectTrustDecision::Never {
                    return ProjectTrustVerdict::Deny;
                }
                nearest.get_or_insert(decision);
            }
            match root_key.as_deref() {
                Some(rk) if key != rk => cursor = dir.parent(),
                _ => break,
            }
        }

        match nearest.unwrap_or(ProjectTrustDecision::Ask) {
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

    /// Returns all normalized project keys whose decision is [`ProjectTrustDecision::Always`].
    pub fn trusted_keys(&self) -> HashSet<String> {
        self.decisions.iter().filter(|(_, v)| **v == ProjectTrustDecision::Always).map(|(k, _)| k.clone()).collect()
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
            "projectTrust": { "/repo/p0": "never" }
        }));
        assert_eq!(store.decision_for(Path::new("/repo/p0")), ProjectTrustDecision::Never);
        store.set_decision(Path::new("/repo/p1"), ProjectTrustDecision::Never);
        assert_eq!(store.decision_for(Path::new("/repo/p1")), ProjectTrustDecision::Never);
    }
}
