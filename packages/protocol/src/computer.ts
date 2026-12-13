// Generated from the Rust crates easyhub-protocol and easyhub-app-protocol
// (cargo test -p easyhub-app-protocol with EASYHUB_UPDATE_PROTOCOL_GOLDEN=1). Do not edit.

import type { BlobDigest, JsonValue, ThreadId } from "./common.ts";

/**
 * Which stack runs Computer Use: the Rust helper, or (Windows, until the owner signs off) the desktop's legacy host.
 */
export type ComputerBackendSection = "helper" | "desktopHost";

/**
 * Whether the end-of-run cleanup (held keys and buttons released) is done.
 */
export type ComputerCleanupState = "ready" | "pending" | "failed";

/**
 * The foreground lane in `computer` (Node's `host/command-queue-foreground.ts`): one keyboard and pointer, which the
 * sessions' foreground requests take one at a time.
 */
export type ComputerLaneSection = {
/**
 * Requests waiting behind the one in the lane.
 */
queued: number,
/**
 * The phase of the request in the lane (Node's `ComputerUseActivityPhase`, such as `active_foreground`).
 */
phase: string, };

/**
 * Params of `computer/pointerReleased` (desktop -> core notification): the user moved the real pointer over an agent
 * arrow, so the core ends that session's pointer hold.
 */
export type ComputerPointerReleasedParams = { sessionThreadId: ThreadId, };

/**
 * How a hold of the user's on the desktop ends (`host/user-input-refusal.ts` `resume_mode`): `idle` once the user has
 * been idle for the idle-resume interval, `manual` when they press Resume.
 */
export type ComputerResumeMode = "idle" | "manual";

/**
 * Section value of `computer` (SPEC R40).
 */
export type ComputerSection = { active: boolean, observeOnly: boolean, controller: string | null,
/**
 * Every session with an open execution, oldest first (the overlay draws one activity per session,
 * `overlay/model.ts`); `active`, `observeOnly` and `sessionThreadId` describe the latest of them.
 */
sessions: Array<ComputerSessionSection>, sessionThreadId: ThreadId | null,
/**
 * The user's hold on the desktop, which the pill offers to resume or stop; `null` while the user holds none.
 */
userControl: ComputerUserControlSection | null,
/**
 * The foreground lane every session's foreground input takes in turn; `null` while it is free.
 */
lane: ComputerLaneSection | null, backend: ComputerBackendSection, cleanupState: ComputerCleanupState,
/**
 * Seconds of user idleness after which a hold ends by itself; 0 = only Resume ends it.
 */
idleResumeSeconds: number, };

/**
 * How a session's active command reaches the screen.
 */
export type ComputerSessionMode = "foreground" | "background";

/**
 * One session's open execution in `computer`.
 */
export type ComputerSessionSection = { sessionThreadId: ThreadId, observeOnly: boolean,
/**
 * Windows with an active command of this session (the overlay and the user-input report read them).
 */
windowIds: Array<string>,
/**
 * How the active command reaches the screen; `null` while none runs.
 */
mode: ComputerSessionMode | null,
/**
 * The active command's phase word; `null` while none runs.
 */
phase: string | null, };

/**
 * Why a `takeover` of the user's hold is raised (`computer/userControl`).
 */
export type ComputerTakeoverReason = "desktop_unavailable" | "display_changed";

/**
 * The user's hold on the desktop in `computer` (Node's coordinator `userControlActive` and `takeoverReason`,
 * `session/coordinator.ts`): while it is active, automation waits.
 */
export type ComputerUserControlSection = { active: boolean,
/**
 * Why the user holds the desktop (Node's `pauseForUser` reasons: `user_takeover`, `user_stop`, `user_input_active`,
 * `input_cleanup_unconfirmed`, `authorization_changed`; `user_pause`, `desktop_unavailable` and `display_changed` from
 * `computer/userControl` pause and takeover).
 */
reason: string, resumeMode: ComputerResumeMode, };

/**
 * The failure of a `dev/computer/run` command.
 */
export type DevComputerRunError = { code: string, message: string, };

/**
 * Params of `dev/computer/run` (client -> core): one command through the harness, refused with -32601 unless the core
 * was started with `EASYHUBD_TEST_HOOKS=1`.
 */
export type DevComputerRunParams = { sessionThreadId: ThreadId, command: JsonValue,
/**
 * At most 120000.
 */
timeoutMs?: number, };

/**
 * Result of `dev/computer/run`.
 */
