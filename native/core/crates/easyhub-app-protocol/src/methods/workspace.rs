//! Project, projectFs, fs watch, search, transfer, LSP, and document client methods.

macro_rules! rows {
    ($cb:ident ! (@acc { $($acc:tt)* } $rest:tt)) => {
        $cb!(@acc {
            $($acc)*
            /// Registered projects; pager of section `projects`.
            ProjectList => "project/list" {
                params: ProjectListParams,
                result: JsonValue,
                scope: shared_read("project"),
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's `project.inspect`.
            ProjectRead => "project/read" {
                params: ProjectReadParams,
                result: JsonValue,
                scope: shared_read("project"),
                class: C1,
                mutation: none,
                origins: [Local, Ssh],
            },
            /// Register a project.
            ProjectCreate => "project/create" {
                params: ProjectCreateParams,
                result: JsonValue,
                scope: global("project"),
                class: C2,
                mutation: op(Project),
                origins: [Local, Ssh, Relay],
            },
            /// Mark used.
            ProjectTouch => "project/touch" {
                params: ProjectTouchParams,
                result: JsonValue,
                scope: global("project"),
                class: C2,
                mutation: op(Project),
                origins: [Local, Ssh, Relay],
            },
            /// Rename (alias).
            ProjectUpdate => "project/update" {
                params: ProjectUpdateParams,
                result: JsonValue,
                scope: global("project"),
                class: C2,
                mutation: op(Project),
                origins: [Local, Ssh, Relay],
            },
            /// Remove; drops watches, LSP and processes under it internally.
            ProjectDelete => "project/delete" {
                params: ProjectDeleteParams,
                result: JsonValue,
                scope: global("project"),
                class: C2,
                mutation: op(Project),
                origins: [Local, Ssh, Relay],
            },
            /// Create the folder when missing.
            ProjectEnsureDirectory => "project/ensureDirectory" {
                params: ProjectEnsureDirectoryParams,
                result: JsonValue,
                scope: global("project"),
                class: C2,
                mutation: op(Project),
                origins: [Local, Ssh],
            },
            /// Today's `projectDirectory`.
            ProjectDirectory => "project/directory" {
                params: ProjectDirectoryParams,
                result: JsonValue,
                scope: shared_read("project"),
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's `projectRecoveryDirectory`.
            ProjectRecoveryDirectory => "project/recoveryDirectory" {
                params: ProjectRecoveryDirectoryParams,
                result: JsonValue,
                scope: shared_read("project"),
                class: C1,
                mutation: none,
                origins: [Local, Ssh],
            },
            /// Today's `getTaskWorkspace`.
            ProjectTaskWorkspace => "project/taskWorkspace" {
                params: ProjectTaskWorkspaceParams,
                result: JsonValue,
                scope: shared_read("project"),
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Code graph query (linked `easyhub-graph`).
            ProjectCodeGraph => "project/codeGraph" {
                params: ProjectCodeGraphParams,
                result: JsonValue,
                scope: none,
                class: C3,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// List one directory.
            ProjectFsListDir => "projectFs/listDir" {
                params: ProjectFsListDirParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Read a text file (replaces the `In`/`Authorized` variants; origin rules apply).
            ProjectFsReadText => "projectFs/readText" {
                params: ProjectFsReadTextParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Compare-and-set write; mismatch → `preconditionFailed`.
            ProjectFsWriteText => "projectFs/writeText" {
                params: ProjectFsWriteTextParams,
                result: JsonValue,
                scope: none,
                class: C2,
                mutation: op(ProjectFs),
                origins: [Local, Ssh, Relay],
            },
            /// Recovery-backed multi-file write.
            ProjectFsWriteTextBatch => "projectFs/writeTextBatch" {
                params: ProjectFsWriteTextBatchParams,
                result: JsonValue,
                scope: none,
                class: C2,
                mutation: op(ProjectFs),
                origins: [Local, Ssh, Relay],
            },
            /// Stat a project entry.
            ProjectFsStat => "projectFs/stat" {
                params: ProjectFsStatParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Create a file or directory.
            ProjectFsCreate => "projectFs/create" {
                params: ProjectFsCreateParams,
                result: JsonValue,
                scope: none,
                class: C2,
                mutation: op(ProjectFs),
                origins: [Local, Ssh, Relay],
            },
            /// Rename an entry.
            ProjectFsRename => "projectFs/rename" {
                params: ProjectFsRenameParams,
                result: JsonValue,
                scope: none,
                class: C2,
                mutation: op(ProjectFs),
                origins: [Local, Ssh, Relay],
            },
            /// Move an entry.
            ProjectFsMove => "projectFs/move" {
                params: ProjectFsMoveParams,
                result: JsonValue,
                scope: none,
                class: C2,
                mutation: op(ProjectFs),
                origins: [Local, Ssh, Relay],
            },
            /// Copy an entry.
            ProjectFsCopy => "projectFs/copy" {
                params: ProjectFsCopyParams,
                result: JsonValue,
                scope: none,
                class: C2,
                mutation: op(ProjectFs),
                origins: [Local, Ssh, Relay],
            },
            /// Move an entry to the OS trash.
            ProjectFsTrash => "projectFs/trash" {
                params: ProjectFsTrashParams,
                result: JsonValue,
                scope: none,
                class: C2,
                mutation: op(ProjectFs),
                origins: [Local, Ssh, Relay],
            },
            /// Absolute path of an entry.
            ProjectFsEntryPath => "projectFs/entryPath" {
                params: ProjectFsEntryPathParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Read an absolute path the connection may read.
            ProjectFsReadLocal => "projectFs/readLocal" {
                params: ProjectFsReadLocalParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Stat absolute paths (single and list form).
            ProjectFsStatLocal => "projectFs/statLocal" {
                params: ProjectFsStatLocalParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Host/server directory browser.
            ProjectFsBrowseDirs => "projectFs/browseDirs" {
                params: ProjectFsBrowseDirsParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Workspace text search.
            ProjectFsSearchText => "projectFs/searchText" {
                params: ProjectFsSearchTextParams,
                result: JsonValue,
                scope: none,
                class: C3,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Recovery-backed workspace replace.
            ProjectFsReplaceText => "projectFs/replaceText" {
                params: ProjectFsReplaceTextParams,
                result: JsonValue,
                scope: none,
                class: C3,
                mutation: op(ProjectFs),
                origins: [Local, Ssh, Relay],
            },
            /// Editor recovery: `inspect` | `restore` | `discard`.
            ProjectFsRecovery => "projectFs/recovery" {
                params: ProjectFsRecoveryParams,
                result: JsonValue,
                scope: none,
                class: C2,
                mutation: op(ProjectFs),
                origins: [Local, Ssh, Relay],
            },
            /// Editor backup read.
            ProjectFsBackupRead => "projectFs/backup/read" {
                params: ProjectFsBackupReadParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Editor backup write.
            ProjectFsBackupWrite => "projectFs/backup/write" {
                params: ProjectFsBackupWriteParams,
                result: JsonValue,
                scope: none,
                class: C2,
                mutation: op(ProjectFs),
                origins: [Local, Ssh, Relay],
            },
            /// Editor backup delete.
            ProjectFsBackupDelete => "projectFs/backup/delete" {
                params: ProjectFsBackupDeleteParams,
                result: JsonValue,
                scope: none,
                class: C2,
                mutation: op(ProjectFs),
                origins: [Local, Ssh, Relay],
            },
            /// Read a `.code-workspace` file.
            ProjectFsWorkspaceFileRead => "projectFs/workspaceFile/read" {
                params: ProjectFsWorkspaceFileReadParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh],
            },
            /// Write a `.code-workspace` file.
            ProjectFsWorkspaceFileWrite => "projectFs/workspaceFile/write" {
                params: ProjectFsWorkspaceFileWriteParams,
                result: JsonValue,
                scope: none,
                class: C2,
                mutation: op(ProjectFs),
                origins: [Local, Ssh],
            },
            /// Scoped editor settings.
            ProjectFsReadEditorSettings => "projectFs/readEditorSettings" {
                params: ProjectFsReadEditorSettingsParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Rendered snapshot of a file by the desktop host (`host/capture/fileSnapshot`).
            ProjectFsCaptureSnapshot => "projectFs/captureSnapshot" {
                params: ProjectFsCaptureSnapshotParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// URL of the core's local page server for a file or a project's pages.
            ProjectFsLocalPageUrl => "projectFs/localPageUrl" {
                params: ProjectFsLocalPageUrlParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Lease a page held in memory (`index.html` and sibling files) from the core page server, for the visualize pane and its exports (Node's `localVirtualPageUrl`, local-page-server.ts).
            ProjectFsLocalPageVirtual => "projectFs/localPage/virtual" {
                params: v2::desktop_files::ProjectFsLocalPageVirtualParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local],
            },
            /// Describe local paths for the desktop and mint one-file grants (Node's `describeLocalPaths`, selected-file-access.ts).
            ProjectFsGrantDescribe => "projectFs/grant/describe" {
                params: v2::desktop_files::ProjectFsGrantDescribeParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local],
            },
            /// Check a one-file grant against the path asked for and answer the file's folder and name (Node's `requireGrant`, selected-file-access.ts).
            ProjectFsGrantRedeem => "projectFs/grant/redeem" {
                params: v2::desktop_files::ProjectFsGrantRedeemParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local],
            },
            /// End every page lease a desktop window holds (Node's `revokeLocalPagesForOwner`, local-page-server.ts).
            ProjectFsLocalPageRevokeOwner => "projectFs/localPage/revokeOwner" {
                params: v2::desktop_files::ProjectFsLocalPageRevokeOwnerParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local],
            },
            /// Origin of the core's local page server (Node's `localPageOrigin`, local-page-server.ts).
            ProjectFsLocalPageOrigin => "projectFs/localPage/origin" {
                params: v2::desktop_files::ProjectFsLocalPageOriginParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local],
            },
            /// The mime the core page server serves `file` as from under `root` (`type` is empty when it would not): Node's `pageAssetType`, used by the visualize version snapshot to decide which page assets to keep.
            ProjectFsLocalPageAssetType => "projectFs/localPage/assetType" {
                params: v2::desktop_files::ProjectFsLocalPageAssetTypeParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local],
            },
            /// What a paired device's file preview reads first: kind, mime, size and modification time (Node's `previewProjectFile`).
            ProjectFsPreviewFile => "projectFs/previewFile" {
                params: ProjectFsPreviewFileParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// One bounded window of a previewable file, base64 (Node's `previewProjectFileRange`).
            ProjectFsPreviewRange => "projectFs/previewRange" {
                params: ProjectFsPreviewRangeParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Connection-owned watch; changes on scoped feed `fs:<watchId>`.
            FsWatch => "fs/watch" {
                params: FsWatchParams,
                result: v2::feed::Subscription,
                scope: fs_watch(watch_id),
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Drop a watch.
            FsUnwatch => "fs/unwatch" {
                params: FsUnwatchParams,
                result: v2::feed::EmptyResult,
                scope: fs_watch(watch_id),
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Sessioned fuzzy file search; results on `search:<sessionId>`.
            SearchStart => "search/start" {
                params: SearchStartParams,
                result: v2::feed::Subscription,
                scope: fuzzy(session_id),
                class: C3,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// New query for a search session.
            SearchUpdate => "search/update" {
                params: SearchUpdateParams,
                result: v2::feed::EmptyResult,
                scope: fuzzy(session_id),
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// End a search session.
            SearchStop => "search/stop" {
                params: SearchStopParams,
                result: v2::feed::EmptyResult,
                scope: fuzzy(session_id),
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Open one read handle (connection-owned).
            TransferBeginRead => "transfer/beginRead" {
                params: v2::domain::TransferBeginReadParams,
                result: v2::domain::TransferBeginReadResponse,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Zip a folder (git-aware list, size cap) into a read transfer.
            TransferBeginZip => "transfer/beginZip" {
                params: TransferBeginZipParams,
                result: v2::domain::TransferBeginReadResponse,
                scope: none,
                class: C3,
                mutation: none,
                origins: [Local, Ssh],
            },
            /// "Download to this PC", begin: stat the file `rel` of the server folder `root` through this PC's link to server `serverId`, refuse it when it is over the 2 GiB limit, and open a part file in `downloadsDir`. Answers the download, the plain name it will take and its size.
            TransferServerDownloadBegin => "transfer/serverDownload/begin" {
                params: v2::server_download::TransferServerDownloadBeginParams,
                result: v2::server_download::TransferServerDownloadBeginResponse,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local],
            },
            /// Moves one ranged read (at most 4 MiB) of a download into its part file; a download nobody steps for two minutes is discarded.
            TransferServerDownloadStep => "transfer/serverDownload/step" {
                params: v2::server_download::TransferServerDownloadIdParams,
                result: v2::server_download::TransferServerDownloadStepResponse,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local],
            },
            /// Publishes a complete download under the first free "name", "name (2)", ... in the download folder and answers its path; only a file fetched here may then be opened (`/check`).
            TransferServerDownloadFinish => "transfer/serverDownload/finish" {
                params: v2::server_download::TransferServerDownloadIdParams,
                result: v2::server_download::TransferServerDownloadFinishResponse,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local],
            },
            /// Cancels a download and removes its part file; answers `true` when there was one, `false` otherwise.
            TransferServerDownloadAbort => "transfer/serverDownload/abort" {
                params: v2::server_download::TransferServerDownloadIdParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local],
            },
            /// Whether `path` is a file this core finished downloading (a boolean): only such a file may be handed to the OS.
            TransferServerDownloadCheck => "transfer/serverDownload/check" {
                params: v2::server_download::TransferServerDownloadCheckParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local],
            },
            /// One page of an open read.
            TransferReadRange => "transfer/readRange" {
                params: TransferReadRangeParams,
                result: v2::op::BlobReadResponse,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// A paired phone's download, first stage: opens the file and answers a grant that expires.
            TransferAuthorizeRead => "transfer/authorizeRead" {
                params: TransferAuthorizeReadParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Relay],
            },
            /// A paired phone's download, second stage: consumes the grant once into a transfer.
            TransferRedeemGrant => "transfer/redeemGrant" {
                params: TransferRedeemGrantParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Relay],
            },
            /// A paired phone's download is done: the file must still be the leased version; the transfer ends either way.
            TransferFinishRead => "transfer/finishRead" {
                params: TransferFinishReadParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Relay],
            },
            /// Close a read (finish or abort).
            TransferEndRead => "transfer/endRead" {
                params: TransferEndReadParams,
                result: v2::feed::EmptyResult,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Open an upload.
            TransferBeginWrite => "transfer/beginWrite" {
                params: TransferBeginWriteParams,
                result: JsonValue,
                scope: none,
                class: C2,
                mutation: op(Transfer),
                origins: [Local, Ssh],
            },
            /// One upload chunk.
            TransferWriteChunk => "transfer/writeChunk" {
                params: TransferWriteChunkParams,
                result: v2::feed::EmptyResult,
                scope: keyed("transferUpload", transfer_id),
                class: C2,
                mutation: none,
                origins: [Local, Ssh],
            },
            /// Commit an upload.
            TransferCommit => "transfer/commit" {
                params: TransferCommitParams,
                result: JsonValue,
                scope: keyed("transferUpload", transfer_id),
                class: C2,
                mutation: op(Transfer),
                origins: [Local, Ssh],
            },
            /// Abort an upload.
            TransferAbort => "transfer/abort" {
                params: TransferAbortParams,
                result: JsonValue,
                scope: keyed("transferUpload", transfer_id),
                class: C2,
                mutation: none,
                origins: [Local, Ssh],
            },
            /// Server trash info.
            TransferTrashInfo => "transfer/trash/info" {
                params: TransferTrashInfoParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh],
            },
            /// Move a server entry to trash.
            TransferTrashEntry => "transfer/trash/entry" {
                params: TransferTrashEntryParams,
                result: JsonValue,
                scope: none,
                class: C2,
                mutation: op(Transfer),
                origins: [Local, Ssh],
            },
            /// Mint a one-file grant for a paired device's path outside every project (Node's `rememberFileGrant`).
            TransferGrantMint => "transfer/grant/mint" {
                params: TransferGrantMintParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Relay],
            },
            /// Subscribes the project's language-server feed `lsp:<root>`
            /// (`lsp/status/updated`, `lsp/diagnostics/updated`).
            LspSubscribe => "lsp/subscribe" {
                params: LspSubscribeParams,
                result: v2::feed::Subscription,
                scope: keyed("lsp", root),
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Ends the subscription of `lsp/subscribe`.
            LspUnsubscribe => "lsp/unsubscribe" {
                params: LspSubscribeParams,
                result: v2::feed::EmptyResult,
                scope: keyed("lsp", root),
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Document sync.
            LspDocument => "lsp/document" {
                params: LspDocumentParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Language-server request (may carry edits).
            LspRequest => "lsp/request" {
                params: LspRequestParams,
                result: JsonValue,
                scope: none,
                class: C2,
                mutation: op(Lsp),
                origins: [Local, Ssh, Relay],
            },
            /// Document preview.
            DocumentPreview => "document/preview" {
                params: DocumentPreviewParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh],
            },
            /// Document preview pages.
            DocumentPreviewPages => "document/previewPages" {
                params: DocumentPreviewPagesParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// LibreOffice status.
            DocumentLibreOfficeStatus => "document/libreOfficeStatus" {
                params: DocumentLibreOfficeStatusParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Install LibreOffice (external effect).
            DocumentInstallLibreOffice => "document/installLibreOffice" {
                params: DocumentInstallLibreOfficeParams,
                result: JsonValue,
                scope: none,
                class: C2,
                mutation: op(Document),
                origins: [Local, Ssh, Relay],
            },
        } $rest);
    };
}

pub(super) use rows;
