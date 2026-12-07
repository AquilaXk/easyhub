//! Fail-closed JSON-RPC method and notification authorization against semantic [`DaemonPermission`]s.
//!
//! Every method in `CLIENT_METHODS` and every notification in `CLIENT_NOTIFICATIONS` is explicitly
//! classified into one of the nine additive [`DaemonPermission`] domains (or handshake/unsubscribe).
//! Any unknown or unmapped method fails closed with [`MethodPermission::Deny`].

use easyhub_protocol::DaemonPermission;
use easyhub_protocol::PermissionSet;
use serde_json::Value;

/// Authorization requirement for a single JSON-RPC request or notification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MethodPermission {
    /// Connection handshake (`initialize`, `initialized`), allowed before/during session setup.
    Handshake,
    /// Releasing this connection's own subscription (`feed/unsubscribe`, `thread/unsubscribe`).
    AlwaysAllowed,
    /// Requires a specific additive [`DaemonPermission`].
    Require(DaemonPermission),
    /// Unknown or unclassified method: always refused (fail-closed), even for `PermissionSet::ALL`.
    Deny,
}

/// Evaluates whether `granted` satisfies `requirement` (fail-closed on [`MethodPermission::Deny`]).
#[inline]
pub const fn is_authorized(granted: PermissionSet, requirement: MethodPermission) -> bool {
    match requirement {
        MethodPermission::Handshake | MethodPermission::AlwaysAllowed => true,
        MethodPermission::Require(permission) => granted.contains(permission),
        MethodPermission::Deny => false,
    }
}

fn is_daemon_feed_id(feed_id: &str) -> bool {
    feed_id == "app" || feed_id.starts_with("login:")
}

/// Returns the fail-closed permission required to answer a server-to-client request `method`.
pub fn required_server_request_response_permission(method: &str) -> MethodPermission {
    match method {
        "item/tool/requestApproval" | "item/tool/requestUserInput" | "item/permissions/requestApproval" => {
            MethodPermission::Require(DaemonPermission::WorkspaceWrite)
        }
        "item/browser/requestApproval" | "item/computer/requestApproval" => MethodPermission::Require(DaemonPermission::HubExecute),
        "host/browser/command"
        | "host/browser/liveControl"
        | "host/browser/pages/resolve"
        | "host/browser/pages/list"
        | "host/browser/pages/close"
        | "host/browser/pages/surface"
        | "host/browser/page/navigate"
        | "host/browser/page/stop"
        | "host/browser/page/eval"
        | "host/browser/page/read"
        | "host/browser/page/renderCheckpoint"
        | "host/browser/page/domQuiet"
        | "host/browser/page/dialog/answer"
        | "host/browser/page/sync"
        | "host/browser/snapshot"
        | "host/browser/revision"
        | "host/browser/ref/call"
        | "host/browser/ref/mint"
        | "host/browser/input/batch"
        | "host/browser/screenshot"
        | "host/browser/cdp/send"
        | "host/browser/cookies"
        | "host/browser/storage"
        | "host/browser/initScripts"
        | "host/browser/intercept"
        | "host/browser/performance"
        | "host/browser/emulation"
        | "host/browser/downloads"
        | "host/browser/upload"
        | "host/browser/upload/receiver"
        | "host/browser/signIn"
        | "host/browser/credentials/fill"
        | "host/browser/turn"
        | "host/screen/indicator"
        | "host/computer/capture"
        | "host/computer/displays"
        | "host/computer/foregroundLease"
        | "host/computer/internalWindows"
        | "host/computer/pointerFeedback"
        | "host/computer/pixels"
        | "host/computer/appWindows"
        | "host/computer/appInput"
        | "host/computer/cursorPrepare"
        | "host/computer/permissions"
        | "host/computer/processFate"
        | "host/computer/revokeScopes"
        | "host/computer/command"
        | "host/visualize/command"
        | "host/systemProxy/resolve"
        | "host/notification/status"
        | "host/update/command"
        | "host/capture/fileSnapshot"
        | "host/files/trashItem"
        | "host/window/open"
        | "host/window/close"
        | "host/window/focus"
        | "model/proxy/execute" => MethodPermission::Require(DaemonPermission::DaemonManage),
        _ => MethodPermission::Deny,
    }
}

