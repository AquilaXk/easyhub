// Generated from the Rust crates easyhub-protocol and easyhub-app-protocol
// (cargo test -p easyhub-app-protocol with EASYHUB_UPDATE_PROTOCOL_GOLDEN=1). Do not edit.

import type { JsonValue, ThreadId } from "./common.ts";

/**
 * A payload too large for the response, left in the host's blob store and read by digest.
 */
export type BrowserBlobRef = { digest: string, size: number, };

export type BrowserChildSession = { sessionId: string, frameId: string, url: string, };

export type BrowserClipRect = { x: number, y: number, width: number, height: number, };

export type BrowserClipRef = { snapshotId: string, ref: string, };

/**
 * Params of `browser/command`.
 */
export type BrowserCommandParams = { action: string, input?: JsonValue, };

export type BrowserCookiesOp = "get" | "set" | "delete" | "clear";

/**
 * The last dialog the host dismissed by itself.
 */
export type BrowserDismissedDialog = { type: string, message: string, at: number,
/**
 * Why nobody saw it: `unreachable` (its bridge request never reached the host) or `early` (it fired before the bridge was installed). Absent from an older host.
 */
reason?: string, };

export type BrowserDownloadsOp = "list" | "take";

/**
 * `capabilities.host.browserEngine`: this host serves the `host/browser/*` engine lane. `features` names optional parts of
 * version 1 the host implements; a host that omits the capability gets the `host/browser/command` forward path.
 */
export type BrowserEngineCapability = { version: number, features: Array<string>, };

/**
 * One CDP event of the allowlist (`BROWSER_ENGINE_EVENT_METHODS`), or a synthetic `EasyHub.*` one.
 */
export type BrowserEngineEvent = { sessionId?: string, method: string, params: JsonValue, t: number, };

/**
 * `test/browserEngine/run`: one tool call run through the engine. Registered only when easyhubd starts with EASYHUBD_TEST_HOOKS=1.
 */
export type BrowserEngineTestRunParams = { threadId: ThreadId, tool: BrowserTestTool, args: JsonValue, };

export type BrowserEngineTestRunResult = { text: string, image?: BrowserTestRunImage, isError: boolean, outcome?: JsonValue, };

export type BrowserEvalWorld = "main" | "utility";

export type BrowserExceptionDetails = { text: string, line?: number, column?: number, };

/**
 * The offset of a cross-origin frame in the top viewport.
 */
export type BrowserFrameOffset = { x: number, y: number, };

export type BrowserHitGuard = { snapshotId: string, ref: string, };

export type BrowserImageFormat = "png" | "jpeg";

export type BrowserInitScript = { id: string, source: string, };

export type BrowserInputOutcome = "completed" | "dialog" | "cancelled" | "userInput" | "hitGuard";

export type BrowserInputTiming = { inputMs: number, keyEvents: number, mouseEvents: number, };

export type BrowserInsertTextStep = { text: string, };

export type BrowserInterceptOp = "add" | "remove" | "list" | "clear";

export type BrowserLeaseSpec = { commandId: string, ttlMs: number, };

export type BrowserListOp = "add" | "remove" | "list" | "clear";

export type BrowserMailLink = { url: string, expiresAt: number, };

export type BrowserMintedRef = { ref: string, role: string, name: string, };

export type BrowserNavigateKind = "url" | "reload" | "back" | "forward";

export type BrowserNavigateRefusal = { reason: string, };

export type BrowserOpenSpec = { url?: string, reveal: boolean, };

export type BrowserPageActor = "agent" | "person";

export type BrowserPageCloseReason = "agent" | "turnEnd" | "idle" | "discard";

export type BrowserPageReadKind = "text" | "documents" | "frames";

export type BrowserPageReadOptions = { maxChars?: number, frame?: FrameRef, selector?: string, includeHidden?: boolean,
/**
 * Where a text read starts, in UTF-16 units: a text longer than one read returns is read in parts.
 */
offset?: number,
/**
 * With a `selector`: the attributes of each match to bring back (at most 12; the host's own six when none is named).
 */
attributes?: Array<string>,
/**
 * With a `selector`: how many matches to take rows of (the count of all of them is still answered).
 */
limit?: number, };

/**
 * A JavaScript dialog the page is blocked on.
 */
