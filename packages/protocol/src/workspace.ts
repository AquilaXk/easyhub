// Generated from the Rust crates easyhub-protocol and easyhub-app-protocol
// (cargo test -p easyhub-app-protocol with EASYHUB_UPDATE_PROTOCOL_GOLDEN=1). Do not edit.

import type { JsonValue, OpId, PtySize, ThreadId, WatchId } from "./common.ts";

/**
 * Params of `document/installLibreOffice`.
 */
export type DocumentInstallLibreOfficeParams = { opId: OpId, };

/**
 * Params of `document/libreOfficeStatus`.
 */
export type DocumentLibreOfficeStatusParams = { refresh?: boolean, };

/**
 * Params of `document/previewPages`.
 */
export type DocumentPreviewPagesParams = { root: string, rel: string, options?: JsonValue, };

/**
 * Params of `document/preview`.
 */
export type DocumentPreviewParams = { root: string, rel: string, options?: JsonValue, };

/**
 * What a paired phone asks to download (`transfer/authorizeRead`).
 */
export type DownloadSource = { "kind": "file", rel: string, } | { "kind": "sessionFile", path: string, } | { "kind": "mediaAsset", assetId: string, } | { "kind": "link", itemId: string, href: string, } | { "kind": "attachment", attachmentId: string, } | { "kind": "folder", path: string, } | { "kind": "export", input: JsonValue, };

/**
 * Params of `fs/unwatch`.
 */
export type FsUnwatchParams = { watchId: WatchId, };

/**
 * Params of `fs/watch`.
 */
export type FsWatchParams = { watchId: WatchId, path: string, recursive: boolean, };

/**
 * Params of `lsp/document`.
 */
export type LspDocumentParams = { projectPath: string, root: string, document: JsonValue, };

/**
 * Params of `lsp/request`.
 */
export type LspRequestParams = { opId: OpId, projectPath: string, root: string, request: JsonValue, };

/**
 * Params of `lsp/subscribe` and `lsp/unsubscribe`.
 */
export type LspSubscribeParams = {
/**
 * The project root; the feed is `lsp:<root>`.
 */
root: string, };

/**
 * Process handle of `process/*` (client-chosen, connection-owned).
 */
export type ProcessHandle = string;

/**
 * Params of `process/kill`.
 */
export type ProcessKillParams = { processHandle: ProcessHandle, };

/**
 * Params of `process/resizePty`.
 */
export type ProcessResizePtyParams = { processHandle: ProcessHandle, cols: number, rows: number, };

export type ProcessSpawnParams = { opId: OpId, processHandle: ProcessHandle, argv?: Array<string>,
/**
 * A shell command line (instead of `argv`).
 */
shell?: string, cwd?: string, env?: { [key in string]?: string }, pty?: PtySize,
/**
 * `tool{threadId,toolCallId}` | `terminalTab{tabId}` | `lsp{root,lang}` | `internal`.
 */
owner: JsonValue, outputMode?: string, timeoutMs?: number, };

/**
 * Params of `process/writeStdin`.
 */
export type ProcessWriteStdinParams = { processHandle: ProcessHandle, bytesB64: string, closeStdin?: boolean, };

/**
 * Params of `project/codeGraph`.
 */
export type ProjectCodeGraphParams = { path: string, mode: string, query: string, };

/**
 * Params of `project/create`.
 */
export type ProjectCreateParams = { opId: OpId, path: string, };

/**
 * Params of `project/delete`.
 */
export type ProjectDeleteParams = { opId: OpId, path: string, };

/**
 * Params of `project/deleteWorktree`.
 */
export type ProjectDeleteWorktreeParams = { opId: OpId, threadId?: ThreadId, input: JsonValue, };

/**
 * Params of `project/directory`.
 */
export type ProjectDirectoryParams = { path: string,
/**
 * Answer the registered Project's real path even when `path` names a managed worktree of it.
 */
owner?: boolean,
/**
 * Answer `path` itself as the root of a standalone folder (a folder opened without registering a Project).
 */
standalone?: boolean, };