/// Returns the fail-closed permission required to invoke client JSON-RPC request `method`.
pub fn required_method_permission(method: &str, params: Option<&Value>) -> MethodPermission {
    if method == "initialize" {
        return MethodPermission::Handshake;
    }
    let Some((namespace, action)) = method.split_once('/') else {
        return MethodPermission::Deny;
    };
    match namespace {
        "app" => match action {
            "subscribe" => MethodPermission::Require(DaemonPermission::DaemonRead),
            _ => MethodPermission::Deny,
        },
        "feed" => match action {
            "unsubscribe" => MethodPermission::AlwaysAllowed,
            "heads" => {
                let all_workspace = params
                    .and_then(|p| p.get("feedIds"))
                    .and_then(Value::as_array)
                    .is_some_and(|ids| !ids.is_empty() && ids.iter().all(|v| v.as_str().is_some_and(|id| !id.is_empty() && !is_daemon_feed_id(id))));
                if all_workspace { MethodPermission::Require(DaemonPermission::WorkspaceRead) } else { MethodPermission::Require(DaemonPermission::DaemonRead) }
            }
            "subscribe" => {
                // Fail-closed: only explicit daemon feeds (`app`, `login:*`) use `daemon.read`;
                // bare thread feeds (`sess_*`) and scoped workspace/terminal/process/lsp/fs/search/git/media feeds require `workspace.read`.
                let feed_id = params.and_then(|p| p.get("feedId")).and_then(Value::as_str).unwrap_or("");
                if is_daemon_feed_id(feed_id) {
                    MethodPermission::Require(DaemonPermission::DaemonRead)
                } else {
                    MethodPermission::Require(DaemonPermission::WorkspaceRead)
                }
            }
            _ => MethodPermission::Deny,
        },
        "op" => match action {
            "status" => {
                let scope = params.and_then(|p| p.get("scope")).and_then(Value::as_str).unwrap_or("");
                if scope.starts_with("thread:") || matches!(scope, "project" | "media" | "terminal" | "git" | "room" | "thread") {
                    MethodPermission::Require(DaemonPermission::WorkspaceRead)
                } else {
                    MethodPermission::Require(DaemonPermission::DaemonRead)
                }
            }
            _ => MethodPermission::Deny,
        },
        "blob" => match action {
            "read" => MethodPermission::Require(DaemonPermission::WorkspaceRead),
            "put" => MethodPermission::Require(DaemonPermission::WorkspaceWrite),
            _ => MethodPermission::Deny,
        },
        "model" => match action {
            "list" => MethodPermission::Require(DaemonPermission::DaemonRead),
            _ => MethodPermission::Deny,
        },
        "statusline" => match action {
            "read" => MethodPermission::Require(DaemonPermission::DaemonRead),
            _ => MethodPermission::Deny,
        },
        "tools" => match action {
            "toolsStatus" => MethodPermission::Require(DaemonPermission::DaemonRead),
            _ => MethodPermission::Deny,
        },
        "usage" => match action {
            "getUsageDashboard" | "getUsageRequests" | "getUsageStats" => MethodPermission::Require(DaemonPermission::DaemonRead),
            _ => MethodPermission::Deny,
        },
        "diagnostics" => match action {
            "runDoctor" => MethodPermission::Require(DaemonPermission::DaemonRead),
            _ => MethodPermission::Deny,
        },
        "tidy" => match action {
            "getTidyEngineStatus" | "getTidyInstallStatus" => MethodPermission::Require(DaemonPermission::DaemonRead),
            _ => MethodPermission::Deny,
        },
        "system" => match action {
            "ports/subscribe" | "ports/unsubscribe" => MethodPermission::Require(DaemonPermission::DaemonRead),
            _ => MethodPermission::Deny,
        },
        "notify" => match action {
            "state" => MethodPermission::Require(DaemonPermission::DaemonRead),
            "test" => MethodPermission::Require(DaemonPermission::DaemonManage),
            _ => MethodPermission::Deny,
        },
        "feedback" => match action {
            "upload" => MethodPermission::Require(DaemonPermission::DaemonManage),
            _ => MethodPermission::Deny,
        },
        "approval" => match action {
            "provideSecret" => MethodPermission::Require(DaemonPermission::DaemonManage),
            _ => MethodPermission::Deny,
        },
        "route" | "fast" => match action {
            "set" => MethodPermission::Require(DaemonPermission::WorkspaceWrite),
            _ => MethodPermission::Deny,
        },
        "account" => account_permission(action),
        "agent" => agent_permission(action),
        "browser" => browser_permission(action),
        "channel" => channel_permission(action),
        "computer" => computer_permission(action),
        "config" => config_permission(action),
        "connections" => connections_permission(action),
        "connector" => match action {
            "listConnectorTools" => MethodPermission::Require(DaemonPermission::DaemonRead),
            "addConnectorAccount" => MethodPermission::Require(DaemonPermission::DaemonManage),
            _ => MethodPermission::Deny,
        },
        "desktop" => desktop_permission(action),
        "desktopPet" => match action {
            "placement/resolve" | "state/read" => MethodPermission::Require(DaemonPermission::DaemonRead),
            "state/write" => MethodPermission::Require(DaemonPermission::DaemonManage),
            _ => MethodPermission::Deny,
        },
        "dev" => match action {
            "computer/run" => MethodPermission::Require(DaemonPermission::HubExecute),
            _ => MethodPermission::Deny,
        },
        "document" => match action {
            "libreOfficeStatus" => MethodPermission::Require(DaemonPermission::DaemonRead),
            "preview" | "previewPages" => MethodPermission::Require(DaemonPermission::WorkspaceRead),
            "installLibreOffice" => MethodPermission::Require(DaemonPermission::DaemonManage),
            _ => MethodPermission::Deny,
        },
        "fs" => match action {
            "watch" | "unwatch" => MethodPermission::Require(DaemonPermission::WorkspaceRead),
            _ => MethodPermission::Deny,
        },
        "git" => git_permission(action),
        "github" => github_permission(action),
        "host" => match action {
            "claim" | "humanOnly/begin" | "humanOnly/end" | "remoteTarget/set" | "state/set" => MethodPermission::Require(DaemonPermission::DaemonManage),
            _ => MethodPermission::Deny,
        },
        "import" => match action {
            "getConversationImportJobs" | "listImportableConversations" => MethodPermission::Require(DaemonPermission::DaemonRead),
            "cancelConversationImport" | "registerConversationImportFile" | "startConversationImport" => {
                MethodPermission::Require(DaemonPermission::DaemonManage)
            }
            _ => MethodPermission::Deny,
        },
        "instructions" => match action {
            "getInstructionFile" | "listInstructionFiles" => MethodPermission::Require(DaemonPermission::DaemonRead),
            "resetInstructionFile" | "saveInstructionFile" | "setInstructionFiles" => MethodPermission::Require(DaemonPermission::DaemonManage),
            _ => MethodPermission::Deny,
        },
        "localProvider" => local_provider_permission(action),
        "lsp" => match action {
            "document" | "request" | "subscribe" | "unsubscribe" => MethodPermission::Require(DaemonPermission::WorkspaceRead),
            _ => MethodPermission::Deny,
        },
        "mcp" => mcp_permission(action),
        "media" => media_permission(action),
        "memory" => match action {
            "recall" => MethodPermission::Require(DaemonPermission::DaemonRead),
            "memoryControl" => MethodPermission::Require(DaemonPermission::DaemonManage),
            _ => MethodPermission::Deny,
        },
        "migrate" => match action {
            "profile/status" => MethodPermission::Require(DaemonPermission::DaemonRead),
            "profile/adopt" => MethodPermission::Require(DaemonPermission::DaemonManage),
            _ => MethodPermission::Deny,
        },
        "modelProxy" => match action {
            "run" => MethodPermission::Require(DaemonPermission::DaemonManage),
            _ => MethodPermission::Deny,
        },
        "pcAccess" => match action {
            "readiness" => MethodPermission::Require(DaemonPermission::DaemonRead),
            "approve" => MethodPermission::Require(DaemonPermission::AccessManage),
            _ => MethodPermission::Deny,
        },
        "plugins" => match action {
            "pluginsStatus" => MethodPermission::Require(DaemonPermission::DaemonRead),
            "addPlugin" | "reloadPlugins" | "removePlugin" | "setPluginEnabled" | "updatePlugin" => MethodPermission::Require(DaemonPermission::DaemonManage),
            _ => MethodPermission::Deny,
        },
        "process" => match action {
            "spawn" | "kill" | "resizePty" | "writeStdin" => MethodPermission::Require(DaemonPermission::HubExecute),
            _ => MethodPermission::Deny,
        },
        "project" => project_permission(action),
        "projectFs" => project_fs_permission(action, params),
        "remoteAccess" => remote_access_permission(action),
        "remoteHosts" => match action {
            "list" | "presence" => MethodPermission::Require(DaemonPermission::DaemonRead),
            "forget" | "redeemCode" | "rename" | "touch" => MethodPermission::Require(DaemonPermission::TunnelManage),
            _ => MethodPermission::Deny,
        },
        "review" => match action {
            "diff/get" => MethodPermission::Require(DaemonPermission::WorkspaceRead),
            _ => MethodPermission::Deny,
        },
        "room" => match action {
            "continue" | "create" | "leave" | "remove" | "reset" | "send" | "update" => MethodPermission::Require(DaemonPermission::WorkspaceWrite),
            _ => MethodPermission::Deny,
        },
        "search" => match action {
            "start" | "stop" | "update" => MethodPermission::Require(DaemonPermission::WorkspaceRead),
            _ => MethodPermission::Deny,
        },
        "skills" => match action {
            "getDisabledSkills" | "skillContent" | "skillsStatus" => MethodPermission::Require(DaemonPermission::DaemonRead),
            "addSkill" | "reloadSkills" | "removeSkill" | "saveSkill" | "setDisabledSkills" | "setSkillEnabled" => {
                MethodPermission::Require(DaemonPermission::DaemonManage)
            }
            _ => MethodPermission::Deny,
        },
        "takeover" => match action {
            "state" => MethodPermission::Require(DaemonPermission::DaemonRead),
            "ready" => MethodPermission::Require(DaemonPermission::DaemonManage),
            _ => MethodPermission::Deny,
        },
        "terminal" => match action {
            "attach" | "profiles" | "focus" | "pause" | "resume" => MethodPermission::Require(DaemonPermission::WorkspaceRead),
            "ensure" | "dispose" => MethodPermission::Require(DaemonPermission::HubExecute),
            _ => MethodPermission::Deny,
        },
        "test" => match action {
            "browserEngine/run" => MethodPermission::Require(DaemonPermission::HubExecute),
            _ => MethodPermission::Deny,
        },
        "thread" => thread_permission(action),
        "transfer" => transfer_permission(action),
        "turn" => match action {
            "interrupt" | "retryFailed" | "start" | "steer" | "takeover" => MethodPermission::Require(DaemonPermission::WorkspaceWrite),
            _ => MethodPermission::Deny,
        },
        "ui" => match action {
            "providerModels/announce" | "settings/announce" => MethodPermission::Require(DaemonPermission::DaemonManage),
            _ => MethodPermission::Deny,
        },
        "update" => match action {
            "checkForUpdate" | "getUpdateStatus" => MethodPermission::Require(DaemonPermission::DaemonRead),
            "desktop/command" | "runUpdateNow" => MethodPermission::Require(DaemonPermission::DaemonManage),
            _ => MethodPermission::Deny,
        },
        "visualize" => match action {
            "command" => MethodPermission::Require(DaemonPermission::WorkspaceWrite),
            _ => MethodPermission::Deny,
        },
        "voice" => match action {
            "getVoiceStatus" => MethodPermission::Require(DaemonPermission::DaemonRead),
            "prepareTranscription" | "toggleVoice" | "transcribeAudio" => MethodPermission::Require(DaemonPermission::DaemonManage),
            _ => MethodPermission::Deny,
        },
        _ => MethodPermission::Deny,
    }
}

