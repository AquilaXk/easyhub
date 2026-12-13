// Generated from the Rust crates easyhub-protocol and easyhub-app-protocol
// (cargo test -p easyhub-app-protocol with EASYHUB_UPDATE_PROTOCOL_GOLDEN=1). Do not edit.

import type { RequestId } from "./rpc.ts";
import type { ApprovalRemember, ScopedFeedKind } from "./thread.ts";

/**
 * What a registered unit of work is. The first five make a stop wait; the last three only
 * keep an unattended core alive.
 */
export type ActivityKind = "turn" | "approvalWait" | "subAgent" | "scheduledRun" | "backgroundShell" | "goal" | "schedule" | "channel";

/**
 * One category entry of an aggregate tool card header (`categories` / `doneCategories`).
 */
export type AggregateCategory = { key: string, category: string, active: string, done: string, noun: string, pluralNoun: string, effect: boolean, count: number, };

export type AttachmentKind = "image" | "file" | "text";

/**
 * The picked file behind a resized image: its blob is kept while the record exists.
 */
export type AttachmentOriginal = { attachmentRef: string, mimeType: string, };

export type AutoEffortBase = "low" | "medium" | "high";

export type AutoEffortModule = { supported: boolean, enabled: boolean,
/**
 * The judge model is on disk.
 */
installed: boolean,
/**
 * A download is in flight, including the boot download the settings did not start.
 */
installing: boolean, ready: boolean,
/**
 * Why the judge last failed to load; empty when it loaded or never failed.
 */
lastError: string, info: EffortJudgeInfo, };

/**
 * Server-produced and embedded in store records, which parse it strictly.
 */
export type BlobDescriptor = { digest: BlobDigest, bytes: number, mediaType: string, };

/**
 * Content digest `sha256:<64 lowercase hex>`.
 */
export type BlobDigest = string;

/**
 * `{"blob":{"digest":"sha256:…","bytes":n,"mediaType":"…"}}`.
 */
export type BlobRef = { blob: BlobDescriptor, };

/**
 * WebSocket close codes (P §4.5, X17).
 */
export type CloseCode = 1000 | 1001 | 1003 | 1007 | 1008 | 1009 | 4000 | 4001 | 4002;

/**
 * How a compaction ended (the `status` of its divider row).
 */
export type CompactionStatus = "compacted" | "failed" | "no_change";

export type ConversationNotificationOverride = { target: NotificationTarget, setting: ConversationNotificationSetting, };

/**
 * An override in force; "inherit" is the absence of an entry.
 */
export type ConversationNotificationSetting = { "mode": "always" } | { "mode": "muted", until: number | null, };

/**
 * One completion a woken batch delivered, located in the row's joined text: the row's text is the entries' texts joined by a
 * newline, and `start`/`end` are the entry's own text as UTF-16 code unit offsets (`text.slice(start, end)` in JavaScript).
 */
export type DeliveredCompletion = {
/**
 * The execution the entry reports; absent for an entry that named none.
 */
executionId?: string,
/**
 * The job's surface (`agent`, `shell`, ...) as the queued entry recorded it.
 */
surface?: string,
/**
 * The job's final status as the queued entry recorded it.
 */
status?: string, start: number, end: number, };

/**
 * Feed a server notification travels on (P §6, DS §2.1).
 */
export type Delivery = "thread" | "app" | { "scoped": ScopedFeedKind } | "anyScoped" | "connection";

export type DeliveryState = "notSent" | "ambiguous" | "accepted";

/**
 * `files` of `WORKTREE_DIRTY`: a path preview, or a count (carry `too-large`).
 */
export type DirtyFiles = number | Array<string>;

/**
 * Structured detail of a coded domain failure, one variant per code that
 * carries details today (worktree, merge, room and schedule refusals). Fields
 * and their optionality are the union over every producer of that code.
 * Shared by core-api and the wire. The error's text is never here: it is the error's own
 * `message`, as Node's `error.message`.
 */
