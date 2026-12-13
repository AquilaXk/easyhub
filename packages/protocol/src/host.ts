// Generated from the Rust crates easyhub-protocol and easyhub-app-protocol
// (cargo test -p easyhub-app-protocol with EASYHUB_UPDATE_PROTOCOL_GOLDEN=1). Do not edit.

import type { ProxyAnswer, ProxyCall, ProxyEvent, ProxyVerdict } from "./account.ts";
import type { ActivityKind, JsonValue, OpId, ThreadId } from "./common.ts";
import type { ComputerTakeoverReason } from "./computer.ts";
import type { HostClaimResources, WindowFocusValue } from "./connections.ts";
import type { RequestId } from "./rpc.ts";

/**
 * Params of `browser/bridge/abort` (desktop -> core).
 */
export type BrowserBridgeAbortParams = { signalId: string, };

/**
 * Result of `browser/bridge/abort`.
 */
export type BrowserBridgeAbortResult = {
/**
 * How many running commands were stopped.
 */
cancelled: number, };

/**
 * Params of `browser/bridge/run` (desktop -> core): one command of the loopback browser bridge.
 */
export type BrowserBridgeRunParams = {
/**
 * The bridge's wire command: an object with `action`, the action's fields, `session_id` (`browser` when absent), `turn_id` and the runtime-set `unattended_run`, `unattended_agent`, `session_life` and `mail_link`.
 */
command: JsonValue,
/**
 * Names this call for `browser/bridge/abort`.
 */
signalId: string, };

/**
 * Result of `browser/bridge/run` and `browser/bridge/turn`: the bridge's own answer.
 */
export type BrowserBridgeRunResult = { ok: boolean, value?: BrowserBridgeValue,
/**
 * The redacted message of why the command failed.
 */
error?: string,
/**
 * The failed command's `BrowserCommandTiming`.
 */
timing?: JsonValue,
/**
 * The HTTP status the bridge answers when it is not 200: 400 (invalid request) or 429 (the allowance of concurrent commands is spent).
 */
status?: number, };

/**
 * Params of `browser/bridge/turn` (desktop -> core).
 */
export type BrowserBridgeTurnParams = { phase: BrowserBridgeTurnPhase,
/**
 * The session; `browser` when absent.
 */
sessionId?: string,
/**
 * The runtime's turn number: a positive safe integer.
 */
turnId: number,
/**
 * A turn that ended badly: its temporary pages are closed.
 */
aborted?: boolean, };

/**
 * Which end of a turn `browser/bridge/turn` marks.
 */
export type BrowserBridgeTurnPhase = "begin" | "finish";

/**
 * A bridge reply: what the browser command answered.
 */
export type BrowserBridgeValue = { text: string,
/**
 * The image of the reply (the same shape as a computer bridge reply's).
 */
image?: ComputerBridgeImage,
/**
 * `blocked` when the command ended inconclusively.
 */
outcome?: string,
/**
 * The command's `BrowserCommandTiming`: diagnostics, never model text.
 */
timing?: JsonValue, };

/**
 * The `browser/frame` push (Node's `browserRemoteFrame` event): its params are Node's payload itself, one frame of a session the
 * phone streams (`DesktopRemoteBrowserStreamFrame`: `frameId`, `sessionId`, `seq`, `documentId`, the page facts and, unless
 * withheld, `image` `{mimeType, data}` as base64), field for field and in the order Node's relay built it. At most one is
 * unacknowledged per subscription; the newest frame goes next, after the phone's `browser/streamAck` or 1.5 s.
 */
export type BrowserFrameParams = JsonValue;

/**
 * `browser/streamAck` (phone → core notification, Node's `browserRemoteStreamAck([sessionId, seq])`): the phone painted the
 * `browser/frame` of `seq`, so its next (newest) frame of the session may go out.
 */
export type BrowserStreamAckParams = { sessionId: string, seq: number, };

/**
 * Params of `browser/stream` (a phone's request, Node's `browserRemoteStream([sessionId, options])`): `on` starts or renews this
 * connection's subscription to the browser session with `request` (Node's `DesktopRemoteBrowserStreamOptions`
 * `{maxWidth, maxHeight, fit?}`, checked as `normalizeRemoteBrowserStreamOptions` checks it); `on: false` ends it (Node's `null`
 * options). A subscription lapses 4 s after its last renewal. On every change the core sends the host
 * `host/browser/viewFrames{on:true, request}` with the largest options of the session's subscribers, and `{on:false}` when the last
 * one ends; the phone's live-view signals name only a session it streams.
 */
export type BrowserStreamParams = { sessionId: string, on: boolean, request?: JsonValue, };

