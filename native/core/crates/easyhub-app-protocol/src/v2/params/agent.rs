//! Params for `agent/*`, `room/*`, `instructions/*`, and `connector/*` methods.

#![allow(clippy::derive_partial_eq_without_eq)]

use easyhub_protocol::*;
use serde::Deserialize;
use serde::Serialize;

/// Params of `agent/agentDefinitionPresence`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct AgentAgentDefinitionPresenceParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub agent_ids: Vec<String>,
}

/// Params of `agent/archivedAgentIdentities`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct AgentArchivedAgentIdentitiesParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub agent_ids: Vec<String>,
}

/// Params of `agent/getAgentDefinition`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct AgentGetAgentDefinitionParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub agent_id: String,
}

/// Params of `agent/getAgentAvatarImage`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct AgentGetAgentAvatarImageParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub agent_id: String,
}

/// Params of `agent/getAgentConnectors`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct AgentGetAgentConnectorsParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub agent_id: String,
}

/// Params of `agent/getAgentAlwaysAllowedTools`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct AgentGetAgentAlwaysAllowedToolsParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub agent_id: String,
}

/// Params of `agent/getAgentConnectorTools`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct AgentGetAgentConnectorToolsParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub agent_id: String,
}

/// Params of `agent/getAgentPermissions`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct AgentGetAgentPermissionsParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub agent_id: String,
}

/// Params of `agent/getLeadPersona`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct AgentGetLeadPersonaParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
}

/// Params of `agent/getLeadAgentBody`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct AgentGetLeadAgentBodyParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
}

/// Params of `agent/getLeadStatus`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct AgentGetLeadStatusParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
}

/// Params of `agent/getLeadHomeRoute`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct AgentGetLeadHomeRouteParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
}

/// Params of `agent/getLeadAppearance`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct AgentGetLeadAppearanceParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
}

/// Params of `agent/saveAgentDefinition`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct AgentSaveAgentDefinitionParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub payload: JsonValue,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<JsonValue>,
}

impl crate::common::HasOpId for AgentSaveAgentDefinitionParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `agent/deleteAgentDefinition`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct AgentDeleteAgentDefinitionParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub agent_id: String,
}

impl crate::common::HasOpId for AgentDeleteAgentDefinitionParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `agent/restoreAgentDefinition`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct AgentRestoreAgentDefinitionParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub agent_id: String,
}

impl crate::common::HasOpId for AgentRestoreAgentDefinitionParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `agent/purgeAgentDefinition`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct AgentPurgeAgentDefinitionParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub agent_id: String,
}

impl crate::common::HasOpId for AgentPurgeAgentDefinitionParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `agent/setAgentConnectors`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct AgentSetAgentConnectorsParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub agent_id: String,
    pub connectors: JsonValue,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<JsonValue>,
}

impl crate::common::HasOpId for AgentSetAgentConnectorsParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `agent/setAgentConnectorEnabled`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct AgentSetAgentConnectorEnabledParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub agent_id: String,
    pub connector_id: String,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<JsonValue>,
}

impl crate::common::HasOpId for AgentSetAgentConnectorEnabledParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `agent/setAgentConnectorToolPermission`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct AgentSetAgentConnectorToolPermissionParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub agent_id: String,
    pub connector_id: String,
    pub tool_name: String,
    pub permission: JsonValue,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<JsonValue>,
}

impl crate::common::HasOpId for AgentSetAgentConnectorToolPermissionParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `agent/setAgentPermission`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct AgentSetAgentPermissionParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub agent_id: String,
    pub action: String,
    pub mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<JsonValue>,
}

impl crate::common::HasOpId for AgentSetAgentPermissionParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `agent/recordAgentApprovalAudit`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct AgentRecordAgentApprovalAuditParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub agent_id: String,
    pub action: String,
    pub decision: String,
}

impl crate::common::HasOpId for AgentRecordAgentApprovalAuditParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `agent/saveLeadPersona`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct AgentSaveLeadPersonaParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub text: String,
}

