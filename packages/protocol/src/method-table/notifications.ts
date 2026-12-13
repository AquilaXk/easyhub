// Generated from the Rust crates easyhub-protocol and easyhub-app-protocol
// (cargo test -p easyhub-app-protocol with EASYHUB_UPDATE_PROTOCOL_GOLDEN=1). Do not edit.

export const clientNotifications = [
  {
    "delivery": null,
    "method": "initialized",
    "params": "()"
  },
  {
    "delivery": null,
    "method": "terminal/input",
    "params": "TerminalInputParams"
  },
  {
    "delivery": null,
    "method": "terminal/resize",
    "params": "TerminalResizeParams"
  },
  {
    "delivery": null,
    "method": "process/input",
    "params": "ProcessInputParams"
  },
  {
    "delivery": null,
    "method": "client/activity",
    "params": "ClientActivityParams"
  },
  {
    "delivery": null,
    "method": "client/draftRoute",
    "params": "ClientDraftRouteParams"
  },
  {
    "delivery": null,
    "method": "client/perfLog",
    "params": "ClientPerfLogParams"
  },
  {
    "delivery": null,
    "method": "host/power",
    "params": "HostPowerParams"
  },
  {
    "delivery": null,
    "method": "host/update/report",
    "params": "HostUpdateReportParams"
  },
  {
    "delivery": null,
    "method": "host/browser/surface",
    "params": "HostBrowserSurfaceParams"
  },
  {
    "delivery": null,
    "method": "host/screen/displaysChanged",
    "params": "ScreenDisplaysParams"
  },
  {
    "delivery": null,
    "method": "host/screen/indicator/stop",
    "params": "ScreenIndicatorStopParams"
  },
  {
    "delivery": null,
    "method": "host/browser/page",
    "params": "HostBrowserPageParams"
  },
  {
    "delivery": null,
    "method": "host/browser/frame",
    "params": "HostBrowserFrameParams"
  },
  {
    "delivery": null,
    "method": "host/browser/events",
    "params": "HostBrowserEventsParams"
  },
  {
    "delivery": null,
    "method": "host/browser/page/facts",
    "params": "HostBrowserPageFactsParams"
  },
  {
    "delivery": null,
    "method": "host/browser/userInput",
    "params": "HostBrowserUserInputParams"
  },
  {
    "delivery": null,
    "method": "browser/streamAck",
    "params": "BrowserStreamAckParams"
  },
  {
    "delivery": null,
    "method": "host/notification/clicked",
    "params": "HostNotificationClickedParams"
  },
  {
    "delivery": null,
    "method": "host/window/closed",
    "params": "HostWindowClosedParams"
  },
  {
    "delivery": null,
    "method": "computer/pointerReleased",
    "params": "ComputerPointerReleasedParams"
  },
  {
    "delivery": null,
    "method": "host/computer/scopeReport",
    "params": "HostComputerScopeReportParams"
  },
  {
    "delivery": null,
    "method": "model/proxy/event",
    "params": "ModelProxyEventParams"
  },
  {
    "delivery": null,
    "method": "model/proxy/heartbeat",
    "params": "ModelProxyHeartbeatParams"
  },
  {
    "delivery": null,
    "method": "modelProxy/cancel",
    "params": "ModelProxyRunCancelParams"
  },
  {
    "delivery": null,
    "method": "ui/newTab/created",
    "params": "UiNewTabCreatedParams"
  },
  {
    "delivery": null,
    "method": "ui/terminalRun/claimed",
    "params": "UiTerminalRunClaimedParams"
  },
  {
    "delivery": null,
    "method": "ui/screenSessions/changed",
    "params": "UiScreenSessionsChangedParams"
  },
  {
    "delivery": null,
    "method": "remote/connectionTimeline",
    "params": "RemoteConnectionTimelineParams"
  },
  {
    "delivery": null,
    "method": "setup/declined",
    "params": "SetupDeclinedParams"
  }
] as const;