/**
 * A phone's live-view signal (`browser/webrtcSignal` request, Node's `browserRemoteWebrtcSignal`
 * call) and the core's signal to that phone (the `browser/webrtcSignal` push, Node's
 * `browserRemoteWebrtc` event). `signal` is the validated wire object of
 * `easyhub-remote::webrtc::signal` (`ClientSignal` / `DesktopSignal`).
 */
export type BrowserWebrtcSignalParams = { signal: JsonValue, };

/**
 * `client/activity`: sent on user input, at most once per 60 s (client-side rate).
 */
export type ClientActivityParams = { at: number, };

/**
 * `client/draftRoute`: sent when a client's active New Task draft selects or releases ACP providers.
 */
export type ClientDraftRouteParams = { providers: Array<string>, };

export type ClientPerfLogParams = { line: string, };

/**
 * Params of `computer/bridge/abort` (desktop -> core).
 */
export type ComputerBridgeAbortParams = { sessionKey: string,
/**
 * The call to end; absent: the whole session is aborted.
 */
signalId?: string, };

/**
 * Result of `computer/bridge/abort`.
 */
export type ComputerBridgeAbortResult = {
/**
 * False when a session abort's cleanup was not confirmed.
 */
ok: boolean,
/**
 * How many running or queued calls were cancelled.
 */
cancelled: number, };

/**
 * The image of a bridge reply.
 */
export type ComputerBridgeImage = {
/**
 * Base64.
 */
data: string,
/**
 * `image/png` or `image/jpeg`.
 */
mimeType: string, };

/**
 * Params of `computer/bridge/run` (desktop -> core): one command of the loopback computer bridge, for the session it names.
 */
export type ComputerBridgeRunParams = {
/**
 * The bridge's wire command (`ComputerCommand`): an object with `action` and the action's fields; `session_id`, `turn_id` and `runtime_id` ride in it.
 */
command: JsonValue,
/**
 * The session the command runs in (the bridge's `session_id`, `default` when it names none).
 */
sessionKey: string,
/**
 * Names this call for `computer/bridge/abort`.
 */
signalId: string, };

/**
 * Result of `computer/bridge/run`: the bridge's own answer.
 */
export type ComputerBridgeRunResult = { ok: boolean, value?: ComputerBridgeValue,
/**
 * The redacted message of why the command failed.
 */
error?: string,
/**
 * The HTTP status the bridge answers when it is not 200: 400 (invalid request) or 429 (the allowance of concurrent requests is spent).
 */
status?: number, };

/**
 * A bridge reply (`ComputerCommandResult`).
 */
export type ComputerBridgeValue = { text: string, image?: ComputerBridgeImage, };

/**
 * What the Computer Use pill asks of `computer/userControl`.
 */
export type ComputerUserControlAction = "resume" | "stop" | "pause" | "takeover" | "configureIdleResume";

/**
 * Params of `computer/userControl` (desktop → core): the pill's Resume or Stop of the user's hold on the desktop.
 */
export type ComputerUserControlParams = { action: ComputerUserControlAction,
/**
 * The session the pill acts for; absent: every session.
 */
sessionThreadId?: ThreadId,
/**
 * `takeover` only: why the hold is taken. Checked by `ComputerUserControlParams::validate` (computer_host.rs).
 */
reason?: ComputerTakeoverReason,
/**
 * `configureIdleResume` only, 0..=60.
 */
seconds?: number, };

/**
 * Result of `computer/userControl`: whether the user's hold changed.
 */
export type ComputerUserControlResult = { ok: boolean, };

/**
 * Notification `core/drain` (`lifecycle-remote.md` §5.1 step 2): the core is draining; sent to
 * every connected client with what is still running, and the token that authorizes an abort.
 */
export type CoreDrainParams = { drainId: string, running: Array<DrainRunning>, confirmToken: string, };

/**
 * One unit of running work, as listed to the user.
 */
export type DrainRunning = { threadId: string | null, turnId: string | null, kind: ActivityKind, title: string, };

/**
 * `host/browser/frame` (host → core notification, Node's `browserRemoteFrame` desktop operation): a frame of a viewed
 * session (`DesktopRemoteBrowserStreamFrame`) without its picture bytes. When `frame.image` is present (`{mimeType:
 * "image/jpeg"}`, no `data`), the picture is the next X17 frame of the session's stream on the same connection, and the
 * core sends the frame once it has the picture; a frame without `image` carries facts only.
 */
export type HostBrowserFrameParams = {
/**
 * The session, as in `host/browser/viewFrames`.
 */
tabId: string, frame: JsonValue, };

/**
 * Params of `host/browser/liveControl` (core → host): a live-view control that is not page
 * input. The page input itself goes as `host/browser/command{action:"input"}`. The result is null;
 * a failure is a JSON-RPC error.
 */
export type HostBrowserLiveControlParams = { sessionId: string, kind: LiveControlKind, request: JsonValue, };