export type DomainErrorDetail = { "type": "worktreeBusyJobs", reason: string, outcome?: string, admission?: string, sessions?: Array<string>, entryId?: string, kept?: string, workers?: number, jobs?: number, shellJobs?: number, starting?: number, sessionId?: string, } | { "type": "worktreeDirty", reason?: string, operation?: string, count?: number, files?: DirtyFiles, paths?: Array<string>, maxFiles?: number, maxBytes?: number, head?: string, baseCommit?: string, recoveryRef?: string, restored?: boolean, cause?: string, restoreError?: string, entryId?: string, ignored?: Array<string>, } | { "type": "worktreeDirtyChoice", count: number, paths: Array<string>, } | { "type": "worktreeTargetMismatch", target?: string, current?: string, expected?: string, actual?: string, } | { "type": "worktreeUnmerged", commit?: string, entryId?: string, branch?: string, mergeTarget?: string, commits?: number, } | { "type": "worktreeProjectUnknown", projectPath?: string, reason?: string, } | { "type": "worktreeUnsupportedRepo", projectPath?: string, file?: string, line?: number, rel?: string, baseBranch?: string, branch?: string, } | { "type": "worktreePathUnsafe", entryId: string, path: string, reason?: string, links?: Array<string>, count?: number, } | { "type": "worktreeRevisionConflict", entryId?: string, remaining?: Array<RemovalRemnant>, branch?: string, txId?: string, expectedRevision?: number, revision?: number, } | { "type": "worktreeBranchOccupied", branch: string, path?: string,
/**
 * `session` or `external` (today's `kind`).
 */
kind?: string, sessionId?: string, } | { "type": "worktreeMissing", entryId?: string, worktreeId?: string, path?: string, } | { "type": "worktreeFileRecovery", entryId: string, path: string, recoveryRoot: string, } | { "type": "worktreeDefaultBranch", branch: string, } | { "type": "worktreeDiskInsufficient", requiredBytes: number, freeBytes?: number, path: string, reason?: string, } | { "type": "worktreeLargeRepoConfirm", estimateBytes: number, thresholdBytes: number, } | { "type": "worktreeProjectMismatch", projectPath: string, worktreeId?: string, worktreeProject?: string, repoCommonDir?: string, } | { "type": "worktreeRemovalIncomplete", entryId: string, path: string, retryable: boolean, remaining: Array<RemovalRemnant>, reason?: string, revision?: number, } | { "type": "mergeFailed", reason: string, source?: string, aborted?: boolean, } | { "type": "mergeTargetDirty", operation: string, files: Array<string>, count?: number, } | { "type": "roomMemberSwitchedOff", name: string, } | { "type": "scheduleNameTaken", name: string, } | { "type": "scheduleRenameRunning", name: string, } | { "type": "scheduleRenameReloadFailed", name: string, } | { "type": "mergeConflict", files: Array<string>, };

/**
 * Why the core is winding down (LR §5, SPEC R22). Shared by core-api and the wire.
 */
export type DrainReason = "update" | "quit" | "restart" | "noClients";

/**
 * The auto-effort judge model card (`effortJudgeInfo`).
 */
export type EffortJudgeInfo = { model: string, quantization: string, engine: string, device: string, modelBytes: number, ready: boolean, };

/**
 * The embedding model behind the memory module (`getEmbeddingInfo`).
 */
export type EmbeddingInfo = { model: string, dtype: string | null, dimensions: number | null,
/**
 * Empty until the model is loaded.
 */
device: string, engine: string, supported: boolean, };

export type EnabledModule = { enabled: boolean, };

/**
 * `{"reason": …, …typed fields}`.
 */
