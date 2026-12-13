//! Params for `project/*`, `projectFs/*`, `fs/*`, `search/*`, `transfer/*`, `lsp/*`, and `document/*` methods.

#![allow(clippy::derive_partial_eq_without_eq)]

use easyhub_protocol::*;
use serde::Deserialize;
use serde::Serialize;

/// Params of `project/inspectProjectBranch`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ProjectInspectProjectBranchParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub input: JsonValue,
}

/// Params of `project/getProjectBranchMenu`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ProjectGetProjectBranchMenuParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub input: JsonValue,
}

/// Params of `project/getProjectConnectors`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ProjectGetProjectConnectorsParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub project_path: String,
}

/// Params of `project/listWorktrees`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ProjectListWorktreesParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
}

/// Params of `project/previewWorktreeCleanup`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ProjectPreviewWorktreeCleanupParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<JsonValue>,
}

/// Params of `project/selectProjectBranch`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ProjectSelectProjectBranchParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub input: JsonValue,
}

impl crate::common::HasOpId for ProjectSelectProjectBranchParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `project/mergeProjectBranch`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ProjectMergeProjectBranchParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub input: JsonValue,
}

impl crate::common::HasOpId for ProjectMergeProjectBranchParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `project/manageProjectBranch`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ProjectManageProjectBranchParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub input: JsonValue,
}

impl crate::common::HasOpId for ProjectManageProjectBranchParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `project/removeWorktree`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ProjectRemoveWorktreeParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<JsonValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<JsonValue>,
}

impl crate::common::HasOpId for ProjectRemoveWorktreeParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `project/pruneWorktrees`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ProjectPruneWorktreesParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<JsonValue>,
}

impl crate::common::HasOpId for ProjectPruneWorktreesParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `project/deleteWorktree`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ProjectDeleteWorktreeParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub input: JsonValue,
}

impl crate::common::HasOpId for ProjectDeleteWorktreeParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `project/setArchivedSessionWorktrees`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ProjectSetArchivedSessionWorktreesParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub input: JsonValue,
}

impl crate::common::HasOpId for ProjectSetArchivedSessionWorktreesParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `project/setProjectConnectorEnabled`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ProjectSetProjectConnectorEnabledParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub project_path: String,
    pub connector_id: String,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<JsonValue>,
}

impl crate::common::HasOpId for ProjectSetProjectConnectorEnabledParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `project/list`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ProjectListParams {}

/// Params of `project/read`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ProjectReadParams {
    pub path: String,
}

/// Params of `project/create`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ProjectCreateParams {
    pub op_id: OpId,
    pub path: String,
}

impl crate::common::HasOpId for ProjectCreateParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `project/touch`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ProjectTouchParams {
    pub op_id: OpId,
    pub path: String,
}

impl crate::common::HasOpId for ProjectTouchParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `project/update`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectUpdateParams {
    pub op_id: OpId,
    pub path: String,
    pub alias: JsonValue,
}

impl crate::common::HasOpId for ProjectUpdateParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `project/delete`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ProjectDeleteParams {
    pub op_id: OpId,
    pub path: String,
}

impl crate::common::HasOpId for ProjectDeleteParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `project/ensureDirectory`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ProjectEnsureDirectoryParams {
    pub op_id: OpId,
    pub path: String,
}

impl crate::common::HasOpId for ProjectEnsureDirectoryParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `project/directory`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ProjectDirectoryParams {
    pub path: String,
    /// Answer the registered Project's real path even when `path` names a managed worktree of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "codegen", ts(optional))]
    pub owner: Option<bool>,
    /// Answer `path` itself as the root of a standalone folder (a folder opened without registering a Project).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "codegen", ts(optional))]
    pub standalone: Option<bool>,
}

/// Params of `project/recoveryDirectory`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ProjectRecoveryDirectoryParams {
    pub path: String,
}

/// Params of `project/taskWorkspace`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ProjectTaskWorkspaceParams {}

/// Params of `project/codeGraph`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ProjectCodeGraphParams {
    pub path: String,
    pub mode: String,
    pub query: String,
}

