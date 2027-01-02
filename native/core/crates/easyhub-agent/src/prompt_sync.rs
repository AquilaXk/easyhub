//! Dynamic prompt/instruction change tracking, skill-list ownership filtering, GPT loading-tool
//! name consistency, shipped rule tier ordering, and tool/notice section deduplication.

use std::collections::{BTreeMap, HashSet};

use serde_json::Value;
use sha2::{Digest, Sha256};

/// Observed state of an instruction file on disk.
///
/// Crucially, an `Unreadable` file (permission denied / transient I/O error) is distinguished
/// from `Deleted` so unreadable files are NEVER reported as deleted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstructionFileState {
    Present(String),
    Empty,
    Deleted,
    Unreadable(String),
}

/// Emitted change delta for a dynamic prompt environment item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PromptChangeDelta {
    InstructionUpdated { path: String, content: String },
    InstructionEmptied { path: String },
    InstructionDeleted { path: String },
    FolderAdded(String),
    WorkflowChanged(String),
    ModeChanged(String),
}

/// Tracks dynamic prompt state across turns, rewind, fork, and compaction so edits, empties,
/// true deletions, new folders, workflows, and modes are reflected accurately and emitted ONCE.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DynamicPromptTracker {
    instruction_digests: BTreeMap<String, Option<String>>,
    folders: HashSet<String>,
    workflow: Option<String>,
    mode: Option<String>,
    emitted_keys: HashSet<String>,
}

impl DynamicPromptTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reconciles instruction files against the previously observed snapshot.
    /// - `Present`: emits `InstructionUpdated` once when content digest changes.
    /// - `Empty`: emits `InstructionEmptied` once when previously non-empty.
    /// - `Deleted`: emits `InstructionDeleted` once when previously known.
    /// - `Unreadable`: emits NOTHING and preserves prior tracked entry (never reported as deleted).
    pub fn reconcile_instructions(&mut self, observed: &[(&str, InstructionFileState)]) -> Vec<PromptChangeDelta> {
        let mut deltas = Vec::new();
        for (path, state) in observed {
            let key_path = (*path).to_owned();
            match state {
                InstructionFileState::Unreadable(_) => {
                    // Never report an unreadable file as deleted; preserve prior known state.
                }
                InstructionFileState::Present(content) => {
                    let digest = sha256_hex(content);
                    let prev = self.instruction_digests.get(&key_path).and_then(|v| v.as_deref());
                    if prev != Some(digest.as_str()) {
                        let emit_key = format!("inst:present:{key_path}:{digest}");
                        self.instruction_digests.insert(key_path.clone(), Some(digest));
                        if self.emitted_keys.insert(emit_key) {
                            deltas.push(PromptChangeDelta::InstructionUpdated { path: key_path, content: content.clone() });
                        }
                    }
                }
                InstructionFileState::Empty => {
                    let was_non_empty = self.instruction_digests.get(&key_path).is_some_and(Option::is_some);
                    if was_non_empty {
                        self.instruction_digests.insert(key_path.clone(), None);
                        let emit_key = format!("inst:empty:{key_path}");
                        if self.emitted_keys.insert(emit_key) {
                            deltas.push(PromptChangeDelta::InstructionEmptied { path: key_path });
                        }
                    }
                }
                InstructionFileState::Deleted => {
                    if self.instruction_digests.remove(&key_path).is_some() {
                        let emit_key = format!("inst:deleted:{key_path}");
                        if self.emitted_keys.insert(emit_key) {
                            deltas.push(PromptChangeDelta::InstructionDeleted { path: key_path });
                        }
                    }
                }
            }
        }
        deltas
    }

    /// Reconciles newly added folders, workflow changes, and orchestration mode changes once.
    pub fn reconcile_environment(&mut self, folders: &[String], workflow: Option<&str>, mode: Option<&str>) -> Vec<PromptChangeDelta> {
        let mut deltas = Vec::new();
        for folder in folders {
            let clean = folder.trim();
            if !clean.is_empty() && self.folders.insert(clean.to_owned()) {
                let key = format!("folder:{clean}");
                if self.emitted_keys.insert(key) {
                    deltas.push(PromptChangeDelta::FolderAdded(clean.to_owned()));
                }
            }
        }
        if let Some(wf) = workflow.map(str::trim).filter(|s| !s.is_empty())
            && self.workflow.as_deref() != Some(wf)
        {
            self.workflow = Some(wf.to_owned());
            let key = format!("workflow:{wf}");
            if self.emitted_keys.insert(key) {
                deltas.push(PromptChangeDelta::WorkflowChanged(wf.to_owned()));
            }
        }
        if let Some(m) = mode.map(str::trim).filter(|s| !s.is_empty())
            && self.mode.as_deref() != Some(m)
        {
            self.mode = Some(m.to_owned());
            let key = format!("mode:{m}");
            if self.emitted_keys.insert(key) {
                deltas.push(PromptChangeDelta::ModeChanged(m.to_owned()));
            }
        }
        deltas
    }

    /// Resets emitted-once markers after a rewind, fork, or compaction rebuild so current
    /// environment state can be accurately re-established if the rebuilt prompt needs it.
    pub fn reset_after_boundary(&mut self) {
        self.emitted_keys.clear();
    }
}

