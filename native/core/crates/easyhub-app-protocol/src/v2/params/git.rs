//! Params for `git/*` and `github/*` methods.

#![allow(clippy::derive_partial_eq_without_eq)]

use easyhub_protocol::*;
use serde::Deserialize;
use serde::Serialize;

/// Params of `git/status`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct GitStatusParams {
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub cwd: Option<JsonValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "codegen", schemars(with = "Option<bool>"), ts(as = "Option<bool>"))]
    pub reuse_line_stats: Option<JsonValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "codegen", schemars(with = "Option<bool>"), ts(as = "Option<bool>"))]
    pub skip_line_stats: Option<JsonValue>,
}

/// Params of `git/branches`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GitBranchesParams {
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub cwd: Option<JsonValue>,
}

/// Params of `git/log`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct GitLogParams {
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub cwd: Option<JsonValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "codegen", schemars(with = "Option<String>"), ts(as = "Option<String>"))]
    pub query: Option<JsonValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "codegen", schemars(with = "Option<u32>"), ts(as = "Option<u32>"))]
    pub skip: Option<JsonValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "codegen", schemars(with = "Option<u32>"), ts(as = "Option<u32>"))]
    pub limit: Option<JsonValue>,
}

/// Params of `git/show`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GitShowParams {
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub cwd: Option<JsonValue>,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub hash: Option<JsonValue>,
}

/// Params of `git/showDiff`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GitShowDiffParams {
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub cwd: Option<JsonValue>,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub hash: Option<JsonValue>,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub path: Option<JsonValue>,
}

/// Params of `git/showFile`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GitShowFileParams {
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub cwd: Option<JsonValue>,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub rev: Option<JsonValue>,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub path: Option<JsonValue>,
}

/// Params of `git/diff`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct GitDiffParams {
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub cwd: Option<JsonValue>,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub path: Option<JsonValue>,
    #[cfg_attr(feature = "codegen", schemars(with = "bool"), ts(as = "bool"))]
    pub staged: Option<JsonValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "codegen", schemars(with = "Option<bool>"), ts(as = "Option<bool>"))]
    pub worktree_only: Option<JsonValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "codegen", schemars(with = "Option<bool>"), ts(as = "Option<bool>"))]
    pub untracked: Option<JsonValue>,
}

/// Params of `git/stashList`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GitStashListParams {
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub cwd: Option<JsonValue>,
}

/// Params of `git/requestContext`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GitRequestContextParams {
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub cwd: Option<JsonValue>,
    #[cfg_attr(feature = "codegen", schemars(with = "GitRequestContextInput"), ts(as = "GitRequestContextInput"))]
    pub input: Option<JsonValue>,
}

/// Input of `git/requestContext` (`requiredGitRequestContextInput`): the listed
/// repository-relative files (0–500, may be empty) and an optional base branch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct GitRequestContextInput {
    pub paths: Vec<String>,
    /// Absent or empty: no base branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
}

/// Params of `git/cliStatus`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct GitCliStatusParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "codegen", schemars(with = "Option<bool>"), ts(as = "Option<bool>"))]
    pub refresh: Option<JsonValue>,
}

/// Params of `git/globalConfig/read`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GitGlobalConfigReadParams {}

/// Params of `git/watch`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GitWatchParams {
    pub cwd: String,
}

/// Params of `git/unwatch`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GitUnwatchParams {
    pub cwd: String,
}

/// Params of `git/stage`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GitStageParams {
    pub op_id: OpId,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub cwd: Option<JsonValue>,
    #[cfg_attr(feature = "codegen", schemars(with = "Vec<String>"), ts(as = "Vec<String>"))]
    pub paths: Option<JsonValue>,
}

impl crate::common::HasOpId for GitStageParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `git/unstage`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GitUnstageParams {
    pub op_id: OpId,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub cwd: Option<JsonValue>,
    #[cfg_attr(feature = "codegen", schemars(with = "Vec<String>"), ts(as = "Vec<String>"))]
    pub paths: Option<JsonValue>,
}

impl crate::common::HasOpId for GitUnstageParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `git/commit`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GitCommitParams {
    pub op_id: OpId,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub cwd: Option<JsonValue>,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub message: Option<JsonValue>,
}

impl crate::common::HasOpId for GitCommitParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `git/commitPaths`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GitCommitPathsParams {
    pub op_id: OpId,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub cwd: Option<JsonValue>,
    pub input: GitCommitPathsInput,
}

/// Input of `git/commitPaths` (`gitCommitPaths(cwd, message, paths)`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GitCommitPathsInput {
    /// 1–20 000 characters.
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub message: Option<JsonValue>,
    /// Repository-relative, 1–500 paths.
    #[cfg_attr(feature = "codegen", schemars(with = "Vec<String>"), ts(as = "Vec<String>"))]
    pub paths: Option<JsonValue>,
}