/// Returns the fail-closed permission required to send client JSON-RPC notification `method`.
pub fn required_notification_permission(method: &str) -> MethodPermission {
    match method {
        "initialized" => MethodPermission::Handshake,
        "terminal/input" | "terminal/resize" | "process/input" | "browser/streamAck" | "computer/pointerReleased" => {
            MethodPermission::Require(DaemonPermission::HubExecute)
        }
        "host/power"
        | "host/update/report"
        | "host/browser/surface"
        | "host/screen/displaysChanged"
        | "host/screen/indicator/stop"
        | "host/browser/page"
        | "host/browser/frame"
        | "host/browser/events"
        | "host/browser/page/facts"
        | "host/browser/userInput"
        | "host/notification/clicked"
        | "host/window/closed"
        | "host/computer/scopeReport"
        | "model/proxy/event"
        | "model/proxy/heartbeat"
        | "modelProxy/cancel" => MethodPermission::Require(DaemonPermission::DaemonManage),
        "client/activity"
        | "client/draftRoute"
        | "client/perfLog"
        | "ui/newTab/created"
        | "ui/terminalRun/claimed"
        | "ui/screenSessions/changed"
        | "remote/connectionTimeline"
        | "setup/declined" => MethodPermission::Require(DaemonPermission::DaemonRead),
        _ => MethodPermission::Deny,
    }
}