/**
 * Params of `project/ensureDirectory`.
 */
export type ProjectEnsureDirectoryParams = { opId: OpId, path: string, };

/**
 * Params of `projectFs/backup/delete`.
 */
export type ProjectFsBackupDeleteParams = { opId: OpId, sourcePath: string, };

/**
 * Params of `projectFs/backup/read`.
 */
export type ProjectFsBackupReadParams = { sourcePath: string, };

/**
 * Params of `projectFs/backup/write`.
 */
export type ProjectFsBackupWriteParams = { opId: OpId, sourcePath: string, content: string, expectedContent: string, };

/**
 * Params of `projectFs/browseDirs`.
 */
export type ProjectFsBrowseDirsParams = { path: string, includeHidden?: boolean, };

/**
 * Params of `projectFs/captureSnapshot`.
 */
export type ProjectFsCaptureSnapshotParams = { root: string, rel: string,
/**
 * A paired device's one-file grant, as on `projectFs/readText`; the window then captures the granted file alone.
 */
accessToken?: string, };

/**
 * Params of `projectFs/copy`.
 */
export type ProjectFsCopyParams = { opId: OpId, root: string, rel: string, targetDirRel: string, };

/**
 * Params of `projectFs/create`.
 */
export type ProjectFsCreateParams = { opId: OpId, root: string, relDir: string, name: string, directory: boolean, };

/**
 * Params of `projectFs/entryPath`.
 */
export type ProjectFsEntryPathParams = { root: string, rel: string,
/**
 * A paired device's one-file grant, as on `projectFs/readText`.
 */
accessToken?: string, };

/**
 * Params of `projectFs/listDir`.
 */
export type ProjectFsListDirParams = { root: string, rel: string, };

/**
 * Params of `projectFs/localPageUrl`.
 */
export type ProjectFsLocalPageUrlParams = { root: string, rel: string,
/**
 * A paired device's one-file grant, as on `projectFs/readText`; the page then serves that file alone.
 */
accessToken?: string,
/**
 * The desktop window that asked: its leases end when it closes (`projectFs/localPage/revokeOwner`).
 */
ownerId?: string, };

/**
 * Params of `projectFs/move`.
 */
export type ProjectFsMoveParams = { opId: OpId, root: string, rel: string, targetDirRel: string, };

/**
 * Params of `projectFs/previewFile`: what a paired device's file preview needs to know before it reads (Node's `previewProjectFile`).
 */
export type ProjectFsPreviewFileParams = { root: string, rel: string,
/**
 * A paired device's one-file grant, as on `projectFs/readText`.
 */
accessToken?: string, };

/**
 * Params of `projectFs/previewRange`: one bounded window of a previewable file (Node's `previewProjectFileRange`).
 */
export type ProjectFsPreviewRangeParams = { root: string, rel: string, accessToken?: string, offset: number, length: number, };

/**
 * Params of `projectFs/readEditorSettings`.
 */
export type ProjectFsReadEditorSettingsParams = { root: string, rel: string, workspaceFile?: string, };

/**
 * Params of `projectFs/readLocal`.
 */
export type ProjectFsReadLocalParams = { path: string,
/**
 * The file's bytes are not in the answer, which names a transfer of them to page through
 * (`transfer/readRange`, then `transfer/endRead`): a 20 MB file is more than one answer carries.
 */
paged?: boolean | null, };

/**
 * Params of `projectFs/readText`.
 */
export type ProjectFsReadTextParams = { root: string, rel: string,
/**
 * A paired device's one-file grant (`transfer/grant/mint`): `root` and `rel` are then Node's `projectPath` and `relPath`.
 */
accessToken?: string,
/**
 * Read as a paired device does (Node's `readProjectTextFileAuthorized`): the file is opened first and the open file is checked.
 */
authorized?: boolean,
/**
 * Answer only `maxChars` code points of the text, from code point `fromChar`; the answer then carries `nextChar` while text remains.
 */
fromChar?: number, maxChars?: number,
/**
 * The `readId` the first window's answer carried: the windows after it are served from that one read of the file (the file is not
 * opened again), so a file replaced between two windows does not mix versions.
 */
readId?: string, };