export type ErrorData = { "reason": "notInitialized" } | { "reason": "alreadyInitialized" } | { "reason": "clientOutdated", serverVersion: string, clientVersion: string, } | { "reason": "serverOutdated", serverVersion: string, clientVersion: string, } | { "reason": "unsupportedFeature", serverVersion: string, clientVersion: string, missingFeatures: Array<string>, } | { "reason": "serverShuttingDown", drainReason: DrainReason, } | { "reason": "coreMigrating", kind: string, done: number, total: number, } | { "reason": "catalogRebuilding", done: number, total: number, } | { "reason": "threadNotFound", threadId: ThreadId, } | { "reason": "threadClosing", threadId: ThreadId, } | { "reason": "turnNotActive", threadId: ThreadId, turnId?: TurnId, } | { "reason": "itemNotFound", threadId: ThreadId, itemId: ItemId, } | { "reason": "queuedEntryNotFound", threadId: ThreadId, queuedId: QueuedId, } | { "reason": "preconditionFailed", expected: JsonValue, actual: JsonValue, } | { "reason": "permissionDenied", method: string, origin: Origin, } | { "reason": "capabilityUnavailable", capability: string, detail: string, } | { "reason": "opFenced", opId: OpId, } | { "reason": "connectionClosed" } | { "reason": "storeDamaged", threadId: ThreadId, fileNo: number, offset: number, } | { "reason": "blobNotFound", digest: BlobDigest, } | { "reason": "itemTooLarge", limit: number, } | { "reason": "domainError", domain: string, code?: string, message?: string, detail?: DomainErrorDetail, } | { "reason": "methodNotFound", method: string, } | { "reason": "invalidParams", path: string, expected: string, } | { "reason": "opIdConflict", opId: OpId, } | { "reason": "opIdExpired", opId: OpId, watermark: string, } | { "reason": "opIdRequired" } | { "reason": "cursorInvalidated", threadId: ThreadId, historyRev: number, } | { "reason": "inputTooLarge", limit: number, } | { "reason": "internal", incidentId: string, } | { "reason": "barrierFailed", scope: string, ioKind: string, } | { "reason": "storageIndeterminate", scope: string, } | { "reason": "storageUnsupported", op: string, osError: string, } | { "reason": "externalOutcomeUnknown", opId: OpId, effect: string, target: string, } | { "reason": "providerError", provider: string, status?: number, kind: string, } | { "reason": "cancelled", by: string, } | { "reason": "blobCorrupt", digest: BlobDigest, } | { "reason": "inflightLimit", class: RequestClass, limit: number, } | { "reason": "windowFull", threadId: ThreadId, } | { "reason": "queueFull", queue: string, } | { "reason": "invalidServerRequestResponse", requestId: RequestId, detail: string, };

export type GpuVendor = "NVIDIA" | "Apple";

/**
 * A held request of an unattended run (Node `meta.heldRequest`, `normalizeHeldRequest`). The
 * desktop paints a pending one as an approval card and answers it with `id` through the
 * ordinary approval call; `status` and `device` show how it settled.
 */
export type HeldRequest = { id: string, status: HeldRequestStatus, agentId: string,
/**
 * `approval` unless the request says otherwise.
 */
kind: string, tool: string, target: string, reason: string,
/**
 * The outbound text the card may show; never a secret.
 */
payload?: string, action?: string, account?: string, editable?: Array<string>, details?: { [key in string]?: string },
/**
 * The remember scopes the request allows.
 */
remember?: Array<string>, run: HeldRun, expiresAt?: number, device?: string, };

export type HeldRequestStatus = "pending" | "approved" | "denied" | "expired";

/**
 * The run that was held.
 */
export type HeldRun = { kind: HeldRunKind, name: string, sessionId?: string, };

export type HeldRunKind = "schedule" | "webhook" | "room";

export type HumanGateResponse = "approve" | "deny" | "edit-and-approve" | "provide-secret" | "skip" | "done";

/**
 * Byte-free image metadata of a user row (`images`): its chip.
 */
export type ImageChip = { id?: ImageChipId, name: string, mimeType: string, bytes: number, attachmentRef?: string, };

/**
 * `id` of an image chip: the paste number or a string id.
 */
export type ImageChipId = bigint | string;

/**
 * The stored original of one restored `[Image: …]` line (`imageRefs`); an
 * image without a stored original has no `ref`, so later images keep their slot.
 */
export type ImageRef = { line: string, ref?: string, };

/**
 * One tool of an imported run: its name and how many times it ran.
 */
export type ImportedTool = { name: string, count: number, };