export type BrowserPendingDialog = { type: string, message: string, defaultPrompt?: string, openedAt: number, sessionId?: string,
/**
 * The dialog belongs to the bridge's own page, not the person's.
 */
bridge: boolean, };

export type BrowserPendingFileChooser = { mode: string, openedAt: number, receiverKey: string, };

export type BrowserPerformanceOp = "start" | "stop" | "metrics";

/**
 * Where an `open`/`reveal` put the page (the old reply's "shown" / "pending" line).
 */
export type BrowserPlacement = "shown" | "pending";

export type BrowserPointerButton = "left" | "right" | "middle";

export type BrowserPointerKind = "move" | "click" | "dblclick" | "hover" | "down" | "up" | "wheel" | "tap" | "dragTo" | "swipe";

export type BrowserPointerStep = { kind: BrowserPointerKind, x: number, y: number, button?: BrowserPointerButton, modifiers?: Array<string>, deltaX?: number, deltaY?: number, toX?: number, toY?: number, hitGuard?: BrowserHitGuard, };

export type BrowserPressStep = { key: string, modifiers?: Array<string>, repeat?: number, };

export type BrowserRefusedRequest = { url: string, reason: string, };

/**
 * The region a screenshot is cut to: an element a snapshot ref names, or a rectangle in CSS pixels.
 */
export type BrowserScreenshotClip = BrowserClipRef | BrowserClipRect;

/**
 * The page's own size in image pixels and the scale its picture was delivered at.
 */
export type BrowserScreenshotScale = { width: number, height: number, scale: number, };

export type BrowserSignInOp = "beforeAction" | "afterCommand";

export type BrowserSnapshotElement = { ref: string, role: string, name: string, tag: string, href?: string, value?: string, sensitive?: boolean,
/**
 * A secret field that holds a value (never shown); an empty one has none.
 */
filled?: boolean, states?: Array<string>, inViewport?: boolean, depth?: number, matchField?: string, };

export type BrowserSnapshotMode = "full" | "interactive" | "query" | "viewport";

/**
 * The shape of `browser/accessibility.ts` `BrowserSnapshotPayload`, moved here as a schema type.
 */
export type BrowserSnapshotPayload = { snapshotId: string, url: string, title: string, scrollY: number, scrollHeight: number, viewportWidth: number, viewportHeight: number, elements: Array<BrowserSnapshotElement>, totalElements: number, scanned: number, scanCapped: boolean, crossOriginFrames: number, headings: Array<string>, text: string,
/**
 * The page holds more text than this excerpt carries.
 */
textClipped?: boolean, query: string,
/**
 * Interactive elements on the page before the query filter.
 */
unfilteredElements?: number, warnings?: Array<string>, };

export type BrowserStorageArea = "local" | "session";

export type BrowserStorageOp = "get" | "set" | "remove" | "clear";

export type BrowserSurfaceOp = "reveal" | "hide" | "handoff";

export type BrowserTabSelector = { index?: number, pageId?: string, };

export type BrowserTestRunImage = { mimeType: string, data: string, };

export type BrowserTestTool = "browser" | "browser_devtools";

export type BrowserTurnOp = "begin" | "end" | "forget";

export type BrowserTypeStep = { text: string, delayMs?: number, };

export type BrowserUploadReceiver = { tag: string, accept?: string, multiple?: boolean, };

export type BrowserUploadRoute = "fileInput" | "chooser" | "drop" | "pickerClick";

export type BrowserUserInputReason = "pointer" | "key" | "dialog" | "takeover" | "filePicker";

/**
 * One tracked download (`browser/downloads.ts` `TrackedBrowserDownload`).
 */
export type DownloadItem = { id: string, file: string, path: string, url: string, mimeType: string, state: string, received: number, total: number, startedAt: number, completedAt?: number, };

/**
 * The overrides of the `emulate` command (`browser/emulation-validation.ts`); the host merges them with the pane viewport.
 */
export type EmulationSpec = { width?: number, height?: number, deviceScaleFactor?: number, mobile?: boolean, touch?: boolean, userAgent?: string, locale?: string, timezone?: string, colorScheme?: string, reducedMotion?: boolean, networkProfile?: string, cpuThrottlingRate?: number, orientation?: string, latitude?: number, longitude?: number, accuracy?: number, headers?: { [key in string]?: string }, };

/**
 * A frame of a page: a child session and/or a frame id; absent means the main frame.
 */