export type DevComputerRunResult = { ok: boolean, text?: string, imageBlob?: HostComputerBlob, error?: DevComputerRunError, helperPid?: number, };

/**
 * One session whose own Browser Use is paused by an open takeover card.
 */
export type HeldTakeover = { sessionId: string,
/**
 * The request id of the takeover the hold is named by (the oldest of the session).
 */
takeoverId: string,
/**
 * What it waits on (`takeoverStep`).
 */
step: string,
/**
 * The surface of that takeover.
 */
surface: TakeoverSurface, };

/**
 * What became of an `appInput`.
 */
export type HostComputerAppInputEffect = "delivered" | "not_editable" | "click_unconfirmed" | "window_gone" | "refused";

/**
 * What the desktop saw of the typing target.
 */
export type HostComputerAppInputEvidence = { editable?: boolean, focusedRole?: string, };

/**
 * What `host/computer/appInput` does.
 */
export type HostComputerAppInputOp = "key" | "type" | "click" | "move" | "wheel";

/**
 * Params of `host/computer/appInput` (core -> host): input into one of the desktop's own windows, delivered through its
 * renderer without OS focus or the pointer. The desktop answers -32602 when `windowId` is not app-owned. A member an
 * `op` does not use is absent.
 */
export type HostComputerAppInputParams = { sessionThreadId: ThreadId, windowId: string, op: HostComputerAppInputOp,
/**
 * `key`: the normalized chord, e.g. `ctrl+a`.
 */
keys?: string,
/**
 * `type`: the text.
 */
text?: string,
/**
 * `click`, `move`, `wheel`: physical pixels relative to the window's bounds.
 */
x?: number, y?: number, button?: HostComputerButton,
/**
 * `click`: 1..=3.
 */
clicks?: number,
/**
 * `wheel`: signed notches.
 */
dx?: number, dy?: number,
/**
 * `wheel`: the modifiers held while it turns, e.g. `ctrl+shift`.
 */
modifiers?: string, };

/**
 * Result of `host/computer/appInput`.
 */
export type HostComputerAppInputResult = { delivered: boolean, effect: HostComputerAppInputEffect, evidence?: HostComputerAppInputEvidence,
/**
 * Where the arrow now stands.
 */
cursor?: HostComputerPoint,
/**
 * `key`, delivered: the key presses sent.
 */
presses?: number,
/**
 * Delivered: the renderer's process.
 */
pid?: number,
/**
 * `click_unconfirmed` and `refused`: the code the refusal carries (`typing_target_unconfirmed`, `background_unsupported`).
 */
code?: string,
/**
 * `click_unconfirmed` and `refused`: the desktop's words for it.
 */
text?: string,
/**
 * `click_unconfirmed`: whether input was accepted for delivery; absent when unknown.
 */
deliveryAccepted?: boolean,
/**
 * `click_unconfirmed`: whether input may have gone out.
 */
inputMayHaveExecuted?: boolean, };

/**
 * One window of the desktop itself. The overlay, pill and indicator windows are not listed: they stay in
 * `host/computer/internalWindows`.
 */
export type HostComputerAppWindow = {
/**
 * Spelled as the helper spells it: `hwnd:0x..`, `cg:<n>` or `x11:0x..`.
 */
windowId: string, kind: HostComputerAppWindowKind, title: string, bounds: HostComputerBounds, scaleFactor: number, displayId: string, focused: boolean, };

/**
 * What an app-owned window is.
 */
export type HostComputerAppWindowKind = "main" | "browser_guest" | "aux";

/**
 * Params of `host/computer/appWindows` (core -> host): none.
 */
export type HostComputerAppWindowsParams = Record<string, never>;

/**
 * Result of `host/computer/appWindows`.
 */
export type HostComputerAppWindowsResult = { windows: Array<HostComputerAppWindow>, };

/**
 * Bytes the host put in the core's blob store with `blob/put` before it answered.
 */
export type HostComputerBlob = { digest: BlobDigest, byteLength: number, mimeType: string, };

/**
 * A rectangle in physical pixels.
 */
export type HostComputerBounds = { x: number, y: number, width: number, height: number, };

/**
 * A pointer button.
 */
export type HostComputerButton = "left" | "right" | "middle";

/**
 * Params of `host/computer/command` (core -> host, dual path only): a whole bridge command, as
 * `computer-bridge/client.mjs` posts it. Answered only while the desktop runs the legacy Windows PowerShell host.
 */
export type HostComputerCommandParams = { sessionThreadId: ThreadId, command: JsonValue, };

