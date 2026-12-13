//! Dependency DAG validation, cycle detection, and topological wave sorting for batched
//! subagent delegations and structured todo plans.

use std::collections::HashMap;
use std::collections::HashSet;
use std::fmt;

use serde::Deserialize;
use serde::Serialize;

// WHY: Prevents quadratic/unbounded dependency graph construction from untrusted model inputs.
pub const MAX_DAG_NODES: usize = 256;
// WHY: Matches agent.json schema maxItems=32 to bound per-spawn dependency fan-in from untrusted model inputs.
pub const MAX_DEPENDS_ON: usize = 32;

/// Parses and deduplicates a `depends_on` JSON field into trimmed, non-empty dependency keys.
pub fn parse_depends_on(value: Option<&serde_json::Value>) -> Result<Vec<String>, String> {
    match value {
        None | Some(serde_json::Value::Null) => Ok(Vec::new()),
        Some(serde_json::Value::Array(items)) => {
            if items.len() > MAX_DEPENDS_ON {
                return Err(format!("depends_on exceeds maximum of {MAX_DEPENDS_ON} entries."));
            }
            let mut parsed = Vec::with_capacity(items.len());
            let mut seen = HashSet::with_capacity(items.len());
            for item in items {
                let Some(s) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) else {
                    return Err("depends_on entries must be non-empty task/tag key strings.".to_owned());
                };
                if seen.insert(s.to_owned()) {
                    parsed.push(s.to_owned());
                }
            }
            Ok(parsed)
        }
        Some(_) => Err("depends_on must be an array of task/tag keys.".to_owned()),
    }
}

/// One node in a dependency DAG.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct DagNode {
    pub key: String,
    #[serde(default)]
    pub depends_on: Vec<String>,
}

/// Fail-closed validation errors for a batch/plan dependency DAG.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum DagError {
    TooManyNodes { count: usize, max: usize },
    EmptyKey,
    DuplicateKey(String),
    SelfDependency(String),
    UnknownDependency { node: String, dependency: String },
    CycleDetected { cycle: Vec<String> },
}

impl fmt::Display for DagError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooManyNodes { count, max } => write!(f, "batch dependency graph has {count} nodes, exceeding limit {max}"),
            Self::EmptyKey => write!(f, "batch dependency node key must not be empty"),
            Self::DuplicateKey(key) => write!(f, "batch item keys must be unique (duplicate \"{key}\")"),
            Self::SelfDependency(key) => write!(f, "item \"{key}\" cannot depend on itself"),
            Self::UnknownDependency { node, dependency } => {
                write!(f, "item \"{node}\" depends on unknown item \"{dependency}\"; dependencies must name other items in this batch")
            }
            Self::CycleDetected { cycle } => {
                write!(f, "batch dependencies must not contain a cycle: {}", cycle.join(" -> "))
            }
        }
    }
}

impl std::error::Error for DagError {}

/// Validates `nodes` and returns deterministic topological execution waves (level 0 has no dependencies;
/// level `k` depends only on levels `< k`, so all nodes in a wave may execute in parallel).
pub fn resolve_dependency_waves(nodes: &[DagNode]) -> Result<Vec<Vec<String>>, DagError> {
    resolve_waves_inner(nodes, false)
}

/// Validates `nodes` for an assistant-turn spawn batch where dependencies may also reference
/// previously registered upstream task/tag keys outside this batch. Enforces node cap, non-empty
/// unique keys, no self-dependencies, and no intra-batch cycles; external dependencies are validated
/// fail-closed against the live job board at spawn time.
pub fn resolve_dependency_waves_allowing_external(nodes: &[DagNode]) -> Result<Vec<Vec<String>>, DagError> {
    resolve_waves_inner(nodes, true)
}

