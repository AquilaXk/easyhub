// Generated from the Rust crates easyhub-protocol and easyhub-app-protocol
// (cargo test -p easyhub-app-protocol with EASYHUB_UPDATE_PROTOCOL_GOLDEN=1). Do not edit.

export const channelsMediaClientMethods = [
  {
    "class": "C1",
    "method": "channel/getChannelSettings",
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
    "params": "ChannelGetChannelSettingsParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "channel/getChannelSetup",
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
    "params": "ChannelGetChannelSetupParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "channel/getChannelWorkerStatus",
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
    "params": "ChannelGetChannelWorkerStatusParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "channel/setWebhookConfig",
    "mutation": {
      "domain": "channel",
      "kind": "op"
    },
    "opScope": {
      "domain": "channel",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ChannelSetWebhookConfigParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "channel/saveSchedule",
    "mutation": {
      "domain": "channel",
      "kind": "op"
    },
    "opScope": {
      "domain": "channel",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ChannelSaveScheduleParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "channel/deleteSchedule",
    "mutation": {
      "domain": "channel",
      "kind": "op"
    },
    "opScope": {
      "domain": "channel",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ChannelDeleteScheduleParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "channel/setScheduleEnabled",
    "mutation": {
      "domain": "channel",
      "kind": "op"
    },
    "opScope": {
      "domain": "channel",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ChannelSetScheduleEnabledParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "channel/runScheduleNow",
    "mutation": {
      "domain": "channel",
      "kind": "op"
    },
    "opScope": {
      "domain": "channel",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ChannelRunScheduleNowParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "channel/runWebhookNow",
    "mutation": {
      "domain": "channel",
      "kind": "op"
    },
    "opScope": {
      "domain": "channel",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ChannelRunWebhookNowParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "channel/retryRoutineDelivery",
    "mutation": {
      "domain": "channel",
      "kind": "op"
    },
    "opScope": {
      "domain": "channel",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ChannelRetryRoutineDeliveryParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "channel/testWebhook",
    "mutation": {
      "domain": "channel",
      "kind": "op"
    },
    "opScope": {
      "domain": "channel",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ChannelTestWebhookParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "channel/saveWebhook",
    "mutation": {
      "domain": "channel",
      "kind": "op"
    },
    "opScope": {
      "domain": "channel",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ChannelSaveWebhookParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "channel/deleteWebhook",
    "mutation": {
      "domain": "channel",
      "kind": "op"
    },
    "opScope": {
      "domain": "channel",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ChannelDeleteWebhookParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "channel/setWebhookEnabled",
    "mutation": {
      "domain": "channel",
      "kind": "op"
    },
    "opScope": {
      "domain": "channel",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "ChannelSetWebhookEnabledParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C1",
    "method": "import/getConversationImportJobs",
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
    "params": "ImportGetConversationImportJobsParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "import/listImportableConversations",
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
    "params": "ImportListImportableConversationsParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "import/startConversationImport",
    "mutation": {
      "domain": "import",
      "kind": "op"
    },
    "opScope": {
      "domain": "import",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "ImportStartConversationImportParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "import/cancelConversationImport",
    "mutation": {
      "domain": "import",
      "kind": "op"
    },
    "opScope": {
      "domain": "import",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "ImportCancelConversationImportParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "import/registerConversationImportFile",
    "mutation": {
      "domain": "import",
      "kind": "op"
    },
    "opScope": {
      "domain": "import",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "ImportRegisterConversationImportFileParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C1",
    "method": "media/getMediaDefault",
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
    "params": "MediaGetMediaDefaultParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "media/getMediaJob",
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
    "params": "MediaGetMediaJobParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "media/getMediaPins",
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
    "params": "MediaGetMediaPinsParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "media/listMediaAssets",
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
    "params": "MediaListMediaAssetsParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "media/listMediaBoards",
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
    "params": "MediaListMediaBoardsParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "media/listMediaLanes",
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
    "params": "MediaListMediaLanesParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "media/readMediaAsset",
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
    "params": "MediaReadMediaAssetParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "media/resolveMediaFile",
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
    "params": "MediaResolveMediaFileParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "media/startMediaJob",
    "mutation": {
      "domain": "media",
      "kind": "op"
    },
    "opScope": {
      "domain": "media",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "MediaStartMediaJobParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "media/cancelMediaJob",
    "mutation": {
      "domain": "media",
      "kind": "op"
    },
    "opScope": {
      "domain": "media",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "MediaCancelMediaJobParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "media/deleteMediaAsset",
    "mutation": {
      "domain": "media",
      "kind": "op"
    },
    "opScope": {
      "domain": "media",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "MediaDeleteMediaAssetParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "media/deleteMediaAssets",
    "mutation": {
      "domain": "media",
      "kind": "op"
    },
    "opScope": {
      "domain": "media",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "MediaDeleteMediaAssetsParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "media/createMediaBoard",
    "mutation": {
      "domain": "media",
      "kind": "op"
    },
    "opScope": {
      "domain": "media",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "MediaCreateMediaBoardParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "media/renameMediaBoard",
    "mutation": {
      "domain": "media",
      "kind": "op"
    },
    "opScope": {
      "domain": "media",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "MediaRenameMediaBoardParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "media/deleteMediaBoard",
    "mutation": {
      "domain": "media",
      "kind": "op"
    },
    "opScope": {
      "domain": "media",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "MediaDeleteMediaBoardParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "media/setMediaAssetBoard",
    "mutation": {
      "domain": "media",
      "kind": "op"
    },
    "opScope": {
      "domain": "media",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "MediaSetMediaAssetBoardParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "media/setMediaDefault",
    "mutation": {
      "domain": "media",
      "kind": "op"
    },
    "opScope": {
      "domain": "media",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "MediaSetMediaDefaultParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "media/setMediaPin",
    "mutation": {
      "domain": "media",
      "kind": "op"
    },
    "opScope": {
      "domain": "media",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "MediaSetMediaPinParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "media/cacheMediaThumbnail",
    "mutation": {
      "domain": "media",
      "kind": "op"
    },
    "opScope": {
      "domain": "media",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "MediaCacheMediaThumbnailParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "media/openMediaAsset",
    "mutation": {
      "domain": "media",
      "kind": "op"
    },
    "opScope": {
      "domain": "media",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "MediaOpenMediaAssetParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "media/openMediaFolder",
    "mutation": {
      "domain": "media",
      "kind": "op"
    },
    "opScope": {
      "domain": "media",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "MediaOpenMediaFolderParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C1",
    "method": "media/getMediaPrice",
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
    "params": "MediaGetMediaPriceParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "media/getDreaminaConnector",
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
    "params": "MediaGetDreaminaConnectorParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "media/setDreaminaConnector",
    "mutation": {
      "domain": "media",
      "kind": "op"
    },
    "opScope": {
      "domain": "media",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh"
    ],
    "params": "MediaSetDreaminaConnectorParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C1",
    "method": "mcp/getMcpServerConfig",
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
    "params": "McpGetMcpServerConfigParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "mcp/getMcpOAuthLoginStatus",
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
    "params": "McpGetMcpOAuthLoginStatusParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C1",
    "method": "mcp/mcpStatus",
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
    "params": "McpMcpStatusParams",
    "result": "JsonValue",
    "scope": {
      "kind": "none"
    }
  },
  {
    "class": "C2",
    "method": "mcp/addMcpServer",
    "mutation": {
      "domain": "mcp",
      "kind": "op"
    },
    "opScope": {
      "domain": "mcp",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "McpAddMcpServerParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "mcp/saveMcpServer",
    "mutation": {
      "domain": "mcp",
      "kind": "op"
    },
    "opScope": {
      "domain": "mcp",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "McpSaveMcpServerParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "mcp/removeMcpServer",
    "mutation": {
      "domain": "mcp",
      "kind": "op"
    },
    "opScope": {
      "domain": "mcp",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "McpRemoveMcpServerParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "mcp/setMcpServerEnabled",
    "mutation": {
      "domain": "mcp",
      "kind": "op"
    },
    "opScope": {
      "domain": "mcp",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "McpSetMcpServerEnabledParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "mcp/reconnectMcp",
    "mutation": {
      "domain": "mcp",
      "kind": "op"
    },
    "opScope": {
      "domain": "mcp",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "McpReconnectMcpParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "mcp/beginMcpOAuthLogin",
    "mutation": {
      "domain": "mcp",
      "kind": "op"
    },
    "opScope": {
      "domain": "mcp",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "McpBeginMcpOAuthLoginParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "mcp/cancelMcpOAuthLogin",
    "mutation": {
      "domain": "mcp",
      "kind": "op"
    },
    "opScope": {
      "domain": "mcp",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "McpCancelMcpOAuthLoginParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "mcp/completeMcpOAuthLogin",
    "mutation": {
      "domain": "mcp",
      "kind": "op"
    },
    "opScope": {
      "domain": "mcp",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "McpCompleteMcpOAuthLoginParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "mcp/signOutMcpServer",
    "mutation": {
      "domain": "mcp",
      "kind": "op"
    },
    "opScope": {
      "domain": "mcp",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "McpSignOutMcpServerParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "mcp/probeMcpServerAuth",
    "mutation": {
      "domain": "mcp",
      "kind": "op"
    },
    "opScope": {
      "domain": "mcp",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "McpProbeMcpServerAuthParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  },
  {
    "class": "C2",
    "method": "mcp/enablePluginMcp",
    "mutation": {
      "domain": "mcp",
      "kind": "op"
    },
    "opScope": {
      "domain": "mcp",
      "field": "threadId",
      "kind": "threadOrDomain"
    },
    "origins": [
      "local",
      "ssh",
      "relay"
    ],
    "params": "McpEnablePluginMcpParams",
    "result": "JsonValue",
    "scope": {
      "field": "threadId",
      "kind": "threadOrNone"
    }
  }
] as const;