/**
 * Result of `host/computer/command`: the host's value as the bridge's `{ ok, value }` carried it.
 */
export type HostComputerCommandResult = { ok: boolean, text?: string, imageBlob?: HostComputerBlob, frame?: HostComputerFrame, isError?: boolean, error?: string, };

/**
 * Params of `host/computer/cursorPrepare` (core -> host): ready the agent's arrow before the first pointer input of a
 * session. The desktop answers within 750 ms (`overlay/cursor-readiness.ts`); the core waits at most 900 ms and goes
 * on without it.
 */
export type HostComputerCursorPrepareParams = { sessionThreadId: ThreadId, windowId?: string, x: number, y: number, };

/**
 * Result of `host/computer/cursorPrepare`.
 */
export type HostComputerCursorPrepareResult = { state: HostComputerCursorState, };

/**
 * How ready the arrow is.
 */
export type HostComputerCursorState = "ready" | "unavailable" | "timeout";

/**
 * A display to capture: by id, by index, or (both absent) the primary one.
 */
export type HostComputerDisplayTarget = { displayId?: string, index?: number, };

/**
 * Structured frame geometry and source returned alongside a `host/computer/command` reply,
 * including `image_output: "file"` replies that omit inline image bytes.
 */
export type HostComputerFrame = { id: string, width: number, height: number, kind: HostComputerFrameKind, sourceId?: string, windowId?: string, displayId?: string, };

/**
 * Whether a computer frame was captured from a window or a display.
 */
export type HostComputerFrameKind = "window" | "screen";

/**
 * Params of `host/computer/permissions` (core -> host): `request` asks macOS to show its own prompts
 * (`requestComputerPermissions`) before the grants are read; absent or false only reads.
 */
export type HostComputerPermissionsParams = { request?: boolean, };

/**
 * Result of `host/computer/permissions`: the grants as the desktop reads them (`host/permission-reads.ts`). Each is the
 * host's own word: `granted`, `denied`, `not-determined`, `restricted`, `not_required_on_windows`,
 * `target_integrity_dependent`, `accessibility_dependent` or a Linux capability state; the core matches the ones it knows.
 */
export type HostComputerPermissionsResult = { screenCapture: string, accessibility: string, input: string,
/**
 * Linux only: each capability's probed readiness, structurally.
 */
linux?: JsonValue, };

/**
 * One backend the host tried for a capture.
 */
export type HostComputerPixelsAttempt = { backend: string, ok: boolean, reason?: string, };

/**
 * How the pixels of `host/computer/pixels` are taken.
 */
export type HostComputerPixelsBackend = "screen" | "app_owned" | "composited";

/**
 * The encoding of `host/computer/pixels`.
 */
export type HostComputerPixelsFormat = "jpeg" | "png";

/**
 * Params of `host/computer/pixels` (core -> host): one capture, encoded by the desktop, which uploads the bytes with
 * `blob/put` before it answers. Replaces `host/computer/capture` for display and app-owned pixels. Errors are -32000
 * with `data.code` `computer_capture_unavailable`, `computer_capture_permission` or `computer_window_gone`.
 */
export type HostComputerPixelsParams = { sessionThreadId?: ThreadId, target: HostComputerPixelsTarget, backend: HostComputerPixelsBackend, maxWidth: number, maxHeight?: number, format: HostComputerPixelsFormat,
/**
 * 1..=100.
 */
quality: number,
/**
 * The part of the display to capture, in physical pixels of the screen (the display's origin included): the core's display
 * zoom asks for the region at full resolution and answers `source` with the rectangle delivered, which must equal the region.
 * Absent = the whole display (g25-fu-cu-b, s3-10).
 */
region?: HostComputerPixelsRegion, };

/**
 * A rectangle of a display in physical pixels of the screen.
 */
export type HostComputerPixelsRegion = { x: number, y: number, width: number, height: number, };

/**
 * Result of `host/computer/pixels`.
 */
export type HostComputerPixelsResult = { blob: HostComputerBlob, captureWidth: number, captureHeight: number, source: HostComputerPixelsSource,
/**
 * The backend that produced the pixels.
 */
backend: string,
/**
 * Epoch ms.
 */
capturedAt: number, attempts: Array<HostComputerPixelsAttempt>, };

/**
 * What was captured, in physical pixels of the screen.
 */
export type HostComputerPixelsSource = { x: number, y: number, width: number, height: number, scaleFactor: number, displayId: string | null, windowId: string | null, };