/**
 * A run of tool use inside an imported assistant message's text. `start`/`end` locate the
 * run's canonical line (`[ran tools: shell ×6, Read ×2]`) in `text` as UTF-16 code-unit
 * offsets, Node's string indices; the client keeps a run only where the text still holds
 * that line, and draws the text around the runs as assistant rows. The calls' results were
 * never imported.
 */
export type ImportedToolRun = { start: number, end: number, tools: Array<ImportedTool>, };

/**
 * A module with a separate install step (`office`, `tidy`, `visualize`, `media`).
 */
export type InstallableModule = { enabled: boolean, installed: boolean, };

export type InstructionFilesMode = "all" | "agents" | "claude" | "off";

/**
 * A transcript item; assigned when the item starts and never reused.
 */
export type ItemId = string;

/**
 * Attributes shared by every item (today's `DesktopTranscriptItem` common fields).
 */
export type ItemMeta = { turnId?: TurnId, at?: number, status?: ItemStatus, label?: string, detail?: string,
/**
 * Human-readable model label.
 */
model?: string,
/**
 * Actual route id.
 */
modelId?: string, provider?: string, agent?: string,
/**
 * The stable message id of the row's message (`meta.transcript.messageId`):
 * what a compaction's dropped-message ids and a room line's `room.id` name.
 */
messageId?: string,
/**
 * Delivered into the thread outside any turn (agent-home delivery).
 */
posted?: boolean,
/**
 * Remaining row attributes of today's transcript row.
 */
ext: { [key in string]?: JsonValue }, };

export type ItemStatus = "inProgress" | "completed" | "failed" | "declined" | "interrupted";

export type JsonValue = number | string | boolean | Array<JsonValue> | { [key in string]?: JsonValue } | null;

export type Limits = { maxInboundFrameBytes: number,
/**
 * Host role only (X17): raw BGRA bound of the pinned live-view size.
 */
maxMediaFrameBytes: number,
/**
 * `INLINE_MAX`.
 */
maxItemFieldBytes: number,
/**
 * Outbound non-snapshot frame bound.
 */
maxFrameBytes: number, queueBytes: number, controlReserveBytes: number, eventBudgetBytes: number,
/**
 * The ordered class's event room (events never dropped, P §6.5), apart from `queueBytes`:
 * one event of any size enters an empty room; behind it, events queue while the queued bytes
 * stay within this bound, and the connection closes 4000 when the peer has not drained them.
 */
orderedQueueBytes: number, maxSnapshotBytes: number, ringBytes: number, appRingBytes: number,
/**
 * Terminal feed replay ring, in characters (`REPLAY_BUFFER_LIMIT`).
 */
terminalRingChars: number, maxBlobPageBytes: number,
/**
 * Raw `blob/put` chunk bound, so the frame stays under `maxInboundFrameBytes` after base64.
 */
maxBlobPutChunkBytes: number,
/**
 * How much base64 payload of `transfer/writeChunk` and `blob/put` requests a sender may have sent and not yet had answered,
 * across every upload on one connection (`4 * ceil(rawChunkLength / 3)` per request; JSON, WebSocket and SSH overhead are not
 * counted, the frame bound covers the request's envelope). A core that states it also applies one upload's chunks (one
 * `transferId`, one blob `digest`) in the order they arrive, so a sender may pipeline them. The raw chunk of an upload is `maxBlobPutChunkBytes`. Interactive
 * calls never take part in this window.
 */
maxUploadInFlightBytes: number, maxConnections: number, heartbeatTickMs: number, maxProcesses: number,
/**
 * Per-terminal input buffer before socket reads pause (P §7.3).
 */
terminalInputBufferBytes: number, };

export type LocalDisk = { availableBytes: number | null, };

/**
 * Machine-readable reason why the local `git` tool is unavailable.
 */
export type LocalGitUnavailableCode = "notFound" | "envDisabled";

/**
 * One GPU. An Apple GPU reports its name and shared memory only.
 */
export type LocalGpu = { index?: number, uuid?: string, vendor: GpuVendor, name: string, memoryBytes: number, freeMemoryBytes?: number, };

