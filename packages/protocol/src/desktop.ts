// Generated from the Rust crates easyhub-protocol and easyhub-app-protocol
// (cargo test -p easyhub-app-protocol with EASYHUB_UPDATE_PROTOCOL_GOLDEN=1). Do not edit.

import type { JsonValue, OpId } from "./common.ts";

/**
 * Params of `desktop/attachment/resolve` and `desktop/attachment/stage`: an attachment (content hash) of a session.
 * Resolve answers `{attachment: {id, name, mimeType, kind, size}, bytes, viewName, dataUrl}`; stage answers `{path, attachment}`.
 */
export type DesktopAttachmentParams = { sessionId: string, attachmentId: string, };

/**
 * Params of `desktop/attachment/thumbnail`: the attachment's content hash (anything else answers `dataUrl: null`).
 */
export type DesktopAttachmentThumbnailParams = { attachmentRef: string, };

/**
 * Params of `desktop/attachment/write`: a `data:` URL and the attachment's name (any text; its extension is checked against an allowlist).
 */
export type DesktopAttachmentWriteParams = { dataUrl: string, name?: string, };

/**
 * Params of `desktop/computer/inputAccess/request`: none.
 */
export type DesktopComputerInputAccessRequestParams = Record<string, never>;

/**
 * Params of `desktop/fonts/list`: none. Answers `{families: string[]}`.
 */
export type DesktopFontsListParams = Record<string, never>;

/**
 * Params of `desktop/launchVersion/acknowledge`: the record file and the version whose notice was shown.
 */
export type DesktopLaunchVersionAcknowledgeParams = { path: string, version: string, };

/**
 * Params of `desktop/launchVersion/record`: the record file, the launched version and the process arguments (`--updated` marks a relaunch after an update).
 */
export type DesktopLaunchVersionRecordParams = { path: string, version: string, argv: Array<string>, };

/**
 * Params of `desktop/link/resolve`: a conversation link's href and the session's folder. Answers `{path: string | null}`.
 */
export type DesktopLinkResolveParams = { href: string, cwd?: string, };

/**
 * Params of `desktop/link/resolvePath`: an already decoded path and the session's folder. Answers `{path: string | null}`.
 */
export type DesktopLinkResolvePathParams = { path: string, cwd?: string, };

/**
 * Params of `desktop/localLink/open`: the project folder (absolute), the link's href, and the path the user confirmed (an executable target).
 */
export type DesktopLocalLinkOpenParams = { projectPath: string, href: string, confirmedPath?: string, };

/**
 * Params of `desktop/modelBootstrap/read`: none.
 */
export type DesktopModelBootstrapReadParams = Record<string, never>;

/**
 * Params of `desktop/nativeToolCache/gc`: the kinds of native tool a bundled copy now serves (`graph`, `patch`, `spawn`, `supervisor`; others are ignored).
 */
export type DesktopNativeToolCacheGcParams = { bundledKinds: Array<string>, };

/**
 * Params of `desktopPet/placement/resolve`: one of the rules that place the pet window, by `op`. Every answer is a plain
 * document: `geometry` -> `{ window, sprite, coreWidth, pinInset }`; `pinned`, `clamp`, `clampFree`, `herePosition`, `positionOn` ->
 * a point; `hereAnchor` -> the anchor; `displayFor` -> the display's id, or null for no display.
 */
export type DesktopPetPlacementResolveParams = { "op": "geometry" } & PlacementScale | { "op": "pinned" } & PlacementPinned | { "op": "clamp" } & PlacementClamp | { "op": "clampFree" } & PlacementClampFree | { "op": "hereAnchor" } & PlacementHereAnchor | { "op": "herePosition" } & PlacementHerePosition | { "op": "displayFor" } & PlacementDisplayFor | { "op": "positionOn" } & PlacementPositionOn;

/**
 * The pet's per-device settings, as `desktop-pet.json` stores them.
 */
export type DesktopPetPrefs = { enabled: boolean, keepAbove: boolean, collapsed: boolean, autoAdvance: boolean, autoClose: boolean, pinned: boolean, pinnedHere: boolean, onScreen: boolean,
/**
 * One of 50, 60, ... 200.
 */
scale: number,
/**
 * Saved free-floating window positions by display id.
 */
positions: { [key in string]?: PetPoint }, hereAnchor: PetHereAnchor | null, };

