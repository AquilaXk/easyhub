// Generated from the Rust crates easyhub-protocol and easyhub-app-protocol
// (cargo test -p easyhub-app-protocol with EASYHUB_UPDATE_PROTOCOL_GOLDEN=1). Do not edit.

import type { RoomLine } from "./agent.ts";
import type { BrowserEngineCapability } from "./browser.ts";
import type { BlobDigest, CompactionStatus, DeliveredCompletion, DrainReason, HeldRequest, ImageChip, ImageRef, ImportedToolRun, ItemId, ItemMeta, JsonValue, Limits, MaybeBlob, MessageAttachment, MessageReaction, MessageSource, OpId, OrchestrationMode, Origin, PastedText, ProviderErrorDetail, QueuedId, QuotaResume, RoutineTrigger, SectionUpdate, SkippedFallback, SubscriptionId, ThreadId, ToolApprovalDecision, ToolApprovalResult, ToolRun, TurnId, UserInput } from "./common.ts";
import type { ConnectionKind } from "./connections.ts";
import type { RequestId } from "./rpc.ts";

/**
 * `app/snapshot`: every unkeyed app section plus keyed sections bounded by
 * configuration (SPEC R14). Replaces the whole section store.
 */
export type AppSnapshotParams = { sections: Array<SectionUpdate>, };

export type AppSubscribeParams = { resumeFrom?: FeedPosition, };

export type AppSubscribeResponse = { subscription: Subscription, };

/**
 * Node accepts only `implicit`; anything else means none.
 */
export type ApprovalMode = "implicit";

/**
 * A phone notification's button on an approval (today's `answerApprovalNotification`).
 */
export type ApprovalNotificationAction = "allow" | "deny";

/**
 * What came of the button: `answered` (this answer resolved the approval), `settled` (it was answered already),
 * `open` (Allow is not taken from a notification for it: the phone opens the app instead).
 */
export type ApprovalNotificationOutcome = "answered" | "settled" | "open";

/**
 * Secret answer of a human-gate `provide-secret` request (today's `provideSecretInput`);
 * never part of a decision or a log record.
 */
export type ApprovalProvideSecretParams = { opId: OpId, requestId: RequestId, secret: string, };

export type ApprovalRemember = "once" | "session" | "agent" | "always";

/**
 * Durable outcome of a server request (P §8.4).
 */
export type ApprovalResolution = { "kind": "decided", decision: ToolApprovalDecision, device: string, connectionKind: ConnectionKind, at: number, } | { "kind": "timedOut", at: number, } | { "kind": "interrupted", at: number, } | { "kind": "cancelled", at: number, } | { "kind": "withdrawn", at: number, } | { "kind": "unavailable", at: number, };

/**
 * One upload chunk; raw chunk ≤ `limits.maxBlobPutChunkBytes`. The blob is
 * complete when the bytes received hash to `digest`.
 */
export type BlobPutParams = { digest: BlobDigest, offset: number, bytesB64: string, };

export type BlobReadParams = { digest: BlobDigest, offset?: number,
/**
 * At most `limits.maxBlobPageBytes`.
 */
length?: number, };

export type BlobReadResponse = { bytesB64: string, };

export type BrowserApprovalRequestParams = {
/**
 * Form submit / Enter, send/post click, upload, … (policy is the core's).
 */
action: string, request: JsonValue, threadId: ThreadId, turnId?: TurnId, itemId?: ItemId,
/**
 * Top-level chat that shows a sub-agent's request.
 */
surfaceThreadId?: ThreadId,
/**
 * Delegation chain from the surface thread to the asking thread.
 */
chain?: Array<ThreadId>, requestedAt: number, expiresAt?: number,
/**
 * Per-surface presentation order; the lowest is the active card (P §8.5).
 */
order: number, };

export type CapabilityState = { "state": "available" } | { "state": "unavailable", detail: string, };

export type ClientInfo = { name: string, title?: string,
/**
 * Semantic version checked for major-compatible range against `serverVersion`.
 */
version: string, kind: ConnectionKind, build?: string, };

export type ComputerApprovalRequestParams = { request: JsonValue, threadId: ThreadId, turnId?: TurnId, itemId?: ItemId,
/**
 * Top-level chat that shows a sub-agent's request.
 */
surfaceThreadId?: ThreadId,
/**
 * Delegation chain from the surface thread to the asking thread.
 */
chain?: Array<ThreadId>, requestedAt: number, expiresAt?: number,
/**
 * Per-surface presentation order; the lowest is the active card (P §8.5).
 */
order: number, };

/**
 * What the core knows about this connection.
 */
export type ConnectionInfo = { origin: Origin,
/**
 * Host-stamped device name used on submits, aborts and decisions (today's `viewerDevice`).
 */
device: string,
/**
 * The id of the desktop window this connection is the socket of (`EasyHub-Window`); absent for any other connection.
 */
window?: string, };

export type CoreState = { "state": "serving" } | { "state": "migrating", kind: string, done: number, total: number, } | { "state": "draining", reason: DrainReason, };

/**
 * How this core start's one-time `desktop` defaults separation ended (Node's app-ready `separateDefaults`). A
 * failure never stops the core; the desktop records it in its own diagnostics log as `defaults-separation-failed`
 * with `{ message }`, and the next start tries again.
 */
export type DefaultsSeparation = { ok: boolean,
/**
 * The failure's `error.message`, as Node's catch received it; absent when `ok`.
 */
message?: string, };

/**
 * Empty result `{}`.
 */
export type EmptyResult = Record<string, never>;

/**
 * Params of `fast/set`.
 */
export type FastSetParams = { opId: OpId, threadId?: ThreadId, on: boolean, };

/**
 * 128-bit random feed epoch, lowercase hex.
 */
export type FeedEpoch = string;

/**
 * The live subscriptions whose heads the client needs to check after waking.
 */
export type FeedHeadsParams = {
/**
 * If omitted, check every live subscription on this connection.
 */
feedIds?: Array<FeedId>, };

/**
 * A head for each requested subscription, in request order; null if not live on this connection.
 */
export type FeedHeadsResponse = {
/**
 * The corresponding feed ids when the request did not specify any.
 */
feedIds?: Array<FeedId>, positions: Array<FeedPosition | null>, };

/**
 * Feed id: `app`, a thread id, or a scoped feed `<kind>:<key>` (see `ScopedFeedKind`).
 */
export type FeedId = string;

/**
 * A client's last position in a feed.
 */
export type FeedPosition = { epoch: FeedEpoch, seq: number, };

/**
 * `feed/snapshot`: the read model of a scoped feed (terminal screen text,
 * search result set, login flow state, port list).
 */
export type FeedSnapshotParams = { feedId: FeedId, state: JsonValue, };

/**
 * Generic subscription to a scoped feed whose id the client already knows
 * (`login:<flowId>`, `media:<jobId>`, `lsp:<root>`).
 */
export type FeedSubscribeParams = { feedId: FeedId, resumeFrom?: FeedPosition, };

export type FeedSubscribeResponse = { subscription: Subscription, };

export type FeedUnsubscribeParams = { feedId: FeedId, };

/**
 * Params of `feedback/upload`.
 */
export type FeedbackUploadParams = { opId: OpId, input: JsonValue, };

export type HistoryResetReason = "rewind" | "clear";

/**
 * The desktop host role (DS §12.2): what this connection serves for the core.
 */
export type HostCapabilities = {
/**
 * In-app browser: `host/browser/command`, `item/browser/requestApproval` presentation.
 */
browser: boolean, visualize: boolean,
/**
 * OS toast and sound: `host/notification/show`.
 */
notifications: boolean,
/**
 * `host/systemProxy/resolve`.
 */
systemProxy: boolean,
/**
 * Sends `host/power`.
 */
power: boolean,
/**
 * May send X17 binary media frames.
 */
media: boolean,
/**
 * Desktop updater: `host/update/command`, sends `host/update/report`.
 */
updater: boolean,
/**
 * File snapshots and the local page server.
 */
files: boolean,
/**
 * Computer Use screen reads: `host/computer/capture`, `host/computer/displays`.
 */
computer: boolean,
/**
 * Window objects of the desktop: `host/window/open`, `host/window/close`, `host/window/focus`; sends `host/window/closed`.
 */
windows: boolean,
/**
 * The browser engine lane (`host/browser/*`, version 1); absent = the `host/browser/command` forward path.
 */
browserEngine?: BrowserEngineCapability, };