/**
 * Params of `projectFs/recovery`.
 */
export type ProjectFsRecoveryParams = { opId: OpId, root: string, action: string, id?: string, revision?: string, };

/**
 * Params of `projectFs/rename`.
 */
export type ProjectFsRenameParams = { opId: OpId, root: string, rel: string, newName: string, };

/**
 * Params of `projectFs/replaceText`.
 */
export type ProjectFsReplaceTextParams = { opId: OpId, root: string, options: JsonValue, replacement: string, relPaths?: Array<string>, };

/**
 * Params of `projectFs/searchText`.
 */
export type ProjectFsSearchTextParams = { root: string, options: JsonValue, };

/**
 * Params of `projectFs/statLocal`.
 */
export type ProjectFsStatLocalParams = { paths: Array<string>, };

/**
 * Params of `projectFs/stat`.
 */
export type ProjectFsStatParams = { root: string, rel: string,
/**
 * A paired device's one-file grant, as on `projectFs/readText`.
 */
accessToken?: string, };

/**
 * Params of `projectFs/trash`.
 */
export type ProjectFsTrashParams = { opId: OpId, root: string, rel: string,
/**
 * The OS trash is the desktop window's (Node's `trashItem` host request): the core confines the path and asks the window.
 */
viaHost?: boolean, };

/**
 * Params of `projectFs/workspaceFile/read`.
 */
export type ProjectFsWorkspaceFileReadParams = { workspaceFile: string, };

/**
 * Params of `projectFs/workspaceFile/write`.
 */
export type ProjectFsWorkspaceFileWriteParams = { opId: OpId, workspaceFile: string, folders: JsonValue, };

/**
 * Params of `projectFs/writeTextBatch`.
 */
export type ProjectFsWriteTextBatchParams = { opId: OpId, root: string, files: JsonValue, };

/**
 * Params of `projectFs/writeText`.
 */
export type ProjectFsWriteTextParams = { opId: OpId, root: string, rel: string, content: string, expectedContent: string, encoding?: string,
/**
 * A paired device's one-file grant, as on `projectFs/readText`.
 */
accessToken?: string, };

/**
 * Params of `project/getProjectBranchMenu`.
 */
export type ProjectGetProjectBranchMenuParams = { threadId?: ThreadId, input: JsonValue, };

/**
 * Params of `project/getProjectConnectors`.
 */
export type ProjectGetProjectConnectorsParams = { threadId?: ThreadId, projectPath: string, };

/**
 * Params of `project/inspectProjectBranch`.
 */
export type ProjectInspectProjectBranchParams = { threadId?: ThreadId, input: JsonValue, };

/**
 * Params of `project/list`.
 */
export type ProjectListParams = Record<string, never>;

/**
 * Params of `project/listWorktrees`.
 */
export type ProjectListWorktreesParams = { threadId?: ThreadId, };

/**
 * Params of `project/manageProjectBranch`.
 */
export type ProjectManageProjectBranchParams = { opId: OpId, threadId?: ThreadId, input: JsonValue, };

/**
 * Params of `project/mergeProjectBranch`.
 */
export type ProjectMergeProjectBranchParams = { opId: OpId, threadId?: ThreadId, input: JsonValue, };

/**
 * Params of `project/previewWorktreeCleanup`.
 */
export type ProjectPreviewWorktreeCleanupParams = { threadId?: ThreadId, input?: JsonValue, };

/**
 * Params of `project/pruneWorktrees`.
 */
export type ProjectPruneWorktreesParams = { opId: OpId, threadId?: ThreadId, input?: JsonValue, };