/**
 * `host/browser/page` (host → core notification): what a viewed browser page shows now — the
 * document and the geometry its stream locked (Node's `source.page()` and
 * `remoteMedia.geometryChanged`). `geometry` is `null` when the stream ended. The core's X17
 * frames carry pixels only; the phone's input coordinates need this.
 */
export type HostBrowserPageParams = {
/**
 * The browser session a phone streams (`sessionId` of its `browser/stream`; the source
 * `browser:<id>` of its live-view signals), as in `host/browser/viewFrames`.
 */
tabId: string, documentId?: string,
/**
 * `{generation, cssWidth, cssHeight, deviceScaleFactor, pixelWidth, pixelHeight}`.
 */
geometry?: JsonValue, };

/**
 * `host/browser/surface` (host → core notification): the window process's browser host asked its
 * window to reveal or hide a session's browser surface (`browserRemoteOpen`). The core publishes
 * it as `ui/openRequested { kind: "browser" }` so every attached client, paired phones included,
 * opens the same surface. Fields are `UiOpenBrowser`'s.
 */
export type HostBrowserSurfaceParams = { sessionId: string, reveal?: boolean, hide?: boolean, handoff?: boolean, tabId?: string, title?: string, error?: string, };

/**
 * A subscriber change → `on` with the largest options of the session's subscribers, last subscriber gone → `off`
 * (SPEC §4.7.3; Node's `browserRemote('stream', [sessionId, options | null])`).
 */
export type HostBrowserViewFramesParams = { tabId: string,
/**
 * The X17 `streamId` the host stamps on this tab's frames.
 */
streamId: number, on: boolean,
/**
 * The largest `{maxWidth, maxHeight, fit?}` of the session's subscribers (Node's `largest`, `remote-browser-streams.ts`);
 * `null` with `on: false`.
 */
request: JsonValue, };

/**
 * Claims the host role for this install (`hostId` generated per install).
 */
export type HostClaimParams = { hostId: HostId,
/**
 * Where the desktop keeps the server cores and the askpass helper the core launches.
 */
resources?: HostClaimResources,
/**
 * The `host/*` methods this claimant serves. Absent: every method of the capabilities declared in `capabilities.host`
 * (the boolean routing); present: a request for a method not listed is not sent to this claimant (`unsupportedMethod`).
 */
serves?: Array<string>, };

/**
 * Params of `host/browser/command` (core → host): a browser action on the pages of `threadId`, with its input. The host
 * answers with the action's result, which may carry the desktop's `BrowserCommandTiming` as `timing`, or fails it with the
 * JSON-RPC error -32000, whose message is already redacted and whose `data.timing` is the failed command's
 * `BrowserCommandTiming`. Both timings are diagnostics: the core writes them to its agent trace (`browser_timing` rows)
 * and never shows them to the model.
 */
export type HostCommandParams = { action: string, input?: JsonValue, threadId?: ThreadId, };

/**
 * Params of `host/computer/capture` (core → host): the `capture` command exactly as the loopback bridge was
 * posted it (`computer-bridge/client.mjs`: the host command plus `session_id`).
 */
export type HostComputerCaptureParams = { command: JsonValue, };

/**
 * Result of `host/computer/capture`: the computer host's reply value (`{ text, image? }`), as the bridge's
 * `{ ok: true, value }` carried it. A command the host refused is a JSON-RPC error carrying the host's message.
 */
export type HostComputerCaptureResult = { text: string, image?: HostComputerImage, };

/**
 * One display of `host/computer/displays` (`computer/host/display-reads.ts` `readDisplays`).
 */
export type HostComputerDisplay = { index: number, id: string, primary: boolean, scale_factor: number, width: number, height: number,
/**
 * The display's origin in native desktop coordinates (`nativeDisplayGeometry`, physical pixels on Windows and Linux).
 * Absent from an older desktop's list: a display at 0,0.
 */
x: number, y: number,
/**
 * The OS's name for the display; absent from an older desktop's list.
 */
label?: string | null, };

/**
 * Params of `host/computer/displays` (core → host): none.
 */
export type HostComputerDisplaysParams = Record<string, never>;

/**
 * Params of `host/computer/foregroundLease` (core → host): one foreground-lock request of a Computer Use helper. Windows
 * lets only a process that may set the foreground take the lock, which while the user works in a EasyHub window is the
 * desktop, so the core relays the request there (`foreground-lock-host.ts` `handle`). A number the op does not use is 0.
 */
export type HostComputerForegroundLeaseParams = { op: HostComputerLeaseOp,
/**
 * The helper that asks: the core's id for it, never reused (`LeaseWorker.instance`).
 */
instance: string,
/**
 * The helper's request in flight that asks, 1..2^31-1.
 */
action: number,
/**
 * The ask's number within that request, 1..2^31-1.
 */
seq: number,
/**
 * `acquire`: the longest the lock may be held, 1..1000 ms.
 */
holdMs: number,
/**
 * `acquire`: when the helper stops waiting for the answer, in ms on QueryPerformanceCounter.
 */
answerBy: number,
/**
 * `release`: the lease it ends; 0 when the helper was told none.
 */
lease: number, };