/**
 * What the person chose for a refused image: every choice is local (no model is called and no history record is changed), and
 * each can be undone.
 */
export type ImageRecoveryAction = { "type": "state" } | { "type": "continueWithout", images: Array<ImageRecoveryTarget>, } | { "type": "replace", image: ImageRecoveryTarget, data: string, name: string, } | { "type": "undo", images: Array<ImageRecoveryTarget>, } | { "type": "newBranchWithoutContext" } | { "type": "undoNewBranch" } | { "type": "recheckHistory" };

/**
 * One image of a conversation, by the message it sits in and its position there (the ids a refusal names it by).
 */
export type ImageRecoveryTarget = { messageId: string, part: number, };

export type InitializeCapabilities = {
/**
 * Exact notification methods suppressed for this connection.
 */
optOutNotificationMethods?: Array<string>, experimentalApi?: boolean,
/**
 * Receive every pending approval request even without a thread subscription (P §8.3).
 */
approvalsInbox?: boolean, host?: HostCapabilities,
/**
 * Executes `model/proxy/execute` with this machine's accounts (DS §12.4).
 */
modelProxy?: boolean,
/**
 * Folds a feed frame that stands for a run of positions (`feed.from`): the writer may coalesce a thread's text appends for this
 * connection (Node's phone mailbox, `remote-streaming-mailbox.ts`). A client without it gets every frame.
 */
feedRanges?: boolean,
/**
 * What this connection shows of a tool's output (a phone). The core sends the rows of `thread/snapshot`, `thread/window/changed`,
 * `thread/transcript/changed` and the feed's item events with each tool output already cut to it, and says on the row how long
 * the output was (`meta.ext.remoteOutputTruncated`); `thread/items/read` answers the item whole. Absent: every row whole.
 */
toolOutput?: ToolOutputDisplay,
/**
 * Protocol feature flags this client requires the server to advertise in `serverInfo.features`.
 * Unknown or unsupported required features are refused fail-closed during `initialize`.
 */
requiredFeatures?: Array<string>, };

export type InitializeParams = { clientInfo: ClientInfo, capabilities?: InitializeCapabilities, };

export type InitializeResponse = {
/**
 * Set once per core start, before any connection is served.
 * Absent from a core that predates it; read that as `ok`.
 */
defaultsSeparation?: DefaultsSeparation, userAgent: string, platformFamily: string, platformOs: string, serverVersion: string, serverBuild: string,
/**
 * Changes on every core start; a different value means every held epoch is stale.
 */
serverInstanceId: string,
/**
 * Server identity and negotiated protocol capability flags (`serverInfo.features`).
 * Absent from older cores predating capability negotiation.
 */
serverInfo?: ServerInfo, coreState: CoreState, limits: Limits, capabilities: ServerCapabilities, connection: ConnectionInfo, };

/**
 * Deltas are hints; `item/completed` is authoritative.
 */
export type ItemDeltaParams = { threadId: ThreadId, turnId: TurnId, itemId: ItemId, delta: string,
/**
 * Reasoning summary part index.
 */
index?: number, };

export type ItemNotificationParams = { threadId: ThreadId, turnId: TurnId, item: ThreadItem,
/**
 * A group room log's view as it stands once this row has landed: the row and the room's activity are one revision, so a
 * client folds both before it tells anyone (the view is never sent separately from the row it landed with).
 *
 * Absent: the view is unchanged. `null`: the room shows no activity now (the clear travels with its row).
 */
roomView?: ThreadRoomView | null, };

/**
 * Opaque cursor, or an item anchor (today's `before`/`after` row reads).
 */
export type ItemsCursor = string | {
/**
 * Always `item`.
 */
type: string, itemId: ItemId, };

/**
 * Params of `model/list`.
 */
export type ModelListParams = { force?: boolean, refresh?: boolean, quick?: boolean,
/**
 * Return the models with read completeness, including when there are no rows.
 */
withCatalogState?: boolean, };

export type ModelRequestPhase = "started" | "completed" | "failed";

/**
 * `thread/modelRequest/updated`: one provider request of a turn (Node `model.request.*`).
 * Request ids are `model_request_<index>`, the index counting from 1.
 */
export type ModelRequestUpdatedParams = { threadId: ThreadId, turnId: TurnId, requestId: string, requestIndex: number, phase: ModelRequestPhase,
/**
 * On `completed` and `failed`.
 */
durationMs?: number,
/**
 * Node's usage delta summary of the request, on `completed`.
 */
usage?: JsonValue,
/**
 * On `completed`: the tool calls the response streamed, in stream order, each `{ id, name, arguments }` (Node's
 * `onAssistantToolCallObserved`, which a headless exec shows as the call's `item.started` before the request's
 * completion). Absent when the response called no tool.
 */
toolCalls?: Array<JsonValue>, };

/**
 * Today's `DesktopModelSelection`.
 */
export type ModelSelection = { provider: string, model: string, effort?: string, fast?: boolean, autoEffort?: boolean, effortAuto?: boolean, modelParameters?: { [key in string]?: string }, contextPercent?: number, contextTokens?: number,
/**
 * The Lead's ordered fallback models; `[]` clears, absent keeps.
 */
fallbacks?: Array<ModelSelection>,
/**
 * Compare-and-set: applied only while the target route has no model.
 */
onlyIfEmpty?: boolean, };

/**
 * Today's `DesktopNewTaskDraft`.
 */
export type NewTaskDraft = { projectPath?: string, route?: ModelSelection, workflowId?: string, orchestrationMode?: OrchestrationMode,
/**
 * Today's `DesktopNewTaskWorktree`.
 */
worktree?: JsonValue, };

/**
 * `thread:<id>` or a domain name (`config`, `project`, …).
 */
export type OpScopeName = string;

export type OpStatusEntry = { opId: OpId, } & ({ "state": "applied", seq?: number, result?: JsonValue, } | { "state": "rejected", error: JsonValue, } | { "state": "inProgress" } | { "state": "externalUnknown", effect: string, target: string, } | { "state": "notApplied" } | { "state": "expired" });

export type OpStatusParams = { scope: OpScopeName, opIds: Array<OpId>,
/**
 * Record every unknown id newer than the watermark as fenced before answering.
 */
fence: boolean, };

export type OpStatusResponse = { ops: Array<OpStatusEntry>, };

export type PermissionsRequestParams = {
/**
 * Offered permission scopes.
 */
scopes: Array<JsonValue>, request: JsonValue, threadId: ThreadId, turnId?: TurnId, itemId?: ItemId,
/**
 * Top-level chat that shows a sub-agent's request.
 */
surfaceThreadId?: ThreadId,
/**
 * Delegation chain from the surface thread to the asking thread.
 */
chain?: Array<ThreadId>, requestedAt: number, expiresAt?: number,
/**
 * Per-surface presentation order; the lowest is the active card (P §8.5).
 */
order: number, };

/**
 * Today's `DesktopPromptAttachment`.
 */
export type PromptAttachment = { id: number,
/**
 * Always `image` today.
 */
type: string, content?: string, attachmentRef?: string, sizeBytes?: number, mediaType: string, filename?: string, sourcePath?: string, metadataText?: string, originalRef?: string, originalMediaType?: string, };

/**
 * Today's `DesktopPromptContent`: a string or an array of parts.
 */
export type PromptContent = string | Array<PromptPart>;

/**
 * Value of `thread/promptHistory/updated`.
 */
export type PromptHistoryChange = { "kind": "added", prompt: string, } | { "kind": "replaced", prompts: Array<string>, };

/**
 * One part of a prompt (today's `DesktopPromptContent` array form).
 */
export type PromptPart = { "type": "text", text?: string, textKind?: string, attachmentRef?: string, sizeBytes?: number, mimeType?: string, filename?: string, } | { "type": "image",
/**
 * Base64 bytes; a part that names a stored `attachment_ref` instead has none.
 */
data?: string, mimeType: string, attachmentRef?: string, sizeBytes?: number, filename?: string, } | { "type": "file", data?: string, mimeType: string, filename?: string, attachmentRef?: string, sizeBytes?: number, };

export type PromptPriority = "now" | "next" | "later";

export type PromptRestore = { id: string, ids: Array<string>, text: string, device: string, at: number, };

export type ProviderAccountChange = { provider: string, accountId: string, at: number, };