/**
 * Params of `desktopPet/state/changed`: the stored settings.
 */
export type DesktopPetStateChangedParams = { prefs: DesktopPetPrefs, };

/**
 * Params of `desktopPet/state/read`: none.
 */
export type DesktopPetStateReadParams = Record<string, never>;

/**
 * Params of `desktopPet/state/write`: the settings document. Anything malformed in it is stored as the default for that field.
 */
export type DesktopPetStateWriteParams = { prefs: JsonValue, };

/**
 * Params of `desktop/userFile/write`: the file and exactly one of `text` (UTF-8) and `dataBase64`.
 */
export type DesktopUserFileWriteParams = { path: string, text?: string, dataBase64?: string, };

/**
 * Params of `desktop/workflowConfig/read`: the JSONC settings file. Answers `{config: object | null}`.
 */
export type DesktopWorkflowConfigReadParams = { path: string, };

/**
 * Params of `migrate/profile/adopt`: the Electron profile directory (absolute, existing).
 */
export type MigrateProfileAdoptParams = { userData: string, };

/**
 * Result of `migrate/profile/adopt`: the generation reached and the profile files whose bytes now stand in the data dir.
 */
export type MigrateProfileAdopted = { generation: number, moved: Array<string>, };

/**
 * Result of `migrate/profile/status`.
 */
export type MigrateProfileStatus = {
/**
 * The generation of the profile move the data dir is at (1 until the second generation completed).
 */
generation: number,
/**
 * The profile directory the core has recorded (the journal's, else the migration's), if any.
 */
profile: string | null,
/**
 * A profile is recorded: a different one named later is refused.
 */
completedWithProfile: boolean, };

/**
 * Params of `migrate/profile/status`: none.
 */
export type MigrateProfileStatusParams = Record<string, never>;

/**
 * Params of `notify/state`: none.
 */
export type NotifyStateParams = Record<string, never>;

/**
 * Result of `notify/state`.
 */
export type NotifyStateResult = {
/**
 * The desktop host answered that this PC shows OS notifications (`Notification.isSupported()`).
 */
supported: boolean,
/**
 * The config's `notifications` subtree after the defaults were written (`null` while it has none).
 */
notifications: JsonValue, };

/**
 * Params of `notify/test`.
 */
export type NotifyTestParams = { opId: OpId, target?: string, };

/**
 * Where a pinned-here window stands relative to the app window's content bounds: its top-left `dx` from the left edge (or,
 * `right`, from the right edge, positive leftward), and `dy` from the top (or, `bottom`, the bottom).
 */
export type PetHereAnchor = { right: boolean, bottom: boolean, dx: bigint, dy: bigint,
/**
 * Measured against the composer card instead of the content bounds.
 */
composer?: boolean, };

/**
 * A saved free-floating window position (screen px).
 */
export type PetPoint = { x: bigint, y: bigint, };

export type PlacementClamp = { point: PlacementPoint, size: PlacementSize, workArea: PlacementRect, };

export type PlacementClampFree = { point: PlacementPoint, scale: number, workArea: PlacementRect, };

/**
 * The app window's composer card (CSS px), the bottom edge of the pill above it, and the pill's extent.
 */
export type PlacementComposer = { rect: PlacementRect, island?: number, islandSpan?: PlacementIslandSpan, };

/**
 * A display: its id and its work area (screen px).
 */
export type PlacementDisplay = { id: bigint, workArea: PlacementRect, };

export type PlacementDisplayFor = { point: PlacementPoint, size: PlacementSize, displays: Array<PlacementDisplay>, };

export type PlacementHereAnchor = { point: PlacementPoint, sprite: PlacementRect, content: PlacementRect, };

export type PlacementHerePosition = { anchor: PetHereAnchor, content: PlacementRect, };

/**
 * The extent of the status island's pill (CSS px).
 */
export type PlacementIslandSpan = { left: number, right: number, top: number, };

export type PlacementPinned = { content: PlacementRect, composer: PlacementComposer, zoom: number, scale: number, };

