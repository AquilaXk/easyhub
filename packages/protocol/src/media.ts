// Generated from the Rust crates easyhub-protocol and easyhub-app-protocol
// (cargo test -p easyhub-app-protocol with EASYHUB_UPDATE_PROTOCOL_GOLDEN=1). Do not edit.

import type { JsonValue, OpId, ThreadId } from "./common.ts";

/**
 * Params of `media/cacheMediaThumbnail`.
 */
export type MediaCacheMediaThumbnailParams = { opId: OpId, threadId?: ThreadId, id: string, input: JsonValue, };

/**
 * Params of `media/cancelMediaJob`.
 */
export type MediaCancelMediaJobParams = { opId: OpId, threadId?: ThreadId, id: string, };

/**
 * Params of `media/createMediaBoard`.
 */
export type MediaCreateMediaBoardParams = { opId: OpId, threadId?: ThreadId, name: string, };

/**
 * Params of `media/deleteMediaAsset`.
 */
export type MediaDeleteMediaAssetParams = { opId: OpId, threadId?: ThreadId, id: string, };

/**
 * Params of `media/deleteMediaAssets`.
 */
export type MediaDeleteMediaAssetsParams = { opId: OpId, threadId?: ThreadId, filter: JsonValue, };

/**
 * Params of `media/deleteMediaBoard`.
 */
export type MediaDeleteMediaBoardParams = { opId: OpId, threadId?: ThreadId, id: string, };

export type MediaFormat = "jpeg";

/**
 * Params of `media/getDreaminaConnector`.
 */
export type MediaGetDreaminaConnectorParams = { threadId?: ThreadId, };

/**
 * Params of `media/getMediaDefault`.
 */
export type MediaGetMediaDefaultParams = { threadId?: ThreadId, kind: string, };

/**
 * Params of `media/getMediaJob`.
 */
export type MediaGetMediaJobParams = { threadId?: ThreadId, id: string, };

/**
 * Params of `media/getMediaPins`.
 */
export type MediaGetMediaPinsParams = { threadId?: ThreadId, };

/**
 * Params of `media/getMediaPrice`.
 */
export type MediaGetMediaPriceParams = { threadId?: ThreadId, input: JsonValue, };

/**
 * Params of `media/listMediaAssets`.
 */
export type MediaListMediaAssetsParams = { threadId?: ThreadId, options?: JsonValue, };

/**
 * Params of `media/listMediaBoards`.
 */
export type MediaListMediaBoardsParams = { threadId?: ThreadId, };

/**
 * Params of `media/listMediaLanes`.
 */
export type MediaListMediaLanesParams = { threadId?: ThreadId, options?: JsonValue, };

/**
 * Params of `media/openMediaAsset`.
 */
export type MediaOpenMediaAssetParams = { opId: OpId, threadId?: ThreadId, id: string, };

/**
 * Params of `media/openMediaFolder`.
 */
export type MediaOpenMediaFolderParams = { opId: OpId, threadId?: ThreadId, id?: string, };

export type MediaPurpose = "browserView";

/**
 * Params of `media/readMediaAsset`.
 */
export type MediaReadMediaAssetParams = { threadId?: ThreadId, id: string, options?: JsonValue, };

/**
 * Params of `media/renameMediaBoard`.
 */
export type MediaRenameMediaBoardParams = { opId: OpId, threadId?: ThreadId, id: string, name: string, };

/**
 * Params of `media/resolveMediaFile`.
 */
export type MediaResolveMediaFileParams = { threadId?: ThreadId, id: string, options?: JsonValue, };

/**
 * Params of `media/setDreaminaConnector`.
 */
export type MediaSetDreaminaConnectorParams = { opId: OpId, threadId?: ThreadId, input: JsonValue, };

/**
 * Params of `media/setMediaAssetBoard`.
 */
export type MediaSetMediaAssetBoardParams = { opId: OpId, threadId?: ThreadId, ids: Array<string>, boardId: JsonValue, };

/**
 * Params of `media/setMediaDefault`.
 */
export type MediaSetMediaDefaultParams = { opId: OpId, threadId?: ThreadId, input: JsonValue, };

/**
 * Params of `media/setMediaPin`.
 */
export type MediaSetMediaPinParams = { opId: OpId, threadId?: ThreadId, input: JsonValue, };

/**
 * Params of `media/startMediaJob`.
 */
export type MediaStartMediaJobParams = { opId: OpId, threadId?: ThreadId, input: JsonValue, };