fn account_permission(action: &str) -> MethodPermission {
    match action {
        "checkCustomProviderKeyEnv" | "discoverCustomProviderModels" | "getOAuthProviderLoginStatus" | "getQuotaHistory" | "listWebSearchModels" => {
            MethodPermission::Require(DaemonPermission::DaemonRead)
        }
        "authenticateProvider"
        | "beginOAuthProviderLogin"
        | "cancelOAuthProviderLogin"
        | "completeOAuthProviderLogin"
        | "consumeCodexRateLimitResetCredit"
        | "forgetProviderAuth"
        | "loginOAuthProvider"
        | "refreshProviderSetup"
        | "removeCustomProvider"
        | "saveCustomProvider"
        | "saveCustomProviderKey"
        | "saveOpenAIUsageSessionKey"
        | "saveProviderApiKey"
        | "testCustomProvider"
        | "updateCustomProviderModel"
        | "updateProviderAccounts" => MethodPermission::Require(DaemonPermission::DaemonManage),
        _ => MethodPermission::Deny,
    }
}

fn agent_permission(action: &str) -> MethodPermission {
    match action {
        "agentDefinitionPresence"
        | "archivedAgentIdentities"
        | "getAgentAlwaysAllowedTools"
        | "getAgentAvatarImage"
        | "getAgentConnectorTools"
        | "getAgentConnectors"
        | "getAgentDefinition"
        | "getAgentPermissions"
        | "getLeadAgentBody"
        | "getLeadAppearance"
        | "getLeadHomeRoute"
        | "getLeadPersona"
        | "getLeadStatus"
        | "memory/list"
        | "pool/list" => MethodPermission::Require(DaemonPermission::DaemonRead),
        "deleteAgentDefinition"
        | "home/open"
        | "home/reset"
        | "memory/delete"
        | "purgeAgentDefinition"
        | "recordAgentApprovalAudit"
        | "restoreAgentDefinition"
        | "saveAgentDefinition"
        | "saveLeadAgentBody"
        | "saveLeadIdentity"
        | "saveLeadPersona"
        | "setAgentConnectorEnabled"
        | "setAgentConnectorToolPermission"
        | "setAgentConnectors"
        | "setAgentPermission"
        | "setLeadAppearance"
        | "setLeadCreated" => MethodPermission::Require(DaemonPermission::DaemonManage),
        _ => MethodPermission::Deny,
    }
}

fn browser_permission(action: &str) -> MethodPermission {
    match action {
        "bridge/abort" | "bridge/run" | "bridge/turn" | "command" | "screenDisplays" | "stream" | "webrtcSignal" => {
            MethodPermission::Require(DaemonPermission::HubExecute)
        }
        _ => MethodPermission::Deny,
    }
}

fn channel_permission(action: &str) -> MethodPermission {
    match action {
        "getChannelSettings" | "getChannelSetup" | "getChannelWorkerStatus" => MethodPermission::Require(DaemonPermission::DaemonRead),
        "call"
        | "deleteSchedule"
        | "deleteWebhook"
        | "retryRoutineDelivery"
        | "runScheduleNow"
        | "runWebhookNow"
        | "saveSchedule"
        | "saveWebhook"
        | "setScheduleEnabled"
        | "setWebhookConfig"
        | "setWebhookEnabled"
        | "testWebhook" => MethodPermission::Require(DaemonPermission::AutomationManage),
        _ => MethodPermission::Deny,
    }
}