fn sha256_hex(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

/// Skill descriptor paired with the tool names required for it to be usable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnedSkill {
    pub name: String,
    pub required_tools: Vec<String>,
}

/// Filters the visible skill list so it strictly follows active tool ownership:
/// a skill with `required_tools` appears only if every required tool is owned/active.
pub fn filter_skills_for_tool_ownership(skills: &[OwnedSkill], active_tools: &HashSet<String>) -> Vec<OwnedSkill> {
    skills.iter().filter(|skill| skill.required_tools.iter().all(|req| active_tools.contains(req))).cloned().collect()
}

/// Canonical loading-tool name used consistently across all GPT provider routes (`openai`,
/// `openai-oauth`, `openai-chat`, `azure-openai`, `codex`) so switching between GPT routes never
/// breaks tool-name continuity.
pub const CANONICAL_GPT_LOADING_TOOL: &str = "Skill";

/// Returns `true` if `provider` is a GPT-family route.
pub fn is_gpt_route(provider: &str) -> bool {
    let lower = provider.trim().to_ascii_lowercase();
    matches!(lower.as_str(), "openai" | "openai-oauth" | "openai-chat" | "azure-openai" | "codex")
}

/// Resolves the canonical skill/deferred-tool loading name when switching from `from_provider` to
/// `to_provider`: keeps the loading-tool name consistent across GPT route switches.
pub fn sync_gpt_loading_tool_name(from_provider: &str, to_provider: &str, current_name: &str) -> String {
    if is_gpt_route(from_provider) && is_gpt_route(to_provider) {
        return CANONICAL_GPT_LOADING_TOOL.to_owned();
    }
    if is_gpt_route(to_provider) && matches!(current_name, "skill_view" | "Skill" | "load_skill" | "") {
        return CANONICAL_GPT_LOADING_TOOL.to_owned();
    }
    if current_name.trim().is_empty() { CANONICAL_GPT_LOADING_TOOL.to_owned() } else { current_name.trim().to_owned() }
}

/// Shipped rule ordering tiers:
/// 1. `IdentityAndWorkflow` first
/// 2. `OutcomeDeciding` rules second
/// 3. `MethodAndReference` third
/// 4. `UserAdditions` last
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RuleTier {
    IdentityAndWorkflow = 0,
    OutcomeDeciding = 1,
    MethodAndReference = 2,
    UserAdditions = 3,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PromptRuleSection {
    pub id: String,
    pub tier: RuleTier,
    pub body: String,
}

/// Orders shipped prompt rules strictly by tier while preserving relative order within each tier
/// and deduplicating identical section IDs (latest wins).
pub fn order_shipped_rules(sections: &[PromptRuleSection]) -> Vec<PromptRuleSection> {
    let mut deduped: Vec<PromptRuleSection> = Vec::new();
    for section in sections {
        deduped.retain(|existing| existing.id != section.id);
        deduped.push(section.clone());
    }
    deduped.sort_by_key(|section| section.tier);
    deduped
}

/// Deduplicates assembled tool definitions by tool `name`, keeping the latest definition while
/// preserving first-seen slot order for prompt prefix stability.
pub fn dedup_tool_definitions(tools: Vec<Value>) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    let mut index_by_name: BTreeMap<String, usize> = BTreeMap::new();
    for tool in tools {
        let name = tool.get("name").or_else(|| tool.pointer("/function/name")).and_then(Value::as_str).map(str::trim).unwrap_or_default().to_owned();
        if name.is_empty() {
            out.push(tool);
            continue;
        }
        if let Some(&idx) = index_by_name.get(&name) {
            out[idx] = tool;
        } else {
            index_by_name.insert(name, out.len());
            out.push(tool);
        }
    }
    out
}