/**
 * Result of `host/computer/foregroundLease`, the reply lines of `foreground-lock-host.ts`: `ack` answers an `acquire`
 * (`ack <action> <seq> <lease> <answer> <deadline>` on the helper's stdin), `released` a `release`
 * (`released <action> <seq> <lease> <outcome>`); `unavailable` says no lease owner serves the desktop. A member the kind
 * does not carry is absent.
 */
export type HostComputerForegroundLeaseResult = { kind: HostComputerLeaseReplyKind,
/**
 * `ack`, `unavailable`: `locked`, `refused`, `busy`, `quarantined`, `expired` or `unavailable`.
 */
answer?: string,
/**
 * `ack`, `released`: the lease; 0 when none was taken.
 */
lease?: number,
/**
 * `ack`: when the lease ends, in ms on QueryPerformanceCounter; 0 when none was taken.
 */
deadlineAt?: number,
/**
 * `released`: `released`, `unknown`, `failed` or `none`.
 */
outcome?: string,
/**
 * `unavailable`: why no lease owner answered.
 */
reason?: string,
/**
 * The desktop's facts for the request (`takeFacts`), for the helper's `foreground_lock.host`.
 */
facts?: JsonValue, };

/**
 * The image of a computer host reply: its media type and base64 bytes.
 */
export type HostComputerImage = { mimeType: string, data: string, };

/**
 * Params of `host/computer/internalWindows` (core → host): none.
 */
export type HostComputerInternalWindowsParams = Record<string, never>;

/**
 * Result of `host/computer/internalWindows`: the desktop's own Computer Use windows (overlay, pill, indicator), which no
 * window list may show (`overlay/internal-windows.ts`).
 */
export type HostComputerInternalWindowsResult = {
/**
 * Their ids as the helper names windows (`hwnd:0x…`), matched without regard to case (`normalizedWindowId`).
 */
windowIds: Array<string>, };

/**
 * What a `host/computer/foregroundLease` request does (`foreground-lock-host.ts` `LeaseThreadRequest`): `acquire` and
 * `release` relay a helper's `@@EASYHUB_FGLOCK@@` line; `gone` says the helper exited, so a lease it holds ends now
 * (`workerGone`).
 */
export type HostComputerLeaseOp = "acquire" | "release" | "gone";

/**
 * How the desktop answered a `host/computer/foregroundLease`.
 */
export type HostComputerLeaseReplyKind = "ack" | "released" | "unavailable";

/**
 * Params of `host/computer/pointerFeedback` (core → host): a helper's pointer progress, which the overlay draws as the
 * agent's arrow. Each event is a `@@EASYHUB_POINTER@@` line the core checked against the request it belongs to
 * (`worker-pool.ts` `reportPointerProgress`). The host answers `null`.
 */
export type HostComputerPointerFeedbackParams = { sessionId: ThreadId,
/**
 * In the helper's order, each with what `publishPointerProgress` takes: `x`, `y`, `held`, `phase`, `mode` and
 * `windowId`.
 */
events: Array<JsonValue>, };

/**
 * Result of `host/capture/fileSnapshot`: the picture of the file.
 */
export type HostFileSnapshot = {
/**
 * `data:image/png;base64,…` or `data:image/jpeg;base64,…`.
 */
dataUrl: string, mtimeMs: number, size: number, };

/**
 * Params of `host/capture/fileSnapshot` (core → host). The core has already confined the path.
 */
export type HostFileSnapshotParams = { root: string, rel: string, grant?: boolean, };

/**
 * Params of `host/files/trashItem` (core → host): the absolute path the core has already confined.
 */
export type HostFilesTrashItemParams = { path: string, };

/**
 * Params of `host/humanOnly/begin`: the desktop holds Computer Use for one human-only dialog (`withHumanOnlyApproval`); `label` names what for in the refusal, empty names nothing.
 */
export type HostHumanOnlyBeginParams = { label: string, };

/**
 * Result of `host/humanOnly/begin`, answered once the Computer Use operations already running ended; `holdId` ends the hold.
 */
export type HostHumanOnlyBeginResult = { holdId: string, };

/**
 * Params of `host/humanOnly/end`: the dialog of hold `holdId` closed.
 */
export type HostHumanOnlyEndParams = { holdId: string, };

/**
 * Per-install desktop host id claimed with `host/claim`.
 */
export type HostId = string;

export type HostNotificationClickedParams = { threadId: ThreadId,
/**
 * The server connection the clicked notification was for.
 */
connectionId?: string, };