fn computer_permission(action: &str) -> MethodPermission {
    match action {
        "bridge/abort" | "bridge/run" | "userControl" => MethodPermission::Require(DaemonPermission::HubExecute),
        _ => MethodPermission::Deny,
    }
}

fn config_permission(action: &str) -> MethodPermission {
    match action {
        "getAutoClear"
        | "getBotOrder"
        | "getCacheWarmingSettings"
        | "getCompactionSettings"
        | "getConfiguredOrchestrationMode"
        | "getDeveloperSettings"
        | "getHeartbeatSettings"
        | "getNetworkProxy"
        | "getOrchestrationMode"
        | "getOutputStyle"
        | "getProfile"
        | "getReactionSettings"
        | "getRecapSettings"
        | "getSessionTitleSettings"
        | "getSettingsSnapshot"
        | "getSystemShell"
        | "getTheme"
        | "getToolModuleSettings"
        | "getUpdateSettings"
        | "getWorkflowPack"
        | "getWorktreeSettings"
        | "isSetupRequestActive"
        | "listOutputStyles"
        | "read" => MethodPermission::Require(DaemonPermission::DaemonRead),
        "batchWrite"
        | "claimSetupRequest"
        | "completeOnboarding"
        | "completeSetupRequest"
        | "createWorkflow"
        | "deleteWorkflow"
        | "installBuiltinFeature"
        | "saveStarterGuideState"
        | "saveWorkflowPack"
        | "setAiSessionTitles"
        | "setAutoClear"
        | "setAutoEffortBase"
        | "setAutoUpdate"
        | "setBotOrder"
        | "setBuiltinToolEnabled"
        | "setCacheWarmingEnabled"
        | "setCompactionSettings"
        | "setDeveloperOption"
        | "setExtensionScope"
        | "setHeartbeatEnabled"
        | "setHeartbeatInterval"
        | "setMemoryToolsEnabled"
        | "setModelPreferences"
        | "setNetworkProxy"
        | "setProfile"
        | "setReactionsEnabled"
        | "setRecapEnabled"
        | "setSystemShell"
        | "setTheme"
        | "setWebSearchEnabled"
        | "setWebSearchRoute"
        | "setWorktreeSettings"
        | "skipOnboarding"
        | "testNetworkProxy"
        | "value/write" => MethodPermission::Require(DaemonPermission::DaemonManage),
        _ => MethodPermission::Deny,
    }
}

fn connections_permission(action: &str) -> MethodPermission {
    match action {
        "endpoint"
        | "link/get"
        | "ports/list"
        | "restore/get"
        | "restore/progress"
        | "ssh/configHosts"
        | "ssh/diagnosticsLog"
        | "ssh/inspect"
        | "ssh/list"
        | "ssh/serverLog"
        | "ssh/serverLoginStatus"
        | "ssh/serverLogins"
        | "subscribe"
        | "unsubscribe" => MethodPermission::Require(DaemonPermission::DaemonRead),
        "link/requestSignIn"
        | "link/retry"
        | "link/retryNow"
        | "ports/dismiss"
        | "ports/forward"
        | "ports/stop"
        | "restore/set"
        | "ssh/askpassReply"
        | "ssh/cancel"
        | "ssh/cleanup"
        | "ssh/connect"
        | "ssh/diagnosticsCopy"
        | "ssh/forget"
        | "ssh/open"
        | "ssh/openEphemeral"
        | "ssh/rename"
        | "ssh/serverLoginBegin"
        | "ssh/serverLoginCancel"
        | "ssh/serverLoginComplete"
        | "ssh/serverLoginLogout"
        | "ssh/serverLoginRemoveCustom"
        | "ssh/serverLoginSaveKey"
        | "ssh/updateSettings" => MethodPermission::Require(DaemonPermission::TunnelManage),
        _ => MethodPermission::Deny,
    }
}

fn desktop_permission(action: &str) -> MethodPermission {
    match action {
        "attachment/resolve" | "attachment/thumbnail" | "fonts/list" | "link/resolve" | "link/resolvePath" | "modelBootstrap/read" | "workflowConfig/read" => {
            MethodPermission::Require(DaemonPermission::DaemonRead)
        }
        "attachment/stage"
        | "attachment/write"
        | "computer/inputAccess/request"
        | "launchVersion/acknowledge"
        | "launchVersion/record"
        | "localLink/open"
        | "nativeToolCache/gc"
        | "userFile/write" => MethodPermission::Require(DaemonPermission::DaemonManage),
        _ => MethodPermission::Deny,
    }
}

fn git_permission(action: &str) -> MethodPermission {
    match action {
        "branches" | "cliStatus" | "diff" | "globalConfig/read" | "log" | "requestContext" | "show" | "showDiff" | "showFile" | "stashList" | "status"
        | "unwatch" | "watch" => MethodPermission::Require(DaemonPermission::WorkspaceRead),
        "abortOperation" | "amend" | "applyPatch" | "cherryPickCommit" | "commit" | "commitPaths" | "continue" | "createTag" | "deleteBranch" | "deleteTag"
        | "fetch" | "ignore" | "pull" | "push" | "renameBranch" | "resetToCommit" | "revertCommit" | "revertFile" | "stage" | "stash" | "stashApply"
        | "stashDrop" | "stashPop" | "sync" | "undoLastCommit" | "unstage" => MethodPermission::Require(DaemonPermission::WorkspaceWrite),
        "cli/install" => MethodPermission::Require(DaemonPermission::WorkspaceManage),
        "globalConfig/write" => MethodPermission::Require(DaemonPermission::DaemonManage),
        _ => MethodPermission::Deny,
    }
}