export type FrameRef = { sessionId?: string, frameId?: string, };

/**
 * `host/browser/cdp/send`: refused with -32015 for the methods in `BROWSER_ENGINE_CDP_REFUSED`.
 */
export type HostBrowserCdpSendParams = { pageId: string, sessionId?: string, method: string, params?: JsonValue, timeoutMs?: number, expect?: Precondition, };

export type HostBrowserCdpSendResult = { result: JsonValue, facts: PageFacts, };

/**
 * `host/browser/cookies`.
 */
export type HostBrowserCookiesParams = { pageId: string, op: BrowserCookiesOp, urls?: Array<string>, cookie?: JsonValue, name?: string, };

export type HostBrowserCookiesResult = { cookies?: Array<JsonValue>,
/**
 * How many cookies matched; `cookies` lists at most 200 of them.
 */
total?: number, facts: PageFacts, };

/**
 * `host/browser/credentials/fill`: the page is held to `expect` while the password is written.
 */
export type HostBrowserCredentialsFillParams = { pageId: string, account: string, expect?: Precondition, };

export type HostBrowserCredentialsFillResult = { usernameFilled: boolean, passwordFilled: boolean,
/**
 * `no-password-field` when the page has no visible password field of its own document.
 */
reason?: string, facts: PageFacts, };

/**
 * `host/browser/downloads`.
 */
export type HostBrowserDownloadsParams = { sessionId: string, op: BrowserDownloadsOp, since?: number, id?: string, };

export type HostBrowserDownloadsResult = { items: Array<DownloadItem>, blob?: BrowserBlobRef, };

/**
 * `host/browser/emulation`: `overrides: null` clears them.
 */
export type HostBrowserEmulationParams = { pageId: string, overrides: EmulationSpec | null, };

export type HostBrowserEmulationResult = { applied: EmulationSpec | null,
/**
 * What the host configured, in the command's words (`userAgent`, `locale=ko-KR`, `media`, ...), the siblings of a group the page kept included.
 * Absent when overrides were cleared.
 */
labels?: Array<string>, facts: PageFacts, };

/**
 * `host/browser/events` (host to core notification): ordered with the page's other notifications on the same writer; a batch stays under 200 KiB serialized.
 */
export type HostBrowserEventsParams = { pageId: string, seq: number, events: Array<BrowserEngineEvent>, };

/**
 * `host/browser/initScripts`.
 */
export type HostBrowserInitScriptsParams = { pageId: string, op: BrowserListOp, source?: string, id?: string, };

export type HostBrowserInitScriptsResult = { id?: string, scripts?: Array<BrowserInitScript>, };

/**
 * `host/browser/input/batch`: the steps run in order; the batch stops at a dialog.
 */
export type HostBrowserInputBatchParams = { pageId: string, steps: Array<InputStep>, stopOnDialog: boolean, timeoutMs: number, expect: Precondition,
/**
 * The steps change what an element holds (a checkbox they click): a batch that completes counts as the agent's edit of the document.
 */
edits?: boolean, };

export type HostBrowserInputBatchResult = { outcome: BrowserInputOutcome, completedSteps: number, timing: BrowserInputTiming, facts: PageFacts, };

/**
 * `host/browser/intercept`.
 */
export type HostBrowserInterceptParams = { pageId: string, op: BrowserInterceptOp, rule?: InterceptRule, id?: string, };

export type HostBrowserInterceptResult = { id?: string, rules?: Array<InterceptRule>, };

/**
 * `host/browser/lease/release` (core to host notification): the lease on a page ended.
 */
export type HostBrowserLeaseReleaseParams = { pageId: string, leaseId: string, };

/**
 * `host/browser/page/dialog/answer`.
 */
export type HostBrowserPageDialogAnswerParams = { pageId: string, accept: boolean, promptText?: string, expect: Precondition, };

export type HostBrowserPageDialogAnswerResult = { answered: boolean, facts: PageFacts, };

/**
 * `host/browser/page/domQuiet`.
 */
export type HostBrowserPageDomQuietParams = { pageId: string, quietMs: number, timeoutMs: number, };

export type HostBrowserPageDomQuietResult = { quiet: boolean, mutations: number, facts: PageFacts, };

/**
 * `host/browser/page/eval`.
 */