/**
 * `host/notification/close`: closes the toasts still showing for a server's connection (its notifier ended), so a toast cannot be
 * clicked after the link it is about is gone.
 */
export type HostNotificationCloseParams = { connectionId: string, };

export type HostNotificationShowParams = { title: string, body: string, threadId?: ThreadId, sound?: string, volume?: number,
/**
 * The server connection the notification is for (a server's notifier), so a click focuses that server's window.
 */
connectionId?: string,
/**
 * The server's name, shown as the notification's source.
 */
label?: string, };

/**
 * Result of `host/notification/status` (Node's host method `notificationStatus`).
 */
export type HostNotificationStatus = {
/**
 * Whether this PC can show OS notifications (`Notification.isSupported()`).
 */
supported: boolean,
/**
 * The OS's system idle time in seconds (`powerMonitor.getSystemIdleTime()`: input anywhere
 * on the PC counts); `null` when the host cannot tell, which the caller treats as not
 * active. The caller judges it against its own window (Node: 180 s).
 */
idleSeconds: number | null, };

/**
 * Params of `host/notification/status` (core → host): none.
 */
export type HostNotificationStatusParams = Record<string, never>;

export type HostPowerParams = { event: PowerEvent, };

/**
 * SSH server core the local core bridges phone connections to (R25).
 */
export type HostRemoteTargetSetParams = {
/**
 * `ws://127.0.0.1:<port>/rpc` of the tunnel; absent = the local core.
 */
endpoint?: string, token?: string, };

/**
 * Publishes desktop-owned state into section `hostState`: `{key, value}`, the value's shape
 * picked by the key.
 */
export type HostStateSetParams = { "key": "browserTabs", "value": JsonValue } | { "key": "browserImport", "value": JsonValue } | { "key": "browserDialogApprovalSessions", "value": Array<string> } | { "key": "visualize", "value": VisualizeHostValue } | { "key": "displayPreferences", "value": JsonValue } | { "key": "windowFocus", "value": WindowFocusValue };

export type HostSystemProxyResolveParams = { url: string, };

export type HostSystemProxyResolveResponse = {
/**
 * Chromium proxy rules for the URL (`DIRECT`, `PROXY host:port`, …).
 */
rules: string, };

/**
 * Params of `host/update/command` (core → host).
 */
export type HostUpdateCommandParams = { action: UpdaterAction,
/**
 * Node's `updaterInstall` argument `args[0]`: the user confirmed the install.
 */
confirmed?: boolean, };

/**
 * Today's `DesktopUpdaterState`.
 */
export type HostUpdateReportParams = { state: JsonValue, };

/**
 * Params of `host/visualize/command` (core → host): the loopback bridge's request body.
 * The result is the service's object (`{text, tabs?, path?, …}`), `null` when it returns nothing
 * (`visualizeCommand`: `(await visualize.command(…)) ?? null`).
 */
export type HostVisualizeCommandParams = { sessionId: string, cwd: string, action: VisualizeAction, input?: JsonValue,
/**
 * An `open`'s tool call id; the desktop keeps it with the tab it reveals so the turn's end names opens whose tab is gone.
 */
callId?: string, };

/**
 * What `host/browser/liveControl` carries to the viewed page.
 */
export type LiveControlKind = "resize" | "videoLimit";

/**
 * Server core → the connection running a `model/proxy/execute` request: the call was given up
 * (cancelled, abandoned); stop spending on it. The connection's answer is no longer read.
 */
export type ModelProxyCancelParams = { requestId: RequestId, };

/**
 * Electron → server core: one streamed event of a `model/proxy/execute` request.
 */
export type ModelProxyEventParams = { requestId: RequestId, event: ProxyEvent, };

/**
 * Server core → a connection with `capabilities.modelProxy`: run one model call
 * with this machine's accounts. Completion is the response; losing the
 * connection resolves the call `cancelled`.
 */
export type ModelProxyExecuteParams = { call: ProxyCall, };

/**
 * Electron → server core: these `model/proxy/execute` requests are still being run; the first beat of a request claims it, each renews its lease.
 */
export type ModelProxyHeartbeatParams = { requestIds: Array<RequestId>, };

/**
 * A failed call answers with a JSON-RPC error whose data is a
 * [`crate::v2::model_proxy::ProxyFailure`].
 */
export type ModelProxyResult = { result: ProxyAnswer, };

/**
 * Electron → its local core: stop the `modelProxy/run` run `run_id` (the abort of a
 * `model/proxy/cancel`).
 */
export type ModelProxyRunCancelParams = { runId: string, };

/**
 * Local core → Electron: one streamed event of a `modelProxy/run` request.
 */
export type ModelProxyRunEventParams = { runId: string, event: ProxyEvent, };

/**
 * Electron → its local core: execute a proxied call.
 */