fn github_permission(action: &str) -> MethodPermission {
    match action {
        "account" | "login/status" | "pr/defaultBranch" | "pr/diff" | "pr/list" | "pr/view" | "starStatus" | "status" => {
            MethodPermission::Require(DaemonPermission::WorkspaceRead)
        }
        "pr/checkout" | "pr/create" | "pr/merge" | "request" | "star" => MethodPermission::Require(DaemonPermission::WorkspaceWrite),
        "install" | "login/cancel" | "login/openBrowser" | "login/start" | "logout" => MethodPermission::Require(DaemonPermission::DaemonManage),
        _ => MethodPermission::Deny,
    }
}

fn local_provider_permission(action: &str) -> MethodPermission {
    match action {
        "getLocalProviderModelDetails" | "inspectHuggingFaceModel" | "searchLocalProviderModels" => MethodPermission::Require(DaemonPermission::DaemonRead),
        "cancelLocalProviderInstallation"
        | "deleteLocalProviderModel"
        | "discardLocalProviderInstallation"
        | "installLocalProviderModel"
        | "registerHuggingFaceModel"
        | "setLocalProviderContext"
        | "setLocalProviderIdleTtl"
        | "startLocalProviderInstallation"
        | "startLocalProviderModelMaintenance" => MethodPermission::Require(DaemonPermission::DaemonManage),
        _ => MethodPermission::Deny,
    }
}

fn mcp_permission(action: &str) -> MethodPermission {
    match action {
        "getMcpOAuthLoginStatus" | "getMcpServerConfig" | "mcpStatus" => MethodPermission::Require(DaemonPermission::DaemonRead),
        "addMcpServer"
        | "beginMcpOAuthLogin"
        | "cancelMcpOAuthLogin"
        | "completeMcpOAuthLogin"
        | "enablePluginMcp"
        | "probeMcpServerAuth"
        | "reconnectMcp"
        | "removeMcpServer"
        | "saveMcpServer"
        | "setMcpServerEnabled"
        | "signOutMcpServer" => MethodPermission::Require(DaemonPermission::DaemonManage),
        _ => MethodPermission::Deny,
    }
}

fn media_permission(action: &str) -> MethodPermission {
    match action {
        "cacheMediaThumbnail"
        | "getDreaminaConnector"
        | "getMediaDefault"
        | "getMediaJob"
        | "getMediaPins"
        | "getMediaPrice"
        | "listMediaAssets"
        | "listMediaBoards"
        | "listMediaLanes"
        | "readMediaAsset"
        | "resolveMediaFile" => MethodPermission::Require(DaemonPermission::WorkspaceRead),
        "cancelMediaJob"
        | "createMediaBoard"
        | "deleteMediaAsset"
        | "deleteMediaAssets"
        | "deleteMediaBoard"
        | "openMediaAsset"
        | "openMediaFolder"
        | "renameMediaBoard"
        | "setDreaminaConnector"
        | "setMediaAssetBoard"
        | "setMediaDefault"
        | "setMediaPin"
        | "startMediaJob" => MethodPermission::Require(DaemonPermission::WorkspaceWrite),
        _ => MethodPermission::Deny,
    }
}

fn project_permission(action: &str) -> MethodPermission {
    match action {
        "codeGraph"
        | "directory"
        | "getProjectBranchMenu"
        | "getProjectConnectors"
        | "inspectProjectBranch"
        | "list"
        | "listWorktrees"
        | "previewWorktreeCleanup"
        | "read"
        | "recoveryDirectory"
        | "taskWorkspace" => MethodPermission::Require(DaemonPermission::WorkspaceRead),
        "create"
        | "delete"
        | "deleteWorktree"
        | "ensureDirectory"
        | "manageProjectBranch"
        | "mergeProjectBranch"
        | "pruneWorktrees"
        | "removeWorktree"
        | "selectProjectBranch"
        | "setArchivedSessionWorktrees"
        | "setProjectConnectorEnabled"
        | "touch"
        | "update" => MethodPermission::Require(DaemonPermission::WorkspaceManage),
        _ => MethodPermission::Deny,
    }
}

fn project_fs_permission(action: &str, params: Option<&Value>) -> MethodPermission {
    match action {
        "grant/describe" => {
            // `projectFs/grant/describe` defaults to `mint: true`, which persists new file access grants.
            let mint = params.and_then(|p| p.get("mint")).and_then(Value::as_bool).unwrap_or(true);
            if mint { MethodPermission::Require(DaemonPermission::WorkspaceWrite) } else { MethodPermission::Require(DaemonPermission::WorkspaceRead) }
        }
        "backup/read"
        | "browseDirs"
        | "captureSnapshot"
        | "entryPath"
        | "grant/redeem"
        | "listDir"
        | "localPage/assetType"
        | "localPage/origin"
        | "localPage/virtual"
        | "localPageUrl"
        | "previewFile"
        | "previewRange"
        | "readEditorSettings"
        | "readLocal"
        | "readText"
        | "recovery"
        | "searchText"
        | "stat"
        | "statLocal"
        | "workspaceFile/read" => MethodPermission::Require(DaemonPermission::WorkspaceRead),
        "backup/delete"
        | "backup/write"
        | "copy"
        | "create"
        | "localPage/revokeOwner"
        | "move"
        | "rename"
        | "replaceText"
        | "trash"
        | "workspaceFile/write"
        | "writeText"
        | "writeTextBatch" => MethodPermission::Require(DaemonPermission::WorkspaceWrite),
        _ => MethodPermission::Deny,
    }
}