/// Params of `projectFs/listDir`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ProjectFsListDirParams {
    pub root: String,
    pub rel: String,
}

/// Params of `projectFs/readText`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ProjectFsReadTextParams {
    pub root: String,
    pub rel: String,
    /// A paired device's one-file grant (`transfer/grant/mint`): `root` and `rel` are then Node's `projectPath` and `relPath`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_token: Option<String>,
    /// Read as a paired device does (Node's `readProjectTextFileAuthorized`): the file is opened first and the open file is checked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authorized: Option<bool>,
    /// Answer only `maxChars` code points of the text, from code point `fromChar`; the answer then carries `nextChar` while text remains.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_char: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_chars: Option<u32>,
    /// The `readId` the first window's answer carried: the windows after it are served from that one read of the file (the file is not
    /// opened again), so a file replaced between two windows does not mix versions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_id: Option<String>,
}

/// Params of `projectFs/writeText`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ProjectFsWriteTextParams {
    pub op_id: OpId,
    pub root: String,
    pub rel: String,
    pub content: String,
    pub expected_content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoding: Option<String>,
    /// A paired device's one-file grant, as on `projectFs/readText`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_token: Option<String>,
}

impl crate::common::HasOpId for ProjectFsWriteTextParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `projectFs/writeTextBatch`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ProjectFsWriteTextBatchParams {
    pub op_id: OpId,
    pub root: String,
    pub files: JsonValue,
}

impl crate::common::HasOpId for ProjectFsWriteTextBatchParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `projectFs/stat`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ProjectFsStatParams {
    pub root: String,
    pub rel: String,
    /// A paired device's one-file grant, as on `projectFs/readText`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_token: Option<String>,
}

/// Params of `projectFs/create`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ProjectFsCreateParams {
    pub op_id: OpId,
    pub root: String,
    pub rel_dir: String,
    pub name: String,
    pub directory: bool,
}

impl crate::common::HasOpId for ProjectFsCreateParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `projectFs/rename`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ProjectFsRenameParams {
    pub op_id: OpId,
    pub root: String,
    pub rel: String,
    pub new_name: String,
}

impl crate::common::HasOpId for ProjectFsRenameParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `projectFs/move`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ProjectFsMoveParams {
    pub op_id: OpId,
    pub root: String,
    pub rel: String,
    pub target_dir_rel: String,
}

impl crate::common::HasOpId for ProjectFsMoveParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `projectFs/copy`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ProjectFsCopyParams {
    pub op_id: OpId,
    pub root: String,
    pub rel: String,
    pub target_dir_rel: String,
}

impl crate::common::HasOpId for ProjectFsCopyParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `projectFs/trash`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ProjectFsTrashParams {
    pub op_id: OpId,
    pub root: String,
    pub rel: String,
    /// The OS trash is the desktop window's (Node's `trashItem` host request): the core confines the path and asks the window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via_host: Option<bool>,
}

impl crate::common::HasOpId for ProjectFsTrashParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `projectFs/entryPath`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ProjectFsEntryPathParams {
    pub root: String,
    pub rel: String,
    /// A paired device's one-file grant, as on `projectFs/readText`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_token: Option<String>,
}

/// Params of `projectFs/readLocal`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ProjectFsReadLocalParams {
    pub path: String,
    /// The file's bytes are not in the answer, which names a transfer of them to page through
    /// (`transfer/readRange`, then `transfer/endRead`): a 20 MB file is more than one answer carries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paged: Option<bool>,
}

/// Params of `projectFs/statLocal`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ProjectFsStatLocalParams {
    pub paths: Vec<String>,
}

/// Params of `projectFs/browseDirs`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ProjectFsBrowseDirsParams {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_hidden: Option<bool>,
}

/// Params of `projectFs/searchText`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ProjectFsSearchTextParams {
    pub root: String,
    pub options: JsonValue,
}

/// Params of `projectFs/replaceText`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ProjectFsReplaceTextParams {
    pub op_id: OpId,
    pub root: String,
    pub options: JsonValue,
    pub replacement: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rel_paths: Option<Vec<String>>,
}