fn resolve_waves_inner(nodes: &[DagNode], allow_external: bool) -> Result<Vec<Vec<String>>, DagError> {
    if nodes.len() > MAX_DAG_NODES {
        return Err(DagError::TooManyNodes { count: nodes.len(), max: MAX_DAG_NODES });
    }
    if nodes.is_empty() {
        return Ok(Vec::new());
    }

    let mut index_by_key: HashMap<&str, usize> = HashMap::with_capacity(nodes.len());
    for (idx, node) in nodes.iter().enumerate() {
        if node.key.trim().is_empty() {
            return Err(DagError::EmptyKey);
        }
        if index_by_key.insert(node.key.as_str(), idx).is_some() {
            return Err(DagError::DuplicateKey(node.key.clone()));
        }
    }

    let mut dependents: Vec<Vec<usize>> = vec![Vec::new(); nodes.len()];
    let mut indegree: Vec<usize> = vec![0; nodes.len()];
    let mut deduped_deps: Vec<Vec<usize>> = vec![Vec::new(); nodes.len()];

    for (idx, node) in nodes.iter().enumerate() {
        let mut seen_dep = HashSet::new();
        for dep in &node.depends_on {
            if dep == &node.key {
                return Err(DagError::SelfDependency(node.key.clone()));
            }
            let Some(&dep_idx) = index_by_key.get(dep.as_str()) else {
                if allow_external {
                    continue;
                }
                return Err(DagError::UnknownDependency { node: node.key.clone(), dependency: dep.clone() });
            };
            if seen_dep.insert(dep_idx) {
                dependents[dep_idx].push(idx);
                deduped_deps[idx].push(dep_idx);
                indegree[idx] += 1;
            }
        }
    }

    // Kahn's algorithm preserving input index order within each wave.
    let mut ready: Vec<usize> = (0..nodes.len()).filter(|&i| indegree[i] == 0).collect();
    let mut waves: Vec<Vec<String>> = Vec::new();
    let mut visited = 0usize;

    while !ready.is_empty() {
        ready.sort_unstable();
        let mut next_ready = Vec::new();
        let mut wave = Vec::with_capacity(ready.len());
        for u in ready {
            visited += 1;
            wave.push(nodes[u].key.clone());
            for &v in &dependents[u] {
                indegree[v] -= 1;
                if indegree[v] == 0 {
                    next_ready.push(v);
                }
            }
        }
        waves.push(wave);
        ready = next_ready;
    }

    if visited != nodes.len() {
        let cycle = find_cycle_path(nodes, &deduped_deps, &indegree);
        return Err(DagError::CycleDetected { cycle });
    }

    Ok(waves)
}

/// Validates `nodes` and returns a flattened deterministic topological execution order.
pub fn topological_sort(nodes: &[DagNode]) -> Result<Vec<String>, DagError> {
    let waves = resolve_dependency_waves(nodes)?;
    Ok(waves.into_iter().flatten().collect())
}

// WHY: Matches `easyhub-store::park::MAX_PARK_PAYLOAD_BYTES` (64 KiB) so serialized DAG checkpoint snapshots fit bounded SQLite storage.
pub const MAX_DAG_CHECKPOINT_BYTES: usize = 64 * 1024;

/// Serializable checkpoint snapshot for a long-running background DAG, designed to be persisted in
/// `CoreState`'s `park_checkpoints.payload_json` and paired with idempotent `memos` (`dag:<key>`).
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct DagCheckpointSnapshot {
    pub waves: Vec<Vec<String>>,
    pub completed: Vec<String>,
}

impl DagCheckpointSnapshot {
    /// Validates `nodes` via [`resolve_dependency_waves`] and initializes an unstarted checkpoint snapshot.
    pub fn from_nodes(nodes: &[DagNode]) -> Result<Self, DagError> {
        let waves = resolve_dependency_waves(nodes)?;
        Ok(Self { waves, completed: Vec::new() })
    }

    /// Deterministic idempotent memo key for a DAG node inside a checkpoint's `memos` table.
    pub fn memo_key_for_node(node_key: &str) -> String {
        format!("dag:{node_key}")
    }

    /// Returns the next wave's unfinished node keys (skipping nodes already present in `completed`
    /// or recovered from idempotent `memos`). Returns `None` once all waves are complete.
    pub fn next_pending_wave(&self) -> Option<Vec<String>> {
        let done: HashSet<&str> = self.completed.iter().map(String::as_str).collect();
        for wave in &self.waves {
            let remaining: Vec<String> = wave.iter().filter(|k| !done.contains(k.as_str())).cloned().collect();
            if !remaining.is_empty() {
                return Some(remaining);
            }
        }
        None
    }

    /// Marks `node_key` as completed (idempotent; ignores keys not belonging to `self.waves`).
    pub fn mark_completed(&mut self, node_key: &str) {
        let known = self.waves.iter().any(|wave| wave.iter().any(|k| k == node_key));
        if known && !self.completed.iter().any(|k| k == node_key) {
            self.completed.push(node_key.to_owned());
        }
    }