export type ModelProxyRunParams = {
/**
 * Stream id the local core stamps on `modelProxy/run/event`.
 */
runId: string, call: ProxyCall,
/**
 * The providers this server may use through this PC: the host's saved list, `null` for every provider enabled here. Always sent: a message without it is refused, never read as every provider.
 */
allowedProviders: Array<string> | null, };

/**
 * Server core → the connection running a `model/proxy/execute` session send: the owner's verdict on the POST its
 * `model/proxy/event` `tailAsk` named `ask`.
 */
export type ModelProxyTailParams = { requestId: RequestId, ask: number, verdict: ProxyVerdict, };

export type PowerEvent = "suspend" | "resume";

/**
 * Client notification `remote/connectionTimeline` (paired phone → core): the phone's own account of a slow reconnect (phase,
 * state and issue tokens with ms offsets), Node's `reportConnectionTimeline`. The core writes it to its log as Node's PC did
 * (`remote-relay-client-calls.ts:181-186`): the first 1500 UTF-16 units, without any character outside `[A-Za-z0-9_=@:. -]`, as
 * `[easyhub-remote-timeline] client=<the relay client id's first 8 units> <text>`, nothing when that leaves no text. Only an
 * attached relay connection is heard. No response.
 */
export type RemoteConnectionTimelineParams = { text: string, };

/**
 * App-feed event: remote pointer position (today's `notify` remote pointer).
 */
export type RemotePointerParams = { pointer: JsonValue, };

/**
 * Params of `browser/screenDisplays` (a granted phone's request, Node's
 * `browserRemoteScreenDisplays`) and of `host/screen/displays` (core → host): none. Both answer
 * `RemoteScreenDisplaySummary[]` (`apps/desktop/src/shared/remote-webrtc.ts`), unchanged.
 */
export type ScreenDisplaysParams = Record<string, never>;

/**
 * Client notification `ui/newTab/created` (UI → core): the pane created the tab that request
 * `openRequestId` (a `ui/openRequested` visualize open with `openUrl`) asked for, and this is
 * the page's agent-facing id (`p…`), Node's `watchNewTab(...).page`.
 *
 * Semantics, from `main/browser/new-tab-waiters.ts`: the core starts waiting when it publishes
 * the open and answers the agent's `open` with this page id. Only a report whose `sessionId`
 * and `openRequestId` both match the pending open settles it, once; a tab nobody named (the
 * user's "+"), another request's tab or a different session's says nothing about it. There is
 * no negative report: a pane that drops or replaces the request sends nothing, so the wait
 * ends with no page id after 3000 ms, or when the open is cancelled, a new open reuses the
 * request id, or the session's browser is released. With no page id the agent is told to find
 * the page with the browser tool's `list_tabs`.
 */
export type UiNewTabCreatedParams = { sessionId: string, openRequestId: string, pageId: string, };

/**
 * `DesktopBrowserOpenRequest` (`shared/contract-browser.ts`).
 */
export type UiOpenBrowser = { sessionId: string,
/**
 * `false` creates or retains the surface without opening the session dock.
 */
reveal?: boolean,
/**
 * Hide only: never create or release pages; overrides `reveal`.
 */
hide?: boolean,
/**
 * A takeover hand-off: the user must act on the page, so the panel opens even where closed.
 */
handoff?: boolean,
/**
 * An agent's `open`: the page it showed (session-local id `p…`).
 */
tabId?: string, title?: string,
/**
 * An agent's `open` that failed, and why: nothing is revealed for it.
 */
error?: string, };

/**
 * App-feed event (`desktop-services.md` §12.4): the core asks attached UIs to open something.
 * One variant per Node flow it replaces: `browser-open-requested`, `terminal-run-requested`
 * and the visualize open (`visualize/open-actions.ts`).
 */
export type UiOpenRequestedParams = { "kind": "browser" } & UiOpenBrowser | { "kind": "terminal" } & UiOpenTerminal | { "kind": "visualize" } & UiOpenVisualize;

/**
 * `DesktopTerminalRunRequest` (`shared/terminal-command.ts`): the `terminal` tool ran a command
 * in one of the session's terminals.
 */
export type UiOpenTerminal = { sessionId: string,
/**
 * The terminal the command went to; its tab is selected. (The spec's §6.3 sketch calls it
 * `tabId`; Node's request, which this follows, calls it `terminalId`.)
 */
terminalId?: string,
/**
 * Every terminal the core runs for the session: tabs the device lacks are added.
 */
tabs?: Array<UiTerminalTab>,
/**
 * The core waits on this: the desktop renderer claims it once a pane really shows
 * `terminalId`; unclaimed, the run is reported as running in the background. Not sent to
 * paired clients.
 */
requestId?: string, };

/**
 * The visualize open: a web URL handed to the session's browser panel (`openUrl`), or a
 * revealed tab (`reveal`, `tab`), as `DesktopVisualizeEvent` carries them.
 */