impl crate::common::HasOpId for ProjectFsReplaceTextParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `projectFs/recovery`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ProjectFsRecoveryParams {
    pub op_id: OpId,
    pub root: String,
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
}

impl crate::common::HasOpId for ProjectFsRecoveryParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `projectFs/backup/read`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ProjectFsBackupReadParams {
    pub source_path: String,
}

/// Params of `projectFs/backup/write`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ProjectFsBackupWriteParams {
    pub op_id: OpId,
    pub source_path: String,
    pub content: String,
    pub expected_content: String,
}

impl crate::common::HasOpId for ProjectFsBackupWriteParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `projectFs/backup/delete`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ProjectFsBackupDeleteParams {
    pub op_id: OpId,
    pub source_path: String,
}

impl crate::common::HasOpId for ProjectFsBackupDeleteParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `projectFs/workspaceFile/read`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ProjectFsWorkspaceFileReadParams {
    pub workspace_file: String,
}

/// Params of `projectFs/workspaceFile/write`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ProjectFsWorkspaceFileWriteParams {
    pub op_id: OpId,
    pub workspace_file: String,
    pub folders: JsonValue,
}

impl crate::common::HasOpId for ProjectFsWorkspaceFileWriteParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `projectFs/readEditorSettings`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ProjectFsReadEditorSettingsParams {
    pub root: String,
    pub rel: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_file: Option<String>,
}

/// Params of `projectFs/captureSnapshot`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ProjectFsCaptureSnapshotParams {
    pub root: String,
    pub rel: String,
    /// A paired device's one-file grant, as on `projectFs/readText`; the window then captures the granted file alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_token: Option<String>,
}

/// Params of `projectFs/localPageUrl`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ProjectFsLocalPageUrlParams {
    pub root: String,
    pub rel: String,
    /// A paired device's one-file grant, as on `projectFs/readText`; the page then serves that file alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_token: Option<String>,
    /// The desktop window that asked: its leases end when it closes (`projectFs/localPage/revokeOwner`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_id: Option<String>,
}

/// Params of `projectFs/previewFile`: what a paired device's file preview needs to know before it reads (Node's `previewProjectFile`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ProjectFsPreviewFileParams {
    pub root: String,
    pub rel: String,
    /// A paired device's one-file grant, as on `projectFs/readText`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_token: Option<String>,
}

/// Params of `projectFs/previewRange`: one bounded window of a previewable file (Node's `previewProjectFileRange`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ProjectFsPreviewRangeParams {
    pub root: String,
    pub rel: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_token: Option<String>,
    #[cfg_attr(feature = "codegen", ts(type = "number"))]
    pub offset: u64,
    #[cfg_attr(feature = "codegen", ts(type = "number"))]
    pub length: u64,
}

/// Params of `fs/watch`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct FsWatchParams {
    pub watch_id: WatchId,
    pub path: String,
    pub recursive: bool,
}

/// Params of `fs/unwatch`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct FsUnwatchParams {
    pub watch_id: WatchId,
}

/// Params of `search/start`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct SearchStartParams {
    pub session_id: SearchSessionId,
    pub roots: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_ignored: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_directories: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consumer: Option<String>,
}

/// Params of `search/update`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct SearchUpdateParams {
    pub session_id: SearchSessionId,
    pub query: String,
}

/// Params of `search/stop`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct SearchStopParams {
    pub session_id: SearchSessionId,
}

/// Params of `transfer/beginZip`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct TransferBeginZipParams {
    pub root: String,
    pub rel: String,
}

/// Params of `transfer/readRange`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct TransferReadRangeParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transfer_id: Option<TransferId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rel: Option<String>,
    #[cfg_attr(feature = "codegen", ts(type = "number"))]
    pub offset: u64,
    #[cfg_attr(feature = "codegen", ts(type = "number"))]
    pub length: u64,
    /// A phone's read names the version it leased; another is `changed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

/// Params of `transfer/endRead`: the transfer, or the unredeemed grant, to release.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct TransferEndReadParams {
    pub transfer_id: TransferId,
}