/**
 * The features Node's relay announced to a phone in its challenge, each true when this core serves it. Node offered every flag
 * but `nativePush` always; `nativePush` only while the relay could deliver a native push (`relayNativePlatforms().length > 0`).
 */
export type RemoteCapabilities = {
/**
 * The update, trash, browser-page release, deduplicated submit, preview and pull-request calls (`remoteParity`).
 */
remoteParity: boolean,
/**
 * `remoteAccess/registerNativePush`: the relay this core's leg is on delivers native pushes.
 */
nativePush: boolean,
/**
 * The remote browser pane may send the `viewport` control.
 */
browserDrive: boolean,
/**
 * A conversation browser's tabs ride its frames and its tab controls are accepted.
 */
browserSessionTabs: boolean,
/**
 * Terminal resizes follow the size-owner claim.
 */
termSizeOwner: boolean,
/**
 * The host folder browser (`projectFs/browseDirs`).
 */
hostDirectories: boolean,
/**
 * The usage ledger's request list.
 */
usageRequests: boolean,
/**
 * Project file recovery (`projectFs/recovery`).
 */
projectRecovery: boolean,
/**
 * `autoEffort` in model selections.
 */
routeAutoEffort: boolean,
/**
 * `effortAuto` in model selections; a host offering only `routeAutoEffort` rejects that key.
 */
routeEffortAuto: boolean,
/**
 * The agent visualize panel.
 */
visualize: boolean,
/**
 * The host file download lane (`transfer/*`).
 */
fileDownloads: boolean,
/**
 * Legacy flag, always false: handoff secrets must be entered on the PC.
 */
secretInput: boolean,
/**
 * The WebRTC live view's version (Node's `REMOTE_WEBRTC_VERSION`); 0 when it is not served.
 */
browserWebrtc: number,
/**
 * A take-over's fit is honored and frames are marked.
 */
browserFit: boolean,
/**
 * The encrypted HTTP media lane.
 */
mediaE2ee: boolean, };

/**
 * Closed window descriptor of a thread subscription (P §6.3).
 */
export type ResumeWindow = { lastItems: number, } | { lastTurns: number, } | { none: boolean, };

/**
 * A prompt the thread can be rewound to.
 */
export type RewindTarget = {
/**
 * The canonical target: `thread/rewind`'s `itemId` takes it, and it names one occurrence (the position the
 * prompt's row carries in `meta.ext.historyPosition`). A prompt a compaction took out of the model's context is
 * a target all the same. A rewind that names a position the history no longer holds is refused; one it still
 * holds is the prompt the reader chose, whatever else moved.
 */
position: string,
/**
 * The prompt's text, as a rewind to it hands back.
 */
text: string, };

/**
 * Params of `route/set`.
 */
export type RouteSetParams = { opId: OpId, threadId?: ThreadId, agentId?: string, route: JsonValue, };

/**
 * Kinds of scoped feeds; the feed id is `<kind>:<key>` (`ports` and `connections` have no key).
 */
export type ScopedFeedKind = "fs" | "search" | "process" | "login" | "git" | "lsp" | "media" | "ports" | "connections";

/**
 * Core capabilities (D6: office and JS skills are unavailable without Node).
 */
export type ServerCapabilities = { office: CapabilityState, jsSkills: CapabilityState, browser: CapabilityState, computer: CapabilityState, voice: CapabilityState,
/**
 * What a paired phone may use: Node's relay challenge flags (`remote-relay-client-lifecycle.ts:117-151` at b6f10295a).
 * Absent from a core that predates it; read that as every flag off.
 */
remote: RemoteCapabilities,
/**
 * The version of the window method table the server holds a window-scoped connection to (`boundary::window_scope`); 0 from a core that has none.
 */
windowScope: number, };

/**
 * Server identity and advertised protocol feature flags (`serverInfo.features`).
 */
export type ServerInfo = { name: string, version: string, features: Array<string>, };

/**
 * To every eligible connection, losers included (P §8.4 step 4); to the claimant alone, with an empty threadId and resolution cancelled, for a `host/*` request the core stopped waiting for without its answer (DS §12).
 */
export type ServerRequestResolvedParams = { threadId: ThreadId, requestId: RequestId, resolution: ApprovalResolution, };

/**
 * Node's `TOOL_MODES`.
 */
export type SessionToolMode = "full" | "readonly" | "lead";

/**
 * `setup/declined`, from a Desktop window: it was told the setup change `id` (its conversation's `setupUiRequest`) but does
 * not show that conversation, so it will not claim it. The core answers the change once every window it told has declined
 * or closed.
 */
export type SetupDeclinedParams = { id: string, };

/**
 * `setup/hostRequest`, to each Desktop window's own socket and never to a paired phone: a setup `status` read of the
 * Desktop host's own state, which any of those windows may claim (`config/claimSetupRequest`) until its claim window ends.
 */
export type SetupHostRequestParams = { id: string, };

/**
 * The setup tool's desktop request waiting for a window to claim it (Node's session store
 * `setupUiRequest`): its id, and when the thread took it.
 */
export type SetupUiRequest = { id: string, at: number, };

/**
 * The grant a positioned snapshot installs. Its `windowVersion` is at least the snapshot's feed seq and above every
 * version the subscription held before: a subscription's window version never repeats.
 *
 * It is the whole truth from the snapshot on, on a first attach, a reconnect and a lag recovery alike: every range
 * id from before is void and every row held under one is dropped, whatever the subscription had asked for. The
 * core keeps no demand across a snapshot; a client that still wants an older range asks again with
 * `thread/window/set` from this `windowVersion`, and until `thread/window/changed` grants it no change in that range
 * reaches it.
 *
 * `ranges` names `tail` when the snapshot carries stored records, and `added` holds exactly those: the newest stored
 * records, whole, as a page of them reads. With `followTail` and no range, the first record the subscription is sent
 * makes the range `tail`.
 */
export type SnapshotWindow = { windowVersion: number, lineage: number, ranges: Array<WindowRange>, added: Array<WindowAdded>, followTail: boolean, };

export type SortDirection = "asc" | "desc";

/**
 * Params of `statusline/read`.
 */
export type StatuslineReadParams = {
/**
 * The thread whose footer is read.
 */
sessionId: string,
/**
 * The process id of the front end showing it: routes are kept per host, so two front ends on one machine do not read
 * each other's.
 */
clientHostPid?: number,
/**
 * Tokens the active context holds now, for the context share of the status.
 */
activeContextTokens?: number,
/**
 * The route the front end shows right now, when it knows one the stored routes do not (`options.currentRoute`).
 */
currentRoute?: JsonValue,
/**
 * What the last provider answer reported of usage (`providerOut`), for the limits' quota windows.
 */
providerOut?: JsonValue,
/**
 * The cached quota snapshot the front end holds (`usageSnapshot`: `quotaWindows`, `balance`).
 */
usageSnapshot?: JsonValue, };

/**
 * Result of `statusline/read`. `status` is null when no route resolves; `limits` is null with it.
 */
export type StatuslineReadResult = { status?: JsonValue, limits?: JsonValue, };

export type StorageState = "ok" | "durabilityPending" | "indeterminate";

/**
 * Caller options of `turn/start` (today's `DesktopSubmitOptions` without the
 * host-only fields `device`, `hop`, `roomRow`, `origin`; a request carrying
 * any of them is `invalidParams`, P §4.3).
 */
export type SubmitOptions = {
/**
 * Today's submit `id`: the client's correlation id reused by queue and transcript.
 */
clientSubmissionId?: string, submittedAt?: number, displayText?: string, goalCommand?: string, retryFailedTurn?: boolean,
/**
 * The failed user message a retry replays from the model history (`retryTurnId`).
 */
retryTurnId?: string,
/**
 * The failed attempt of that message (`retryAttemptId`).
 */
retryAttemptId?: string, priority?: PromptPriority, pastedImages?: { [key in string]?: PromptAttachment }, pastedTexts?: { [key in string]?: PastedText }, kickoff?: boolean,
/**
 * The agent tool's `context` of a queued follow-up (`submitAsync` option `context`): kept on
 * the queue entry as Node keeps it. Host-only: a connection's request carrying it is
 * `invalidParams`.
 */
context?: string,
/**
 * The stored files' sizes by `attachmentRef`, which the message's attachment records take
 * in place of a part's claimed `sizeBytes` (`attachmentBlobSize`). Host-only, like `context`.
 */
attachmentSizes?: { [key in string]?: number },
/**
 * A follow-up that only joins a running turn's queue; an idle session refuses it instead of starting a turn. Host-only.
 */
queueOnly?: boolean, };