export type UiOpenVisualize = { sessionId: string, openUrl?: string,
/**
 * With `openUrl`: names the request, so the browser tab the pane creates reports back to
 * the agent's open (`ui/newTab/created`) and no other tab does.
 */
openRequestId?: string,
/**
 * An agent open or content update: bring the panel up on this tab.
 */
tab?: string, reveal?: boolean, };

/**
 * Client notification `ui/screenSessions/changed` (UI → core): the sessions the user is looking
 * at right now. Node asks `isSessionOnScreen(sessionId)` (`screen-sessions.ts`) at each
 * delivery: true only while the window is visible, not minimized and focused, and its page
 * reports painting that session. The host applies those window conditions itself, so this is
 * the effective set: empty while the window is hidden, minimized or unfocused, or its page is
 * gone (reload, navigation, renderer crash). It is a full replacement, sent on every change of
 * the set (a report from the page, focus, blur, minimize, hide, show) and once when the UI
 * attaches. The core treats a session as on screen only while it is in the latest set, and
 * treats a detached UI as an empty set. No response.
 *
 * A paired phone sends the same notification over its relay connection, with its page
 * visibility and app foreground applied. `browserId` is the id its direct Web Push
 * subscription is keyed by (Node's `setForeground(visible, browserId)`): at most 64 UTF-16
 * units, kept until the phone states another, and ignored on every connection that is not a
 * relay connection.
 *
 * On a relay connection two more optional fields carry what Node's phone sent as `setForeground`
 * and `setVisualizePanels`: `foreground` (false = the app is backgrounded; a connection starts in
 * the foreground) and `visualizeSessionIds` (the sessions whose visualize panel the page shows;
 * none until stated). Each is kept until the phone states another, and ignored on every
 * connection that is not a relay connection. A paired phone counts as viewing a session's
 * visualize panel (`hostState` key `remoteViewing`) only while attached, in the foreground and
 * with that session in `visualizeSessionIds` (Node's `clientViewsSessionLane`).
 */
export type UiScreenSessionsChangedParams = {
/**
 * Absent only from a paired phone stating one of the other fields alone (Node's `setForeground` or `setVisualizePanels`):
 * its last set stays. A UI's notification without it changes nothing.
 */
sessionIds?: Array<string>, browserId?: string, visualizeSessionIds?: Array<string>, foreground?: boolean, };

/**
 * Client notification `ui/terminalRun/claimed` (UI → core): a pane now shows the terminal of a
 * `ui/openRequested` terminal open that carried `requestId`.
 *
 * No response. The core waits for the claim 2000 ms (the renderer's 1500 ms shown-wait plus
 * 500 ms for the claim's trip back) and then settles the run as `shown: false`, reported to the
 * agent as running in the background; with no UI attached it settles `shown: false` at once. A
 * claim settles its run once: a claim for an unknown or already-settled id has no effect.
 */
export type UiTerminalRunClaimedParams = { requestId: string, };

/**
 * `DesktopTerminalRunTab`.
 */
export type UiTerminalTab = { id: string,
/**
 * Tab number within the session (1 = the session's first terminal).
 */
tab: number, cwd?: string | null, };

/**
 * Params of `update/desktop/command` (any client → core).
 */
export type UpdateDesktopCommandParams = { opId: OpId, action: UpdaterAction,
/**
 * `install` only: the user confirmed installing past running agent tasks (Node's relay `showDesktopUpdate`
 * argument, remote-methods.ts:1062-1063), passed on to the host as `host/update/command`'s `confirmed`.
 */
confirmed?: boolean, };

export type UpdaterAction = "check" | "install";

/**
 * The visualize service's actions (`host/visualize/command`).
 */
export type VisualizeAction = "open" | "close" | "annotate" | "capture" | "export" | "check" | "inspect" | "act";

/**
 * The agent's mark on displayed pane `pane` (selectors and labels only).
 */
export type VisualizeAnnotation = { pane: number, selector: string, label?: string, };

/**
 * `visualize/changed` (core → one paired phone, in order): one change of the agent's visualize tabs as Node's relay pushed it
 * (`remote-relay-push-lanes.ts`, the `visualize` desktop event): `{sessionId, state (path-free), reveal, tab, updated, held,
 * heldSince, openUrl}`, the producer's effect fields exactly as it published them (`held` absent when the turn is released). An
 * event too large for one control frame arrives as ordered parts of the same notification, `{part: {id, index, count, text}}`, whose
 * texts joined are the event's JSON; the core queues all parts of an event to a phone together, so a phone has all of an event's
 * parts or none.
 */
export type VisualizeChangedParams = JsonValue;

/**
 * An open of a finished turn whose tab had nothing left to show.
 */