/// What a paired phone asks to download (`transfer/authorizeRead`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum DownloadSource {
    /// A file of the conversation's project, by its path in the project. The project is the host catalog's, never the caller's.
    File { rel: String },
    /// A file the conversation names, by its absolute path or its path in the conversation's folder.
    SessionFile { path: String },
    /// A media asset of the host's media store, by its id; the conversation must still be in the catalog.
    MediaAsset {
        #[serde(rename = "assetId")]
        asset_id: String,
    },
    /// A link the conversation shows, by its `href` as written (decoded by the core as the desktop decodes it); `itemId` names the row.
    Link {
        #[serde(rename = "itemId")]
        item_id: String,
        href: String,
    },
    /// An attachment the conversation's transcript names, by its content hash.
    Attachment {
        #[serde(rename = "attachmentId")]
        attachment_id: String,
    },
    /// A folder the conversation names (absolute, or in its folder), served as a zip of its work files.
    Folder { path: String },
    /// A visualize export rendered for the validated conversation.
    Export { input: JsonValue },
}

/// Params of `transfer/authorizeRead`: the first stage of a phone's download, a grant that expires.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct TransferAuthorizeReadParams {
    /// The conversation the phone names: the grant and the transfer it becomes end with it (Node's `Grant.sessionId`).
    pub session_id: String,
    pub source: DownloadSource,
    /// `save`, `share` or `open`.
    pub purpose: String,
}

/// Params of `transfer/redeemGrant`: the second stage, which consumes the grant once into a transfer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct TransferRedeemGrantParams {
    pub grant_id: String,
}

/// Params of `transfer/finishRead`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct TransferFinishReadParams {
    pub transfer_id: TransferId,
}

/// Params of `transfer/beginWrite`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct TransferBeginWriteParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rel: Option<String>,
    #[cfg_attr(feature = "codegen", ts(type = "number"))]
    pub size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
}

impl crate::common::HasOpId for TransferBeginWriteParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `transfer/writeChunk`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct TransferWriteChunkParams {
    pub transfer_id: TransferId,
    #[cfg_attr(feature = "codegen", ts(type = "number"))]
    pub offset: u64,
    pub bytes_b64: String,
}

/// Params of `transfer/commit`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct TransferCommitParams {
    pub op_id: OpId,
    pub transfer_id: TransferId,
}

impl crate::common::HasOpId for TransferCommitParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `transfer/abort`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct TransferAbortParams {
    pub transfer_id: TransferId,
}

/// Params of `transfer/trash/info`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct TransferTrashInfoParams {
    pub path: String,
}

/// Params of `transfer/trash/entry`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct TransferTrashEntryParams {
    pub op_id: OpId,
    pub path: String,
    pub rel: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permanent: Option<bool>,
}

impl crate::common::HasOpId for TransferTrashEntryParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `transfer/grant/mint`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct TransferGrantMintParams {
    /// The local path to describe; absent when `attachmentId` names a conversation's attachment instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<JsonValue>,
    /// A conversation's attachment (with `sessionId`), staged in the PC's temp folder and granted to that conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachment_id: Option<JsonValue>,
}

/// Params of `lsp/document`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct LspDocumentParams {
    pub project_path: String,
    pub root: String,
    pub document: JsonValue,
}

/// Params of `lsp/subscribe` and `lsp/unsubscribe`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct LspSubscribeParams {
    /// The project root; the feed is `lsp:<root>`.
    pub root: String,
}

/// Params of `lsp/request`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct LspRequestParams {
    pub op_id: OpId,
    pub project_path: String,
    pub root: String,
    pub request: JsonValue,
}

impl crate::common::HasOpId for LspRequestParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `document/preview`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct DocumentPreviewParams {
    pub root: String,
    pub rel: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<JsonValue>,
}

/// Params of `document/previewPages`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct DocumentPreviewPagesParams {
    pub root: String,
    pub rel: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<JsonValue>,
}

/// Params of `document/libreOfficeStatus`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct DocumentLibreOfficeStatusParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh: Option<bool>,
}

/// Params of `document/installLibreOffice`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct DocumentInstallLibreOfficeParams {
    pub op_id: OpId,
}

impl crate::common::HasOpId for DocumentInstallLibreOfficeParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}
