// Generated from the Rust crates easyhub-protocol and easyhub-app-protocol
// (cargo test -p easyhub-app-protocol with EASYHUB_UPDATE_PROTOCOL_GOLDEN=1). Do not edit.

export const serverRequests = [
  {
    "method": "item/tool/requestApproval",
    "params": "ToolApprovalRequestParams",
    "requires": null,
    "result": "ToolApprovalDecision"
  },
  {
    "method": "item/tool/requestUserInput",
    "params": "UserInputRequestParams",
    "requires": null,
    "result": "ToolApprovalDecision"
  },
  {
    "method": "item/permissions/requestApproval",
    "params": "PermissionsRequestParams",
    "requires": null,
    "result": "ToolApprovalDecision"
  },
  {
    "method": "item/browser/requestApproval",
    "params": "BrowserApprovalRequestParams",
    "requires": null,
    "result": "ToolApprovalDecision"
  },
  {
    "method": "item/computer/requestApproval",
    "params": "ComputerApprovalRequestParams",
    "requires": null,
    "result": "ToolApprovalDecision"
  },
  {
    "method": "host/browser/command",
    "params": "HostCommandParams",
    "requires": "host.browser",
    "result": "JsonValue"
  },
  {
    "method": "host/browser/liveControl",
    "params": "HostBrowserLiveControlParams",
    "requires": "host.browser",
    "result": "JsonValue"
  },
  {
    "method": "host/browser/pages/resolve",
    "params": "HostBrowserPagesResolveParams",
    "requires": "host.browserEngine",
    "result": "HostBrowserPagesResolveResult"
  },
  {
    "method": "host/browser/pages/list",
    "params": "HostBrowserPagesListParams",
    "requires": "host.browserEngine",
    "result": "HostBrowserPagesListResult"
  },
  {
    "method": "host/browser/pages/close",
    "params": "HostBrowserPagesCloseParams",
    "requires": "host.browserEngine",
    "result": "HostBrowserPagesCloseResult"
  },
  {
    "method": "host/browser/pages/surface",
    "params": "HostBrowserPagesSurfaceParams",
    "requires": "host.browserEngine",
    "result": "HostBrowserPagesSurfaceResult"
  },
  {
    "method": "host/browser/page/navigate",
    "params": "HostBrowserPageNavigateParams",
    "requires": "host.browserEngine",
    "result": "HostBrowserPageNavigateResult"
  },
  {
    "method": "host/browser/page/stop",
    "params": "HostBrowserPageStopParams",
    "requires": "host.browserEngine",
    "result": "HostBrowserPageFactsResult"
  },
  {
    "method": "host/browser/page/eval",
    "params": "HostBrowserPageEvalParams",
    "requires": "host.browserEngine",
    "result": "HostBrowserPageEvalResult"
  },
  {
    "method": "host/browser/page/read",
    "params": "HostBrowserPageReadParams",
    "requires": "host.browserEngine",
    "result": "HostBrowserPageReadResult"
  },
  {
    "method": "host/browser/page/renderCheckpoint",
    "params": "HostBrowserPageRenderCheckpointParams",
    "requires": "host.browserEngine",
    "result": "HostBrowserPageRenderCheckpointResult"
  },
  {
    "method": "host/browser/page/domQuiet",
    "params": "HostBrowserPageDomQuietParams",
    "requires": "host.browserEngine",
    "result": "HostBrowserPageDomQuietResult"
  },
  {
    "method": "host/browser/page/dialog/answer",
    "params": "HostBrowserPageDialogAnswerParams",
    "requires": "host.browserEngine",
    "result": "HostBrowserPageDialogAnswerResult"
  },
  {
    "method": "host/browser/page/sync",
    "params": "HostBrowserPageSyncParams",
    "requires": "host.browserEngine",
    "result": "HostBrowserPageSyncResult"
  },
  {
    "method": "host/browser/snapshot",
    "params": "HostBrowserSnapshotParams",
    "requires": "host.browserEngine",
    "result": "HostBrowserSnapshotResult"
  },
  {
    "method": "host/browser/revision",
    "params": "HostBrowserRevisionParams",
    "requires": "host.browserEngine",
    "result": "HostBrowserRevisionResult"
  },
  {
    "method": "host/browser/ref/call",
    "params": "HostBrowserRefCallParams",
    "requires": "host.browserEngine",
    "result": "HostBrowserRefCallResult"
  },
  {
    "method": "host/browser/ref/mint",
    "params": "HostBrowserRefMintParams",
    "requires": "host.browserEngine",
    "result": "HostBrowserRefMintResult"
  },
  {
    "method": "host/browser/input/batch",
    "params": "HostBrowserInputBatchParams",
    "requires": "host.browserEngine",
    "result": "HostBrowserInputBatchResult"
  },
  {
    "method": "host/browser/screenshot",
    "params": "HostBrowserScreenshotParams",
    "requires": "host.browserEngine",
    "result": "HostBrowserScreenshotResult"
  },
  {
    "method": "host/browser/cdp/send",
    "params": "HostBrowserCdpSendParams",
    "requires": "host.browserEngine",
    "result": "HostBrowserCdpSendResult"
  },
  {
    "method": "host/browser/cookies",
    "params": "HostBrowserCookiesParams",
    "requires": "host.browserEngine",
    "result": "HostBrowserCookiesResult"
  },
  {
    "method": "host/browser/storage",
    "params": "HostBrowserStorageParams",
    "requires": "host.browserEngine",
    "result": "HostBrowserStorageResult"
  },
  {
    "method": "host/browser/initScripts",
    "params": "HostBrowserInitScriptsParams",
    "requires": "host.browserEngine",
    "result": "HostBrowserInitScriptsResult"
  },
  {
    "method": "host/browser/intercept",
    "params": "HostBrowserInterceptParams",
    "requires": "host.browserEngine",
    "result": "HostBrowserInterceptResult"
  },
  {
    "method": "host/browser/performance",
    "params": "HostBrowserPerformanceParams",
    "requires": "host.browserEngine",
    "result": "HostBrowserPerformanceResult"
  },
  {
    "method": "host/browser/emulation",
    "params": "HostBrowserEmulationParams",
    "requires": "host.browserEngine",
    "result": "HostBrowserEmulationResult"
  },
  {
    "method": "host/browser/downloads",
    "params": "HostBrowserDownloadsParams",
    "requires": "host.browserEngine",
    "result": "HostBrowserDownloadsResult"
  },
  {
    "method": "host/browser/upload",
    "params": "HostBrowserUploadParams",
    "requires": "host.browserEngine",
    "result": "HostBrowserUploadResult"
  },
  {
    "method": "host/browser/upload/receiver",
    "params": "HostBrowserUploadReceiverParams",
    "requires": "host.browserEngine",
    "result": "HostBrowserUploadReceiverResult"
  },
  {
    "method": "host/browser/signIn",
    "params": "HostBrowserSignInParams",
    "requires": "host.browserEngine",
    "result": "HostBrowserSignInResult"
  },
  {
    "method": "host/browser/credentials/fill",
    "params": "HostBrowserCredentialsFillParams",
    "requires": "host.browserEngine",
    "result": "HostBrowserCredentialsFillResult"
  },
  {
    "method": "host/browser/turn",
    "params": "HostBrowserTurnParams",
    "requires": "host.browserEngine",
    "result": "HostBrowserTurnResult"
  },
  {
    "method": "host/screen/indicator",
    "params": "crate::v2::screen_indicator::ScreenIndicatorParams",
    "requires": "host.browser",
    "result": "crate::v2::screen_indicator::ScreenIndicatorResult"
  },
  {
    "method": "host/computer/capture",
    "params": "HostComputerCaptureParams",
    "requires": "host.computer",
    "result": "HostComputerCaptureResult"
  },
  {
    "method": "host/computer/displays",
    "params": "HostComputerDisplaysParams",
    "requires": "host.computer",
    "result": "Vec<HostComputerDisplay>"
  },
  {
    "method": "host/computer/foregroundLease",
    "params": "HostComputerForegroundLeaseParams",
    "requires": "host.computer",
    "result": "HostComputerForegroundLeaseResult"
  },
  {
    "method": "host/computer/internalWindows",
    "params": "HostComputerInternalWindowsParams",
    "requires": "host.computer",
    "result": "HostComputerInternalWindowsResult"
  },
  {
    "method": "host/computer/pointerFeedback",
    "params": "HostComputerPointerFeedbackParams",
    "requires": "host.computer",
    "result": "()"
  },
  {
    "method": "host/computer/pixels",
    "params": "HostComputerPixelsParams",
    "requires": "host.computer",
    "result": "HostComputerPixelsResult"
  },
  {
    "method": "host/computer/appWindows",
    "params": "HostComputerAppWindowsParams",
    "requires": "host.computer",
    "result": "HostComputerAppWindowsResult"
  },
  {
    "method": "host/computer/appInput",
    "params": "HostComputerAppInputParams",
    "requires": "host.computer",
    "result": "HostComputerAppInputResult"
  },
  {
    "method": "host/computer/cursorPrepare",
    "params": "HostComputerCursorPrepareParams",
    "requires": "host.computer",
    "result": "HostComputerCursorPrepareResult"
  },
  {
    "method": "host/computer/permissions",
    "params": "HostComputerPermissionsParams",
    "requires": "host.computer",
    "result": "HostComputerPermissionsResult"
  },
  {
    "method": "host/computer/processFate",
    "params": "HostComputerProcessFateParams",
    "requires": "host.computer",
    "result": "HostComputerProcessFateResult"
  },
  {
    "method": "host/computer/revokeScopes",
    "params": "HostComputerRevokeScopesParams",
    "requires": "host.computer",
    "result": "HostComputerRevokeScopesResult"
  },
  {
    "method": "host/computer/command",
    "params": "HostComputerCommandParams",
    "requires": "host.computer",
    "result": "HostComputerCommandResult"
  },
  {
    "method": "host/visualize/command",
    "params": "HostVisualizeCommandParams",
    "requires": "host.visualize",
    "result": "Option<JsonValue>"
  },
  {
    "method": "host/systemProxy/resolve",
    "params": "HostSystemProxyResolveParams",
    "requires": "host.systemProxy",
    "result": "HostSystemProxyResolveResponse"
  },
  {
    "method": "host/notification/status",
    "params": "HostNotificationStatusParams",
    "requires": "host.notifications",
    "result": "HostNotificationStatus"
  },
  {
    "method": "host/update/command",
    "params": "HostUpdateCommandParams",
    "requires": "host.updater",
    "result": "JsonValue"
  },
  {
    "method": "host/capture/fileSnapshot",
    "params": "HostFileSnapshotParams",
    "requires": "host.files",
    "result": "HostFileSnapshot"
  },
  {
    "method": "host/files/trashItem",
    "params": "HostFilesTrashItemParams",
    "requires": "host.files",
    "result": "JsonValue"
  },
  {
    "method": "host/window/open",
    "params": "HostWindowOpenParams",
    "requires": "host.windows",
    "result": "HostWindowOpenResult"
  },
  {
    "method": "host/window/close",
    "params": "HostWindowCloseParams",
    "requires": "host.windows",
    "result": "crate::v2::feed::EmptyResult"
  },
  {
    "method": "host/window/focus",
    "params": "HostWindowFocusParams",
    "requires": "host.windows",
    "result": "crate::v2::feed::EmptyResult"
  },
  {
    "method": "model/proxy/execute",
    "params": "ModelProxyExecuteParams",
    "requires": "modelProxy",
    "result": "ModelProxyResult"
  }
] as const;