/**
 * The core's attach decision, the same object for every subscribing method.
 * Wire order after the response: replay frames or a snapshot at
 * `startSeq - 1`, then live events from `startSeq`.
 */
export type Subscription = { id: SubscriptionId, mode: SubscriptionMode, epoch: FeedEpoch, startSeq: number,
/**
 * The first seq published after this attach. A replay's frames are below it: they were published while the client was away
 * (Node's relay sent a phone only what happened while it was connected). Absent from a core that predates it.
 */
liveSeq: number, };

export type SubscriptionMode = "replay" | "snapshot";

/**
 * What became of the message a takeover named.
 */
export type TakeoverMessage = "successor" | "queued" | "consumed";

/**
 * Why a takeover was refused. The checks run in this order, before anything is changed, and the first that applies is named.
 */
export type TakeoverRefusal = "noRunningTurn" | "turnNotTakeable" | "stopClaimed" | "takenOver" | "tooLate" | "turnMismatch" | "messageUndeliverable";

/**
 * Active-state flags of a loaded thread (Codex flags plus EasyHub's).
 */
export type ThreadActiveFlag = "waitingOnApproval" | "waitingOnUserInput" | "quotaWaiting" | "goalActive" | "backgroundJobs";

/**
 * Params of `thread/agentControl`.
 */
export type ThreadAgentControlParams = { opId: OpId, threadId?: ThreadId, args?: JsonValue, };

export type ThreadAgents = { agentWorkers: Array<JsonValue>, agentJobs: Array<JsonValue>, agentScope: JsonValue | null, };

/**
 * `thread/approval/answerNotification`: the approval the notification was about, in the thread it waits in.
 */
export type ThreadApprovalAnswerNotificationParams = { threadId: ThreadId, approvalId: string, action: ApprovalNotificationAction, };

export type ThreadApprovalAnswerNotificationResponse = { outcome: ApprovalNotificationOutcome, };

/**
 * `thread/approval/answer`: a card's decision on the approval request `approval_id` (the server request's id) of the thread it
 * waits in, the `result` a server-request response would carry.
 */
export type ThreadApprovalAnswerParams = { threadId: ThreadId, approvalId: string, result: JsonValue, };

/**
 * `accepted`: this decision resolved the request; `false` when it was resolved or resolving already (Node's
 * `resolveToolApprovalForSession` result).
 */
export type ThreadApprovalAnswerResponse = { accepted: boolean, };

export type ThreadApprovals = { toolApprovalResult?: ToolApprovalResult, handoffQuestions?: Array<JsonValue>, };

/**
 * Params of `thread/askSide`.
 */
export type ThreadAskSideParams = { opId: OpId, threadId?: ThreadId, question: string,
/**
 * A question the client asks on its own, not one the user typed (a guess at the user's next message): it goes out
 * as written, never compacts the session to make room, and a reply that is no answer is the empty text.
 */
background?: boolean, };

export type ThreadBackgroundTerminalParams = { threadId: ThreadId, opId: OpId, taskId: string, };

/**
 * Params of `thread/cancelSide`.
 */
export type ThreadCancelSideParams = { opId: OpId, threadId?: ThreadId, targetThreadId?: ThreadId,
/**
 * Cancel only an in-flight background side question (never a user-initiated foreground `/btw`).
 */
backgroundOnly?: boolean, };

export type ThreadClearParams = { threadId: ThreadId, opId: OpId, rebuildPrompt?: boolean, };

/**
 * Params of `thread/clearSessionChangeHistory`.
 */
export type ThreadClearSessionChangeHistoryParams = { opId: OpId, threadId?: ThreadId, };

export type ThreadCompactStartParams = { threadId: ThreadId, opId: OpId, options?: JsonValue, };

export type ThreadContext = { contextPercent?: number, contextTokens?: number, contextDefaultPercent?: number, contextWindow: number, displayContextWindow: number, autoCompactTokenLimit: number, stats?: JsonValue, rawContextWindow?: number, effectiveContextWindowPercent?: number, compactBoundaryTokens?: number, };

/**
 * Params of `thread/contextStatus`.
 */
export type ThreadContextStatusParams = { threadId?: ThreadId, options?: JsonValue, };

export type ThreadContinueInModelParams = { threadId: ThreadId, opId: OpId, route: ModelSelection, };

export type ThreadDeleteParams = { threadId: ThreadId, opId: OpId,
/**
 * Today's `deleteSessionIfIdle` expectation (e.g. `{lastUsedAt}`); not idle → the reply `{deleted: false, reason}`, never an error.
 */
ifIdle?: JsonValue, };

export type ThreadFinalAnswerReadParams = { threadId: ThreadId, startedAt: number, };

export type ThreadForkParams = {
/**
 * The source thread; it is never changed.
 */
threadId: ThreadId, opId: OpId,
/**
 * Inherit into this existing empty thread (today's `inheritFrom`); absent creates a new thread.
 */
intoThreadId?: ThreadId, route?: ModelSelection, compact?: boolean, };

/**
 * One publication of the session's state as Node's frame publisher made it (`frame-batched-store.mjs`): the changes
 * since the previous `thread/frame` are one state, and `structureRevision` goes up by one when they changed the rows'
 * structure. Only a reader that shows Node's frames (the phone) reads it; the other notifications are unchanged.
 */
export type ThreadFrameParams = { threadId: ThreadId, structureChanged: boolean, };

/**
 * Params of `thread/getBranchMenu`.
 */
export type ThreadGetBranchMenuParams = { threadId?: ThreadId, };

/**
 * Params of `thread/getSessionUsage`.
 */
export type ThreadGetSessionUsageParams = { threadId?: ThreadId, options?: JsonValue, };

/**
 * Params of `thread/getSessionWorktreeWork`.
 */
export type ThreadGetSessionWorktreeWorkParams = { threadId?: ThreadId, input?: JsonValue, };

export type ThreadGoalControlParams = { threadId: ThreadId, opId: OpId,
/**
 * Today's `goalControl` action other than set/clear.
 */
action: string, args?: JsonValue, };

export type ThreadGoalSetParams = { threadId: ThreadId, opId: OpId, goal: JsonValue, };

export type ThreadHistoryResetParams = { threadId: ThreadId, reason: HistoryResetReason,
/**
 * Items after this one are discarded; absent for `clear`.
 */
fromItemId?: ItemId,
/**
 * `hasOlder` of the thread's transcript after the reset: the only change of
 * that flag outside a snapshot.
 */
hasOlder: boolean, };

export type ThreadIdParams = { threadId: ThreadId, };

/**
 * Params of `thread/imageRecovery`.
 */
export type ThreadImageRecoveryParams = { opId: OpId, threadId?: ThreadId, action: ImageRecoveryAction, };

/**
 * Params of `thread/inheritancePreflight`.
 */
export type ThreadInheritancePreflightParams = { threadId?: ThreadId, sourceThreadId?: ThreadId, selection?: JsonValue, };

