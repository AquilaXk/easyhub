//! Params for `remoteAccess/*` methods.

#![allow(clippy::derive_partial_eq_without_eq)]

use easyhub_protocol::*;
use serde::Deserialize;
use serde::Serialize;

/// Params of `remoteAccess/setEnabled`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteAccessSetEnabledParams {
    pub op_id: OpId,
    pub enabled: bool,
}

impl crate::common::HasOpId for RemoteAccessSetEnabledParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `remoteAccess/setName`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteAccessSetNameParams {
    pub op_id: OpId,
    pub name: String,
}

impl crate::common::HasOpId for RemoteAccessSetNameParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `remoteAccess/setClientAlias`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteAccessSetClientAliasParams {
    pub op_id: OpId,
    pub client_id: String,
    pub alias: String,
}

impl crate::common::HasOpId for RemoteAccessSetClientAliasParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `remoteAccess/rotate`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct RemoteAccessRotateParams {
    pub op_id: OpId,
}

impl crate::common::HasOpId for RemoteAccessRotateParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `remoteAccess/resolveClaim`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct RemoteAccessResolveClaimParams {
    pub op_id: OpId,
    pub claim_id: String,
    pub approve: bool,
}

impl crate::common::HasOpId for RemoteAccessResolveClaimParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `remoteAccess/pairCode`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct RemoteAccessPairCodeParams {
    pub op_id: OpId,
    pub action: String,
}

impl crate::common::HasOpId for RemoteAccessPairCodeParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `remoteAccess/revokeClient`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct RemoteAccessRevokeClientParams {
    pub op_id: OpId,
    pub client_id: String,
}

impl crate::common::HasOpId for RemoteAccessRevokeClientParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `remoteAccess/settleOwedControllerKeys`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct RemoteAccessSettleOwedControllerKeysParams {
    pub op_id: OpId,
    pub input: JsonValue,
}

impl crate::common::HasOpId for RemoteAccessSettleOwedControllerKeysParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `remoteAccess/deliverScreenControllerKey`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct RemoteAccessDeliverScreenControllerKeyParams {
    pub op_id: OpId,
    pub input: JsonValue,
}

impl crate::common::HasOpId for RemoteAccessDeliverScreenControllerKeyParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `remoteAccess/pushPublicKey`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct RemoteAccessPushPublicKeyParams {}

/// Params of `remoteAccess/activate`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct RemoteAccessActivateParams {
    pub op_id: OpId,
}

impl crate::common::HasOpId for RemoteAccessActivateParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `remoteAccess/state`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct RemoteAccessStateParams {}
/// Params of `remoteAccess/registerPushSubscription`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct RemoteAccessRegisterPushSubscriptionParams {
    pub op_id: OpId,
    pub input: JsonValue,
}

impl crate::common::HasOpId for RemoteAccessRegisterPushSubscriptionParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `remoteAccess/removePushSubscription`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct RemoteAccessRemovePushSubscriptionParams {
    pub op_id: OpId,
    pub endpoint: String,
}

impl crate::common::HasOpId for RemoteAccessRemovePushSubscriptionParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `remoteAccess/registerNativePush`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct RemoteAccessRegisterNativePushParams {
    pub op_id: OpId,
    pub input: JsonValue,
}

impl crate::common::HasOpId for RemoteAccessRegisterNativePushParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}

/// Params of `remoteAccess/removeNativePush`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(schemars::JsonSchema, ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "codegen", ts(optional_fields))]
pub struct RemoteAccessRemoveNativePushParams {
    pub op_id: OpId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
}

impl crate::common::HasOpId for RemoteAccessRemoveNativePushParams {
    fn op_id(&self) -> &OpId {
        &self.op_id
    }
}
