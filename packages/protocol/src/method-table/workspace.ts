// Generated from the Rust crates easyhub-protocol and easyhub-app-protocol
// (cargo test -p easyhub-app-protocol with EASYHUB_UPDATE_PROTOCOL_GOLDEN=1). Do not edit.

export const workspaceClientMethods = [
  {
    "class": "C1",
    "method": "project/list",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ProjectListParams",
    "result": "JsonValue",
    "scope": {
      "key": "project",
      "kind": "sharedRead"
    }
  },
  {
    "class": "C1",
    "method": "project/read",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "ProjectReadParams",
    "result": "JsonValue",
    "scope": {
      "key": "project",
      "kind": "sharedRead"
    }
  },
  {
    "class": "C2",
    "method": "project/create",
    "mutation": {
      "domain": "project",
      "kind": "op"
    },
    "opScope": {
      "domain": "project",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ProjectCreateParams",
    "result": "JsonValue",
    "scope": {
      "key": "project",
      "kind": "global"
    }
  },
  {
    "class": "C2",
    "method": "project/touch",
    "mutation": {
      "domain": "project",
      "kind": "op"
    },
    "opScope": {
      "domain": "project",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ProjectTouchParams",
    "result": "JsonValue",
    "scope": {
      "key": "project",
      "kind": "global"
    }
  },
  {
    "class": "C2",
    "method": "project/update",
    "mutation": {
      "domain": "project",
      "kind": "op"
    },
    "opScope": {
      "domain": "project",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ProjectUpdateParams",
    "result": "JsonValue",
    "scope": {
      "key": "project",
      "kind": "global"
    }
  },
  {
    "class": "C2",
    "method": "project/delete",
    "mutation": {
      "domain": "project",
      "kind": "op"
    },
    "opScope": {
      "domain": "project",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ProjectDeleteParams",
    "result": "JsonValue",
    "scope": {
      "key": "project",
      "kind": "global"
    }
  },
  {
    "class": "C2",
    "method": "project/ensureDirectory",
    "mutation": {
      "domain": "project",
      "kind": "op"
    },
    "opScope": {
      "domain": "project",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "ProjectEnsureDirectoryParams",
    "result": "JsonValue",
    "scope": {
      "key": "project",
      "kind": "global"
    }
  },
  {
    "class": "C1",
    "method": "project/directory",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ProjectDirectoryParams",
    "result": "JsonValue",
    "scope": {
      "key": "project",
      "kind": "sharedRead"
    }
  },
  {
    "class": "C1",
    "method": "project/recoveryDirectory",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "ProjectRecoveryDirectoryParams",
    "result": "JsonValue",
    "scope": {
      "key": "project",
      "kind": "sharedRead"
    }
  },
  {
    "class": "C1",
    "method": "project/taskWorkspace",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ProjectTaskWorkspaceParams",
    "result": "JsonValue",
    "scope": {
      "key": "project",
      "kind": "sharedRead"
    }
  },
  {
    "class": "C3",
    "method": "project/codeGraph",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ProjectCodeGraphParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "projectFs/listDir",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ProjectFsListDirParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "projectFs/readText",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ProjectFsReadTextParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "projectFs/writeText",
    "mutation": {
      "domain": "projectFs",
      "kind": "op"
    },
    "opScope": {
      "domain": "projectFs",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ProjectFsWriteTextParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "projectFs/writeTextBatch",
    "mutation": {
      "domain": "projectFs",
      "kind": "op"
    },
    "opScope": {
      "domain": "projectFs",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ProjectFsWriteTextBatchParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "projectFs/stat",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ProjectFsStatParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "projectFs/create",
    "mutation": {
      "domain": "projectFs",
      "kind": "op"
    },
    "opScope": {
      "domain": "projectFs",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ProjectFsCreateParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "projectFs/rename",
    "mutation": {
      "domain": "projectFs",
      "kind": "op"
    },
    "opScope": {
      "domain": "projectFs",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ProjectFsRenameParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "projectFs/move",
    "mutation": {
      "domain": "projectFs",
      "kind": "op"
    },
    "opScope": {
      "domain": "projectFs",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ProjectFsMoveParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "projectFs/copy",
    "mutation": {
      "domain": "projectFs",
      "kind": "op"
    },
    "opScope": {
      "domain": "projectFs",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ProjectFsCopyParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "projectFs/trash",
    "mutation": {
      "domain": "projectFs",
      "kind": "op"
    },
    "opScope": {
      "domain": "projectFs",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ProjectFsTrashParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "projectFs/entryPath",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ProjectFsEntryPathParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "projectFs/readLocal",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ProjectFsReadLocalParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "projectFs/statLocal",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ProjectFsStatLocalParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "projectFs/browseDirs",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ProjectFsBrowseDirsParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C3",
    "method": "projectFs/searchText",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ProjectFsSearchTextParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C3",
    "method": "projectFs/replaceText",
    "mutation": {
      "domain": "projectFs",
      "kind": "op"
    },
    "opScope": {
      "domain": "projectFs",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ProjectFsReplaceTextParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "projectFs/recovery",
    "mutation": {
      "domain": "projectFs",
      "kind": "op"
    },
    "opScope": {
      "domain": "projectFs",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ProjectFsRecoveryParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "projectFs/backup/read",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ProjectFsBackupReadParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "projectFs/backup/write",
    "mutation": {
      "domain": "projectFs",
      "kind": "op"
    },
    "opScope": {
      "domain": "projectFs",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ProjectFsBackupWriteParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "projectFs/backup/delete",
    "mutation": {
      "domain": "projectFs",
      "kind": "op"
    },
    "opScope": {
      "domain": "projectFs",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ProjectFsBackupDeleteParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "projectFs/workspaceFile/read",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "ProjectFsWorkspaceFileReadParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "projectFs/workspaceFile/write",
    "mutation": {
      "domain": "projectFs",
      "kind": "op"
    },
    "opScope": {
      "domain": "projectFs",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "ProjectFsWorkspaceFileWriteParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "projectFs/readEditorSettings",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ProjectFsReadEditorSettingsParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "projectFs/captureSnapshot",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ProjectFsCaptureSnapshotParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "projectFs/localPageUrl",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ProjectFsLocalPageUrlParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "projectFs/localPage/virtual",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "v2::desktop_files::ProjectFsLocalPageVirtualParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "projectFs/grant/describe",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "v2::desktop_files::ProjectFsGrantDescribeParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "projectFs/grant/redeem",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "v2::desktop_files::ProjectFsGrantRedeemParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "projectFs/localPage/revokeOwner",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "v2::desktop_files::ProjectFsLocalPageRevokeOwnerParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "projectFs/localPage/origin",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "v2::desktop_files::ProjectFsLocalPageOriginParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "projectFs/localPage/assetType",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "v2::desktop_files::ProjectFsLocalPageAssetTypeParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "projectFs/previewFile",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ProjectFsPreviewFileParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "projectFs/previewRange",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ProjectFsPreviewRangeParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "fs/watch",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "FsWatchParams",
    "result": "v2::feed::Subscription",
    "scope": {
      "field": "watchId",
      "kind": "fsWatch"
    }
  },
  {
    "class": "C1",
    "method": "fs/unwatch",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "FsUnwatchParams",
    "result": "v2::feed::EmptyResult",
    "scope": {
      "field": "watchId",
      "kind": "fsWatch"
    }
  },
  {
    "class": "C3",
    "method": "search/start",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "SearchStartParams",
    "result": "v2::feed::Subscription",
    "scope": {
      "field": "sessionId",
      "kind": "fuzzySession"
    }
  },
  {
    "class": "C1",
    "method": "search/update",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "SearchUpdateParams",
    "result": "v2::feed::EmptyResult",
    "scope": {
      "field": "sessionId",
      "kind": "fuzzySession"
    }
  },
  {
    "class": "C1",
    "method": "search/stop",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "SearchStopParams",
    "result": "v2::feed::EmptyResult",
    "scope": {
      "field": "sessionId",
      "kind": "fuzzySession"
    }
  },
  {
    "class": "C1",
    "method": "transfer/beginRead",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "v2::domain::TransferBeginReadParams",
    "result": "v2::domain::TransferBeginReadResponse",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C3",
    "method": "transfer/beginZip",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "TransferBeginZipParams",
    "result": "v2::domain::TransferBeginReadResponse",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "transfer/serverDownload/begin",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "v2::server_download::TransferServerDownloadBeginParams",
    "result": "v2::server_download::TransferServerDownloadBeginResponse",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "transfer/serverDownload/step",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "v2::server_download::TransferServerDownloadIdParams",
    "result": "v2::server_download::TransferServerDownloadStepResponse",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "transfer/serverDownload/finish",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "v2::server_download::TransferServerDownloadIdParams",
    "result": "v2::server_download::TransferServerDownloadFinishResponse",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "transfer/serverDownload/abort",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "v2::server_download::TransferServerDownloadIdParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "transfer/serverDownload/check",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local"
    ],
    "params": "v2::server_download::TransferServerDownloadCheckParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "transfer/readRange",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "TransferReadRangeParams",
    "result": "v2::op::BlobReadResponse",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "transfer/authorizeRead",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "relay"
    ],
    "params": "TransferAuthorizeReadParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "transfer/redeemGrant",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "relay"
    ],
    "params": "TransferRedeemGrantParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "transfer/finishRead",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "relay"
    ],
    "params": "TransferFinishReadParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "transfer/endRead",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "TransferEndReadParams",
    "result": "v2::feed::EmptyResult",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "transfer/beginWrite",
    "mutation": {
      "domain": "transfer",
      "kind": "op"
    },
    "opScope": {
      "domain": "transfer",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "TransferBeginWriteParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "transfer/writeChunk",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "TransferWriteChunkParams",
    "result": "v2::feed::EmptyResult",
    "scope": {
      "field": "transferId",
      "kind": "keyed",
      "namespace": "transferUpload"
    }
  },
  {
    "class": "C2",
    "method": "transfer/commit",
    "mutation": {
      "domain": "transfer",
      "kind": "op"
    },
    "opScope": {
      "domain": "transfer",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "TransferCommitParams",
    "result": "JsonValue",
    "scope": {
      "field": "transferId",
      "kind": "keyed",
      "namespace": "transferUpload"
    }
  },
  {
    "class": "C2",
    "method": "transfer/abort",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "TransferAbortParams",
    "result": "JsonValue",
    "scope": {
      "field": "transferId",
      "kind": "keyed",
      "namespace": "transferUpload"
    }
  },
  {
    "class": "C1",
    "method": "transfer/trash/info",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "TransferTrashInfoParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "transfer/trash/entry",
    "mutation": {
      "domain": "transfer",
      "kind": "op"
    },
    "opScope": {
      "domain": "transfer",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "TransferTrashEntryParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "transfer/grant/mint",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "relay"
    ],
    "params": "TransferGrantMintParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "lsp/subscribe",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "LspSubscribeParams",
    "result": "v2::feed::Subscription",
    "scope": {
      "field": "root",
      "kind": "keyed",
      "namespace": "lsp"
    }
  },
  {
    "class": "C1",
    "method": "lsp/unsubscribe",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "LspSubscribeParams",
    "result": "v2::feed::EmptyResult",
    "scope": {
      "field": "root",
      "kind": "keyed",
      "namespace": "lsp"
    }
  },
  {
    "class": "C1",
    "method": "lsp/document",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "LspDocumentParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "lsp/request",
    "mutation": {
      "domain": "lsp",
      "kind": "op"
    },
    "opScope": {
      "domain": "lsp",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "LspRequestParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "document/preview",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "DocumentPreviewParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "document/previewPages",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "DocumentPreviewPagesParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "document/libreOfficeStatus",
    "mutation": {
      "kind": "none"
    },
    "opScope": {
      "kind": "none"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "DocumentLibreOfficeStatusParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "document/installLibreOffice",
    "mutation": {
      "domain": "document",
      "kind": "op"
    },
    "opScope": {
      "domain": "document",
      "kind": "domain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "DocumentInstallLibreOfficeParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  }
] as const;