export type HostBrowserPageEvalParams = { pageId: string, expression: string, frame?: FrameRef, awaitPromise?: boolean, returnByValue?: boolean, world?: BrowserEvalWorld, timeoutMs: number, expect?: Precondition,
/**
 * The caller holds refs it would keep if the script left the page alone: the host reads the page's observation revision (after a render checkpoint)
 * before and after the script and answers `unchanged`.
 */
checkUnchanged?: boolean, };

export type HostBrowserPageEvalResult = { value?: JsonValue, exception?: BrowserExceptionDetails,
/**
 * With `checkUnchanged`: the script left the document, URL, DOM, scroll and input as they were, opened no popup and raised no dialog. Absent when it
 * was not asked, or the page could not be read before or after (a frame that never confirmed its render checkpoint is unknown, not unchanged).
 */
unchanged?: boolean, facts: PageFacts, };

/**
 * `host/browser/page/facts` (host to core notification).
 */
export type HostBrowserPageFactsParams = { pageId: string, seq: number, facts: PageFacts, };

/**
 * The result of every call that answers with the page's facts alone.
 */
export type HostBrowserPageFactsResult = { facts: PageFacts, };

/**
 * `host/browser/page/navigate`.
 */
export type HostBrowserPageNavigateParams = { pageId: string, kind: BrowserNavigateKind, url?: string, mailLink?: BrowserMailLink, expect: Precondition, };

export type HostBrowserPageNavigateResult = { facts: PageFacts, refused?: BrowserNavigateRefusal, };

/**
 * `host/browser/page/read`.
 */
export type HostBrowserPageReadParams = { pageId: string, kind: BrowserPageReadKind, options?: BrowserPageReadOptions, };

export type HostBrowserPageReadResult = { payload: JsonValue, truncated: boolean, facts: PageFacts, };

/**
 * `host/browser/page/renderCheckpoint`.
 */
export type HostBrowserPageRenderCheckpointParams = { pageId: string, timeoutMs: number, };

export type HostBrowserPageRenderCheckpointResult = { reached: boolean, facts: PageFacts, };

/**
 * `host/browser/page/stop`.
 */
export type HostBrowserPageStopParams = { pageId: string, };

/**
 * `host/browser/page/sync`: resync after a seq gap.
 */
export type HostBrowserPageSyncParams = { pageId: string, };

export type HostBrowserPageSyncResult = { facts: PageFacts,
/**
 * The console ledger's floor; the core resets its cursors to it.
 */
consoleFloor: number, };

/**
 * `host/browser/pages/close`.
 */
export type HostBrowserPagesCloseParams = { pageId: string, reason: BrowserPageCloseReason, };

export type HostBrowserPagesCloseResult = { closed: boolean, nextActivePageId?: string, };

/**
 * `host/browser/pages/list`.
 */
export type HostBrowserPagesListParams = { sessionId: string, };

export type HostBrowserPagesListResult = { pages: Array<PageDescriptor>, activePageId?: string, };

/**
 * `host/browser/pages/resolve` (core to host): the page a session's command works on, opened or adopted when needed.
 */
export type HostBrowserPagesResolveParams = { sessionId: string, background?: boolean, tab?: BrowserTabSelector, open?: BrowserOpenSpec, adopt?: boolean, lease?: BrowserLeaseSpec, };

export type HostBrowserPagesResolveResult = { page: PageDescriptor, leaseId?: string,
/**
 * Set when the call revealed the page (`open.reveal`).
 */
placement?: BrowserPlacement, };

/**
 * `host/browser/pages/surface`: show, hide or hand off the pane (the host also sends `host/browser/surface`).
 */
export type HostBrowserPagesSurfaceParams = { sessionId: string, op: BrowserSurfaceOp, pageId?: string, };

export type HostBrowserPagesSurfaceResult = { facts?: PageFacts,
/**
 * Set by `reveal` of a page the session owns.
 */
placement?: BrowserPlacement, };

/**
 * `host/browser/performance`.
 */
export type HostBrowserPerformanceParams = { pageId: string, op: BrowserPerformanceOp, categories?: Array<string>, exportPath?: string,
/**
 * Save the redacted trace in the host's own trace folder (the old `saveTrace`); `export_path` names another absolute folder instead.
 */
saveTrace?: boolean, };

export type HostBrowserPerformanceResult = { metrics?: JsonValue, summary?: JsonValue, exportedTo?: string, };