/**
 * Params of `project/read`.
 */
export type ProjectReadParams = { path: string, };

/**
 * Params of `project/recoveryDirectory`.
 */
export type ProjectRecoveryDirectoryParams = { path: string, };

/**
 * Params of `project/removeWorktree`.
 */
export type ProjectRemoveWorktreeParams = { opId: OpId, threadId?: ThreadId, input?: JsonValue, options?: JsonValue, };

/**
 * Params of `project/selectProjectBranch`.
 */
export type ProjectSelectProjectBranchParams = { opId: OpId, threadId?: ThreadId, input: JsonValue, };

/**
 * Params of `project/setArchivedSessionWorktrees`.
 */
export type ProjectSetArchivedSessionWorktreesParams = { opId: OpId, threadId?: ThreadId, input: JsonValue, };

/**
 * Params of `project/setProjectConnectorEnabled`.
 */
export type ProjectSetProjectConnectorEnabledParams = { opId: OpId, threadId?: ThreadId, projectPath: string, connectorId: string, enabled: boolean, options?: JsonValue, };

/**
 * Params of `project/taskWorkspace`.
 */
export type ProjectTaskWorkspaceParams = Record<string, never>;

/**
 * Params of `project/touch`.
 */
export type ProjectTouchParams = { opId: OpId, path: string, };

/**
 * Params of `project/update`.
 */
export type ProjectUpdateParams = { opId: OpId, path: string, alias: JsonValue, };

/**
 * Client-chosen fuzzy file search session id.
 */
export type SearchSessionId = string;

/**
 * Params of `search/start`.
 */
export type SearchStartParams = { sessionId: SearchSessionId, roots: Array<string>, limit?: number, includeIgnored?: boolean, includeDirectories?: boolean, consumer?: string, };

/**
 * Params of `search/stop`.
 */
export type SearchStopParams = { sessionId: SearchSessionId, };

/**
 * Params of `search/update`.
 */
export type SearchUpdateParams = { sessionId: SearchSessionId, query: string, };

/**
 * Params of `system/ports/subscribe`.
 */
export type SystemPortsSubscribeParams = Record<string, never>;

/**
 * Params of `system/ports/unsubscribe`.
 */
export type SystemPortsUnsubscribeParams = Record<string, never>;

/**
 * Params of `terminal/attach`.
 */
export type TerminalAttachParams = { tabId: TerminalTabId, resumeFrom?: JsonValue, };

/**
 * Params of `terminal/dispose`.
 */
export type TerminalDisposeParams = { opId: OpId, tabId: TerminalTabId, };

/**
 * Params of `terminal/ensure`.
 */
export type TerminalEnsureParams = { opId: OpId, tabId?: TerminalTabId, options: JsonValue, };

/**
 * Params of `terminal/focus`.
 */
export type TerminalFocusParams = { tabId: TerminalTabId, focused: boolean, };

/**
 * Params of `terminal/pause`.
 */
export type TerminalPauseParams = { tabId: TerminalTabId, };

/**
 * Params of `terminal/profiles`.
 */
export type TerminalProfilesParams = Record<string, never>;

/**
 * Params of `terminal/resume`.
 */
export type TerminalResumeParams = { tabId: TerminalTabId, };

/**
 * Terminal tab id.
 */
export type TerminalTabId = string;

/**
 * Params of `transfer/abort`.
 */
export type TransferAbortParams = { transferId: TransferId, };

/**
 * Params of `transfer/authorizeRead`: the first stage of a phone's download, a grant that expires.
 */
export type TransferAuthorizeReadParams = {
/**
 * The conversation the phone names: the grant and the transfer it becomes end with it (Node's `Grant.sessionId`).
 */
sessionId: string, source: DownloadSource,
/**
 * `save`, `share` or `open`.
 */
purpose: string, };

export type TransferBeginReadParams = { source: TransferSource, };