fn remote_access_permission(action: &str) -> MethodPermission {
    match action {
        "pushPublicKey" | "state" => MethodPermission::Require(DaemonPermission::DaemonRead),
        "activate"
        | "deliverScreenControllerKey"
        | "pairCode"
        | "registerNativePush"
        | "registerPushSubscription"
        | "removeNativePush"
        | "removePushSubscription"
        | "resolveClaim"
        | "revokeClient"
        | "rotate"
        | "setClientAlias"
        | "setEnabled"
        | "setName"
        | "settleOwedControllerKeys" => MethodPermission::Require(DaemonPermission::AccessManage),
        _ => MethodPermission::Deny,
    }
}

fn thread_permission(action: &str) -> MethodPermission {
    match action {
        "unsubscribe" => MethodPermission::AlwaysAllowed,
        "attachment/list"
        | "contextStatus"
        | "finalAnswer/read"
        | "getBranchMenu"
        | "getSessionUsage"
        | "getSessionWorktreeWork"
        | "inheritancePreflight"
        | "items/list"
        | "items/read"
        | "list"
        | "listShellJobs"
        | "listStoppableShellJobs"
        | "modelMessages/list"
        | "read"
        | "resume"
        | "rewindTargets/list"
        | "search"
        | "turns/list"
        | "window/set" => MethodPermission::Require(DaemonPermission::WorkspaceRead),
        "backgroundTerminals/clean" | "backgroundTerminals/release" | "backgroundTerminals/terminate" => {
            MethodPermission::Require(DaemonPermission::HubExecute)
        }
        "agentControl"
        | "approval/answer"
        | "approval/answerNotification"
        | "archive"
        | "askSide"
        | "cancelSide"
        | "clear"
        | "clearSessionChangeHistory"
        | "compact/start"
        | "continueInModel"
        | "delete"
        | "fork"
        | "goal/clear"
        | "goal/control"
        | "goal/set"
        | "imageRecovery"
        | "mergeWorkspace"
        | "metadata/update"
        | "name/set"
        | "pushNotice"
        | "queue/delete"
        | "quotaResume/cancel"
        | "quotaResume/schedule"
        | "readState/update"
        | "reapplyTurnChanges"
        | "rememberPromptHistory"
        | "requestWorktree"
        | "resizeImage"
        | "restoreNewerTranscript"
        | "restoreOlderTranscript"
        | "revertTurnChanges"
        | "revertTurnReview"
        | "revertTurnReviewFile"
        | "rewind"
        | "selectBranch"
        | "setCwd"
        | "setEffort"
        | "setOrchestrationMode"
        | "setOutputStyle"
        | "setProgressHint"
        | "setToolMode"
        | "setWorkflow"
        | "stageAttachmentOriginal"
        | "start"
        | "switchContext"
        | "unarchive" => MethodPermission::Require(DaemonPermission::WorkspaceWrite),
        _ => MethodPermission::Deny,
    }
}

fn transfer_permission(action: &str) -> MethodPermission {
    match action {
        "authorizeRead" | "beginRead" | "endRead" | "finishRead" | "readRange" | "redeemGrant" | "serverDownload/check" | "trash/info" => {
            MethodPermission::Require(DaemonPermission::WorkspaceRead)
        }
        "abort"
        | "beginWrite"
        | "beginZip"
        | "commit"
        | "grant/mint"
        | "serverDownload/abort"
        | "serverDownload/begin"
        | "serverDownload/finish"
        | "serverDownload/step"
        | "trash/entry"
        | "writeChunk" => MethodPermission::Require(DaemonPermission::WorkspaceWrite),
        _ => MethodPermission::Deny,
    }
}

#[cfg(test)]
mod tests {
    use easyhub_app_protocol::CLIENT_METHODS;
    use easyhub_app_protocol::CLIENT_NOTIFICATIONS;
    use easyhub_app_protocol::SERVER_REQUESTS;
    use serde_json::json;

    use super::*;

    #[test]
    fn every_client_method_and_notification_has_explicit_permission_mapping() {
        for spec in CLIENT_METHODS {
            let req = required_method_permission(spec.method, None);
            assert_ne!(req, MethodPermission::Deny, "CLIENT_METHODS entry `{}` is unmapped (fail-closed)", spec.method);
        }
        for spec in CLIENT_NOTIFICATIONS {
            let req = required_notification_permission(spec.method);
            assert_ne!(req, MethodPermission::Deny, "CLIENT_NOTIFICATIONS entry `{}` is unmapped (fail-closed)", spec.method);
        }
        for spec in SERVER_REQUESTS {
            let req = required_server_request_response_permission(spec.method);
            assert_ne!(req, MethodPermission::Deny, "SERVER_REQUESTS entry `{}` is unmapped (fail-closed)", spec.method);
        }
    }

