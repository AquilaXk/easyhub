// Generated from the Rust crates easyhub-protocol and easyhub-app-protocol
// (cargo test -p easyhub-app-protocol with EASYHUB_UPDATE_PROTOCOL_GOLDEN=1). Do not edit.

import type { AttachmentKind, JsonValue, OpId, ThreadId } from "./common.ts";

/**
 * Params of `agent/agentDefinitionPresence`.
 */
export type AgentAgentDefinitionPresenceParams = { threadId?: ThreadId, agentIds: Array<string>, };

/**
 * Params of `agent/archivedAgentIdentities`.
 */
export type AgentArchivedAgentIdentitiesParams = { threadId?: ThreadId, agentIds: Array<string>, };

/**
 * Params of `agent/deleteAgentDefinition`.
 */
export type AgentDeleteAgentDefinitionParams = { opId: OpId, threadId?: ThreadId, agentId: string, };

/**
 * Params of `agent/getAgentAlwaysAllowedTools`.
 */
export type AgentGetAgentAlwaysAllowedToolsParams = { threadId?: ThreadId, agentId: string, };

/**
 * Params of `agent/getAgentAvatarImage`.
 */
export type AgentGetAgentAvatarImageParams = { threadId?: ThreadId, agentId: string, };

/**
 * Params of `agent/getAgentConnectorTools`.
 */
export type AgentGetAgentConnectorToolsParams = { threadId?: ThreadId, agentId: string, };

/**
 * Params of `agent/getAgentConnectors`.
 */
export type AgentGetAgentConnectorsParams = { threadId?: ThreadId, agentId: string, };

/**
 * Params of `agent/getAgentDefinition`.
 */
export type AgentGetAgentDefinitionParams = { threadId?: ThreadId, agentId: string, };

/**
 * Params of `agent/getAgentPermissions`.
 */
export type AgentGetAgentPermissionsParams = { threadId?: ThreadId, agentId: string, };

/**
 * Params of `agent/getLeadAgentBody`.
 */
export type AgentGetLeadAgentBodyParams = { threadId?: ThreadId, };

/**
 * Params of `agent/getLeadAppearance`.
 */
export type AgentGetLeadAppearanceParams = { threadId?: ThreadId, };

/**
 * Params of `agent/getLeadHomeRoute`.
 */
export type AgentGetLeadHomeRouteParams = { threadId?: ThreadId, };

/**
 * Params of `agent/getLeadPersona`.
 */
export type AgentGetLeadPersonaParams = { threadId?: ThreadId, };

/**
 * Params of `agent/getLeadStatus`.
 */
export type AgentGetLeadStatusParams = { threadId?: ThreadId, };

/**
 * Params of `agent/home/open`.
 */
export type AgentHomeOpenParams = { opId: OpId, agentId: string, };

/**
 * Params of `agent/home/reset`.
 */
export type AgentHomeResetParams = { opId: OpId, agentId: string, };

/**
 * Params of `agent/memory/delete`.
 */
export type AgentMemoryDeleteParams = { opId: OpId, agentId: string, entryId: string, indexRevision: JsonValue, };

/**
 * Params of `agent/memory/list`.
 */
export type AgentMemoryListParams = { agentId: string, };

/**
 * Params of `agent/pool/list`.
 */
export type AgentPoolListParams = Record<string, never>;

/**
 * Params of `agent/purgeAgentDefinition`.
 */
export type AgentPurgeAgentDefinitionParams = { opId: OpId, threadId?: ThreadId, agentId: string, };

/**
 * Params of `agent/recordAgentApprovalAudit`.
 */
export type AgentRecordAgentApprovalAuditParams = { opId: OpId, threadId?: ThreadId, agentId: string, action: string, decision: string, };

/**
 * Params of `agent/restoreAgentDefinition`.
 */
export type AgentRestoreAgentDefinitionParams = { opId: OpId, threadId?: ThreadId, agentId: string, };

/**
 * Params of `agent/saveAgentDefinition`.
 */
export type AgentSaveAgentDefinitionParams = { opId: OpId, threadId?: ThreadId, payload: JsonValue, options?: JsonValue, };

/**
 * Params of `agent/saveLeadAgentBody`.
 */
export type AgentSaveLeadAgentBodyParams = { opId: OpId, threadId?: ThreadId, text: string, };

/**
 * Params of `agent/saveLeadIdentity`.
 */
export type AgentSaveLeadIdentityParams = { opId: OpId, threadId?: ThreadId, payload: JsonValue, };

/**
 * Params of `agent/saveLeadPersona`.
 */
export type AgentSaveLeadPersonaParams = { opId: OpId, threadId?: ThreadId, text: string, };

/**
 * Params of `agent/setAgentConnectorEnabled`.
 */
export type AgentSetAgentConnectorEnabledParams = { opId: OpId, threadId?: ThreadId, agentId: string, connectorId: string, enabled: boolean, options?: JsonValue, };

