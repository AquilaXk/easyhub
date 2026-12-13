//! Params for `config/*` methods.

#![allow(clippy::derive_partial_eq_without_eq)]

use easyhub_protocol::*;
use serde::Deserialize;
use serde::Serialize;

/// Params of `config/getSettingsSnapshot`: `options` is `{ heavy }` (default on: adds the MCP, plugin and skill status).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigGetSettingsSnapshotParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    #[serde(default)]
    pub options: Option<JsonValue>,
}

/// Params of `config/getBotOrder`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigGetBotOrderParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
}

/// The one bot order (Lead and Sessions bot lists): trimmed, de-duplicated agent ids, at most
/// 500. Mixy is pinned first by the UI and is not part of it. Empty means no stored order.
/// Result of `config/getBotOrder` and `config/setBotOrder`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
pub struct BotOrder {
    pub order: Vec<String>,
}

/// Params of `config/setBotOrder`. Node rejects more than 500 ids, or an id that is empty after
/// trimming or longer than 128, with `usage: setBotOrder(an array of agent ids)`; an empty
/// list clears the stored order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigSetBotOrderParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub order: Vec<String>,
}

impl crate::common::HasOpId for ConfigSetBotOrderParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `config/getAutoClear`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigGetAutoClearParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
}

/// Params of `config/getCacheWarmingSettings`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigGetCacheWarmingSettingsParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
}

/// Params of `config/getCompactionSettings`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigGetCompactionSettingsParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
}

/// Params of `config/getDeveloperSettings`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigGetDeveloperSettingsParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
}

/// Params of `config/getOutputStyle`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigGetOutputStyleParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
}

/// Params of `config/getOrchestrationMode`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigGetOrchestrationModeParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
}

/// Params of `config/getConfiguredOrchestrationMode`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigGetConfiguredOrchestrationModeParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
}

/// Params of `config/getProfile`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigGetProfileParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
}

/// Params of `config/getRecapSettings`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigGetRecapSettingsParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
}

/// Params of `config/getSessionTitleSettings`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigGetSessionTitleSettingsParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
}

/// Params of `config/getHeartbeatSettings`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigGetHeartbeatSettingsParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
}

/// Params of `config/getReactionSettings`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigGetReactionSettingsParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
}

/// Params of `config/getSystemShell`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigGetSystemShellParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
}

/// Params of `config/getTheme`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigGetThemeParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
}

/// Params of `config/getToolModuleSettings`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigGetToolModuleSettingsParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
}

/// Params of `config/getUpdateSettings`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigGetUpdateSettingsParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
}

/// Params of `config/getWorktreeSettings`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigGetWorktreeSettingsParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
}

/// Params of `config/listOutputStyles`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigListOutputStylesParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
}

/// Params of `config/getNetworkProxy`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigGetNetworkProxyParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<JsonValue>,
}

/// Params of `config/testNetworkProxy`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigTestNetworkProxyParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<JsonValue>,
}

/// Params of `config/getWorkflowPack`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigGetWorkflowPackParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub workflow_id: String,
}

/// Params of `config/isSetupRequestActive`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigIsSetupRequestActiveParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub id: String,
    pub owner: String,
}

/// Params of `config/setAutoUpdate`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigSetAutoUpdateParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub enabled: bool,
}

impl crate::common::HasOpId for ConfigSetAutoUpdateParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `config/setCacheWarmingEnabled`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigSetCacheWarmingEnabledParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub enabled: bool,
}

impl crate::common::HasOpId for ConfigSetCacheWarmingEnabledParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `config/setRecapEnabled`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigSetRecapEnabledParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub enabled: bool,
}

impl crate::common::HasOpId for ConfigSetRecapEnabledParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `config/setAiSessionTitles`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigSetAiSessionTitlesParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub enabled: bool,
}

impl crate::common::HasOpId for ConfigSetAiSessionTitlesParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `config/setHeartbeatEnabled`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigSetHeartbeatEnabledParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub enabled: bool,
}

impl crate::common::HasOpId for ConfigSetHeartbeatEnabledParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `config/setReactionsEnabled`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigSetReactionsEnabledParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub enabled: bool,
}

impl crate::common::HasOpId for ConfigSetReactionsEnabledParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `config/setWebSearchEnabled`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigSetWebSearchEnabledParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub enabled: bool,
}