/// Deduplicates notice section strings preserving first-seen order.
pub fn read_notice_sections_dedup(sections: &[&str]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for section in sections {
        let trimmed = section.trim();
        if !trimmed.is_empty() && seen.insert(trimmed.to_owned()) {
            out.push(trimmed.to_owned());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn dynamic_instructions_never_report_unreadable_as_deleted_and_emit_once() {
        let mut tracker = DynamicPromptTracker::new();
        let d1 = tracker.reconcile_instructions(&[("AGENTS.md", InstructionFileState::Present("v1".into()))]);
        assert_eq!(d1.len(), 1);
        assert!(tracker.reconcile_instructions(&[("AGENTS.md", InstructionFileState::Present("v1".into()))]).is_empty());

        // Unreadable file MUST NOT be reported as deleted.
        let unreadable = tracker.reconcile_instructions(&[("AGENTS.md", InstructionFileState::Unreadable("EACCES".into()))]);
        assert!(unreadable.is_empty());

        // Emptied file emits InstructionEmptied once.
        let emptied = tracker.reconcile_instructions(&[("AGENTS.md", InstructionFileState::Empty)]);
        assert_eq!(emptied, vec![PromptChangeDelta::InstructionEmptied { path: "AGENTS.md".into() }]);

        // True deletion emits InstructionDeleted once.
        let deleted = tracker.reconcile_instructions(&[("AGENTS.md", InstructionFileState::Deleted)]);
        assert_eq!(deleted, vec![PromptChangeDelta::InstructionDeleted { path: "AGENTS.md".into() }]);
        assert!(tracker.reconcile_instructions(&[("AGENTS.md", InstructionFileState::Deleted)]).is_empty());

        // Environment changes emit once; reset_after_boundary clears emitted set.
        let env = tracker.reconcile_environment(&["/repo/docs".into()], Some("review"), Some("autonomous"));
        assert_eq!(env.len(), 3);
        assert!(tracker.reconcile_environment(&["/repo/docs".into()], Some("review"), Some("autonomous")).is_empty());
        tracker.reset_after_boundary();
        let env2 = tracker.reconcile_environment(&["/repo/extra".into()], Some("plan"), Some("guided"));
        assert_eq!(env2.len(), 3);
    }

    #[test]
    fn skills_follow_tool_ownership_gpt_tool_name_stays_synced_and_rules_order_correctly() {
        let skills = vec![
            OwnedSkill { name: "browser-qa".into(), required_tools: vec!["browser".into()] },
            OwnedSkill { name: "git-flow".into(), required_tools: vec!["shell".into()] },
        ];
        let active: HashSet<String> = ["shell".to_owned()].into_iter().collect();
        let visible = filter_skills_for_tool_ownership(&skills, &active);
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].name, "git-flow");

        assert_eq!(sync_gpt_loading_tool_name("openai", "openai-oauth", "skill_view"), CANONICAL_GPT_LOADING_TOOL);
        assert_eq!(sync_gpt_loading_tool_name("openai-oauth", "codex", "Skill"), CANONICAL_GPT_LOADING_TOOL);

        let ordered = order_shipped_rules(&[
            PromptRuleSection { id: "user".into(), tier: RuleTier::UserAdditions, body: "custom".into() },
            PromptRuleSection { id: "method".into(), tier: RuleTier::MethodAndReference, body: "ref".into() },
            PromptRuleSection { id: "outcome".into(), tier: RuleTier::OutcomeDeciding, body: "safety".into() },
            PromptRuleSection { id: "identity".into(), tier: RuleTier::IdentityAndWorkflow, body: "id".into() },
        ]);
        let tiers: Vec<RuleTier> = ordered.iter().map(|s| s.tier).collect();
        assert_eq!(tiers, vec![RuleTier::IdentityAndWorkflow, RuleTier::OutcomeDeciding, RuleTier::MethodAndReference, RuleTier::UserAdditions]);

        let deduped = dedup_tool_definitions(vec![json!({"name": "read", "v": 1}), json!({"name": "edit", "v": 1}), json!({"name": "read", "v": 2})]);
        assert_eq!(deduped, vec![json!({"name": "read", "v": 2}), json!({"name": "edit", "v": 1})]);
        assert_eq!(read_notice_sections_dedup(&["A", "B", "A", "  "]), vec!["A", "B"]);
    }
}