export type ThreadItem = { "type": "userMessage", id: ItemId, content: Array<UserInput>,
/**
 * Device that submitted the prompt (host-stamped).
 */
device?: string,
/**
 * The client correlation id of the submit.
 */
clientSubmissionId?: string,
/**
 * The turn's change-record key (what review reads and reverts address).
 */
checkpointId?: string, appliedSkills?: Array<string>,
/**
 * The row text Node shows, chips included; the client's `user` row `text`.
 * Computed at commit (migration: for 1.4.5 history).
 */
displayText: string,
/**
 * Whether the prompt belongs in the composer's prompt history.
 * Computed at commit (migration: for 1.4.5 history).
 */
countsForPromptHistory: boolean,
/**
 * Sender, attachments, reactions and the other facts of the row.
 */
details?: UserRowDetails, meta: ItemMeta, } | { "type": "agentMessage", id: ItemId, text: MaybeBlob<string>,
/**
 * Tool use an imported assistant message recorded (Node `importedToolRuns`); the
 * client draws each as tool cards. Empty for every other message.
 */
importedToolRuns?: Array<ImportedToolRun>, meta: ItemMeta, } | { "type": "reasoning", id: ItemId, summary: Array<string>, content: Array<string>, meta: ItemMeta, } | { "type": "contextCompaction", id: ItemId, summary?: MaybeBlob<string>,
/**
 * How it ended; the divider's label (`Conversation compacted`, `Compact failed`, …) and
 * stats are `meta.label` and `meta.detail`.
 */
status?: CompactionStatus, meta: ItemMeta, } | { "type": "subAgentActivity", id: ItemId, agent: string, threadId?: ThreadId, meta: ItemMeta, } | { "type": "toolCall", id: ItemId, name: string, input: JsonValue, output?: MaybeBlob<JsonValue>,
/**
 * The tool row's shared facts (call id, display args/result, timing, aggregate).
 */
run?: ToolRun, meta: ItemMeta, } | { "type": "turnEnd", id: ItemId, status: TurnEndStatus, elapsedMs: number, verb?: string, checkpointId?: string,
/**
 * The turn's last assistant row, on a `done` end.
 */
finalAssistantId?: ItemId,
/**
 * A `failed` end's reason, details, error kind and quota stop.
 */
detail?: string, errorDetails?: string, errorKind?: { [key in string]?: JsonValue }, quota?: { [key in string]?: JsonValue }, skippedFallbacks?: Array<SkippedFallback>, meta: ItemMeta, } | { "type": "statusRow", id: ItemId, kind: string, meta: ItemMeta, } | { "type": "roomRow", id: ItemId, room: RoomLine, text: MaybeBlob<string>, attachments?: Array<MessageAttachment>, images?: Array<ImageChip>, reactions?: Array<MessageReaction>, meta: ItemMeta, } | { "type": "agentJob", id: ItemId, tag?: string, taskId?: string, meta: ItemMeta, };

export type ThreadItemsListParams = { threadId: ThreadId, turnId?: TurnId, cursor?: ItemsCursor, limit?: number, sortDirection?: SortDirection, byteBudget?: number, };

export type ThreadItemsListResponse = { data: Array<ThreadItem>, hasOlder: boolean, hasNewer: boolean, nextCursor?: string, backwardsCursor?: string, };

export type ThreadItemsReadParams = { threadId: ThreadId, itemIds: Array<ItemId>, turnId?: TurnId, };

export type ThreadItemsReadResponse = { items: Array<ThreadItem>, };

export type ThreadListParams = { cursor?: string, limit?: number, sortKey?: string, sortDirection?: SortDirection, archived?: boolean, cwd?: string, searchTerm?: string, };

export type ThreadListResponse = { data: Array<ThreadSummary>, nextCursor?: string, backwardsCursor?: string, };

/**
 * Params of `thread/listShellJobs`.
 */
export type ThreadListShellJobsParams = { threadId?: ThreadId, };

/**
 * Params of `thread/listStoppableShellJobs`.
 */
export type ThreadListStoppableShellJobsParams = { threadId?: ThreadId, };

/**
 * Params of `thread/mergeWorkspace`.
 */
export type ThreadMergeWorkspaceParams = { opId: OpId, threadId?: ThreadId, input: JsonValue, };

export type ThreadMetadataUpdateParams = { threadId: ThreadId, opId: OpId, favorite?: boolean,
/**
 * Today's `setSessionProject`.
 */
projectPath?: string, };

export type ThreadModelMessagesListParams = { threadId: ThreadId, start: number, limit?: number, };

export type ThreadNameSetParams = { threadId: ThreadId, opId: OpId, title: string, };

export type ThreadNameUpdatedParams = { threadId: ThreadId, title: string, };

/**
 * `thread/notification`: a runtime notification (a finished background task, a channel
 * message) as Node's `runtime.onNotification` delivers it. The delivered text also lands as
 * a `task-notification` user row; this is the live event with its status.
 */
export type ThreadNotificationParams = { threadId: ThreadId, turnId?: TurnId, content: string,
/**
 * Node's `meta`; `meta.status` is `completed`, `failed`, `cancelled`, `canceled` or
 * `timed_out` when the notification settles a task.
 */
meta: JsonValue, };

export type ThreadOpParams = { threadId: ThreadId, opId: OpId, };

export type ThreadPageParams = { threadId: ThreadId, cursor?: string, limit?: number, };

/**
 * Params of `thread/pushNotice`.
 */
export type ThreadPushNoticeParams = { opId: OpId, threadId?: ThreadId, text: string, level?: string, };

export type ThreadQueueChangedParams = { threadId: ThreadId, queued: Array<JsonValue>, };

export type ThreadQueueDeleteParams = { threadId: ThreadId, opId: OpId,
/**
 * Absent with `restore`: every queued entry is handed back (today's `restoreQueued` with no id).
 */
queuedId?: QueuedId,
/**
 * Today's `restoreQueued` submission identity.
 */
submissionId?: string,
/**
 * Hand the entry back to the composer.
 */
restore: boolean,
/**
 * The composer's text when the entry is handed back (today's `restoreQueued` first
 * argument): the reply's `text` ends with it.
 */
currentText?: string, };

export type ThreadReadParams = { threadId: ThreadId, window?: ResumeWindow, includeTurns?: boolean, };

export type ThreadReadResponse = { thread: ThreadSummary, state: ThreadState, items: Array<ThreadItem>, hasOlder: boolean, turns?: Array<Turn>, };

export type ThreadReadStateUpdateParams = { threadId: ThreadId, opId: OpId, messageCount: number, consumedUnread?: boolean, };

/**
 * Params of `thread/reapplyTurnChanges`.
 */
export type ThreadReapplyTurnChangesParams = { opId: OpId, threadId?: ThreadId, checkpointId: string, file: JsonValue, revision: number, };

/**
 * Params of `thread/rememberPromptHistory`.
 */
export type ThreadRememberPromptHistoryParams = { threadId: ThreadId, opId: OpId, text: string, };

/**
 * Params of `thread/requestWorktree`.
 */
export type ThreadRequestWorktreeParams = { opId: OpId, threadId?: ThreadId, input: JsonValue, };

/**
 * Params of `thread/resizeImage`.
 */
export type ThreadResizeImageParams = { opId: OpId, threadId?: ThreadId, input: JsonValue, };

/**
 * Params of `thread/restoreOlderTranscript` and `thread/restoreNewerTranscript`.
 */
export type ThreadRestoreTranscriptParams = { threadId?: ThreadId, };

export type ThreadResumeParams = { threadId: ThreadId, window: ResumeWindow, resumeFrom?: ThreadResumePosition,
/**
 * `true`: the positioned projection. The subscription holds ranges of the transcript, first the newest rows
 * `window` asks for with what the running turn depends on, changed with `thread/window/set`; transcript events
 * reach it as `thread/transcript/changed`. Absent or `false`: the feed as it was.
 */
positionedWindow?: boolean, };

/**
 * Thread resume position: replay requires an equal window (P §6.3 rule 3).
 */
export type ThreadResumePosition = { epoch: FeedEpoch, seq: number, window: ResumeWindow, subscriptionId?: SubscriptionId, windowVersion?: number, };

export type ThreadResumeResponse = { thread: ThreadSummary, subscription: Subscription, };

/**
 * Params of `thread/revertTurnChanges`.
 */
export type ThreadRevertTurnChangesParams = { opId: OpId, threadId?: ThreadId, checkpointId: string, file: JsonValue, revision: number, };

/**
 * Params of `thread/revertTurnReviewFile`.
 */
export type ThreadRevertTurnReviewFileParams = { opId: OpId, threadId?: ThreadId, file: string, checkpointId?: string, };

/**
 * Params of `thread/revertTurnReview`.
 */
export type ThreadRevertTurnReviewParams = { opId: OpId, threadId?: ThreadId, checkpointId?: string, };

export type ThreadRewindParams = { threadId: ThreadId, opId: OpId, itemId: ItemId, restoreFiles?: boolean, };

/**
 * `thread/rewindTargets/list`.
 */
export type ThreadRewindTargetsListParams = { threadId: ThreadId, cursor?: string, limit?: number, };

export type ThreadRewindTargetsListResponse = {
/**
 * Newest first.
 */
data: Array<RewindTarget>, nextCursor?: string, };

/**
 * A group room's log as its views see it while the room runs (Node `agent-room-views.ts`
 * `decorateRoomSnapshot`, pushed with the room's session state): the client lays it over the
 * room log thread's own fields. Absent when the room has no exchange state and no handed-off
 * questions.
 */