    #[test]
    fn unknown_methods_and_notifications_fail_closed_even_for_full_permissions() {
        for bogus in ["", "unknown", "unknown/method", "config/backdoor", "remoteAccess/escalate", "thread/inject"] {
            let req = required_method_permission(bogus, None);
            assert_eq!(req, MethodPermission::Deny, "unexpected allow for `{bogus}`");
            assert!(!is_authorized(PermissionSet::ALL, req));
        }
        assert_eq!(required_notification_permission("terminal/backdoor"), MethodPermission::Deny);
        assert!(!is_authorized(PermissionSet::ALL, MethodPermission::Deny));
    }

    #[test]
    fn semantic_domain_isolation_matches_least_privilege() {
        let ws_read = PermissionSet::singleton(DaemonPermission::WorkspaceRead);
        let daemon_read = PermissionSet::singleton(DaemonPermission::DaemonRead);
        assert!(is_authorized(ws_read, required_method_permission("thread/read", None)));
        assert!(is_authorized(ws_read, required_method_permission("projectFs/readText", None)));
        assert!(is_authorized(ws_read, required_method_permission("projectFs/grant/describe", Some(&json!({ "mint": false })))));
        assert!(is_authorized(ws_read, required_method_permission("git/status", None)));
        assert!(is_authorized(ws_read, required_method_permission("feed/subscribe", Some(&json!({ "feedId": "process:term_1" })))));
        assert!(is_authorized(ws_read, required_method_permission("feed/subscribe", Some(&json!({ "feedId": "terminal:t1" })))));
        assert!(is_authorized(ws_read, required_method_permission("feed/subscribe", Some(&json!({ "feedId": "sess_12345" })))));
        assert!(is_authorized(ws_read, required_method_permission("feed/heads", Some(&json!({ "feedIds": ["sess_12345", "terminal:t1"] })))));
        assert!(is_authorized(ws_read, required_method_permission("op/status", Some(&json!({ "scope": "thread:t1" })))));
        assert!(is_authorized(ws_read, required_method_permission("op/status", Some(&json!({ "scope": "project" })))));

        // daemon.read MUST NOT subscribe to workspace/thread/terminal/fs/search/media feeds or read workspace op scopes.
        assert!(is_authorized(daemon_read, required_method_permission("feed/subscribe", Some(&json!({ "feedId": "app" })))));
        assert!(is_authorized(daemon_read, required_method_permission("feed/subscribe", Some(&json!({ "feedId": "login:flow1" })))));
        for workspace_feed in ["sess_12345", "terminal:t1", "process:p1", "fs:w1", "search:s1", "git:repo", "media:jobs", "lsp:p1", ""] {
            assert!(
                !is_authorized(daemon_read, required_method_permission("feed/subscribe", Some(&json!({ "feedId": workspace_feed })))),
                "daemon.read must deny feed/subscribe `{workspace_feed}`"
            );
        }
        for workspace_scope in ["thread:t1", "thread", "project", "media", "terminal", "git", "room"] {
            assert!(
                !is_authorized(daemon_read, required_method_permission("op/status", Some(&json!({ "scope": workspace_scope })))),
                "daemon.read must deny op/status `{workspace_scope}`"
            );
        }

        // Read-only workspace scope MUST NOT access writes, grant minting, server downloads, execution, daemon management, tunnels, access, or automation.
        for denied in [
            "thread/start",
            "turn/start",
            "projectFs/writeText",
            "projectFs/grant/describe",
            "transfer/serverDownload/begin",
            "transfer/serverDownload/step",
            "transfer/serverDownload/finish",
            "transfer/serverDownload/abort",
            "transfer/abort",
            "project/delete",
            "terminal/ensure",
            "process/spawn",
            "thread/backgroundTerminals/terminate",
            "git/globalConfig/write",
            "github/login/start",
            "config/batchWrite",
            "remoteAccess/pairCode",
            "connections/ssh/connect",
            "channel/saveSchedule",
            "app/subscribe",
        ] {
            assert!(!is_authorized(ws_read, required_method_permission(denied, None)), "workspace.read must deny `{denied}`");
        }
        assert!(!is_authorized(ws_read, required_notification_permission("terminal/input")));
        assert!(!is_authorized(ws_read, required_notification_permission("process/input")));
        assert!(is_authorized(PermissionSet::singleton(DaemonPermission::HubExecute), required_notification_permission("terminal/input")));

        // Server-request approval responses distinguish workspace.write vs hub.execute and fail closed on unknown methods.
        let ws_write = PermissionSet::singleton(DaemonPermission::WorkspaceWrite);
        let hub_exec = PermissionSet::singleton(DaemonPermission::HubExecute);
        assert!(is_authorized(ws_write, required_server_request_response_permission("item/tool/requestApproval")));
        assert!(!is_authorized(ws_write, required_server_request_response_permission("item/browser/requestApproval")));
        assert!(!is_authorized(ws_write, required_server_request_response_permission("item/computer/requestApproval")));
        assert!(is_authorized(hub_exec, required_server_request_response_permission("item/browser/requestApproval")));
        assert!(is_authorized(hub_exec, required_server_request_response_permission("item/computer/requestApproval")));
        assert_eq!(required_server_request_response_permission("item/unknown/requestApproval"), MethodPermission::Deny);
    }
}