impl crate::common::HasOpId for GitCommitPathsParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `git/amend`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct GitAmendParams {
    pub op_id: OpId,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub cwd: Option<JsonValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "codegen", schemars(with = "Option<String>"), ts(as = "Option<String>"))]
    pub message: Option<JsonValue>,
}

impl crate::common::HasOpId for GitAmendParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `git/undoLastCommit`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GitUndoLastCommitParams {
    pub op_id: OpId,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub cwd: Option<JsonValue>,
}

impl crate::common::HasOpId for GitUndoLastCommitParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `git/push`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GitPushParams {
    pub op_id: OpId,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub cwd: Option<JsonValue>,
}

impl crate::common::HasOpId for GitPushParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `git/pull`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GitPullParams {
    pub op_id: OpId,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub cwd: Option<JsonValue>,
}

impl crate::common::HasOpId for GitPullParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `git/fetch`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GitFetchParams {
    pub op_id: OpId,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub cwd: Option<JsonValue>,
}

impl crate::common::HasOpId for GitFetchParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `git/sync`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GitSyncParams {
    pub op_id: OpId,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub cwd: Option<JsonValue>,
}

impl crate::common::HasOpId for GitSyncParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `git/stash`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct GitStashParams {
    pub op_id: OpId,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub cwd: Option<JsonValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "codegen", schemars(with = "Option<String>"), ts(as = "Option<String>"))]
    pub message: Option<JsonValue>,
}

impl crate::common::HasOpId for GitStashParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `git/stashPop`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GitStashPopParams {
    pub op_id: OpId,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub cwd: Option<JsonValue>,
}

impl crate::common::HasOpId for GitStashPopParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `git/stashApply`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GitStashApplyParams {
    pub op_id: OpId,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub cwd: Option<JsonValue>,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub r#ref: Option<JsonValue>,
}

impl crate::common::HasOpId for GitStashApplyParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `git/stashDrop`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GitStashDropParams {
    pub op_id: OpId,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub cwd: Option<JsonValue>,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub r#ref: Option<JsonValue>,
}

impl crate::common::HasOpId for GitStashDropParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `git/createTag`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GitCreateTagParams {
    pub op_id: OpId,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub cwd: Option<JsonValue>,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub value: Option<JsonValue>,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub at: Option<JsonValue>,
}

impl crate::common::HasOpId for GitCreateTagParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `git/deleteTag`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GitDeleteTagParams {
    pub op_id: OpId,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub cwd: Option<JsonValue>,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub value: Option<JsonValue>,
}

impl crate::common::HasOpId for GitDeleteTagParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `git/deleteBranch`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GitDeleteBranchParams {
    pub op_id: OpId,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub cwd: Option<JsonValue>,
    pub input: GitDeleteBranchInput,
}

/// Input of `git/deleteBranch` (`gitDeleteBranch(cwd, branch)`): a local branch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GitDeleteBranchInput {
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub branch: Option<JsonValue>,
}

impl crate::common::HasOpId for GitDeleteBranchParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `git/renameBranch`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GitRenameBranchParams {
    pub op_id: OpId,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub cwd: Option<JsonValue>,
    pub input: GitRenameBranchInput,
}

/// Input of `git/renameBranch` (`gitRenameBranch(cwd, branch, nextBranch)`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GitRenameBranchInput {
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub branch: Option<JsonValue>,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub next_branch: Option<JsonValue>,
}

impl crate::common::HasOpId for GitRenameBranchParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `git/resetToCommit`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct GitResetToCommitParams {
    pub op_id: OpId,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub cwd: Option<JsonValue>,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub value: Option<JsonValue>,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub mode: Option<JsonValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "codegen", schemars(with = "Option<bool>"), ts(as = "Option<bool>"))]
    pub confirmed_dirty: Option<JsonValue>,
}

impl crate::common::HasOpId for GitResetToCommitParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `git/revertCommit`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GitRevertCommitParams {
    pub op_id: OpId,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub cwd: Option<JsonValue>,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub value: Option<JsonValue>,
}

impl crate::common::HasOpId for GitRevertCommitParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `git/revertFile`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct GitRevertFileParams {
    pub op_id: OpId,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub cwd: Option<JsonValue>,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub path: Option<JsonValue>,
    #[cfg_attr(feature = "codegen", schemars(with = "bool"), ts(as = "bool"))]
    pub untracked: Option<JsonValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "codegen", schemars(with = "Option<String>"), ts(as = "Option<String>"))]
    pub mode: Option<JsonValue>,
}

impl crate::common::HasOpId for GitRevertFileParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `git/cherryPickCommit`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GitCherryPickCommitParams {
    pub op_id: OpId,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub cwd: Option<JsonValue>,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub value: Option<JsonValue>,
}

