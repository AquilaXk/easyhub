//! Desktop, desktop pet, browser, visualize, computer, notify, UI, host, takeover, and model proxy client methods.

macro_rules! rows {
    ($cb:ident ! (@acc { $($acc:tt)* } $rest:tt)) => {
        $cb!(@acc {
            $($acc)*
            /// The absolute host path a conversation link's href names (decoded as MarkdownLink decodes it, `:line`/`#L` dropped, relative to the session's folder); `path` is null for a web link, a UNC target or a relative link with no folder.
            DesktopLinkResolve => "desktop/link/resolve" {
                params: DesktopLinkResolveParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// The same resolution for an already decoded path (`resolveLinkedPath`).
            DesktopLinkResolvePath => "desktop/link/resolvePath" {
                params: DesktopLinkResolvePathParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// An attachment of a session by content hash: served only when THIS session's transcript (the window, else the whole stored conversation) names the id and the stored bytes hash to it. Refusals carry code `file-download:not-linked`, `file-download:not-found` or `file-download:changed`.
            DesktopAttachmentResolve => "desktop/attachment/resolve" {
                params: DesktopAttachmentParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// The same check, then the bytes written to `<temp>/easyhub-attachments/<id16>-<name>` on the PC; answers the path.
            DesktopAttachmentStage => "desktop/attachment/stage" {
                params: DesktopAttachmentParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// The object a JSONC settings file holds; `config` is null when the file is missing, empty or NUL-filled.
            DesktopWorkflowConfigRead => "desktop/workflowConfig/read" {
                params: DesktopWorkflowConfigReadParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local],
            },
            /// The installed font families of the PC (one OS listing per process, cached); an empty list when the OS cannot list them.
            DesktopFontsList => "desktop/fonts/list" {
                params: DesktopFontsListParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// The decision for a chat link to a file or folder under a project (`openLocalFileLink` up to the OS hand-off): `{result: "editor"}` hands the file to EasyHub's editor, `{result: "file" | "folder", path}` asks the caller to open `path` with the OS, `{confirmationPath}` asks the user first (an executable target; ask again with `confirmedPath` set to it). A link that escapes the project (lexically or through a junction or symlink), names a network path, a missing file or a device name is refused with the old texts.
            DesktopLocalLinkOpen => "desktop/localLink/open" {
                params: v2::desktop_residual_b::DesktopLocalLinkOpenParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local],
            },
            /// A `data:` attachment written under `<temp>/easyhub-attachments/<stem>-<digest16>.<ext>` on the PC (owner-only), only for an inert type; answers `{path}`.
            DesktopAttachmentWrite => "desktop/attachment/write" {
                params: v2::desktop_residual_b::DesktopAttachmentWriteParams,
                result: JsonValue,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// The thumbnail of a stored attachment image by content hash, `{dataUrl: string | null}`: a JPEG scaled to 320 pixels when the picture decodes, else the original while it is at most 512 KiB.
            DesktopAttachmentThumbnail => "desktop/attachment/thumbnail" {
                params: v2::desktop_residual_b::DesktopAttachmentThumbnailParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Records `version` as launched in the profile's launch record and answers `{announce, writeError?}`: whether its update is still to be announced.
            DesktopLaunchVersionRecord => "desktop/launchVersion/record" {
                params: v2::desktop_residual_b::DesktopLaunchVersionRecordParams,
                result: JsonValue,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// The renderer showed (or could never show) `version`'s update notice: stop retrying it. Answers `{writeError?}`.
            DesktopLaunchVersionAcknowledge => "desktop/launchVersion/acknowledge" {
                params: v2::desktop_residual_b::DesktopLaunchVersionAcknowledgeParams,
                result: JsonValue,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// The persisted model route of the config file for the first renderer snapshot, `{snapshot: object | null}`.
            DesktopModelBootstrapRead => "desktop/modelBootstrap/read" {
                params: v2::desktop_residual_b::DesktopModelBootstrapReadParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local],
            },
            /// Removes the caches of the native tool kinds (`graph`, `patch`, `spawn`, `supervisor`) a bundled copy superseded; answers `{removed: string[], failed: {kind, error}[]}`.
            DesktopNativeToolCacheGc => "desktop/nativeToolCache/gc" {
                params: v2::desktop_residual_b::DesktopNativeToolCacheGcParams,
                result: JsonValue,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// Writes a user-owned file (`text` or `dataBase64`) so a crash cannot leave it NUL-filled: an existing file is rewritten in place and flushed (identity and mode kept; a symlink stays a link), a new one is created through a temp file. Answers `{bytes}`.
            DesktopUserFileWrite => "desktop/userFile/write" {
                params: v2::desktop_residual_b::DesktopUserFileWriteParams,
                result: JsonValue,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// Computer Use on Linux needs write access to /dev/uinput: installs the uaccess udev rule with one polkit prompt when access is missing (one prompt at a time) and answers `{ok: true}` or `{ok: false, reason, message?, exitCode?, detail?}`; `{ok: false, reason: "failed"}` off Linux.
            DesktopComputerInputAccessRequest => "desktop/computer/inputAccess/request" {
                params: v2::desktop_residual_b::DesktopComputerInputAccessRequestParams,
                result: JsonValue,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// The desktop pet's per-device settings (desktop-pet-store.ts `readDesktopPetPrefs`), every field normalized: anything malformed reads as the default for that field. The first read of a data dir without the file copies the profile's `desktop-pet.json` once.
            DesktopPetStateRead => "desktopPet/state/read" {
                params: v2::desktop_pet::DesktopPetStateReadParams,
                result: v2::desktop_pet::DesktopPetPrefs,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// Stores the pet's settings (`writeDesktopPetPrefs`): the given document is normalized as a read does, written atomically and announced to every client as `desktopPet/state/changed`. Answers what was stored.
            DesktopPetStateWrite => "desktopPet/state/write" {
                params: v2::desktop_pet::DesktopPetStateWriteParams,
                result: v2::desktop_pet::DesktopPetPrefs,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// One of the rules that place the desktop pet's window (desktop-pet-store.ts: `desktopPetGeometry`, `pinnedPetPosition`, `clampPetPosition`, `clampFreePetPosition`, `petHereAnchor`, `petHerePosition`, `displayForPetPosition`, `petPositionOn`), named by `op`, over the rectangles and displays the window controller read from Electron. Answers a point, an anchor, a display id (null for none) or the geometry.
            DesktopPetPlacementResolve => "desktopPet/placement/resolve" {
                params: v2::desktop_pet::DesktopPetPlacementResolveParams,
                result: JsonValue,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// UI-originated in-app browser control; forwarded as `host/browser/command`.
            BrowserCommand => "browser/command" {
                params: BrowserCommandParams,
                result: JsonValue,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// UI-originated visualize command and pane reads; forwarded as `host/visualize/command`.
            VisualizeCommand => "visualize/command" {
                params: VisualizeCommandParams,
                result: JsonValue,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// The Computer Use pill's Resume or Stop (Node's coordinator `resumeAfterUserTakeover`, the pill's Stop).
            ComputerUserControl => "computer/userControl" {
                params: v2::host::ComputerUserControlParams,
                result: v2::host::ComputerUserControlResult,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local, Ssh],
            },
            /// One command the desktop's loopback computer bridge accepted (the bridge's wire shape: the helper's vocabulary plus `session_id`, `turn_id`, `runtime_id`), run through the core's computer service with the bridge's own semantics: per-session serialisation, the allowance of concurrent requests, abort, the runtime-only actions (secret bind and input, turn settlement, session abort, execution end, session release), saved-login owners by process fate, redaction and the reply limits. `signalId` names this call for `computer/bridge/abort`. The answer is the bridge's own (`ok`, `value` or `error`, and the HTTP `status` it would have been: 400 invalid request, 429 allowance spent).
            ComputerBridgeRun => "computer/bridge/run" {
                params: v2::host::ComputerBridgeRunParams,
                result: v2::host::ComputerBridgeRunResult,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// Ends the work of one bridge call (`signalId`: its caller's connection dropped) or, without one, aborts the session (the helper is stopped and its input cleaned up, as `session_abort` does).
            ComputerBridgeAbort => "computer/bridge/abort" {
                params: v2::host::ComputerBridgeAbortParams,
                result: v2::host::ComputerBridgeAbortResult,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// One command the desktop's loopback browser bridge accepted (the bridge's wire shape: the `browser` tool's fields beside `action`, `session_id`, `turn_id` and the runtime-set `unattended_run`, `unattended_agent`, `session_life` and `mail_link`), run through the core's browser command path with the bridge's own semantics: the tool's validation, the allowance of 32 concurrent commands, the runtime-only secret, saved-login and handoff actions, `begin_turn` and `finish_turn`, a card raised through the session's approval gate, redaction of the secrets of the session. `signalId` names the call for `browser/bridge/abort`.
            BrowserBridgeRun => "browser/bridge/run" {
                params: v2::host::BrowserBridgeRunParams,
                result: v2::host::BrowserBridgeRunResult,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// A turn of a bridge session starts or ends (what `begin_turn` and `finish_turn` commands do): an end waits for the session's commands still running, then closes the temporary pages the turn opened for itself.
            BrowserBridgeTurn => "browser/bridge/turn" {
                params: v2::host::BrowserBridgeTurnParams,
                result: v2::host::BrowserBridgeRunResult,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// Ends the work of one bridge call (`signalId`: its caller's connection dropped).
            BrowserBridgeAbort => "browser/bridge/abort" {
                params: v2::host::BrowserBridgeAbortParams,
                result: v2::host::BrowserBridgeAbortResult,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// One Computer Use command through the live helper pool outside a model turn (test hook: served only by a `test-hooks` build started with EASYHUBD_TEST_HOOKS=1; the handler calls DevComputerRunParams::validate).
            DevComputerRun => "dev/computer/run" {
                params: v2::computer_host::DevComputerRunParams,
                result: v2::computer_host::DevComputerRunResult,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// Today's `sendTestNotification`.
            NotifyTest => "notify/test" {
                params: NotifyTestParams,
                result: JsonValue,
                scope: none,
                class: C2,
                mutation: op(Notify),
                origins: [Local, Ssh, Relay],
            },
            /// What Settings › Notifications reads besides the sections: whether this PC shows OS notifications (the desktop host's
            /// `host/notification/status`, false with no host: Node asked its window at each read, desktop-service.ts:866) and the
            /// stored notification document after the default of this PC and of every paired device without stored preferences was
            /// written (Node's `notificationPreferencesState` wrote them, notification-preferences.ts `withDefaults`).
            NotifyState => "notify/state" {
                params: NotifyStateParams,
                result: NotifyStateResult,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Node's `notifySettingsChanged(scope)` (desktop-operations.ts:459-464): open settings pages on every client re-read.
            /// Published to every client as `ui/settings/changed`. The desktop's alone: Node's relay methods had no such call (a
            /// phone's own setting write announces through `config/value/write`'s `announce`).
            UiSettingsAnnounce => "ui/settings/announce" {
                params: v2::config::UiSettingsChangedParams,
                result: v2::feed::EmptyResult,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local, Ssh],
            },
            /// Node's `notifyProviderModelsChanged(origin)` (desktop-operations.ts:455-458, relay remote-methods.ts:916-917): every
            /// client drops its provider model lists. Published to every client, the caller included, as `ui/providerModels/changed`.
            /// The only input rule is Node's `requiredString(origin, 'origin', 128)`.
            UiProviderModelsAnnounce => "ui/providerModels/announce" {
                params: v2::config::UiProviderModelsChangedParams,
                result: v2::feed::EmptyResult,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Claim the desktop host role.
            HostClaim => "host/claim" {
                params: v2::host::HostClaimParams,
                result: v2::feed::EmptyResult,
                scope: global("host"),
                class: C2,
                mutation: none,
                origins: [Local, Ssh],
            },
            /// Publish desktop-owned state into section `hostState`.
            HostStateSet => "host/state/set" {
                params: v2::host::HostStateSetParams,
                result: v2::feed::EmptyResult,
                scope: global("host"),
                class: C2,
                mutation: none,
                origins: [Local, Ssh],
            },
            /// Bridge phone connections to an SSH server core (R25).
            HostRemoteTargetSet => "host/remoteTarget/set" {
                params: v2::host::HostRemoteTargetSetParams,
                result: v2::feed::EmptyResult,
                scope: global("host"),
                class: C2,
                mutation: none,
                origins: [Local, Ssh],
            },
            /// Hold the core's Computer Use for a human-only dialog; answered once its running operations ended.
            HostHumanOnlyBegin => "host/humanOnly/begin" {
                params: v2::host::HostHumanOnlyBeginParams,
                result: v2::host::HostHumanOnlyBeginResult,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local, Ssh],
            },
            /// End a hold of `host/humanOnly/begin`.
            HostHumanOnlyEnd => "host/humanOnly/end" {
                params: v2::host::HostHumanOnlyEndParams,
                result: v2::feed::EmptyResult,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local, Ssh],
            },
            /// Whether the person may act on takeover `takeoverId` of session `sessionId`: answered once its commands drained, `false` when it ends first or is never seen (the core's takeover owner, Node's `takeoverReady`).
            TakeoverReady => "takeover/ready" {
                params: v2::takeover::TakeoverReadyParams,
                result: v2::takeover::TakeoverReadyResult,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local, Ssh],
            },
            /// What the core holds for takeovers and secret slots: the sessions with an open takeover card (id, step, surface), the step of a screen takeover, and which of the named secret request ids hold a value (never the value). The desktop's takeover gate and secret request slots mirror it.
            TakeoverState => "takeover/state" {
                params: v2::takeover_state::TakeoverStateParams,
                result: v2::takeover_state::TakeoverStateResult,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local, Ssh],
            },
            /// Run one `browser` or `browser_devtools` tool call through the Rust engine (test hook, EASYHUBD_TEST_HOOKS=1 only).
            TestBrowserEngineRun => "test/browserEngine/run" {
                params: BrowserEngineTestRunParams,
                result: BrowserEngineTestRunResult,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local],
            },
            /// A paired phone's WebRTC live-view signal (Node's `browserRemoteWebrtcSignal` relay call).
            /// The reply settles once every signal it caused was pushed (`browser/webrtcSignal`).
            BrowserWebrtcSignal => "browser/webrtcSignal" {
                params: v2::host::BrowserWebrtcSignalParams,
                result: v2::feed::EmptyResult,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Relay],
            },
            /// A phone starts or stops streaming a browser session (Node's `browserRemoteStream`).
            BrowserStream => "browser/stream" {
                params: v2::host::BrowserStreamParams,
                result: v2::feed::EmptyResult,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Relay],
            },
            /// The displays a granted phone may choose for the remote screen (Node's
            /// `browserRemoteScreenDisplays`): `RemoteScreenDisplaySummary[]` from the host.
            BrowserScreenDisplays => "browser/screenDisplays" {
                params: v2::host::ScreenDisplaysParams,
                result: JsonValue,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Relay],
            },
            /// Run a proxied model call for a server core; events as `modelProxy/run/event`.
            ModelProxyRun => "modelProxy/run" {
                params: v2::host::ModelProxyRunParams,
                result: v2::host::ModelProxyResult,
                scope: none,
                class: C2,
                mutation: none,
                origins: [Local, Ssh],
            },
        } $rest);
    };
}

pub(super) use rows;