export type ThreadRoomView = {
/**
 * The room has an exchange state: the log reads busy (so the composer offers stop).
 */
busy: boolean,
/**
 * The speaking member's pending approval, as Node's queue presents it (`toolApproval`).
 */
toolApproval?: JsonValue,
/**
 * The typing row naming who speaks (`{ kind: 'notice', id, tone: 'info', text, room: { kind:
 * 'typing', speaker, name } }`), shown after the transcript.
 */
typing?: JsonValue,
/**
 * The supervisor is choosing the next speaker (between two members' turns, or before the first): `typing` is then the
 * hand-off row, which names nobody, so the band keeps its place until the next speaker replaces it or the room finishes.
 */
deciding?: boolean,
/**
 * The questions of sessions the members handed work to, while they wait.
 */
handoffQuestions?: Array<JsonValue>, };

export type ThreadRoute = {
/**
 * Always sent, `null` before the conversation has a provider (context-state.mjs `routeState`: `runtime.sessionProvider ?? null`).
 */
sessionProvider?: string, sessionModel?: string, fast?: boolean, fastCapable?: boolean, autoEffort?: boolean, effortAuto?: boolean, modelParameters?: { [key in string]?: string }, selectedContextWindow?: number, effort?: string, provider?: string, model?: string, turnEffort?: string, effortOptions?: Array<JsonValue>, cwd?: string, sessionForkedFrom?: string, systemShell?: JsonValue, webSearchRoute?: JsonValue, autoClear?: JsonValue, };

export type ThreadRuntime = { busy: boolean,
/**
 * The turn that is running; absent while none is. A turn's end is written once, when the turn closes: an end of
 * another turn than this one closed a turn that is over, whatever `busy` says.
 */
turnId?: TurnId, commandBusy: boolean, thinking?: JsonValue, spinner?: JsonValue, commandStatus?: JsonValue, progressHint?: JsonValue, activeTools?: JsonValue, storage?: StorageState,
/**
 * Provider keepalives seen while no content arrives (SPEC §4.9), epoch ms.
 */
waitingOnProviderSince?: number, clientHostPid?: number, toasts: Array<JsonValue>, activeToolSummary?: string, toolMode?: string, setupChanged?: JsonValue, };

export type ThreadSearchParams = { query: string, };

/**
 * Params of the `thread/<section>/updated` notifications: one typed section of the projection.
 */
export type ThreadSectionParams<T> = { threadId: ThreadId, value: T, };

/**
 * Params of `thread/selectBranch`.
 */
export type ThreadSelectBranchParams = { opId: OpId, threadId?: ThreadId, input: JsonValue, };

/**
 * The session options Node's `createEasyHubSessionRuntime` takes (headless exec sets all of
 * them, `headless-exec.mjs` `createHeadlessSessionRuntime`). Stored in the thread's header.
 */
export type ThreadSessionOptions = {
/**
 * Node default `interactive`.
 */
toolProfile?: ToolProfile,
/**
 * Node default `full`.
 */
toolMode?: SessionToolMode,
/**
 * Node default none: approvals go to a person. Under `implicit` every approval ask is
 * denied at once with Node's text, as when no approval UI is wired.
 */
approvalMode?: ApprovalMode,
/**
 * Node default `false`: the session may not delegate to agents.
 */
disallowDelegation?: boolean,
/**
 * Node default `true`: finished background work wakes the session.
 */
autoWakeCompletions?: boolean,
/**
 * The web-search feature switch for this session (`EASYHUB_FEATURE_WEB_SEARCH`).
 */
webSearch?: boolean,
/**
 * The memory feature switch for this session (`EASYHUB_FEATURE_MEMORY`).
 */
memory?: boolean, };

/**
 * Params of `thread/setCwd`.
 */
export type ThreadSetCwdParams = { opId: OpId, threadId?: ThreadId, path: string, };

/**
 * Params of `thread/setEffort`.
 */
export type ThreadSetEffortParams = { opId: OpId, threadId?: ThreadId, value: string, options?: JsonValue, };

/**
 * Params of `thread/setOrchestrationMode`.
 */
export type ThreadSetOrchestrationModeParams = { opId: OpId, threadId?: ThreadId, mode: string, options?: JsonValue, };

/**
 * Params of `thread/setOutputStyle`.
 */
export type ThreadSetOutputStyleParams = { opId: OpId, threadId?: ThreadId, value: string, };

/**
 * Params of `thread/setProgressHint`.
 */
export type ThreadSetProgressHintParams = { threadId?: ThreadId,
/**
 * Absent or empty: the hint is cleared.
 */
text?: string,
/**
 * `info` when not sent.
 */
tone?: string,
/**
 * A finite number is rounded and held in 0..=100.
 */
percent?: number, };

/**
 * Params of `thread/setToolMode`.
 */
export type ThreadSetToolModeParams = { opId: OpId, threadId?: ThreadId, mode: string, };

/**
 * Params of `thread/setWorkflow`.
 */
export type ThreadSetWorkflowParams = { opId: OpId, threadId?: ThreadId, workflowId: string, options?: JsonValue, };

export type ThreadSnapshotParams = { thread: ThreadSummary, state: ThreadState, items: Array<ThreadItem>, hasOlder: boolean,
/**
 * On the snapshot of a positioned subscription: the ranges it holds from this snapshot on. `items` are then the
 * rows no record holds (the running turn's in-progress items and live-only rows), every one of them whatever the
 * window asked for, and the stored records are in `window.added`. A record shown and not yet stored is in
 * neither: it arrives as its unit once it is stored.
 */
window?: SnapshotWindow, };

/**
 * Params of `thread/stageAttachmentOriginal`.
 */
export type ThreadStageAttachmentOriginalParams = { opId: OpId, threadId?: ThreadId, input: JsonValue, };

/**
 * `thread/stage/updated`: a run stage a client shows as its status, not a transcript row (Node's `onStageChange`
 * relayed to the turn's `applyStageChange`: the spinner's mode and verb), with the stage's detail.
 */
export type ThreadStageUpdatedParams = { threadId: ThreadId, stage: string, detail?: JsonValue, };

export type ThreadStartKind = "project" | "projectTask" | "task" | "control";

export type ThreadStartParams = { opId: OpId, kind: ThreadStartKind, projectPath?: string, draft?: NewTaskDraft,
/**
 * Starts the first turn in the same request (today's `submitNewTask`).
 */
initialInput?: TurnInput,
/**
 * How the session runs; absent is an interactive session (Node's defaults).
 */
session?: ThreadSessionOptions, };

export type ThreadStartResponse = { thread: ThreadSummary, turn?: TurnStartResponse, };

export type ThreadStartedParams = { thread: ThreadSummary, };

/**
 * The runtime projection of one thread (today's `DesktopSessionState` fields,
 * grouped as the thread-feed notifications of P §5.1 carry them).
 */
export type ThreadState = { title?: string, runtime?: ThreadRuntime, route?: ThreadRoute, context?: ThreadContext, todo?: JsonValue, goal?: JsonValue, queued?: Array<JsonValue>, quotaResume?: QuotaResume, agents?: ThreadAgents, shellJobs?: JsonValue, workflow?: ThreadWorkflow, workspace?: JsonValue, approvals?: ThreadApprovals, promptRestore?: PromptRestore, providerAccountChange?: ProviderAccountChange, remoteEnabled?: boolean,
/**
 * The setup tool's desktop request, from the notice until it is claimed or its claim window
 * ends.
 */
setupUiRequest?: SetupUiRequest,
/**
 * A group room log's view while the room runs (`thread/roomView/updated`).
 */
roomView?: ThreadRoomView,
/**
 * The composer's Up-arrow recall (today's `promptHistoryList`, Node's merged list): the
 * thread's user prompts over the whole transcript plus the per-folder saved prompt
 * history of its cwd, newest first, trimmed, at most `PROMPT_HISTORY_LIMIT` (50), one
 * entry per whitespace-collapsed text.
 */
promptHistoryList?: Array<string>, };

export type ThreadStatus = { "type": "notLoaded" } | { "type": "idle" } | { "type": "systemError" } | { "type": "active", activeFlags: Array<ThreadActiveFlag>, };

export type ThreadStatusChangedParams = { threadId: ThreadId, status: ThreadStatus, };

