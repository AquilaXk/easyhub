//! Params for `process/*`, `terminal/*`, `system/*`, `browser/*`, `visualize/*`, and `notify/*` methods.

#![allow(clippy::derive_partial_eq_without_eq)]

use easyhub_protocol::*;
use serde::Deserialize;
use serde::Serialize;

/// Params of `notify/state`: none.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
pub struct NotifyStateParams {}

/// Result of `notify/state`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
pub struct NotifyStateResult {
    /// The desktop host answered that this PC shows OS notifications (`Notification.isSupported()`).
    pub supported: bool,
    /// The config's `notifications` subtree after the defaults were written (`null` while it has none).
    pub notifications: JsonValue,
}

/// Params of `process/kill`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ProcessKillParams {
    pub process_handle: ProcessHandle,
}

/// Params of `process/resizePty`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ProcessResizePtyParams {
    pub process_handle: ProcessHandle,
    pub cols: u16,
    pub rows: u16,
}

/// Params of `process/writeStdin`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct ProcessWriteStdinParams {
    pub process_handle: ProcessHandle,
    pub bytes_b64: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub close_stdin: Option<bool>,
}

/// Params of `terminal/ensure`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct TerminalEnsureParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab_id: Option<TerminalTabId>,
    pub options: JsonValue,
}

impl crate::common::HasOpId for TerminalEnsureParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `terminal/attach`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct TerminalAttachParams {
    pub tab_id: TerminalTabId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_from: Option<JsonValue>,
}

/// Params of `terminal/profiles`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct TerminalProfilesParams {}

/// Params of `terminal/focus`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct TerminalFocusParams {
    pub tab_id: TerminalTabId,
    pub focused: bool,
}

/// Params of `terminal/pause`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct TerminalPauseParams {
    pub tab_id: TerminalTabId,
}

/// Params of `terminal/resume`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct TerminalResumeParams {
    pub tab_id: TerminalTabId,
}

/// Params of `terminal/dispose`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct TerminalDisposeParams {
    pub op_id: OpId,
    pub tab_id: TerminalTabId,
}

impl crate::common::HasOpId for TerminalDisposeParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `system/ports/subscribe`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct SystemPortsSubscribeParams {}

/// Params of `system/ports/unsubscribe`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct SystemPortsUnsubscribeParams {}

/// Params of `browser/command`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct BrowserCommandParams {
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<JsonValue>,
}

/// Params of `visualize/command`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct VisualizeCommandParams {
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<JsonValue>,
}

/// Params of `notify/test`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct NotifyTestParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
}

impl crate::common::HasOpId for NotifyTestParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}