export type TransferBeginReadResponse = { transferId: TransferId, size: number, mimeType?: string,
/**
 * Domain detail of the opened entry (today's preview/download descriptor).
 */
entry?: JsonValue, };

/**
 * Params of `transfer/beginWrite`.
 */
export type TransferBeginWriteParams = { opId: OpId, root?: string, rel?: string, size: number, name?: string, scope?: string, };

/**
 * Params of `transfer/beginZip`.
 */
export type TransferBeginZipParams = { root: string, rel: string, };

/**
 * Params of `transfer/commit`.
 */
export type TransferCommitParams = { opId: OpId, transferId: TransferId, };

/**
 * Params of `transfer/endRead`: the transfer, or the unredeemed grant, to release.
 */
export type TransferEndReadParams = { transferId: TransferId, };

/**
 * Params of `transfer/finishRead`.
 */
export type TransferFinishReadParams = { transferId: TransferId, };

/**
 * Params of `transfer/grant/mint`.
 */
export type TransferGrantMintParams = {
/**
 * The local path to describe; absent when `attachmentId` names a conversation's attachment instead.
 */
path?: string, sessionId?: JsonValue,
/**
 * A conversation's attachment (with `sessionId`), staged in the PC's temp folder and granted to that conversation.
 */
attachmentId?: JsonValue, };

/**
 * One read or write transfer.
 */
export type TransferId = string;

/**
 * Params of `transfer/readRange`.
 */
export type TransferReadRangeParams = { transferId?: TransferId, root?: string, rel?: string, offset: number, length: number,
/**
 * A phone's read names the version it leased; another is `changed`.
 */
version?: string, };

/**
 * Params of `transfer/redeemGrant`: the second stage, which consumes the grant once into a transfer.
 */
export type TransferRedeemGrantParams = { grantId: string, };

/**
 * Params of `transfer/serverDownload/begin`: the file `rel` of the server's folder `root`, copied into `downloads_dir` of this PC.
 */
export type TransferServerDownloadBeginParams = {
/**
 * The server window's connection id (the id of the link this PC holds to the server).
 */
serverId: string,
/**
 * This PC's download folder (created when missing).
 */
downloadsDir: string, root: string, rel: string, };

/**
 * The answer of `transfer/serverDownload/begin`: the download, the plain name it will take and the file's size in bytes.
 */
export type TransferServerDownloadBeginResponse = { downloadId: string, name: string, size: number, };

/**
 * Params of `transfer/serverDownload/check`: a path on this PC.
 */
export type TransferServerDownloadCheckParams = { path: string, };

/**
 * The answer of `transfer/serverDownload/finish`: where the file now is, under the first free name in the folder.
 */
export type TransferServerDownloadFinishResponse = { path: string, };

/**
 * Params of `transfer/serverDownload/step`, `/finish` and `/abort`: the download `begin` answered.
 */
export type TransferServerDownloadIdParams = { downloadId: string, };

/**
 * The answer of `transfer/serverDownload/step`: the bytes written so far, the file's size, and whether it is all here.
 */
export type TransferServerDownloadStepResponse = { received: number, size: number, done: boolean, };

/**
 * What a read transfer opens; the real path is verified after open.
 */
export type TransferSource = { "kind": "file", root: string, rel: string, } | { "kind": "localFile", path: string, } | { "kind": "mediaAsset", assetId: string, } | { "kind": "attachment", threadId: ThreadId, attachmentId: string, } | { "kind": "export", input: JsonValue, } | { "kind": "granted", accessToken: string, projectPath: string, relPath: string, };

/**
 * Params of `transfer/trash/entry`.
 */
export type TransferTrashEntryParams = { opId: OpId, path: string, rel: string, permanent?: boolean, };

/**
 * Params of `transfer/trash/info`.
 */
export type TransferTrashInfoParams = { path: string, };

/**
 * Params of `transfer/writeChunk`.
 */
export type TransferWriteChunkParams = { transferId: TransferId, offset: number, bytesB64: string, };