/**
 * One list row (today's `DesktopSessionSummary`), live on the app feed as
 * `thread/summary/updated`.
 */
export type ThreadSummary = { id: ThreadId, preview: string, title: string, updatedAt: number, messageCount: number, cwd: string,
/**
 * Today's `DesktopSessionClassification`.
 */
classification: JsonValue, projectPath?: string, status?: ThreadStatus, parentThreadId?: ThreadId,
/**
 * Inherit source (`inheritedFromSessionId` today).
 */
forkedFromId?: ThreadId, agentSession?: boolean, activityAt?: number, incomingTail?: number[], compactCount?: number, readMessageCount?: number, readRevision?: number, working?: boolean, leadWorking?: boolean, agentWorking?: boolean, awaitingApproval?: boolean, awaitingQuestion?: boolean, archived?: boolean, favorite?: boolean, agentHome?: string, agentDeleted?: boolean, taskAgent?: string, handedBy?: Array<string>, taskFrom?: string, readWith?: ThreadId, sessionMode?: string,
/**
 * Today's `DesktopAgentRoomSummary`.
 */
agentRoom?: JsonValue, lastMessagePreview?: string,
/**
 * Today's `RoutineProvenance`.
 */
lastMessageRoutine?: JsonValue, sourceType?: string, sourceName?: string, provider?: string, model?: string, createdAt?: number,
/**
 * Today's `DesktopSessionWorkspace`.
 */
workspace?: JsonValue, };

export type ThreadSummaryUpdatedParams = { thread: ThreadSummary, };

/**
 * Params of `thread/switchContext`.
 */
export type ThreadSwitchContextParams = { opId: OpId, threadId?: ThreadId, input?: JsonValue, };

/**
 * `thread/transcript/changed`: a transcript event of the positioned projection, in one of two forms.
 *
 * Without `change` it is a feed frame with a seq of its own: the place of a frame that tells every other
 * subscription a record's rows, with whatever that frame carries beside the transcript. It never carries a row.
 *
 * With `change` it is a stored record's unit, sent to the subscriptions whose grants hold the record and to no
 * other, once the record is stored and whenever it then reads differently. It takes no seq of its own: it stands at
 * `atFeedPosition`, as `thread/window/changed` does.
 */
export type ThreadTranscriptChangedParams = { threadId: ThreadId,
/**
 * The lineage the change belongs to; ranges of another one do not hold it.
 */
lineage: number, turnId?: TurnId, change?: TranscriptChange,
/**
 * Present with `change`: the feed position the change stands at.
 */
atFeedPosition?: FeedPosition,
/**
 * As on `item/completed`.
 */
roomView?: ThreadRoomView | null, };

export type ThreadTurnsListParams = { threadId: ThreadId, cursor?: string, limit?: number, sortDirection?: SortDirection, itemsView?: boolean, };

export type ThreadTurnsListResponse = { data: Array<Turn>, nextCursor?: string, };

export type ThreadValueParams = { threadId: ThreadId, value: JsonValue, };

/**
 * `thread/window/changed`: the ranges a positioned subscription holds from `atFeedPosition` on. It sits in the
 * subscription's lane at that position, as a snapshot does: every frame through it was delivered by the ranges
 * before, every later one by these. Its feed stamp is `atFeedPosition`, which it does not advance.
 */
export type ThreadWindowChangedParams = { threadId: ThreadId, subscriptionId: SubscriptionId,
/**
 * The `thread/window/set` this answers; absent when the core changed the ranges (a lineage change).
 */
requestId?: string, windowVersion: number, lineage: number, atFeedPosition: FeedPosition,
/**
 * Every range held now; one held before with the same `id` and not in `added` is unchanged.
 */
ranges: Array<WindowRange>,
/**
 * The ids of ranges no longer held. Their rows may be dropped now; no row body is sent for them.
 */
removed: Array<string>, added: Array<WindowAdded>, followTail: boolean, };

/**
 * `thread/window/set`. A range held and not named in `want` is released. The call returning grants nothing and
 * releases nothing: rows are dropped when `thread/window/changed` says so.
 */
export type ThreadWindowSetParams = { threadId: ThreadId, subscriptionId: SubscriptionId,
/**
 * The `windowVersion` whose ranges `want` was made from; another version standing refuses the call.
 */
baseWindowVersion: number, requestId: string, want: WindowWant, };

export type ThreadWindowSetResponse = { requestId: string, };

export type ThreadWorkflow = { workflow?: JsonValue, orchestrationMode?: OrchestrationMode, pendingWorkflowSwitch?: boolean, pendingOrchestrationModeSwitch?: boolean, };

export type TokenUsageUpdatedParams = { threadId: ThreadId, usage: JsonValue, };

export type ToolApprovalKind = "shell" | "patch" | "mcp" | "builtin" | "outbound" | "humanGate";

export type ToolApprovalRequestParams = { kind: ToolApprovalKind, tool: string,
/**
 * The card content (tool input, editable fields, reason).
 */
request: JsonValue, threadId: ThreadId, turnId?: TurnId, itemId?: ItemId,
/**
 * Top-level chat that shows a sub-agent's request.
 */
surfaceThreadId?: ThreadId,
/**
 * Delegation chain from the surface thread to the asking thread.
 */
chain?: Array<ThreadId>, requestedAt: number, expiresAt?: number,
/**
 * Per-surface presentation order; the lowest is the active card (P §8.5).
 */
order: number, };

export type ToolBatchPhase = "started" | "completed";

/**
 * `thread/toolBatch/updated`: the tool calls of one model response run together (Node
 * `tool.batch.*`). Batch ids are `tool_batch_<request index>`.
 */
export type ToolBatchUpdatedParams = { threadId: ThreadId, turnId: TurnId, batchId: string, phase: ToolBatchPhase,
/**
 * On `completed`.
 */
iteration?: number,
/**
 * On `completed`: the calls the batch ran.
 */
calls?: number,
/**
 * On `completed`.
 */
durationMs?: number, };

/**
 * The size a client shows a tool's output at: its first lines lines, at most chars characters.
 */
export type ToolOutputDisplay = { chars: number, lines: number, };

/**
 * `normalizeToolProfile`'s value set.
 */
export type ToolProfile = "interactive" | "headless" | "heartbeat";

/**
 * What a positioned transcript change does to the rows a subscription holds. There is no "replace, or append when
 * missing": a subscription that does not hold `position` is sent no change at all.
 */
export type TranscriptChange = { "op": "insert", after?: string, unit: TranscriptUnit, } | { "op": "replace", unit: TranscriptUnit, } | { "op": "remove", position: string, };

/**
 * One stored record's rows in the positioned projection, as a page of the record reads: they travel together, oldest
 * first, with the results of the calls they opened, the archived mark, and the dividers that follow the record on its
 * last row (`meta.ext.dividersAfter`). Wherever a unit is sent (a snapshot, a range, a change) it is this one.
 */
export type TranscriptUnit = {
/**
 * The occurrence: opaque, of one lineage of this thread, the one position its record has, and a
 * `thread/items/list` cursor in either direction.
 */
position: string, items: Array<ThreadItem>,
/**
 * The occurrence's exact ordinal in its lineage's log order: what a client indexes the units it holds by. A
 * position is not made of it, and positions are never parsed or compared for order. Absent from a unit that
 * states none.
 */
ordinal?: number, };

export type Turn = { id: TurnId, status: TurnStatus, startedAt?: number, completedAt?: number, error?: TurnError,
/**
 * The model's stop reason of the turn's final answer (Node `result.stopReason`, a provider
 * string such as `end_turn`); on a completed turn only.
 */
stopReason?: string,
/**
 * Why the turn ended where it did (Node `result.terminationReason`; `refusal` is the one
 * the headless result treats as an error); on a completed turn only.
 */
terminationReason?: string,
/**
 * The history position of the turn's oldest stored row: a `thread/items/list` cursor, read on from it or back
 * from it. Absent when none of the turn's rows is stored.
 */
startPosition?: string,
/**
 * The history position of the turn's newest stored row, as `start_position`.
 */
endPosition?: string,
/**
 * Present only when the read asked for items (`itemsView`).
 */
items?: Array<ThreadItem>, };

/**
 * How a turn ended (`turndone.status`).
 */
export type TurnEndStatus = "done" | "failed" | "cancelled";

/**
 * Why a turn failed: an error reason object (`{reason, …}`, P §10) and,
 * for provider failures, the typed upstream detail.
 */