impl crate::common::HasOpId for ConfigSetWebSearchEnabledParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `config/setMemoryToolsEnabled`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigSetMemoryToolsEnabledParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub enabled: bool,
}

impl crate::common::HasOpId for ConfigSetMemoryToolsEnabledParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `config/setAutoClear`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigSetAutoClearParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<JsonValue>,
}

impl crate::common::HasOpId for ConfigSetAutoClearParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `config/setCompactionSettings`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigSetCompactionSettingsParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<JsonValue>,
}

impl crate::common::HasOpId for ConfigSetCompactionSettingsParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `config/setDeveloperOption`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigSetDeveloperOptionParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub id: String,
    pub enabled: bool,
}

impl crate::common::HasOpId for ConfigSetDeveloperOptionParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `config/setProfile`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigSetProfileParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<JsonValue>,
}

impl crate::common::HasOpId for ConfigSetProfileParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `config/setHeartbeatInterval`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigSetHeartbeatIntervalParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    #[cfg_attr(feature = "codegen", ts(type = "number"))]
    pub minutes: i64,
}

impl crate::common::HasOpId for ConfigSetHeartbeatIntervalParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `config/setSystemShell`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigSetSystemShellParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub input: JsonValue,
}

impl crate::common::HasOpId for ConfigSetSystemShellParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `config/setTheme`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigSetThemeParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<JsonValue>,
}

impl crate::common::HasOpId for ConfigSetThemeParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `config/setWebSearchRoute`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigSetWebSearchRouteParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub next: JsonValue,
}

impl crate::common::HasOpId for ConfigSetWebSearchRouteParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `config/setAutoEffortBase`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigSetAutoEffortBaseParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub level: String,
}

impl crate::common::HasOpId for ConfigSetAutoEffortBaseParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `config/setBuiltinToolEnabled`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigSetBuiltinToolEnabledParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub name: String,
    pub enabled: bool,
}

impl crate::common::HasOpId for ConfigSetBuiltinToolEnabledParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `config/installBuiltinFeature`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigInstallBuiltinFeatureParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<JsonValue>,
}

impl crate::common::HasOpId for ConfigInstallBuiltinFeatureParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `config/setWorktreeSettings`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigSetWorktreeSettingsParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub patch: JsonValue,
}

impl crate::common::HasOpId for ConfigSetWorktreeSettingsParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `config/setNetworkProxy`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigSetNetworkProxyParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub patch: JsonValue,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<JsonValue>,
}

impl crate::common::HasOpId for ConfigSetNetworkProxyParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `config/saveWorkflowPack`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigSaveWorkflowPackParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub payload: JsonValue,
}

impl crate::common::HasOpId for ConfigSaveWorkflowPackParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `config/createWorkflow`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigCreateWorkflowParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub payload: JsonValue,
}

impl crate::common::HasOpId for ConfigCreateWorkflowParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `config/deleteWorkflow`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigDeleteWorkflowParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub workflow_id: String,
}

impl crate::common::HasOpId for ConfigDeleteWorkflowParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `config/setModelPreferences`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigSetModelPreferencesParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub provider_id: String,
    pub changes: JsonValue,
}

impl crate::common::HasOpId for ConfigSetModelPreferencesParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `config/skipOnboarding`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigSkipOnboardingParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
}

impl crate::common::HasOpId for ConfigSkipOnboardingParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `config/completeOnboarding`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigCompleteOnboardingParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<JsonValue>,
}

impl crate::common::HasOpId for ConfigCompleteOnboardingParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `config/saveStarterGuideState`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigSaveStarterGuideStateParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub state: JsonValue,
}

impl crate::common::HasOpId for ConfigSaveStarterGuideStateParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `config/claimSetupRequest`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigClaimSetupRequestParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub id: String,
    pub owner: String,
}

impl crate::common::HasOpId for ConfigClaimSetupRequestParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `config/completeSetupRequest`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigCompleteSetupRequestParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub id: String,
    pub owner: String,
    pub receipt: JsonValue,
}

impl crate::common::HasOpId for ConfigCompleteSetupRequestParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `config/setExtensionScope`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ConfigSetExtensionScopeParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    pub kind: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub projects: Option<Vec<String>>,
}

impl crate::common::HasOpId for ConfigSetExtensionScopeParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}