/**
 * `host/browser/ref/call`: a function called on the element a snapshot ref names.
 */
export type HostBrowserRefCallParams = { pageId: string, snapshotId: string, ref: string, functionDeclaration: string, args?: Array<JsonValue>, returnByValue?: boolean, timeoutMs?: number, expect?: Precondition,
/**
 * The function writes to the element: unless it throws, refuses (`error`) or answers `unchanged: true`, the host counts the call
 * as the agent's edit of the document.
 */
edits?: boolean, };

export type HostBrowserRefCallResult = { value?: JsonValue, exception?: BrowserExceptionDetails,
/**
 * Where the cross-origin frame the ref lives in sits in the top viewport (absent in the top document, whose points need no offset).
 */
frameOffset?: BrowserFrameOffset, facts: PageFacts, };

/**
 * `host/browser/ref/mint` (core to host): the refs of the top-document nodes a CSS selector names, on a page whose refs come from the accessibility
 * tree. A node the snapshot lists keeps its ref; any other gets one minted in the host's ref table, bound like a listed one, so `ref/call` and the
 * pointer resolve it the same way.
 */
export type HostBrowserRefMintParams = { pageId: string, snapshotId: string, selector: string,
/**
 * More matches than this answer only their count.
 */
limit: number, expect?: Precondition, };

export type HostBrowserRefMintResult = {
/**
 * How many nodes the selector matched.
 */
count: number,
/**
 * In document order; empty past the limit.
 */
matches: Array<BrowserMintedRef>,
/**
 * The page's own message when the selector is not valid CSS.
 */
invalid?: string, facts: PageFacts, };

/**
 * `host/browser/revision`.
 */
export type HostBrowserRevisionParams = { pageId: string, };

/**
 * `revision` is the number a snapshot answers as its `revision` (the sum of every frame's DOM-change counter); `observation` is the
 * whole revision string, as a snapshot answers it.
 */
export type HostBrowserRevisionResult = { revision: number, observation?: string, facts: PageFacts, };

/**
 * `host/browser/screenshot`.
 */
export type HostBrowserScreenshotParams = { pageId: string, format: BrowserImageFormat, quality?: number, fullPage?: boolean, clip?: BrowserScreenshotClip, background?: boolean, };

export type HostBrowserScreenshotResult = { mimeType: string, width: number, height: number,
/**
 * Base64, only when the encoded picture is 128 KiB or less.
 */
data?: string, blob?: BrowserBlobRef,
/**
 * True when an element crop was cut by the viewport or the page (the old "partial" note); absent for a whole picture.
 */
partial?: boolean,
/**
 * Set when a full page past the image limits was delivered scaled down; absent for a picture at the page's own size.
 */
scaledFrom?: BrowserScreenshotScale, facts: PageFacts, };

/**
 * `host/browser/signIn`. `turn` is the session's running turn (what a sign-in remembers is per turn); `action` and `command` (its `ref`,
 * `target`, `text` and `fields`) go with `beforeAction`; `explicitFill` marks a command that filled a saved account, which no automatic
 * sign-in follows.
 */
export type HostBrowserSignInParams = { sessionId: string, pageId: string, op: BrowserSignInOp, turn?: number, action?: string, command?: JsonValue, explicitFill?: boolean, };

/**
 * `note`: the saved-login line of a sign-in the host made on the page (or the line that hands it to the person); the engine puts a fresh
 * observation behind it. `line`: the "Linked sign-in:" line of the identity a provider flow last used here.
 */
export type HostBrowserSignInResult = { note?: string, line?: string,
/**
 * The page facts the host answers every page request with (the sign-in may have moved the page).
 */
facts?: PageFacts, };

/**
 * `host/browser/snapshot`.
 */
export type HostBrowserSnapshotParams = { pageId: string, mode: BrowserSnapshotMode, query?: string, maxElements?: number, textChars?: number, frame?: FrameRef, };

export type HostBrowserSnapshotResult = { snapshotId: string, documentId: string, revision: number,
/**
 * The whole observation revision of the page (every frame's document, viewport, scroll position, DOM-change counter and scroller counters,
 * `|`-separated); the core judges "no observable change" by it. Absent from an older host.
 */
observation?: string, payload: BrowserSnapshotPayload, warnings: Array<string>, facts: PageFacts, };

/**
 * `host/browser/storage`.
 */