export type LocalHardware = { platform: string, arch: string, gpu: LocalGpu | null, gpus: Array<LocalGpu>, supported: boolean,
/**
 * Detection still running.
 */
checking: boolean,
/**
 * Epoch ms of the last completed detection.
 */
checkedAt: number | null, error: string | null, };

/**
 * The model's latest request. A `running` one carries `queueWaitMs` only.
 */
export type LocalInference = { "state": "running", queueWaitMs: number, } | { "state": "complete" } & LocalInferenceEnd | { "state": "failed" } & LocalInferenceEnd;

/**
 * An ended request: every member is present, `null` when the request did not measure it.
 */
export type LocalInferenceEnd = {
/**
 * ISO time the request ended.
 */
at: string, queueWaitMs: number, durationMs: number, firstResponseMs: number | null, outputTokens: number | null, inputTokens: number | null, tokensPerSecond: number | null, error: string | null, };

export type LocalInstallPhase = "runtime" | "model";

export type LocalInstallState = "running" | "failed" | "paused" | "complete";

/**
 * A live installation job, or a paused partial download found on disk (no `jobId`).
 */
export type LocalInstallation = { jobId?: string, phase: LocalInstallPhase, modelId?: string | null, state: LocalInstallState,
/**
 * `preparing`, `verifying`, `paused`, `complete`, or a download stage.
 */
stage: string,
/**
 * `null` while unknown.
 */
percent: number | null, updatedAt?: number, error?: string | null,
/**
 * Paused partial downloads only.
 */
receivedBytes?: number, totalBytes?: number, };

/**
 * One catalog model (Node's `publicModel`).
 */
export type LocalModel = { id: string, name: string, description: string, sizeBytes: number, remainingDownloadBytes: number, estimatedVramBytes: number, minimumVramBytes: number,
/**
 * The user's context size; `null` runs the default.
 */
configuredContextWindow: number | null, defaultContextWindow: number, minContextWindow: number, maxContextWindow: number, contextWindow: number, runtimeContextWindow: number, supportsFunctionCalling?: boolean, supportsReasoning?: boolean, supportsImages: boolean, supportsReasoningSettings: boolean, architecture?: string, compatibility: string, revision?: string, capabilities?: LocalModelCapabilities, loadTimeMs?: number | null, inference?: LocalInference, verification?: LocalVerification, license: string, source: string, recommended: boolean,
/**
 * The GPU has the model's minimum VRAM.
 */
compatible: boolean,
/**
 * The weights file is complete.
 */
installed: boolean,
/**
 * Some file exists, complete or partial.
 */
present: boolean, };

/**
 * What the running server reported when a model loaded.
 */
export type LocalModelCapabilities = {
/**
 * Tool support: `null` when the template does not say.
 */
tools: boolean | null, images: boolean, audio: boolean, video: boolean, reasoningSettings: boolean, };

export type LocalRuntime = { installed: boolean, version: string, downloadBytes: number, source: string, license: string,
/**
 * Empty on an unsupported platform.
 */
backend: string, };

/**
 * How the last server process ended.
 */
export type LocalServerExit = {
/**
 * ISO time.
 */
at: string, modelId: string, exitCode: number | null, signal: string | null,
/**
 * The stop was asked for.
 */
expected: boolean,
/**
 * Redacted tail of the server log.
 */
log: string, };

/**
 * The last integrity check of the model file.
 */
export type LocalVerification = { valid: boolean, sizeBytes: number, sha256: string,
/**
 * ISO time of the check.
 */
at: string, };

/**
 * A login flow (GitHub CLI, provider OAuth, MCP OAuth).
 */
export type LoginFlowId = string;

/**
 * A body that is inline when its encoding is ≤ `INLINE_MAX`, else a blob reference.
 */
export type MaybeBlob<T> = BlobRef | T;

export type MemoryModule = { enabled: boolean, installed: boolean, info: EmbeddingInfo, semanticSearchSupported: boolean, };

