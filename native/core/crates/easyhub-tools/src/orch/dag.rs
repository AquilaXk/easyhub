//! Dependency DAG validation, cycle detection, and topological wave sorting for batched
//! subagent delegations and structured todo plans.
//!
//! Clean-room Rust implementation referencing DeerFlow's MIT `subagents/batch_dependencies.py`.

use std::collections::HashMap;
use std::collections::HashSet;
use std::fmt;

use serde::Deserialize;
use serde::Serialize;

// WHY: Prevents quadratic/unbounded dependency graph construction from untrusted model inputs.
pub const MAX_DAG_NODES: usize = 256;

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
}