    /// Reconciles `completed` against memo keys recovered after daemon restart (`dag:<key>`).
    pub fn apply_recovered_memo_keys(&mut self, memo_keys: &[String]) {
        for key in memo_keys {
            if let Some(node_key) = key.strip_prefix("dag:") {
                self.mark_completed(node_key);
            }
        }
    }

    /// Serializes the snapshot to bounded JSON (Fail-Closed above [`MAX_DAG_CHECKPOINT_BYTES`]).
    pub fn to_payload_json(&self) -> Result<String, String> {
        let json = serde_json::to_string(self).map_err(|e| format!("failed to serialize DAG checkpoint: {e}"))?;
        if json.len() > MAX_DAG_CHECKPOINT_BYTES {
            return Err(format!("DAG checkpoint payload {} bytes exceeds limit {MAX_DAG_CHECKPOINT_BYTES}", json.len()));
        }
        Ok(json)
    }

    /// Deserializes a checkpoint snapshot from bounded JSON (Fail-Closed on oversized or corrupt input).
    pub fn from_payload_json(raw: &str) -> Result<Self, String> {
        if raw.len() > MAX_DAG_CHECKPOINT_BYTES {
            return Err(format!("DAG checkpoint payload {} bytes exceeds limit {MAX_DAG_CHECKPOINT_BYTES}", raw.len()));
        }
        let parsed: Self = serde_json::from_str(raw).map_err(|e| format!("corrupt DAG checkpoint payload: {e}"))?;
        if parsed.waves.len() > MAX_DAG_NODES {
            return Err(format!("DAG checkpoint has {} waves, exceeding limit {MAX_DAG_NODES}", parsed.waves.len()));
        }
        let total_nodes: usize = parsed.waves.iter().map(Vec::len).sum();
        if total_nodes > MAX_DAG_NODES {
            return Err(format!("DAG checkpoint has {total_nodes} nodes, exceeding limit {MAX_DAG_NODES}"));
        }
        if parsed.completed.len() > MAX_DAG_NODES {
            return Err(format!("DAG checkpoint has {} completed entries, exceeding limit {MAX_DAG_NODES}", parsed.completed.len()));
        }
        Ok(parsed)
    }
}

fn find_cycle_path(nodes: &[DagNode], deps: &[Vec<usize>], indegree: &[usize]) -> Vec<String> {
    let mut state = vec![0u8; nodes.len()]; // 0 = unvisited, 1 = visiting, 2 = done
    let mut stack = Vec::new();
    for start in 0..nodes.len() {
        if indegree[start] == 0 || state[start] != 0 {
            continue;
        }
        if let Some(cycle) = dfs_cycle(start, deps, &mut state, &mut stack) {
            return cycle.into_iter().map(|i| nodes[i].key.clone()).collect();
        }
    }
    nodes.iter().enumerate().filter(|(i, _)| indegree[*i] > 0).map(|(_, n)| n.key.clone()).collect()
}