impl crate::common::HasOpId for GitCherryPickCommitParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `git/applyPatch`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct GitApplyPatchParams {
    pub op_id: OpId,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub cwd: Option<JsonValue>,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub path: Option<JsonValue>,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub patch: Option<JsonValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "codegen", schemars(with = "Option<bool>"), ts(as = "Option<bool>"))]
    pub reverse: Option<JsonValue>,
}

impl crate::common::HasOpId for GitApplyPatchParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `git/ignore`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct GitIgnoreParams {
    pub op_id: OpId,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub cwd: Option<JsonValue>,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub path: Option<JsonValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "codegen", schemars(with = "Option<String>"), ts(as = "Option<String>"))]
    pub scope: Option<JsonValue>,
}

impl crate::common::HasOpId for GitIgnoreParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `git/continue`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GitContinueParams {
    pub op_id: OpId,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub cwd: Option<JsonValue>,
}

impl crate::common::HasOpId for GitContinueParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `git/abortOperation`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GitAbortOperationParams {
    pub op_id: OpId,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub cwd: Option<JsonValue>,
}

impl crate::common::HasOpId for GitAbortOperationParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `git/globalConfig/write`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GitGlobalConfigWriteParams {
    pub op_id: OpId,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub key: Option<JsonValue>,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub value: Option<JsonValue>,
}

impl crate::common::HasOpId for GitGlobalConfigWriteParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `git/cli/install`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GitCliInstallParams {
    pub op_id: OpId,
}

impl crate::common::HasOpId for GitCliInstallParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `github/status`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct GithubStatusParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "codegen", schemars(with = "Option<bool>"), ts(as = "Option<bool>"))]
    pub refresh: Option<JsonValue>,
}

/// Params of `github/account`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GithubAccountParams {}

/// Params of `github/login/start`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct GithubLoginStartParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "codegen", schemars(with = "Option<bool>"), ts(as = "Option<bool>"))]
    pub open_browser: Option<JsonValue>,
}

impl crate::common::HasOpId for GithubLoginStartParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `github/login/status`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GithubLoginStatusParams {
    #[cfg_attr(feature = "codegen", schemars(with = "LoginFlowId"), ts(as = "LoginFlowId"))]
    pub flow_id: Option<JsonValue>,
}

/// Params of `github/login/openBrowser`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GithubLoginOpenBrowserParams {
    pub op_id: OpId,
    #[cfg_attr(feature = "codegen", schemars(with = "LoginFlowId"), ts(as = "LoginFlowId"))]
    pub flow_id: Option<JsonValue>,
}

impl crate::common::HasOpId for GithubLoginOpenBrowserParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `github/login/cancel`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GithubLoginCancelParams {
    pub op_id: OpId,
    #[cfg_attr(feature = "codegen", schemars(with = "LoginFlowId"), ts(as = "LoginFlowId"))]
    pub flow_id: Option<JsonValue>,
}

impl crate::common::HasOpId for GithubLoginCancelParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `github/logout`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GithubLogoutParams {
    pub op_id: OpId,
}

impl crate::common::HasOpId for GithubLogoutParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `github/install`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GithubInstallParams {
    pub op_id: OpId,
}

impl crate::common::HasOpId for GithubInstallParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `github/request`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GithubRequestParams {
    pub op_id: OpId,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub cwd: Option<JsonValue>,
    pub input: JsonValue,
}

impl crate::common::HasOpId for GithubRequestParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `github/starStatus`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GithubStarStatusParams {}

/// Params of `github/star`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GithubStarParams {
    pub op_id: OpId,
}

impl crate::common::HasOpId for GithubStarParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `github/pr/list`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GithubPrListParams {
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub cwd: Option<JsonValue>,
}

/// Params of `github/pr/view`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GithubPrViewParams {
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub cwd: Option<JsonValue>,
    pub value: JsonValue,
}

/// Params of `github/pr/diff`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GithubPrDiffParams {
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub cwd: Option<JsonValue>,
    pub value: JsonValue,
}

/// Params of `github/pr/defaultBranch`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GithubPrDefaultBranchParams {
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub cwd: Option<JsonValue>,
}

/// Params of `github/pr/create`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GithubPrCreateParams {
    pub op_id: OpId,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub cwd: Option<JsonValue>,
    pub value: JsonValue,
}

impl crate::common::HasOpId for GithubPrCreateParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `github/pr/checkout`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GithubPrCheckoutParams {
    pub op_id: OpId,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub cwd: Option<JsonValue>,
    pub value: JsonValue,
}

impl crate::common::HasOpId for GithubPrCheckoutParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `github/pr/merge`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GithubPrMergeParams {
    pub op_id: OpId,
    #[cfg_attr(feature = "codegen", schemars(with = "String"), ts(as = "String"))]
    pub cwd: Option<JsonValue>,
    pub value: JsonValue,
    pub method: JsonValue,
}

impl crate::common::HasOpId for GithubPrMergeParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}