/**
 * One attachment of a user message (`meta.transcript.attachments`, `normalizeMessageAttachments`).
 */
export type MessageAttachment = {
/**
 * The content hash (64 lowercase hex, no `sha256:` prefix) the attachment store keeps the bytes under.
 */
id: string,
/**
 * The same hash again: the key the store's census marks as referenced.
 */
attachmentRef: string, kind: AttachmentKind, name: string, mimeType: string, size: number, original?: AttachmentOriginal, };

/**
 * A bot's emoji reaction on a user message, one per bot, in the order left.
 */
export type MessageReaction = { agentId: string, emoji: string, at?: number, };

/**
 * What a stored user-role message is (Node's `meta.source`). Absent on `UserRowDetails` means
 * a typed prompt. Everything but a typed prompt, `Import`, `RoutineTrigger` and `Steering`
 * is runtime-written text: a client shows it as the notice or card it stands for and never
 * as the user's own words, and the core never sends such text as a plain prompt.
 */
export type MessageSource = "import" | "routine-trigger" | "steering" | "schedule-result" | "held-request" | "task-notification" | "compact-summary" | "compact-context" | "compact-active-turn-continuation" | "compact-execution-recovery" | "context-ack" | "skill-context" | "goal-continuation" | "goal-closeout" | "max-output-recovery" | "refusal-recovery" | "stream-cut-recovery" | "content-filter-recovery" | "turn-limit";

/**
 * Mutation column of a method row.
 */
export type Mutation = { "kind": "none" } | { "kind": "op", "domain": OpDomain };

/**
 * One device's preferences (this PC under device id `pc`, a paired device under its client id).
 */
export type NotificationDevicePreferences = { scope: NotificationScope, events: NotificationEvents,
/**
 * Final answers and errors of turns a schedule or webhook started.
 */
automaticRuns: boolean, quietHours: NotificationQuietHours,
/**
 * Paired devices: wait while this PC has recent user input.
 */
holdWhileDesktopActive: boolean,
/**
 * This PC: flash the taskbar.
 */
taskbarFlash: boolean, };

/**
 * Which kinds of event notify.
 */
export type NotificationEvents = { finished: boolean, question: boolean, approval: boolean, error: boolean, };

/**
 * The value of config key `notifications`.
 */
export type NotificationPreferences = {
/**
 * When the store was first written: devices paired before it keep today's behaviour.
 */
migratedAt: number,
/**
 * By device id.
 */
devices: { [key in string]?: NotificationDevicePreferences }, overrides: Array<ConversationNotificationOverride>, };

export type NotificationQuietDays = "every" | "weekdays" | "weekends";

export type NotificationQuietHours = { enabled: boolean,
/**
 * `HH:MM` on the PC's local clock; an end at or before the start spans midnight.
 */
start: string, end: string, days: NotificationQuietDays,
/**
 * Questions and approvals still notify inside quiet hours.
 */
allowWaiting: boolean, };

export type NotificationScope = "all" | "bots" | "off";

/**
 * What a conversation override is attached to.
 */
export type NotificationTarget = { kind: NotificationTargetKind,
/**
 * 1–200 of `[A-Za-z0-9_.:-]`.
 */
id: string, };

export type NotificationTargetKind = "session" | "agent" | "room";

/**
 * Owner scope of a mutation's op record (P §9.2). For a method whose
 * serialization scope resolves to a thread, the op scope is that thread.
 */
export type OpDomain = "core" | "thread" | "config" | "account" | "agent" | "instructions" | "connector" | "project" | "projectFs" | "transfer" | "lsp" | "document" | "media" | "channel" | "import" | "mcp" | "skills" | "plugins" | "localProvider" | "terminal" | "process" | "git" | "github" | "remoteAccess" | "notify" | "room" | "memory" | "update" | "voice" | "diagnostics" | "feedback" | "approval" | "host";

/**
 * Client-generated UUIDv7 that makes a mutation idempotent (P §9.1).
 */
export type OpId = string;

export type OrchestrationMode = "none" | "focused" | "balanced" | "swarm";