/**
 * What `host/computer/pixels` captures, by `kind`.
 */
export type HostComputerPixelsTarget = { "kind": "display" } & HostComputerDisplayTarget | { "kind": "window" } & HostComputerWindowTarget;

/**
 * A point in physical pixels.
 */
export type HostComputerPoint = { x: number, y: number, };

/**
 * Params of `host/computer/processFate` (core -> host): the OS's answer about one process on the desktop's machine, read by the
 * desktop's own computer host, so the core can bind a saved-login owner to its process when the desktop runs the commands.
 * `created` is the process's creation time (a FILETIME as decimal text; empty: whichever process has `pid` now).
 */
export type HostComputerProcessFateParams = { pid: bigint, created: string, };

/**
 * Result of `host/computer/processFate`: the process's state and its creation time when it could be read (empty otherwise).
 */
export type HostComputerProcessFateResult = { state: HostComputerProcessState, created: string, };

/**
 * What the OS says of the process: `unknown` is never read as ended.
 */
export type HostComputerProcessState = "running" | "ended" | "unknown";

/**
 * Params of `host/computer/revokeScopes` (core -> host): automation scopes Computer Use switched off has revoked. Every other
 * `host/computer/*` request of a session names its scope as `automationScope` (a whole number); the desktop keeps a revocable
 * context per scope and connection, commits its effects under it, and answers this once its contexts of `scopes` refuse every
 * effect. A revoked scope never holds again; one first named here is born revoked.
 */
export type HostComputerRevokeScopesParams = { scopes: Array<bigint>, };

/**
 * Result of `host/computer/revokeScopes`: how many scopes it revoked, and the desktop's report of each. An answer without `reports`
 * (an older desktop) states no scope's closure: the core reads it as unconfirmed.
 */
export type HostComputerRevokeScopesResult = { revoked: number, reports?: Array<HostComputerScopeReport> | null, };

export type HostComputerScopeAdmission = "closed" | "unconfirmed";

export type HostComputerScopeCleanup = "pending" | "complete" | "unconfirmed";

/**
 * The desktop's acknowledgement of one revoked scope (the same shape as the native helper's report line).
 */
export type HostComputerScopeReport = { scope: bigint,
/**
 * The scope's report revision at the desktop: 1 for its first revocation's report, one more at each change after it. The
 * core applies a report only when its revision is newer than the one it holds (absent from an older desktop: 0).
 */
revision: bigint,
/**
 * Whether the desktop's context of the scope refuses every effect from now on.
 */
admission: HostComputerScopeAdmission,
/**
 * Calls handed over under the scope and unfinished at its first closure: a diagnostic, not a promise.
 */
unfinished_at_closure: bigint,
/**
 * Those still unfinished at this answer.
 */
unfinished: bigint, cleanup: HostComputerScopeCleanup,
/**
 * Executors below the desktop whose closure is not known yet.
 */
unknown_executors?: Array<string>, };

/**
 * Params of `host/computer/scopeReport` (desktop -> core notification): a revoked scope's report changed after the answer to
 * `host/computer/revokeScopes` (its snapshot): an ordinary release or a compensation returned, an executor ended.
 */
export type HostComputerScopeReportParams = { report: HostComputerScopeReport, };

/**
 * A window to capture, named as the helper names windows (`hwnd:0x..`, `cg:<n>`, `x11:0x..`).
 */
export type HostComputerWindowTarget = { windowId: string, };

/**
 * Params of `takeover/ready`: takeover `takeover_id` of session `session_id`.
 */
export type TakeoverReadyParams = { sessionId: string, takeoverId: string, };

/**
 * Result of `takeover/ready`: true once the person may act on the takeover, false when it ended first or was never seen.
 */
export type TakeoverReadyResult = { ready: boolean, };

/**
 * Params of `takeover/state`: the secret request ids the client asks about (none: no slot is read).
 */
export type TakeoverStateParams = { secretRequestIds: Array<string>, };

/**
 * Result of `takeover/state`.
 */
export type TakeoverStateResult = {
/**
 * Every session with an open takeover, by session id.
 */
held: Array<HeldTakeover>,
/**
 * The step of a screen takeover some session holds: Computer Use refuses new operations for every session meanwhile.
 */
screen?: string,
/**
 * The ids among `secretRequestIds` whose one-shot value slot holds a value.
 */
secretSlots: Array<string>, };

/**
 * The surface a held takeover names.
 */
export type TakeoverSurface = "browser" | "computer";