fn dfs_cycle(u: usize, deps: &[Vec<usize>], state: &mut [u8], stack: &mut Vec<usize>) -> Option<Vec<usize>> {
    state[u] = 1;
    stack.push(u);
    for &dep in &deps[u] {
        if state[dep] == 1 {
            if let Some(pos) = stack.iter().position(|&x| x == dep) {
                let mut cycle = stack[pos..].to_vec();
                cycle.push(dep);
                return Some(cycle);
            }
        } else if state[dep] == 0
            && let Some(found) = dfs_cycle(dep, deps, state, stack)
        {
            return Some(found);
        }
    }
    stack.pop();
    state[u] = 2;
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(key: &str, deps: &[&str]) -> DagNode {
        DagNode { key: key.to_owned(), depends_on: deps.iter().map(|d| (*d).to_owned()).collect() }
    }

    #[test]
    fn computes_deterministic_topological_waves() {
        let nodes = vec![node("deploy", &["test", "docs"]), node("build", &[]), node("lint", &[]), node("test", &["build", "lint"]), node("docs", &["build"])];
        let waves = resolve_dependency_waves(&nodes).expect("valid dag");
        assert_eq!(waves, vec![vec!["build", "lint"], vec!["test", "docs"], vec!["deploy"]]);
        let flat = topological_sort(&nodes).expect("flat");
        assert_eq!(flat, vec!["build", "lint", "test", "docs", "deploy"]);
    }

    #[test]
    fn rejects_cycles_self_deps_duplicates_and_unknowns() {
        let cyc = vec![node("a", &["b"]), node("b", &["c"]), node("c", &["a"])];
        assert!(matches!(resolve_dependency_waves(&cyc), Err(DagError::CycleDetected { .. })));

        assert!(matches!(resolve_dependency_waves(&[node("a", &["a"])]), Err(DagError::SelfDependency(_))));
        assert!(matches!(resolve_dependency_waves(&[node("a", &[]), node("a", &[])]), Err(DagError::DuplicateKey(_))));
        assert!(matches!(resolve_dependency_waves(&[node("a", &["missing"])]), Err(DagError::UnknownDependency { .. })));
    }

    #[test]
    fn allows_external_dependencies_while_still_rejecting_cycles_and_self_deps() {
        let nodes = vec![node("deploy", &["prior-wave", "test"]), node("test", &["prior-wave"])];
        let waves = resolve_dependency_waves_allowing_external(&nodes).expect("external dep allowed");
        assert_eq!(waves, vec![vec!["test"], vec!["deploy"]]);

        let cyc = vec![node("a", &["b", "prior"]), node("b", &["a"])];
        assert!(matches!(resolve_dependency_waves_allowing_external(&cyc), Err(DagError::CycleDetected { .. })));
        assert!(matches!(resolve_dependency_waves_allowing_external(&[node("a", &["a"])]), Err(DagError::SelfDependency(_))));
    }

    #[test]
    fn parses_and_bounds_depends_on_field() {
        assert_eq!(parse_depends_on(None).unwrap(), Vec::<String>::new());
        assert_eq!(parse_depends_on(Some(&serde_json::Value::Null)).unwrap(), Vec::<String>::new());
        assert_eq!(parse_depends_on(Some(&serde_json::json!([" a ", "b", "a"]))).unwrap(), vec!["a", "b"]);
        assert!(parse_depends_on(Some(&serde_json::json!(123))).is_err());
        assert!(parse_depends_on(Some(&serde_json::json!(["  "]))).is_err());
        let too_many: Vec<String> = (0..=MAX_DEPENDS_ON).map(|i| format!("dep_{i}")).collect();
        assert!(parse_depends_on(Some(&serde_json::json!(too_many))).is_err());
    }

    #[test]
    fn dag_checkpoint_snapshot_resumes_next_wave_from_recovered_memos_and_bounds_payload() {
        let nodes = vec![node("deploy", &["test", "docs"]), node("build", &[]), node("test", &["build"]), node("docs", &["build"])];
        let snapshot = DagCheckpointSnapshot::from_nodes(&nodes).expect("snapshot");
        assert_eq!(snapshot.next_pending_wave(), Some(vec!["build".to_owned()]));

        let serialized = snapshot.to_payload_json().expect("serializes");
        let mut restored = DagCheckpointSnapshot::from_payload_json(&serialized).expect("deserializes");
        restored.apply_recovered_memo_keys(&[
            DagCheckpointSnapshot::memo_key_for_node("build"),
            DagCheckpointSnapshot::memo_key_for_node("docs"),
            DagCheckpointSnapshot::memo_key_for_node("unknown_extra"),
        ]);
        assert_eq!(restored.completed, vec!["build".to_owned(), "docs".to_owned()]);
        assert_eq!(restored.next_pending_wave(), Some(vec!["test".to_owned()]));

        restored.mark_completed("test");
        assert_eq!(restored.next_pending_wave(), Some(vec!["deploy".to_owned()]));
        restored.mark_completed("deploy");
        assert_eq!(restored.next_pending_wave(), None);

        let oversized = "x".repeat(MAX_DAG_CHECKPOINT_BYTES + 1);
        assert!(DagCheckpointSnapshot::from_payload_json(&oversized).is_err());

        let too_many_empty_waves = serde_json::json!({ "waves": vec![Vec::<String>::new(); MAX_DAG_NODES + 1], "completed": [] }).to_string();
        assert!(DagCheckpointSnapshot::from_payload_json(&too_many_empty_waves).is_err());

        let too_many_completed =
            serde_json::json!({ "waves": [["a"]], "completed": (0..=MAX_DAG_NODES).map(|i| format!("n{i}")).collect::<Vec<_>>() }).to_string();
        assert!(DagCheckpointSnapshot::from_payload_json(&too_many_completed).is_err());
    }
}