export type TurnError = { message: string,
/**
 * `{reason, …typed fields}` exactly as in JSON-RPC error `data` (P §10).
 */
data: JsonValue, providerError?: ProviderErrorDetail, };

export type TurnInput = { prompt: PromptContent, options?: SubmitOptions, };

export type TurnInterruptParams = { threadId: ThreadId,
/**
 * Absent: the thread's active turn (Node's `abortSession` named none), or, with none running, the idle stop.
 */
turnId?: TurnId,
/**
 * Rewind a submitted prompt only when the composer was empty at cancel.
 */
restorePrompt?: boolean, submissionId?: string, };

/**
 * The C0 reply (R12, amended): what Node's `abortSession` answered. A named or active turn's stop is
 * `cancelRequested: true` with its `turnId`; a thread with no active turn and no turn named is idle
 * (`cancelRequested: false`, no `turnId`), and `submissionId` then hands a queued submission back.
 */
export type TurnInterruptResponse = {
/**
 * A running turn was cancelled.
 */
cancelRequested: boolean, turnId?: TurnId,
/**
 * Node's `aborted`: the stop took a running turn.
 */
aborted: boolean,
/**
 * The prompt handed back to the composer of the device that cancelled; empty when the prompt stays in the
 * transcript, or travels to the device that sent it through `thread/promptRestore`.
 */
restoreText: string,
/**
 * The pasted images and texts of the handed-back prompt, read from the attachment store.
 */
pastedImages?: JsonValue, pastedTexts?: JsonValue,
/**
 * The pasted images and texts a queued steering prompt left unrestored, for the client to discard.
 */
discardPastedImages?: JsonValue, discardPastedTexts?: JsonValue,
/**
 * The submissions (`clientSubmissionId`) the handed-back text came from.
 */
restoredSubmissionIds: Array<string>,
/**
 * The file parts of the handed-back prompt.
 */
content?: JsonValue,
/**
 * An attachment that could not be read back (`N attachment(s) no longer available and dropped.`).
 */
notice?: string,
/**
 * `could-not-stop`: something was under way that the core could not stop. Absent otherwise, including Node's idle reply.
 */
reason?: string, };

export type TurnNotificationParams = { threadId: ThreadId, turn: Turn, };

export type TurnRetryFailedParams = { threadId: ThreadId, opId: OpId, turnKey: string, };

export type TurnStartParams = { threadId: ThreadId, opId: OpId, input: TurnInput, };

/**
 * `turn/start` answers once the input is a turn or a queued entry (X9).
 */
export type TurnStartResponse = { "kind": "started", turnId: TurnId, } | { "kind": "queued", queuedId: QueuedId, };

export type TurnStatus = "inProgress" | "completed" | "interrupted" | "failed";

export type TurnSteerParams = { threadId: ThreadId,
/**
 * Absent: the core steers the thread's active turn (today's `prioritizeQueued` names none).
 */
expectedTurnId?: TurnId, queuedId: QueuedId, };

/**
 * Fixed C0 reply (R12).
 */
export type TurnSteerResponse = {
/**
 * Always `true`.
 */
accepted: boolean, queuedId: QueuedId, };

/**
 * "Send now" on a queued message: the turn the user saw running ends taken over by that message, and the message starts
 * the next turn. One command: the thread decides it in one step against the turn that runs and the queue as they are then.
 */
export type TurnTakeoverParams = { threadId: ThreadId,
/**
 * The takeover's own id, the same for every send of it: a repeat is answered the first one's receipt.
 */
opId: OpId,
/**
 * The turn the user saw running. Any other turn, the one running now included, is left alone.
 */
turnId: TurnId,
/**
 * The queued message: its queue id, or the submission it answers (`clientSubmissionId`).
 */
queuedId: QueuedId, };

/**
 * The receipt of a takeover: what was decided, and what became of the message. A refusal changed nothing: no turn was
 * stopped, and nothing of the turn running now (its tools, approvals and background jobs) was touched.
 */
export type TurnTakeoverResponse = { "kind": "accepted",
/**
 * The turn the request named.
 */
turnId: TurnId,
/**
 * The message's queue id.
 */
queuedId: QueuedId,
/**
 * The submission the message answers (`clientSubmissionId`), which the row of the turn it starts carries.
 */
submissionId?: string,
/**
 * The takeover asked the named turn to stop for the message. False: that turn was already at its end and was left
 * to finish (taken as the next turn, no interruption).
 */
interruptRequested: boolean,
/**
 * Always `successor`.
 */
message: TakeoverMessage,
/**
 * The pasted images and texts of the taken-over turn's prompt, which is not handed back, for the client to discard.
 */
discardPastedImages?: JsonValue, discardPastedTexts?: JsonValue, } | { "kind": "refused",
/**
 * The turn the request named.
 */
turnId: TurnId,
/**
 * The message as the request named it.
 */
queuedId: QueuedId, reason: TakeoverRefusal, message: TakeoverMessage, };

export type UserInputRequestParams = {
/**
 * `ask_user` questions (including room hand-off questions).
 */
questions: Array<JsonValue>, threadId: ThreadId, turnId?: TurnId, itemId?: ItemId,
/**
 * Top-level chat that shows a sub-agent's request.
 */
surfaceThreadId?: ThreadId,
/**
 * Delegation chain from the surface thread to the asking thread.
 */
chain?: Array<ThreadId>, requestedAt: number, expiresAt?: number,
/**
 * Per-surface presentation order; the lowest is the active card (P §8.5).
 */
order: number, };

/**
 * Who and what a user row came from, beyond its content.
 */
export type UserRowDetails = {
/**
 * What the message is; absent for a typed prompt.
 */
source?: MessageSource, routineTrigger?: RoutineTrigger,
/**
 * The request of a `held-request` message; the client's row carries it as `heldRequest`.
 */
heldRequest?: HeldRequest,
/**
 * The sender (`lead` for the user's Lead session).
 */
sender?: string,
/**
 * The bot that sent the message (a bot's `session send`).
 */
fromAgent?: string,
/**
 * Delivered into the running turn (steering): the row's read mark.
 */
steered?: boolean,
/**
 * A person typed it, as its submission recorded (`meta.transcript.typed`): its text is shown as it is. A row without it may
 * be runtime text, which a client hides by its look.
 */
typed?: boolean,
/**
 * Every submission a merged queued batch delivered as this turn.
 */
submissionIds: Array<string>,
/**
 * The executions a woken batch delivered; `null` keeps the position of an entry that named none.
 */
consumedExecutionIds: Array<string | null>,
/**
 * The completions a woken batch of several delivered, each located in the row's text (see [`DeliveredCompletion`]).
 */
completions: Array<DeliveredCompletion>,
/**
 * Bot-to-bot chain position.
 */
hop?: number,
/**
 * The bots that handed the message on, sender last.
 */
botChain: Array<string>,
/**
 * A group-room member turn: the newest user row of the room log its prompt shows.
 */
roomRow?: string, attachments: Array<MessageAttachment>, images: Array<ImageChip>, imageRefs: Array<ImageRef>, reactions: Array<MessageReaction>, };

/**
 * The contents of a range newly held, or of the part of one newly held.
 */
export type WindowAdded = {
/**
 * The [`WindowRange::id`] the units belong to.
 */
range: string,
/**
 * Oldest first, as of `atFeedPosition`.
 */
units: Array<TranscriptUnit>, };

/**
 * One end of a granted range.
 */
export type WindowEdge = { "kind": "continuation", position: string, } | { "kind": "end" };

/**
 * A range of the transcript a subscription holds.
 */
export type WindowRange = {
/**
 * Names the range across window versions for as long as it is held.
 */
id: string, older: WindowEdge, newer: WindowEdge, };

/**
 * A range the client wants held.
 */
export type WindowRangeWant = { "at": "retain", id: string, } | { "at": "before", position: string, rows: number, } | { "at": "after", position: string, rows: number, } | { "at": "around", position: string, before: number, after: number, };

/**
 * What a subscription wants to hold: demand, which the core grants in `thread/window/changed`.
 */
export type WindowWant = { ranges: Array<WindowRangeWant>,
/**
 * Hold the newest rows and every row that arrives.
 */
followTail: boolean,
/**
 * Occurrences held wherever the ranges are (an open card, a prompt being edited).
 */
pinned: Array<string>, };