/**
 * Params of `agent/setAgentConnectorToolPermission`.
 */
export type AgentSetAgentConnectorToolPermissionParams = { opId: OpId, threadId?: ThreadId, agentId: string, connectorId: string, toolName: string, permission: JsonValue, options?: JsonValue, };

/**
 * Params of `agent/setAgentConnectors`.
 */
export type AgentSetAgentConnectorsParams = { opId: OpId, threadId?: ThreadId, agentId: string, connectors: JsonValue, options?: JsonValue, };

/**
 * Params of `agent/setAgentPermission`.
 */
export type AgentSetAgentPermissionParams = { opId: OpId, threadId?: ThreadId, agentId: string, action: string, mode: string, options?: JsonValue, };

/**
 * Params of `agent/setLeadAppearance`.
 */
export type AgentSetLeadAppearanceParams = { opId: OpId, threadId?: ThreadId, avatar: JsonValue, };

/**
 * Params of `agent/setLeadCreated`.
 */
export type AgentSetLeadCreatedParams = { opId: OpId, threadId?: ThreadId, created: boolean, description?: string, };

/**
 * Params of `connector/addConnectorAccount`.
 */
export type ConnectorAddConnectorAccountParams = { opId: OpId, threadId?: ThreadId, input: JsonValue, };

/**
 * Params of `connector/listConnectorTools`.
 */
export type ConnectorListConnectorToolsParams = { threadId?: ThreadId, connectorId: string, };

/**
 * Params of `instructions/getInstructionFile`.
 */
export type InstructionsGetInstructionFileParams = { threadId?: ThreadId, group: string, id: string, };

/**
 * Params of `instructions/listInstructionFiles`.
 */
export type InstructionsListInstructionFilesParams = { threadId?: ThreadId, };

/**
 * Params of `instructions/resetInstructionFile`.
 */
export type InstructionsResetInstructionFileParams = { opId: OpId, threadId?: ThreadId, group: string, id: string, expectedRevision?: JsonValue, };

/**
 * Params of `instructions/saveInstructionFile`.
 */
export type InstructionsSaveInstructionFileParams = { opId: OpId, threadId?: ThreadId, input: JsonValue, };

/**
 * Params of `instructions/setInstructionFiles`.
 */
export type InstructionsSetInstructionFilesParams = { opId: OpId, threadId?: ThreadId, mode: string, };

/**
 * Params of `room/continue`.
 */
export type RoomContinueParams = { opId: OpId, input: JsonValue, };

/**
 * Params of `room/create`.
 */
export type RoomCreateParams = { opId: OpId, input: JsonValue, };

/**
 * Params of `room/leave`.
 */
export type RoomLeaveParams = { opId: OpId, input: JsonValue, };

export type RoomLimit = "rounds" | "messages" | "usage";

/**
 * The payload of a group-room line (`normalizeRoomRow`, the row's `room`).
 */
export type RoomLine = { kind: RoomRowKind, at?: number,
/**
 * The member id of a speech or pass.
 */
speaker?: string,
/**
 * The member's display name.
 */
name?: string,
/**
 * A user line another session sent: its sender session, the sending bot and its name.
 */
fromSession?: string, fromAgent?: string, fromName?: string,
/**
 * Addressee ids and their names, index for index.
 */
to: Array<string>, toName: Array<string>, failed?: boolean,
/**
 * The members a collapsed run of failed passes names.
 */
names: Array<string>, reason?: string, limit?: RoomLimit, usage?: RoomUsage, rounds?: number, messages?: number, tools: Array<RoomTool>, parts: Array<RoomPart>, };

/**
 * A stored file reference of a room line (`parts`).
 */
export type RoomPart = { type: AttachmentKind, attachmentRef: string,
/**
 * `paste` | `file`, for a text part.
 */
textKind?: string, mimeType?: string, filename?: string, sizeBytes?: number, };

/**
 * Params of `room/remove`.
 */
export type RoomRemoveParams = { opId: OpId, input: JsonValue, };

/**
 * Params of `room/reset`.
 */
export type RoomResetParams = { opId: OpId, input: JsonValue, };

export type RoomRowKind = "user" | "speech" | "pass" | "cap" | "stopped" | "interrupted";

/**
 * Params of `room/send`: `input` is `{ threadId, prompt, options }`, the room log and the turn input `turn/start` takes.
 */
export type RoomSendParams = { opId: OpId, input: JsonValue, };

/**
 * A tool a member used in its turn, as the speech line summarises it.
 */
export type RoomTool = { name: string, summary: string, };

/**
 * Params of `room/update`.
 */
export type RoomUpdateParams = { opId: OpId, input: JsonValue, };

/**
 * The usage limit a `cap` line stopped at.
 */
export type RoomUsage = { kind: string, provider: string, model: string, resetAt: number | null, };
