//! Channel, conversation import, media, and MCP client methods.

macro_rules! rows {
    ($cb:ident ! (@acc { $($acc:tt)* } $rest:tt)) => {
        $cb!(@acc {
            $($acc)*
            /// Today's session read action `getChannelSettings`.
            ChannelGetChannelSettings => "channel/getChannelSettings" {
                params: ChannelGetChannelSettingsParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh],
            },
            /// Today's session read action `getChannelSetup`.
            ChannelGetChannelSetup => "channel/getChannelSetup" {
                params: ChannelGetChannelSetupParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getChannelWorkerStatus`.
            ChannelGetChannelWorkerStatus => "channel/getChannelWorkerStatus" {
                params: ChannelGetChannelWorkerStatusParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh],
            },
            /// Today's session configure action `setWebhookConfig`.
            ChannelSetWebhookConfig => "channel/setWebhookConfig" {
                params: ChannelSetWebhookConfigParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Channel),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `saveSchedule`.
            ChannelSaveSchedule => "channel/saveSchedule" {
                params: ChannelSaveScheduleParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Channel),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `deleteSchedule`.
            ChannelDeleteSchedule => "channel/deleteSchedule" {
                params: ChannelDeleteScheduleParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Channel),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `setScheduleEnabled`.
            ChannelSetScheduleEnabled => "channel/setScheduleEnabled" {
                params: ChannelSetScheduleEnabledParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Channel),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `runScheduleNow`.
            ChannelRunScheduleNow => "channel/runScheduleNow" {
                params: ChannelRunScheduleNowParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Channel),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `runWebhookNow`.
            ChannelRunWebhookNow => "channel/runWebhookNow" {
                params: ChannelRunWebhookNowParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Channel),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `retryRoutineDelivery`.
            ChannelRetryRoutineDelivery => "channel/retryRoutineDelivery" {
                params: ChannelRetryRoutineDeliveryParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Channel),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `testWebhook`.
            ChannelTestWebhook => "channel/testWebhook" {
                params: ChannelTestWebhookParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Channel),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `saveWebhook`.
            ChannelSaveWebhook => "channel/saveWebhook" {
                params: ChannelSaveWebhookParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Channel),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `deleteWebhook`.
            ChannelDeleteWebhook => "channel/deleteWebhook" {
                params: ChannelDeleteWebhookParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Channel),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `setWebhookEnabled`.
            ChannelSetWebhookEnabled => "channel/setWebhookEnabled" {
                params: ChannelSetWebhookEnabledParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Channel),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getConversationImportJobs`.
            ImportGetConversationImportJobs => "import/getConversationImportJobs" {
                params: ImportGetConversationImportJobsParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh],
            },
            /// Today's session read action `listImportableConversations`.
            ImportListImportableConversations => "import/listImportableConversations" {
                params: ImportListImportableConversationsParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh],
            },
            /// Today's session configure action `startConversationImport`.
            ImportStartConversationImport => "import/startConversationImport" {
                params: ImportStartConversationImportParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Import),
                origins: [Local, Ssh],
            },
            /// Today's session configure action `cancelConversationImport`.
            ImportCancelConversationImport => "import/cancelConversationImport" {
                params: ImportCancelConversationImportParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Import),
                origins: [Local, Ssh],
            },
            /// Today's session configure action `registerConversationImportFile`.
            ImportRegisterConversationImportFile => "import/registerConversationImportFile" {
                params: ImportRegisterConversationImportFileParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Import),
                origins: [Local, Ssh],
            },
            /// Today's session read action `getMediaDefault`.
            MediaGetMediaDefault => "media/getMediaDefault" {
                params: MediaGetMediaDefaultParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getMediaJob`.
            MediaGetMediaJob => "media/getMediaJob" {
                params: MediaGetMediaJobParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getMediaPins`.
            MediaGetMediaPins => "media/getMediaPins" {
                params: MediaGetMediaPinsParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `listMediaAssets`.
            MediaListMediaAssets => "media/listMediaAssets" {
                params: MediaListMediaAssetsParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `listMediaBoards`.
            MediaListMediaBoards => "media/listMediaBoards" {
                params: MediaListMediaBoardsParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `listMediaLanes`.
            MediaListMediaLanes => "media/listMediaLanes" {
                params: MediaListMediaLanesParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `readMediaAsset`.
            MediaReadMediaAsset => "media/readMediaAsset" {
                params: MediaReadMediaAssetParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `resolveMediaFile`.
            MediaResolveMediaFile => "media/resolveMediaFile" {
                params: MediaResolveMediaFileParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh],
            },
            /// Today's session configure action `startMediaJob`.
            MediaStartMediaJob => "media/startMediaJob" {
                params: MediaStartMediaJobParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Media),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `cancelMediaJob`.
            MediaCancelMediaJob => "media/cancelMediaJob" {
                params: MediaCancelMediaJobParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Media),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `deleteMediaAsset`.
            MediaDeleteMediaAsset => "media/deleteMediaAsset" {
                params: MediaDeleteMediaAssetParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Media),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `deleteMediaAssets`.
            MediaDeleteMediaAssets => "media/deleteMediaAssets" {
                params: MediaDeleteMediaAssetsParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Media),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `createMediaBoard`.
            MediaCreateMediaBoard => "media/createMediaBoard" {
                params: MediaCreateMediaBoardParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Media),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `renameMediaBoard`.
            MediaRenameMediaBoard => "media/renameMediaBoard" {
                params: MediaRenameMediaBoardParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Media),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `deleteMediaBoard`.
            MediaDeleteMediaBoard => "media/deleteMediaBoard" {
                params: MediaDeleteMediaBoardParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Media),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `setMediaAssetBoard`.
            MediaSetMediaAssetBoard => "media/setMediaAssetBoard" {
                params: MediaSetMediaAssetBoardParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Media),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `setMediaDefault`.
            MediaSetMediaDefault => "media/setMediaDefault" {
                params: MediaSetMediaDefaultParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Media),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `setMediaPin`.
            MediaSetMediaPin => "media/setMediaPin" {
                params: MediaSetMediaPinParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Media),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `cacheMediaThumbnail`.
            MediaCacheMediaThumbnail => "media/cacheMediaThumbnail" {
                params: MediaCacheMediaThumbnailParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Media),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `openMediaAsset`.
            MediaOpenMediaAsset => "media/openMediaAsset" {
                params: MediaOpenMediaAssetParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Media),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `openMediaFolder`.
            MediaOpenMediaFolder => "media/openMediaFolder" {
                params: MediaOpenMediaFolderParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Media),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getMediaPrice`.
            MediaGetMediaPrice => "media/getMediaPrice" {
                params: MediaGetMediaPriceParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getDreaminaConnector`.
            MediaGetDreaminaConnector => "media/getDreaminaConnector" {
                params: MediaGetDreaminaConnectorParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh],
            },
            /// Today's session configure action `setDreaminaConnector`.
            MediaSetDreaminaConnector => "media/setDreaminaConnector" {
                params: MediaSetDreaminaConnectorParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Media),
                origins: [Local, Ssh],
            },
            /// Today's session read action `getMcpServerConfig`.
            McpGetMcpServerConfig => "mcp/getMcpServerConfig" {
                params: McpGetMcpServerConfigParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `getMcpOAuthLoginStatus`.
            McpGetMcpOAuthLoginStatus => "mcp/getMcpOAuthLoginStatus" {
                params: McpGetMcpOAuthLoginStatusParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session read action `mcpStatus`.
            McpMcpStatus => "mcp/mcpStatus" {
                params: McpMcpStatusParams,
                result: JsonValue,
                scope: none,
                class: C1,
                mutation: none,
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `addMcpServer`.
            McpAddMcpServer => "mcp/addMcpServer" {
                params: McpAddMcpServerParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Mcp),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `saveMcpServer`.
            McpSaveMcpServer => "mcp/saveMcpServer" {
                params: McpSaveMcpServerParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Mcp),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `removeMcpServer`.
            McpRemoveMcpServer => "mcp/removeMcpServer" {
                params: McpRemoveMcpServerParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Mcp),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `setMcpServerEnabled`.
            McpSetMcpServerEnabled => "mcp/setMcpServerEnabled" {
                params: McpSetMcpServerEnabledParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Mcp),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `reconnectMcp`.
            McpReconnectMcp => "mcp/reconnectMcp" {
                params: McpReconnectMcpParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Mcp),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `beginMcpOAuthLogin`.
            McpBeginMcpOAuthLogin => "mcp/beginMcpOAuthLogin" {
                params: McpBeginMcpOAuthLoginParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Mcp),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `cancelMcpOAuthLogin`.
            McpCancelMcpOAuthLogin => "mcp/cancelMcpOAuthLogin" {
                params: McpCancelMcpOAuthLoginParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Mcp),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `completeMcpOAuthLogin`.
            McpCompleteMcpOAuthLogin => "mcp/completeMcpOAuthLogin" {
                params: McpCompleteMcpOAuthLoginParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Mcp),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `signOutMcpServer`.
            McpSignOutMcpServer => "mcp/signOutMcpServer" {
                params: McpSignOutMcpServerParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Mcp),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `probeMcpServerAuth`.
            McpProbeMcpServerAuth => "mcp/probeMcpServerAuth" {
                params: McpProbeMcpServerAuthParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Mcp),
                origins: [Local, Ssh, Relay],
            },
            /// Today's session configure action `enablePluginMcp`.
            McpEnablePluginMcp => "mcp/enablePluginMcp" {
                params: McpEnablePluginMcpParams,
                result: JsonValue,
                scope: thread_or_none(thread_id),
                class: C2,
                mutation: op(Mcp),
                origins: [Local, Ssh, Relay],
            },
        } $rest);
    };
}

pub(super) use rows;