/**
 * A point in screen px.
 */
export type PlacementPoint = { x: number, y: number, };

export type PlacementPositionOn = { display: PlacementDisplay, prefs: DesktopPetPrefs, scale: number, };

/**
 * A rectangle in screen px (or, for a composer card, the app's CSS px).
 */
export type PlacementRect = { x: number, y: number, width: number, height: number, };

/**
 * The window's size at a pet scale: its window, sprite box and core width.
 */
export type PlacementScale = {
/**
 * One of 50, 60, ... 200.
 */
scale: number, };

/**
 * A size in px.
 */
export type PlacementSize = { width: number, height: number, };

/**
 * Params of `projectFs/grant/describe` (Node's `describeLocalPaths`, selected-file-access.ts): stat each path (1 to 100)
 * and say which project it is in, or, when `mint` is true and it is outside every project, hand back a one-file grant.
 */
export type ProjectFsGrantDescribeParams = { paths: Array<string>,
/**
 * Mint a grant for a file outside every project (the desktop sends `true` unless a link only needs its name).
 */
mint?: boolean,
/**
 * The session the paths are described for; its project list decides which project owns a path.
 */
sessionId?: string, };

/**
 * Params of `projectFs/grant/redeem` (Node's `requireGrant`, selected-file-access.ts): the file a grant names, checked
 * against the path the caller asks for; answers the file's folder and name.
 */
export type ProjectFsGrantRedeemParams = { accessToken: string, projectPath: string, relPath: string, };

/**
 * Params of `projectFs/localPage/assetType` (Node's `pageAssetType`): `root` and `file` are absolute; `dataRoot` (inside root, default root) is where data and document types are served.
 */
export type ProjectFsLocalPageAssetTypeParams = { root: string, file: string, dataRoot?: string, };

/**
 * Params of `projectFs/localPage/origin` (local-page-server.ts `localPageOrigin`): none; answers the page server's origin.
 */
export type ProjectFsLocalPageOriginParams = Record<string, never>;

/**
 * Params of `projectFs/localPage/revokeOwner` (Node's `revokeLocalPagesForOwner`, local-page-server.ts): end every page
 * lease an owner (a desktop window) holds. Internal: the desktop's main process calls it when a window closes.
 */
export type ProjectFsLocalPageRevokeOwnerParams = { ownerId: string, };

/**
 * Params of `projectFs/localPage/virtual` (Node's `localVirtualPageUrl`, local-page-server.ts): the files of an in-memory page; `index.html` is required.
 */
export type ProjectFsLocalPageVirtualParams = { files: Array<VirtualPageFile>,
/**
 * The desktop window that asked: its leases end when it closes (`projectFs/localPage/revokeOwner`).
 */
ownerId?: string, };

/**
 * Params of `host/screen/indicator` (core to desktop): one session's place on the pill. `screen_id` names the session (one per
 * display) and is the key of its later `update` and `hide`; `client_label` and `controlling` are absent on `hide`.
 */
export type ScreenIndicatorParams = { state: ScreenIndicatorState, screenId: string,
/**
 * The phone's name, shown as the pill's tooltip.
 */
clientLabel?: string, controlling?: boolean, };

/**
 * The answer of `host/screen/indicator`: nothing.
 */
export type ScreenIndicatorResult = Record<string, never>;

/**
 * What the pill does for one session.
 */
export type ScreenIndicatorState = "show" | "update" | "hide";

/**
 * Params of `host/screen/indicator/stop` (desktop to core): the pill's Stop was pressed for the session of `screen_id`.
 */
export type ScreenIndicatorStopParams = { screenId: string, };

/**
 * One file of a virtual page: its content is `data_base64` (bytes) or `text` (UTF-8), exactly one of them.
 */
export type VirtualPageFile = {
/**
 * `/`-separated name the page requests, e.g. `index.html`, `app.js`.
 */
path: string, dataBase64?: string, text?: string,
/**
 * The `Content-Type` it is served with, e.g. `text/html; charset=utf-8`.
 */
type: string, };

/**
 * Params of `visualize/command`.
 */
export type VisualizeCommandParams = { action: string, input?: JsonValue, };