export const serverNotifications = [
  {
    "delivery": "thread",
    "method": "thread/snapshot",
    "params": "ThreadSnapshotParams"
  },
  {
    "delivery": "thread",
    "method": "thread/closed",
    "params": "ThreadIdParams"
  },
  {
    "delivery": "thread",
    "method": "thread/status/changed",
    "params": "ThreadStatusChangedParams"
  },
  {
    "delivery": "thread",
    "method": "thread/stage/updated",
    "params": "ThreadStageUpdatedParams"
  },
  {
    "delivery": "thread",
    "method": "thread/name/updated",
    "params": "ThreadNameUpdatedParams"
  },
  {
    "delivery": "thread",
    "method": "thread/tokenUsage/updated",
    "params": "TokenUsageUpdatedParams"
  },
  {
    "delivery": "thread",
    "method": "thread/goal/updated",
    "params": "ThreadValueParams"
  },
  {
    "delivery": "thread",
    "method": "thread/goal/cleared",
    "params": "ThreadIdParams"
  },
  {
    "delivery": "thread",
    "method": "thread/queue/changed",
    "params": "ThreadQueueChangedParams"
  },
  {
    "delivery": "thread",
    "method": "turn/started",
    "params": "TurnNotificationParams"
  },
  {
    "delivery": "thread",
    "method": "turn/completed",
    "params": "TurnNotificationParams"
  },
  {
    "delivery": "thread",
    "method": "thread/notification",
    "params": "ThreadNotificationParams"
  },
  {
    "delivery": "thread",
    "method": "thread/modelRequest/updated",
    "params": "ModelRequestUpdatedParams"
  },
  {
    "delivery": "thread",
    "method": "thread/toolBatch/updated",
    "params": "ToolBatchUpdatedParams"
  },
  {
    "delivery": "thread",
    "method": "item/started",
    "params": "ItemNotificationParams"
  },
  {
    "delivery": "thread",
    "method": "item/completed",
    "params": "ItemNotificationParams"
  },
  {
    "delivery": "thread",
    "method": "item/agentMessage/delta",
    "params": "ItemDeltaParams"
  },
  {
    "delivery": "thread",
    "method": "item/reasoning/textDelta",
    "params": "ItemDeltaParams"
  },
  {
    "delivery": "thread",
    "method": "item/reasoning/summaryTextDelta",
    "params": "ItemDeltaParams"
  },
  {
    "delivery": "thread",
    "method": "thread/historyReset",
    "params": "ThreadHistoryResetParams"
  },
  {
    "delivery": "thread",
    "method": "thread/transcript/changed",
    "params": "ThreadTranscriptChangedParams"
  },
  {
    "delivery": "thread",
    "method": "thread/window/changed",
    "params": "ThreadWindowChangedParams"
  },
  {
    "delivery": "thread",
    "method": "thread/frame",
    "params": "ThreadFrameParams"
  },
  {
    "delivery": "thread",
    "method": "thread/runtime/updated",
    "params": "ThreadSectionParams<ThreadRuntime>"
  },
  {
    "delivery": "thread",
    "method": "thread/route/updated",
    "params": "ThreadSectionParams<ThreadRoute>"
  },
  {
    "delivery": "thread",
    "method": "thread/context/updated",
    "params": "ThreadSectionParams<ThreadContext>"
  },
  {
    "delivery": "thread",
    "method": "thread/todo/updated",
    "params": "ThreadSectionParams<Option<JsonValue>>"
  },
  {
    "delivery": "thread",
    "method": "thread/quotaResume/updated",
    "params": "ThreadSectionParams<Option<QuotaResume>>"
  },
  {
    "delivery": "thread",
    "method": "thread/agents/updated",
    "params": "ThreadSectionParams<ThreadAgents>"
  },
  {
    "delivery": "thread",
    "method": "thread/shellJobs/updated",
    "params": "ThreadSectionParams<JsonValue>"
  },
  {
    "delivery": "thread",
    "method": "thread/workflow/updated",
    "params": "ThreadSectionParams<ThreadWorkflow>"
  },
  {
    "delivery": "thread",
    "method": "thread/workspace/updated",
    "params": "ThreadSectionParams<Option<JsonValue>>"
  },
  {
    "delivery": "thread",
    "method": "thread/approvals/updated",
    "params": "ThreadSectionParams<ThreadApprovals>"
  },
  {
    "delivery": "thread",
    "method": "thread/promptRestore",
    "params": "ThreadSectionParams<Option<PromptRestore>>"
  },
  {
    "delivery": "thread",
    "method": "thread/providerAccount/changed",
    "params": "ThreadSectionParams<Option<ProviderAccountChange>>"
  },
  {
    "delivery": "thread",
    "method": "thread/promptHistory/updated",
    "params": "ThreadSectionParams<PromptHistoryChange>"
  },
  {
    "delivery": "thread",
    "method": "thread/remote/updated",
    "params": "ThreadSectionParams<bool>"
  },
  {
    "delivery": "thread",
    "method": "thread/setupUiRequest/updated",
    "params": "ThreadSectionParams<Option<SetupUiRequest>>"
  },
  {
    "delivery": "thread",
    "method": "thread/roomView/updated",
    "params": "ThreadSectionParams<Option<ThreadRoomView>>"
  },
  {
    "delivery": "connection",
    "method": "error",
    "params": "ErrorNotificationParams"
  },
  {
    "delivery": "connection",
    "method": "serverRequest/resolved",
    "params": "ServerRequestResolvedParams"
  },
  {
    "delivery": "connection",
    "method": "host/notification/show",
    "params": "HostNotificationShowParams"
  },
  {
    "delivery": "connection",
    "method": "host/notification/close",
    "params": "HostNotificationCloseParams"
  },
  {
    "delivery": "connection",
    "method": "host/browser/viewFrames",
    "params": "HostBrowserViewFramesParams"
  },
  {
    "delivery": "connection",
    "method": "host/browser/lease/release",
    "params": "HostBrowserLeaseReleaseParams"
  },
  {
    "delivery": "connection",
    "method": "browser/webrtcSignal",
    "params": "BrowserWebrtcSignalParams"
  },
  {
    "delivery": "connection",
    "method": "browser/frame",
    "params": "BrowserFrameParams"
  },
  {
    "delivery": "connection",
    "method": "visualize/changed",
    "params": "VisualizeChangedParams"
  },
  {
    "delivery": "connection",
    "method": "modelProxy/run/event",
    "params": "ModelProxyRunEventParams"
  },
  {
    "delivery": "connection",
    "method": "model/proxy/cancel",
    "params": "ModelProxyCancelParams"
  },
  {
    "delivery": "connection",
    "method": "model/proxy/tail",
    "params": "ModelProxyTailParams"
  },
  {
    "delivery": "connection",
    "method": "connections/ssh/askpass",
    "params": "SshAskpass"
  },
  {
    "delivery": "connection",
    "method": "connections/ssh/progress",
    "params": "SshProgress"
  },
  {
    "delivery": "connection",
    "method": "connections/ssh/cleanupProgress",
    "params": "SshCleanupProgressParams"
  },
  {
    "delivery": "connection",
    "method": "connections/ssh/serverLoginUpdated",
    "params": "SshServerLoginUpdatedParams"
  },
  {
    "delivery": "connection",
    "method": "connections/notice",
    "params": "ConnectionsNoticeParams"
  },
  {
    "delivery": "connection",
    "method": "connections/signIn",
    "params": "ConnectionsSignInParams"
  },
  {
    "delivery": "connection",
    "method": "setup/hostRequest",
    "params": "SetupHostRequestParams"
  },
  {
    "delivery": "app",
    "method": "app/snapshot",
    "params": "AppSnapshotParams"
  },
  {
    "delivery": "app",
    "method": "thread/started",
    "params": "ThreadStartedParams"
  },
  {
    "delivery": "app",
    "method": "thread/summary/updated",
    "params": "ThreadSummaryUpdatedParams"
  },
  {
    "delivery": "app",
    "method": "thread/deleted",
    "params": "ThreadIdParams"
  },
  {
    "delivery": "app",
    "method": "thread/archived",
    "params": "ThreadIdParams"
  },
  {
    "delivery": "app",
    "method": "thread/unarchived",
    "params": "ThreadIdParams"
  },
  {
    "delivery": "app",
    "method": "warning",
    "params": "WarningParams"
  },
  {
    "delivery": "app",
    "method": "configWarning",
    "params": "WarningParams"
  },
  {
    "delivery": "app",
    "method": "ui/openRequested",
    "params": "UiOpenRequestedParams"
  },
  {
    "delivery": "app",
    "method": "ui/settings/changed",
    "params": "UiSettingsChangedParams"
  },
  {
    "delivery": "app",
    "method": "ui/providerModels/changed",
    "params": "UiProviderModelsChangedParams"
  },
  {
    "delivery": "app",
    "method": "ui/relayPayloadRefused",
    "params": "UiRelayPayloadRefusedParams"
  },
  {
    "delivery": "app",
    "method": "import/progress/updated",
    "params": "crate::v2::import_progress::ImportProgressUpdatedParams"
  },
  {
    "delivery": "app",
    "method": "desktopPet/state/changed",
    "params": "crate::v2::desktop_pet::DesktopPetStateChangedParams"
  },
  {
    "delivery": "app",
    "method": "remote/pointer",
    "params": "RemotePointerParams"
  },
  {
    "delivery": "app",
    "method": "core/drain",
    "params": "CoreDrainParams"
  },
  {
    "delivery": "app",
    "method": "config/updated",
    "params": "SectionUpdate"
  },
  {
    "delivery": "app",
    "method": "project/updated",
    "params": "SectionUpdate"
  },
  {
    "delivery": "app",
    "method": "agent/pool/updated",
    "params": "SectionUpdate"
  },
  {
    "delivery": "app",
    "method": "agent/list/updated",
    "params": "SectionUpdate"
  },
  {
    "delivery": "app",
    "method": "agent/botOrder/updated",
    "params": "SectionUpdate"
  },
  {
    "delivery": "app",
    "method": "model/presets/updated",
    "params": "SectionUpdate"
  },
  {
    "delivery": "app",
    "method": "model/catalog/updated",
    "params": "SectionUpdate"
  },
  {
    "delivery": "app",
    "method": "workflow/list/updated",
    "params": "SectionUpdate"
  },
  {
    "delivery": "app",
    "method": "webSearch/updated",
    "params": "SectionUpdate"
  },
  {
    "delivery": "app",
    "method": "toolModules/updated",
    "params": "SectionUpdate"
  },
  {
    "delivery": "app",
    "method": "account/updated",
    "params": "SectionUpdate"
  },
  {
    "delivery": "app",
    "method": "usage/updated",
    "params": "SectionUpdate"
  },
  {
    "delivery": "app",
    "method": "shellJobs/host/updated",
    "params": "SectionUpdate"
  },
  {
    "delivery": "app",
    "method": "terminal/activity/updated",
    "params": "SectionUpdate"
  },
  {
    "delivery": "app",
    "method": "terminal/tabs/updated",
    "params": "SectionUpdate"
  },
  {
    "delivery": "app",
    "method": "remote/state/updated",
    "params": "SectionUpdate"
  },
  {
    "delivery": "app",
    "method": "notice/updated",
    "params": "SectionUpdate"
  },
  {
    "delivery": "app",
    "method": "update/status/updated",
    "params": "SectionUpdate"
  },
  {
    "delivery": "app",
    "method": "host/state/updated",
    "params": "SectionUpdate"
  },
  {
    "delivery": "app",
    "method": "computer/updated",
    "params": "SectionUpdate"
  },
  {
    "delivery": "app",
    "method": "approval/inbox/updated",
    "params": "SectionUpdate"
  },
  {
    "delivery": "app",
    "method": "core/state/updated",
    "params": "SectionUpdate"
  },
  {
    "delivery": "app",
    "method": "core/health/updated",
    "params": "SectionUpdate"
  },
  {
    "delivery": "app",
    "method": "migration/progress",
    "params": "SectionUpdate"
  },
  {
    "delivery": "app",
    "method": "catalog/index/updated",
    "params": "SectionUpdate"
  },
  {
    "delivery": "app",
    "method": "review/diff/updated",
    "params": "SectionUpdate"
  },
  {
    "delivery": "anyScoped",
    "method": "feed/snapshot",
    "params": "FeedSnapshotParams"
  },
  {
    "delivery": {
      "scoped": "fs"
    },
    "method": "fs/changed",
    "params": "FsChangedParams"
  },
  {
    "delivery": {
      "scoped": "search"
    },
    "method": "search/updated",
    "params": "SearchUpdatedParams"
  },
  {
    "delivery": {
      "scoped": "search"
    },
    "method": "search/completed",
    "params": "SearchCompletedParams"
  },
  {
    "delivery": {
      "scoped": "process"
    },
    "method": "process/outputDelta",
    "params": "ProcessOutputDeltaParams"
  },
  {
    "delivery": {
      "scoped": "process"
    },
    "method": "process/exited",
    "params": "ProcessExitedParams"
  },
  {
    "delivery": {
      "scoped": "login"
    },
    "method": "login/updated",
    "params": "LoginUpdatedParams"
  },
  {
    "delivery": {
      "scoped": "git"
    },
    "method": "git/status/updated",
    "params": "SectionUpdate"
  },
  {
    "delivery": {
      "scoped": "lsp"
    },
    "method": "lsp/status/updated",
    "params": "SectionUpdate"
  },
  {
    "delivery": {
      "scoped": "lsp"
    },
    "method": "lsp/diagnostics/updated",
    "params": "SectionUpdate"
  },
  {
    "delivery": {
      "scoped": "media"
    },
    "method": "media/job/updated",
    "params": "SectionUpdate"
  },
  {
    "delivery": {
      "scoped": "ports"
    },
    "method": "system/ports/updated",
    "params": "SectionUpdate"
  },
  {
    "delivery": {
      "scoped": "connections"
    },
    "method": "connections/updated",
    "params": "SectionUpdate"
  }
] as const;