export type HostBrowserStorageParams = { pageId: string, op: BrowserStorageOp, area: BrowserStorageArea, key?: string, value?: string, };

export type HostBrowserStorageResult = { entries?: JsonValue, facts: PageFacts, };

/**
 * `host/browser/turn`.
 */
export type HostBrowserTurnParams = { sessionId: string, op: BrowserTurnOp, turn?: number,
/**
 * The turn ended badly (its pages were released by the engine).
 */
aborted?: boolean, };

export type HostBrowserTurnResult = {
/**
 * How many pages the host's own turn bookkeeping closed (the engine closes the pages it owns itself).
 */
closed: number, };

/**
 * `host/browser/upload`.
 */
export type HostBrowserUploadParams = { pageId: string, route: BrowserUploadRoute, snapshotId?: string, ref?: string, files: Array<string>, receiverKey: string, expect: Precondition, };

/**
 * `host/browser/upload/receiver`: the frame document that would receive an upload now. With a `ref`, the document the element lives in, read from the
 * element itself (the same frame of the same origin and a cross-origin one are told apart; a reload to the same URL is a new document); without one,
 * the document of the picker the page already opened. `key` is what an approval binds and `host/browser/upload` compares again before it dispatches;
 * `url` is what the approval card shows. A document that cannot be identified is a -32000 failure.
 */
export type HostBrowserUploadReceiverParams = { pageId: string,
/**
 * The snapshot the ref belongs to; read only with a ref.
 */
snapshotId?: string, ref?: string, expect?: Precondition, };

export type HostBrowserUploadReceiverResult = { key: string, url: string, facts: PageFacts, };

export type HostBrowserUploadResult = { dispatched: boolean, verified: boolean, receiver?: BrowserUploadReceiver, facts: PageFacts, };

/**
 * `host/browser/userInput` (host to core notification): the person holds the page, or lets go.
 */
export type HostBrowserUserInputParams = { pageId: string, seq: number, held: boolean, until?: number, reason: BrowserUserInputReason, };

/**
 * One step of `host/browser/input/batch`, by `op`.
 */
export type InputStep = { "op": "type" } & BrowserTypeStep | { "op": "insertText" } & BrowserInsertTextStep | { "op": "press" } & BrowserPressStep | { "op": "pointer" } & BrowserPointerStep;

/**
 * One intercept rule (`browser/intercept.ts` `BrowserInterceptRule`); `id` and `hits` are the host's, absent on an `add`.
 */
export type InterceptRule = { id?: string, pattern: string, resourceTypes: Array<string>, abort: boolean, body: string, hits?: number, };

export type PageDescriptor = { pageId: string, tabId: string, sessionId: string, background: boolean,
/**
 * This call made the page: a command that fails on it closes it when it still holds no document.
 */
created: boolean,
/**
 * A turn that ends badly may close the page: an agent's hidden helper the person did not keep, or the page a session's first command
 * made. A page the person can see, a user tab or a page kept alive is never disposable.
 */
disposable: boolean, facts: PageFacts, };

/**
 * Everything the core needs to know about a page's state; `seq` rises with every change the host reports, so a gap is a lost event.
 */
export type PageFacts = { pageId: string, seq: number, documentId: string,
/**
 * Changes when a document is loaded and stays when only the URL changed inside it (a pushState or hash navigation
 * gives a new `document_id` and keeps this one); the console log and the failure list belong to it. Absent: the
 * `document_id` stands for it.
 */
loadId?: string, url: string, title: string, loading: boolean, mainFrameLoading: boolean, alive: boolean, crashed: boolean, fault?: string, background: boolean, visible: boolean, zoom: number, pendingDialog?: BrowserPendingDialog, dismissedDialog?: BrowserDismissedDialog, pendingFileChooser?: BrowserPendingFileChooser, actor?: BrowserPageActor, userInputAt?: number, childSessions: Array<BrowserChildSession>,
/**
 * The page ids of popups this page opened.
 */
openedPopups: Array<string>, refusedRequests?: Array<BrowserRefusedRequest>, };

/**
 * The page state a mutating call was decided against; the host checks it synchronously right before the CDP send and refuses with -32010 when it no longer holds.
 */
export type Precondition = { documentId: string, origin?: string, url?: string, childSessions?: Array<string>, receiverKey?: string, snapshotId?: string, };