/**
 * Who issued a call: the connection origin (P §4.1, DS §4.2). Shared by
 * core-api (`PermissionDenied.origin`) and the method table.
 */
export type Origin = "local" | "ssh" | "relay";

/**
 * Today's `DesktopPastedText`.
 */
export type PastedText = { id: number, text?: string, attachmentRef?: string, sizeBytes?: number, chars?: number, filename?: string, mimeType?: string, source?: string, };

export type ProviderErrorDetail = { provider: string, status?: number, kind: string,
/**
 * Delivery state of the failed attempt (SPEC §4.9).
 */
delivery?: DeliveryState, };

/**
 * A provider (`anthropic`, `openai-oauth`, `custom-<uuid>`, …).
 */
export type ProviderId = string;

export type PtySize = { cols: number, rows: number, };

/**
 * One `ask_user` answer, aligned by index with the questions.
 */
export type QuestionAnswer = { selected: Array<string>, text?: string, };

/**
 * A queued input entry of a busy thread.
 */
export type QueuedId = string;

/**
 * Today's `DesktopQuotaResume`.
 */
export type QuotaResume = {
/**
 * Always `waiting`.
 */
state: string, turnKey: string, provider: string, model: string,
/**
 * Epoch milliseconds as the provider's error gave them, fractional or whole (a JS number).
 */
resetAt: number, attempts: number, };

/**
 * One thing a worktree removal left behind.
 */
export type RemovalRemnant = {
/**
 * `link`, `registry`, `cleanup` or `error`.
 */
kind: string, path?: string, name?: string, error?: string, };

/**
 * Request class (RL §4.1, SPEC §4.3): static per method, never derived at runtime.
 */
export type RequestClass = "C0" | "C1" | "C2" | "C3";

/**
 * One read for every review family (DS §5.3).
 */
export type ReviewDiffGetParams = { scope: ReviewScope, threadId?: ThreadId,
/**
 * Repository working directory for `repo`.
 */
cwd?: string, checkpointId?: string,
/**
 * One file's patch.
 */
path?: string, oldPath?: string,
/**
 * Several files' patches (today's `gitReviewDiffs`).
 */
files?: Array<JsonValue>, untracked?: boolean,
/**
 * `branch` | `worktree` | … (today's `GitReviewSource`).
 */
source?: string,
/**
 * Include patches (today's `patch: true`).
 */
patch?: boolean,
/**
 * The client's review key; an unchanged review answers `{unchanged:true}`.
 */
known?: string, cursor?: string,
/**
 * Leave the patch text out of a turn review (today's `getTurnReviewDiff {summary: true}`).
 */
summary?: boolean, };

export type ReviewScope = "turn" | "session" | "repo";

export type RoutineKind = "schedule" | "webhook";

/**
 * The routine fire a turn delivered (`routineTrigger`): painted as its marker row.
 */
export type RoutineTrigger = { kind: RoutineKind, name: string, event?: string, };

/**
 * Every section name. The registry is closed: adding one is a contract change.
 */
export type SectionName = "config" | "projects" | "agentPool" | "agents" | "botOrder" | "presets" | "modelCatalog" | "workflows" | "webSearch" | "toolModules" | "providerSetup" | "providerAccounts" | "usage" | "hostShellJobs" | "terminalActivity" | "terminalTabs" | "remote" | "notice" | "update" | "hostState" | "computer" | "approvalInbox" | "core" | "coreHealth" | "migration" | "catalogIndex" | "reviewDiff" | "gitStatus" | "lspStatus" | "lspDiagnostics" | "mediaJobs" | "ports" | "connections";

/**
 * Value above `INLINE_MAX` is replaced by a stub; the client pages the detail
 * with the section's list method.
 */
export type SectionStub = { count: number,
/**
 * Always `true`.
 */
stub: boolean, };

/**
 * Params of every section notification:
 * `{"section", "key", "revision", "value"}` or `{…, "removed": true}` or
 * `{…, "stub": {count, stub:true}}`. Exactly one of `value`, `removed`, `stub`.
 * The client keeps `(section,key)` iff `revision` is greater than the stored one.
 */
