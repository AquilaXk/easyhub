// Generated from the Rust crates easyhub-protocol and easyhub-app-protocol
// (cargo test -p easyhub-app-protocol with EASYHUB_UPDATE_PROTOCOL_GOLDEN=1). Do not edit.

import type { JsonValue, OpId } from "./common.ts";

/**
 * Result of `pcAccess/approve`. `detail` is an English diagnostic for logs, never shown as copy; `exitCode` is
 * the installer's own exit code when a `failed` came from it exiting (the row shows it as a translated line).
 */
export type PcAccessApproval = { outcome: PcAccessOutcome, detail?: string, exitCode?: number, };

/**
 * Params of `pcAccess/approve`: none. The person is at the PC: this is the one UAC prompt.
 */
export type PcAccessApproveParams = Record<string, never>;

/**
 * How an Approve ended.
 */
export type PcAccessOutcome = "installed" | "updated" | "enrolled" | "declined" | "failed" | "in-progress" | "nothing" | "other-user" | "unavailable";

/**
 * The revocations still owed to the service: the access keys of removed pairings whose revoke is not confirmed,
 * and a count that is above zero while revocations may be missing (a damaged or full record, an unreadable key).
 */
export type PcAccessOwed = { keys: Array<string>, unknown: number, };

/**
 * Result of `pcAccess/readiness`.
 */
export type PcAccessReadiness = {
/**
 * The service is installed and matches the bundled one.
 */
installed: boolean,
/**
 * The service is installed but differs from the bundled one: Approve updates it.
 */
outdated: boolean,
/**
 * Paired phones' keys the installed service holds.
 */
enrolledKeys: number,
/**
 * Paired phones' keys it lacks (all of them while it is not installed): what Approve enrolls.
 */
missingKeys: Array<string>,
/**
 * Revocations still owed; nothing is enrolled while any is owed, until Approve applies them.
 */
owed: PcAccessOwed,
/**
 * PC access exists on this machine (false where the helper cannot be asked).
 */
supported: boolean,
/**
 * Another Windows account owns the service (informational: Approve changes nothing).
 */
otherUser: boolean,
/**
 * A paired phone's delegated enroll was refused in a way only elevation fixes (delegation off or denied)
 * and no delegated enroll of it is running: the row offers Approve for the new phone.
 */
needsEnroll: boolean, };

/**
 * Params of `pcAccess/readiness`: none.
 */
export type PcAccessReadinessParams = Record<string, never>;

/**
 * Params of `remoteAccess/activate`.
 */
export type RemoteAccessActivateParams = { opId: OpId, };

/**
 * Params of `remoteAccess/deliverScreenControllerKey`.
 */
export type RemoteAccessDeliverScreenControllerKeyParams = { opId: OpId, input: JsonValue, };

/**
 * Params of `remoteAccess/pairCode`.
 */
export type RemoteAccessPairCodeParams = { opId: OpId, action: string, };

/**
 * Params of `remoteAccess/pushPublicKey`.
 */
export type RemoteAccessPushPublicKeyParams = Record<string, never>;

/**
 * Params of `remoteAccess/registerNativePush`.
 */
export type RemoteAccessRegisterNativePushParams = { opId: OpId, input: JsonValue, };

/**
 * Params of `remoteAccess/registerPushSubscription`.
 */
export type RemoteAccessRegisterPushSubscriptionParams = { opId: OpId, input: JsonValue, };

/**
 * Params of `remoteAccess/removeNativePush`.
 */
export type RemoteAccessRemoveNativePushParams = { opId: OpId, token?: string, };

/**
 * Params of `remoteAccess/removePushSubscription`.
 */
export type RemoteAccessRemovePushSubscriptionParams = { opId: OpId, endpoint: string, };

/**
 * Params of `remoteAccess/resolveClaim`.
 */
export type RemoteAccessResolveClaimParams = { opId: OpId, claimId: string, approve: boolean, };

/**
 * Params of `remoteAccess/revokeClient`.
 */
export type RemoteAccessRevokeClientParams = { opId: OpId, clientId: string, };

/**
 * Params of `remoteAccess/rotate`.
 */
export type RemoteAccessRotateParams = { opId: OpId, };

/**
 * Params of `remoteAccess/setClientAlias`.
 */
export type RemoteAccessSetClientAliasParams = { opId: OpId, clientId: string, alias: string, };

/**
 * Params of `remoteAccess/setEnabled`.
 */
export type RemoteAccessSetEnabledParams = { opId: OpId, enabled: boolean, };

/**
 * Params of `remoteAccess/setName`.
 */
export type RemoteAccessSetNameParams = { opId: OpId, name: string, };

/**
 * Params of `remoteAccess/settleOwedControllerKeys`.
 */
export type RemoteAccessSettleOwedControllerKeysParams = { opId: OpId, input: JsonValue, };

/**
 * Params of `remoteAccess/state`.
 */
export type RemoteAccessStateParams = Record<string, never>;

/**
 * The `pairCode` member of the `remote` section (today's `DesktopRemotePairCode`):
 * the relay code of an open Settings → Connection screen. `remoteAccess/pairCode`
 * issues or renews it; the section carries it, `null` once it expires or is released.
 */
export type RemotePairCode = {
/**
 * Six digits, no separator.
 */
code: string,
/**
 * Epoch ms.
 */
expiresAt: number, };

/**
 * The size of the refused frame and the relay's ceiling, each null when the relay reported none.
 */
export type UiRelayPayloadRefusedParams = { bytes: number | null, limit: number | null, };