export type VisualizeGoneOpen = { tab: string, call: string, };

/**
 * One thing opened in a session (open or since closed); path-free.
 */
export type VisualizeHistoryItem = { id: string, label: string, kind: VisualizeHistoryKind, versions: number,
/**
 * When it was last opened (ms since epoch).
 */
at: number, open: boolean, };

/**
 * The pane kinds and inline kinds a history entry can show, or a `split` of several.
 */
export type VisualizeHistoryKind = "html" | "document" | "pdf" | "image" | "audio" | "video" | "inline" | "mermaid" | "svg" | "chart" | "markdown" | "split";

/**
 * `VisualizeHostEvent` (`apps/desktop/src/shared/visualize.ts`), main → core: the change
 * `DesktopVisualizeEvent` carries, with host paths.
 */
export type VisualizeHostEvent = { sessionId: string, state?: VisualizeHostState, reveal?: boolean,
/**
 * With `reveal`: the tab the open or update was for.
 */
tab?: string,
/**
 * A content update of this tab.
 */
updated?: string,
/**
 * Sent while the session's agent turn runs.
 */
held?: boolean,
/**
 * With `held`: when the turn started (ms).
 */
heldSince?: number, openUrl?: string, };

/**
 * A pane with the symlink-resolved file it shows.
 */
export type VisualizeHostPane = { kind: VisualizePaneKind, label: string, target: string,
/**
 * `""` for an `inline` pane, which has no file.
 */
path: string, inline?: VisualizeInlineContent,
/**
 * What a remote client is told the target is.
 */
remoteTarget: string,
/**
 * The folder this pane's file and page assets must stay inside.
 */
root?: string, version?: number,
/**
 * Inline panes: the render id a remote client's report must carry.
 */
remoteRenderId?: string, };

/**
 * One session's tabs with their resolved files.
 */
export type VisualizeHostState = { sessionId: string, tabs: Array<VisualizeHostTab>,
/**
 * Always written; `null` when no tab is active.
 */
active: string | null, history?: Array<VisualizeHistoryItem>, goneOpens?: Array<VisualizeGoneOpen>,
/**
 * In the producer's snapshot: the session's agent turn is held now (the same fact an event states with `held`).
 */
held?: boolean,
/**
 * With `held`: when the turn started (ms).
 */
heldSince?: number, };

export type VisualizeHostTab = { id: string, label: string,
/**
 * The label a remote client sees.
 */
remoteLabel: string, revision: number,
/**
 * The working directory every pane and page asset must stay inside.
 */
cwd: string, panes: Array<VisualizeHostPane>,
/**
 * Always `true` when present.
 */
missing?: true, problems?: Array<VisualizeProblem>,
/**
 * Always `true` when present.
 */
networkAllowed?: true, versions?: Array<VisualizeVersionView>,
/**
 * The version shown instead of the live files; `null` = live.
 */
version?: number | null, compare?: boolean, restoreAssets?: Array<string>,
/**
 * A data URL.
 */
thumbnail?: string, thumbnailVersion?: number, annotations?: Array<VisualizeAnnotation>,
/**
 * The running turn's own tab, shown at the user's request while the turn still writes it. Always `true` when
 * present.
 */
turnWork?: true, };

/**
 * What the desktop publishes under `visualize`: the visualize service's `hostSnapshot()`
 * (every session's state, sent again on each claim) or one `publishRemote` change event.
 */
export type VisualizeHostValue = Array<VisualizeHostState> | VisualizeHostEvent | string;

export type VisualizeInlineContent = { kind: VisualizeInlineKind, source: string, title?: string,
/**
 * Always `true` when present: a device's snapshot left the source out.
 */
deferred?: true, };

/**
 * What `open` can render straight from `input.content`.
 */
export type VisualizeInlineKind = "mermaid" | "svg" | "chart" | "html" | "markdown";

export type VisualizePaneKind = "html" | "document" | "pdf" | "image" | "audio" | "video" | "inline";

/**
 * One distinct runtime problem of a tab's HTML pane; `source` is project-relative.
 */
export type VisualizeProblem = { kind: VisualizeProblemKind, message: string, source: string, line: number, count: number,
/**
 * Index of the pane (in the tab's displayed panes) it came from.
 */
pane: number, version?: number, };

export type VisualizeProblemKind = "exception" | "rejection" | "csp" | "asset-failed" | "blocked-network" | "blocked-navigation" | "load" | "console-error" | "console-warn" | "render";

/**
 * One agent turn's span (ms since epoch).
 */
export type VisualizeVersionTurn = { since: number, end: number, };

/**
 * One kept version of a tab's files (`n` counts up per tab from 1).
 */
export type VisualizeVersionView = { n: number,
/**
 * When it was kept (ms since epoch).
 */
at: number, label?: string, turns?: Array<VisualizeVersionTurn>, };