export type SectionUpdate = { section: SectionName, key?: string,
/**
 * Per `(section,key)`, strictly increasing.
 */
revision: number, value?: JsonValue, removed?: boolean, stub?: SectionStub, };

/**
 * One fallback route skipped before a turn failed.
 */
export type SkippedFallback = { route: string, provider: string, providerName: string, model: string, reason: string, };

/**
 * One subscription of one connection to one feed.
 */
export type SubscriptionId = string;

/**
 * A thread (today's session, including agent homes, group-room logs and sub-agent sessions).
 */
export type ThreadId = string;

/**
 * What an aggregate tool card (`aggregate: true`, name `__aggregate__`) adds.
 */
export type ToolAggregate = {
/**
 * The calls the card folds, in order.
 */
callIds: Array<string>,
/**
 * First-seen order of the `categories` keys (`args.categoryOrder`).
 */
categoryOrder: Array<string>, categories: { [key in string]?: AggregateCategory }, doneCategories: { [key in string]?: AggregateCategory }, completedCount: number, };

/**
 * EasyHub's `ToolApprovalDecision` without `device`: the core stamps the
 * device from the answering connection (P §8.1). The result type of every
 * approval server request.
 */
export type ToolApprovalDecision = { approved: boolean, reason?: string,
/**
 * `ask_user` answers aligned with the questions; `null` = unanswered.
 */
answers?: Array<QuestionAnswer | null>,
/**
 * `ask_user`: the composer message that answered the question.
 */
reply?: string,
/**
 * Human-in-the-loop response; a secret value never travels here (`approval/provideSecret`).
 */
response?: HumanGateResponse,
/**
 * edit-and-approve: the edited text of the request's editable fields.
 */
editedArgs?: { [key in string]?: string }, remember?: ApprovalRemember,
/**
 * Permission requests: the chosen scope id.
 */
scope?: string, };

/**
 * How the last approval of a thread ended (today's `toolApprovalResult`).
 */
export type ToolApprovalResult = { id: string, approved: boolean, device: string, at: number, expired?: boolean, withdrawn?: boolean, interrupted?: boolean,
/**
 * `ask_user` answers aligned with the questions; `null` = unanswered.
 */
answers?: Array<QuestionAnswer | null>,
/**
 * `ask_user`: the composer message that answered the question.
 */
reply?: string, };

/**
 * A model tool call (the provider's call id as received).
 */
export type ToolCallId = string;

/**
 * A result's side channel: a stable code, the missing capability names and, for a
 * `visualize` call run for another session's work, that owner session.
 */
export type ToolMeta = { code: string, missing: Array<string>, ownerSessionId?: string, };

/**
 * The facts of a tool row shared by every tool-backed item variant
 * (today's `kind: 'tool'` row). `args`, `result` and `rawResult` are the
 * row's display values; the variant's own fields stay the typed call.
 */
export type ToolRun = {
/**
 * The call id tying the row to its call and result messages.
 */
callId?: string, result?: MaybeBlob<string>, rawResult?: MaybeBlob<string>, isError?: boolean, startedAt?: number, completedAt?: number, uiDiff?: MaybeBlob<string>,
/**
 * The structured side channel of a result (`toolMeta`).
 */
toolMeta?: ToolMeta, count?: number, completedCount?: number, aggregate?: ToolAggregate,
/**
 * Built by a live turn's tool cards (`turn-tool-cards.mjs`): the row reads as that turn's card, an `__aggregate__`
 * even for one call, not as the card a restore rebuilds (`mergeRestoredToolItems` merges only two or more).
 */
live?: boolean, };

/**
 * One run: user input to final answer.
 */
export type TurnId = string;

/**
 * One input element of a user message.
 */
export type UserInput = { "type": "text", text: string, } | { "type": "attachment", blob: BlobDescriptor, filename?: string, original?: BlobDescriptor, } | { "type": "pastedText", text: MaybeBlob<string>, filename?: string, };

/**
 * Client-chosen, connection-owned watch id of `fs/watch`.
 */
export type WatchId = string;