impl crate::common::HasOpId for AgentSaveLeadPersonaParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `agent/saveLeadAgentBody`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct AgentSaveLeadAgentBodyParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub text: String,
}

impl crate::common::HasOpId for AgentSaveLeadAgentBodyParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `agent/setLeadCreated`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct AgentSetLeadCreatedParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub created: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

impl crate::common::HasOpId for AgentSetLeadCreatedParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `agent/saveLeadIdentity`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct AgentSaveLeadIdentityParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub payload: JsonValue,
}

impl crate::common::HasOpId for AgentSaveLeadIdentityParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `agent/setLeadAppearance`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct AgentSetLeadAppearanceParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub avatar: JsonValue,
}

impl crate::common::HasOpId for AgentSetLeadAppearanceParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `agent/home/open`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct AgentHomeOpenParams {
    pub op_id: OpId,
    pub agent_id: String,
}

impl crate::common::HasOpId for AgentHomeOpenParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `agent/home/reset`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct AgentHomeResetParams {
    pub op_id: OpId,
    pub agent_id: String,
}

impl crate::common::HasOpId for AgentHomeResetParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `agent/memory/list`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct AgentMemoryListParams {
    pub agent_id: String,
}

/// Params of `agent/memory/delete`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct AgentMemoryDeleteParams {
    pub op_id: OpId,
    pub agent_id: String,
    pub entry_id: String,
    pub index_revision: JsonValue,
}

impl crate::common::HasOpId for AgentMemoryDeleteParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `agent/pool/list`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct AgentPoolListParams {}

/// Params of `room/create`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct RoomCreateParams {
    pub op_id: OpId,
    pub input: JsonValue,
}

impl crate::common::HasOpId for RoomCreateParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `room/update`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RoomUpdateParams {
    pub op_id: OpId,
    pub input: JsonValue,
}

impl crate::common::HasOpId for RoomUpdateParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `room/continue`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct RoomContinueParams {
    pub op_id: OpId,
    pub input: JsonValue,
}

impl crate::common::HasOpId for RoomContinueParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `room/leave`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct RoomLeaveParams {
    pub op_id: OpId,
    pub input: JsonValue,
}

impl crate::common::HasOpId for RoomLeaveParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `room/send`: `input` is `{ threadId, prompt, options }`, the room log and the turn input `turn/start` takes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct RoomSendParams {
    pub op_id: OpId,
    pub input: JsonValue,
}

impl crate::common::HasOpId for RoomSendParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `room/reset`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct RoomResetParams {
    pub op_id: OpId,
    pub input: JsonValue,
}

impl crate::common::HasOpId for RoomResetParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `room/remove`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct RoomRemoveParams {
    pub op_id: OpId,
    pub input: JsonValue,
}

impl crate::common::HasOpId for RoomRemoveParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `instructions/listInstructionFiles`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct InstructionsListInstructionFilesParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
}

/// Params of `instructions/getInstructionFile`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct InstructionsGetInstructionFileParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub group: String,
    pub id: String,
}

/// Params of `instructions/saveInstructionFile`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct InstructionsSaveInstructionFileParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub input: JsonValue,
}

impl crate::common::HasOpId for InstructionsSaveInstructionFileParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `instructions/resetInstructionFile`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct InstructionsResetInstructionFileParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub group: String,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_revision: Option<JsonValue>,
}

impl crate::common::HasOpId for InstructionsResetInstructionFileParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `instructions/setInstructionFiles`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct InstructionsSetInstructionFilesParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub mode: String,
}

impl crate::common::HasOpId for InstructionsSetInstructionFilesParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `connector/listConnectorTools`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConnectorListConnectorToolsParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub connector_id: String,
}

/// Params of `connector/addConnectorAccount`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConnectorAddConnectorAccountParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub input: JsonValue,
}

impl crate::common::HasOpId for ConnectorAddConnectorAccountParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}
