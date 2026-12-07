//! Fail-closed JSON-RPC method and notification authorization against semantic [`DaemonPermission`]s.
//!
//! Every method in `CLIENT_METHODS` and every notification in `CLIENT_NOTIFICATIONS` is explicitly
//! classified into one of the nine additive [`DaemonPermission`] domains (or handshake/unsubscribe).
//! Any unknown or unmapped method fails closed with [`MethodPermission::Deny`].

use easyhub_app_protocol::common::OpDomain;
use easyhub_app_protocol::v1::InitializeCapabilities;
use easyhub_protocol::DaemonPermission;
use easyhub_protocol::Origin;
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
    /// Requires every permission bit in a non-empty [`PermissionSet`].
    RequireAll(PermissionSet),
    /// Requires at least one permission bit in a non-empty [`PermissionSet`].
    RequireAny(PermissionSet),
    /// Unknown or unclassified method: always refused (fail-closed), even for `PermissionSet::ALL`.
    Deny,
}

/// Evaluates whether `granted` satisfies `requirement` (fail-closed on [`MethodPermission::Deny`]).
#[inline]
pub const fn is_authorized(granted: PermissionSet, requirement: MethodPermission) -> bool {
    match requirement {
        MethodPermission::Handshake | MethodPermission::AlwaysAllowed => true,
        MethodPermission::Require(permission) => granted.contains(permission),
        MethodPermission::RequireAll(required) => !required.is_empty() && granted.contains_all(required),
        MethodPermission::RequireAny(allowed) => !allowed.is_empty() && !granted.intersection(allowed).is_empty(),
        MethodPermission::Deny => false,
    }
}

/// Whether `origin` and `effective` satisfy the host / model-proxy authority requirement
/// (`Origin::Local` + `DaemonManage`).
#[inline]
pub const fn can_act_as_host(origin: Origin, effective: Option<PermissionSet>) -> bool {
    if !matches!(origin, Origin::Local) {
        return false;
    }
    match effective {
        Some(perms) => perms.contains(DaemonPermission::DaemonManage),
        None => false,
    }
}

/// Whether `effective` holds permission to receive pending approval requests
/// (`WorkspaceRead`, `WorkspaceWrite`, or `HubExecute`).
#[inline]
pub const fn can_receive_approvals(effective: Option<PermissionSet>) -> bool {
    const APPROVAL_VISIBILITY: PermissionSet = PermissionSet::singleton(DaemonPermission::WorkspaceRead)
        .union(PermissionSet::singleton(DaemonPermission::WorkspaceWrite))
        .union(PermissionSet::singleton(DaemonPermission::HubExecute));
    match effective {
        Some(perms) => !perms.intersection(APPROVAL_VISIBILITY).is_empty(),
        None => false,
    }
}

/// Whether `effective` holds at least one permission able to invoke `op/status` for the requested `fence` mode.
pub(crate) fn can_call_any_op_status(effective: PermissionSet, params: Option<&Value>) -> bool {
    const READ_ANY: PermissionSet = PermissionSet::singleton(DaemonPermission::DaemonRead)
        .union(PermissionSet::singleton(DaemonPermission::WorkspaceRead))
        .union(PermissionSet::singleton(DaemonPermission::HubExecute))
        .union(PermissionSet::singleton(DaemonPermission::AutomationManage))
        .union(PermissionSet::singleton(DaemonPermission::AccessManage));
    const FENCE_ANY: PermissionSet = PermissionSet::singleton(DaemonPermission::DaemonManage)
        .union(PermissionSet::singleton(DaemonPermission::WorkspaceWrite))
        .union(PermissionSet::singleton(DaemonPermission::HubExecute))
        .union(PermissionSet::singleton(DaemonPermission::AutomationManage))
        .union(PermissionSet::singleton(DaemonPermission::AccessManage));
    let fence = !matches!(params.and_then(|p| p.get("fence")), None | Some(Value::Bool(false)));
    let allowed = if fence { FENCE_ANY } else { READ_ANY };
    !effective.intersection(allowed).is_empty()
}

/// Authorizes privileged `initialize` capability claims against transport origin and effective permissions.
///
/// - `capabilities.host` and `capabilities.modelProxy: true` require `Origin::Local` and `DaemonManage`.
/// - `capabilities.approvalsInbox: true` requires `Some(perms)` holding workspace/approval visibility or
///   decision permission (`WorkspaceRead`, `WorkspaceWrite`, or `HubExecute`).
/// - Handshakes that claim none of these privileged capabilities remain allowed so the connection can
///   complete `initialize` and be gated fail-closed on subsequent RPCs.
pub fn authorize_initialize_capabilities(origin: Origin, effective: Option<PermissionSet>, capabilities: Option<&InitializeCapabilities>) -> bool {
    let Some(caps) = capabilities else {
        return true;
    };
    let claims_host_or_proxy = caps.host.is_some() || caps.model_proxy == Some(true);
    if claims_host_or_proxy && !can_act_as_host(origin, effective) {
        return false;
    }
    if caps.approvals_inbox == Some(true) && !can_receive_approvals(effective) {
        return false;
    }
    true
}

fn is_daemon_feed_id(feed_id: &str) -> bool {
    feed_id == "app" || feed_id == "ports" || feed_id == "connections" || feed_id.starts_with("login:")
}

/// Permission required to read or subscribe to `feed_id` (fail-closed to `WorkspaceRead`).
pub(crate) fn feed_permission(feed_id: &str) -> DaemonPermission {
    if is_daemon_feed_id(feed_id) { DaemonPermission::DaemonRead } else { DaemonPermission::WorkspaceRead }
}

fn feed_heads_permission(params: Option<&Value>) -> MethodPermission {
    const BOTH: PermissionSet = PermissionSet::singleton(DaemonPermission::DaemonRead).union(PermissionSet::singleton(DaemonPermission::WorkspaceRead));
    let Some(raw_ids) = params.and_then(|p| p.get("feedIds")).filter(|value| !value.is_null()) else {
        return MethodPermission::RequireAny(BOTH);
    };
    let Some(ids) = raw_ids.as_array() else {
        return MethodPermission::RequireAll(BOTH);
    };
    if ids.is_empty() {
        return MethodPermission::RequireAny(BOTH);
    }
    let mut required = PermissionSet::EMPTY;
    for entry in ids {
        match entry.as_str() {
            Some(id) => required.insert(feed_permission(id)),
            None => required.insert(DaemonPermission::WorkspaceRead),
        }
        if required == BOTH {
            break;
        }
    }
    if required == PermissionSet::singleton(DaemonPermission::DaemonRead) {
        MethodPermission::Require(DaemonPermission::DaemonRead)
    } else if required == PermissionSet::singleton(DaemonPermission::WorkspaceRead) {
        MethodPermission::Require(DaemonPermission::WorkspaceRead)
    } else {
        MethodPermission::RequireAll(required)
    }
}

fn parse_op_domain(scope: &str) -> Option<OpDomain> {
    match scope {
        "core" => Some(OpDomain::Core),
        "thread" => Some(OpDomain::Thread),
        "config" => Some(OpDomain::Config),
        "account" => Some(OpDomain::Account),
        "agent" => Some(OpDomain::Agent),
        "instructions" => Some(OpDomain::Instructions),
        "connector" => Some(OpDomain::Connector),
        "project" => Some(OpDomain::Project),
        "projectFs" => Some(OpDomain::ProjectFs),
        "transfer" => Some(OpDomain::Transfer),
        "lsp" => Some(OpDomain::Lsp),
        "document" => Some(OpDomain::Document),
        "media" => Some(OpDomain::Media),
        "channel" => Some(OpDomain::Channel),
        "import" => Some(OpDomain::Import),
        "mcp" => Some(OpDomain::Mcp),
        "skills" => Some(OpDomain::Skills),
        "plugins" => Some(OpDomain::Plugins),
        "localProvider" => Some(OpDomain::LocalProvider),
        "terminal" => Some(OpDomain::Terminal),
        "process" => Some(OpDomain::Process),
        "git" => Some(OpDomain::Git),
        "github" => Some(OpDomain::Github),
        "remoteAccess" => Some(OpDomain::RemoteAccess),
        "notify" => Some(OpDomain::Notify),
        "room" => Some(OpDomain::Room),
        "memory" => Some(OpDomain::Memory),
        "update" => Some(OpDomain::Update),
        "voice" => Some(OpDomain::Voice),
        "diagnostics" => Some(OpDomain::Diagnostics),
        "feedback" => Some(OpDomain::Feedback),
        "approval" => Some(OpDomain::Approval),
        "host" => Some(OpDomain::Host),
        _ => None,
    }
}

const fn op_domain_permission(domain: OpDomain, fence: bool) -> DaemonPermission {
    match domain {
        OpDomain::Thread
        | OpDomain::Project
        | OpDomain::ProjectFs
        | OpDomain::Transfer
        | OpDomain::Lsp
        | OpDomain::Document
        | OpDomain::Media
        | OpDomain::Terminal
        | OpDomain::Git
        | OpDomain::Github
        | OpDomain::Room => {
            if fence {
                DaemonPermission::WorkspaceWrite
            } else {
                DaemonPermission::WorkspaceRead
            }
        }
        OpDomain::Process => DaemonPermission::HubExecute,
        OpDomain::Channel => DaemonPermission::AutomationManage,
        OpDomain::RemoteAccess => DaemonPermission::AccessManage,
        OpDomain::Core
        | OpDomain::Config
        | OpDomain::Account
        | OpDomain::Agent
        | OpDomain::Instructions
        | OpDomain::Connector
        | OpDomain::Import
        | OpDomain::Mcp
        | OpDomain::Skills
        | OpDomain::Plugins
        | OpDomain::LocalProvider
        | OpDomain::Notify
        | OpDomain::Memory
        | OpDomain::Update
        | OpDomain::Voice
        | OpDomain::Diagnostics
        | OpDomain::Feedback
        | OpDomain::Approval
        | OpDomain::Host => {
            if fence {
                DaemonPermission::DaemonManage
            } else {
                DaemonPermission::DaemonRead
            }
        }
    }
}

fn op_status_permission(params: Option<&Value>) -> MethodPermission {
    let Some(scope) = params.and_then(|p| p.get("scope")).and_then(Value::as_str) else {
        return MethodPermission::Deny;
    };
    let fence = !matches!(params.and_then(|p| p.get("fence")), None | Some(Value::Bool(false)));
    if let Some(thread_id) = scope.strip_prefix("thread:") {
        if thread_id.trim().is_empty() {
            return MethodPermission::Deny;
        }
        return MethodPermission::Require(op_domain_permission(OpDomain::Thread, fence));
    }
    let Some(domain) = parse_op_domain(scope) else {
        return MethodPermission::Deny;
    };
    MethodPermission::Require(op_domain_permission(domain, fence))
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
            "heads" => feed_heads_permission(params),
            "subscribe" => {
                // Fail-closed: only explicit daemon feeds (`app`, `ports`, `connections`, `login:*`) use `daemon.read`;
                // bare thread feeds (`sess_*`) and scoped workspace/terminal/process/lsp/fs/search/git/media feeds require `workspace.read`.
                let feed_id = params.and_then(|p| p.get("feedId")).and_then(Value::as_str).unwrap_or("");
                MethodPermission::Require(feed_permission(feed_id))
            }
            _ => MethodPermission::Deny,
        },
        "op" => match action {
            "status" => op_status_permission(params),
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
    use easyhub_app_protocol::Mutation;
    use easyhub_app_protocol::SERVER_REQUESTS;
    use easyhub_app_protocol::v1::HostCapabilities;
    use serde_json::json;

    use super::*;

    const ALL_OP_DOMAINS: [OpDomain; 33] = [
        OpDomain::Core,
        OpDomain::Thread,
        OpDomain::Config,
        OpDomain::Account,
        OpDomain::Agent,
        OpDomain::Instructions,
        OpDomain::Connector,
        OpDomain::Project,
        OpDomain::ProjectFs,
        OpDomain::Transfer,
        OpDomain::Lsp,
        OpDomain::Document,
        OpDomain::Media,
        OpDomain::Channel,
        OpDomain::Import,
        OpDomain::Mcp,
        OpDomain::Skills,
        OpDomain::Plugins,
        OpDomain::LocalProvider,
        OpDomain::Terminal,
        OpDomain::Process,
        OpDomain::Git,
        OpDomain::Github,
        OpDomain::RemoteAccess,
        OpDomain::Notify,
        OpDomain::Room,
        OpDomain::Memory,
        OpDomain::Update,
        OpDomain::Voice,
        OpDomain::Diagnostics,
        OpDomain::Feedback,
        OpDomain::Approval,
        OpDomain::Host,
    ];

    #[test]
    fn every_client_method_and_notification_has_explicit_permission_mapping() {
        for spec in CLIENT_METHODS {
            let sample = (spec.method == "op/status").then(|| json!({ "scope": "config", "fence": false }));
            let req = required_method_permission(spec.method, sample.as_ref());
            assert_ne!(req, MethodPermission::Deny, "CLIENT_METHODS entry `{}` is unmapped (fail-closed)", spec.method);
        }
        assert_eq!(required_method_permission("op/status", None), MethodPermission::Deny);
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
    fn op_status_maps_every_op_domain_read_and_fence_and_fails_closed_on_unknown_scopes() {
        // Every Mutation::Op(domain) in CLIENT_METHODS must be present in ALL_OP_DOMAINS.
        for spec in CLIENT_METHODS {
            if let Mutation::Op(domain) = spec.mutation {
                assert!(ALL_OP_DOMAINS.contains(&domain), "missing OpDomain `{domain:?}` from ALL_OP_DOMAINS");
            }
        }
        for domain in ALL_OP_DOMAINS {
            let wire = domain.wire();
            assert_eq!(parse_op_domain(wire), Some(domain), "parse_op_domain failed for `{wire}`");
            let (expected_read, expected_fence) = match domain {
                OpDomain::Thread
                | OpDomain::Project
                | OpDomain::ProjectFs
                | OpDomain::Transfer
                | OpDomain::Lsp
                | OpDomain::Document
                | OpDomain::Media
                | OpDomain::Terminal
                | OpDomain::Git
                | OpDomain::Github
                | OpDomain::Room => (DaemonPermission::WorkspaceRead, DaemonPermission::WorkspaceWrite),
                OpDomain::Process => (DaemonPermission::HubExecute, DaemonPermission::HubExecute),
                OpDomain::Channel => (DaemonPermission::AutomationManage, DaemonPermission::AutomationManage),
                OpDomain::RemoteAccess => (DaemonPermission::AccessManage, DaemonPermission::AccessManage),
                OpDomain::Core
                | OpDomain::Config
                | OpDomain::Account
                | OpDomain::Agent
                | OpDomain::Instructions
                | OpDomain::Connector
                | OpDomain::Import
                | OpDomain::Mcp
                | OpDomain::Skills
                | OpDomain::Plugins
                | OpDomain::LocalProvider
                | OpDomain::Notify
                | OpDomain::Memory
                | OpDomain::Update
                | OpDomain::Voice
                | OpDomain::Diagnostics
                | OpDomain::Feedback
                | OpDomain::Approval
                | OpDomain::Host => (DaemonPermission::DaemonRead, DaemonPermission::DaemonManage),
            };
            assert_eq!(
                required_method_permission("op/status", Some(&json!({ "scope": wire, "fence": false }))),
                MethodPermission::Require(expected_read),
                "read op/status for `{wire}`"
            );
            assert_eq!(
                required_method_permission("op/status", Some(&json!({ "scope": wire, "fence": true }))),
                MethodPermission::Require(expected_fence),
                "fence op/status for `{wire}`"
            );
            // Non-boolean fence fails closed to mutation permission.
            assert_eq!(
                required_method_permission("op/status", Some(&json!({ "scope": wire, "fence": "yes" }))),
                MethodPermission::Require(expected_fence),
                "non-bool fence op/status for `{wire}`"
            );
            if expected_read != expected_fence {
                assert!(
                    !is_authorized(
                        PermissionSet::singleton(expected_read),
                        required_method_permission("op/status", Some(&json!({ "scope": wire, "fence": true })))
                    ),
                    "read-only permission must NOT fence `{wire}`"
                );
            }
        }
        // Thread-scoped op/status.
        assert_eq!(
            required_method_permission("op/status", Some(&json!({ "scope": "thread:t1", "fence": false }))),
            MethodPermission::Require(DaemonPermission::WorkspaceRead)
        );
        assert_eq!(
            required_method_permission("op/status", Some(&json!({ "scope": "thread:t1", "fence": true }))),
            MethodPermission::Require(DaemonPermission::WorkspaceWrite)
        );
        // Unknown, empty, or malformed scopes fail closed even for PermissionSet::ALL.
        for bogus in ["", "thread:", "thread:   ", "unknown", "workflow", "Config", "project_fs", "remote_access"] {
            for fence in [false, true] {
                let req = required_method_permission("op/status", Some(&json!({ "scope": bogus, "fence": fence })));
                assert_eq!(req, MethodPermission::Deny, "bogus scope `{bogus}` fence={fence} must fail closed");
                assert!(!is_authorized(PermissionSet::ALL, req));
            }
        }
        assert_eq!(required_method_permission("op/status", Some(&json!({ "fence": false }))), MethodPermission::Deny);
    }

    #[test]
    fn feed_heads_enforces_all_required_permissions_for_mixed_arrays() {
        let daemon_read = PermissionSet::singleton(DaemonPermission::DaemonRead);
        let ws_read = PermissionSet::singleton(DaemonPermission::WorkspaceRead);
        let both = daemon_read.union(ws_read);
        let hub_exec = PermissionSet::singleton(DaemonPermission::HubExecute);

        let mixed = required_method_permission("feed/heads", Some(&json!({ "feedIds": ["app", "sess_1"] })));
        assert_eq!(mixed, MethodPermission::RequireAll(both));
        assert!(!is_authorized(daemon_read, mixed), "daemon.read alone must not read mixed feed/heads");
        assert!(!is_authorized(ws_read, mixed), "workspace.read alone must not read mixed feed/heads");
        assert!(is_authorized(both, mixed), "daemon.read + workspace.read allows mixed feed/heads");

        let mixed_login_term = required_method_permission("feed/heads", Some(&json!({ "feedIds": ["login:flow1", "terminal:t1"] })));
        assert_eq!(mixed_login_term, MethodPermission::RequireAll(both));
        assert!(!is_authorized(daemon_read, mixed_login_term));
        assert!(!is_authorized(ws_read, mixed_login_term));
        assert!(is_authorized(both, mixed_login_term));

        let mixed_empty_id = required_method_permission("feed/heads", Some(&json!({ "feedIds": ["app", ""] })));
        assert_eq!(mixed_empty_id, MethodPermission::RequireAll(both));

        assert_eq!(
            required_method_permission("feed/heads", Some(&json!({ "feedIds": ["app", "ports", "connections", "login:flow1"] }))),
            MethodPermission::Require(DaemonPermission::DaemonRead)
        );
        assert_eq!(
            required_method_permission("feed/heads", Some(&json!({ "feedIds": ["sess_1", "terminal:t1"] }))),
            MethodPermission::Require(DaemonPermission::WorkspaceRead)
        );
        // Omitted, null, or empty feedIds allows either read domain (live feeds are further filtered per connection).
        for omitted in [json!({}), json!({ "feedIds": null }), json!({ "feedIds": [] })] {
            let req = required_method_permission("feed/heads", Some(&omitted));
            assert_eq!(req, MethodPermission::RequireAny(both));
            assert!(is_authorized(daemon_read, req));
            assert!(is_authorized(ws_read, req));
            assert!(!is_authorized(hub_exec, req));
            assert!(!is_authorized(PermissionSet::EMPTY, req));
        }
        // Malformed non-array feedIds fails closed to requiring both read permissions.
        assert_eq!(required_method_permission("feed/heads", Some(&json!({ "feedIds": "app" }))), MethodPermission::RequireAll(both));
        assert!(!is_authorized(PermissionSet::ALL, MethodPermission::RequireAll(PermissionSet::EMPTY)));
        assert!(!is_authorized(PermissionSet::ALL, MethodPermission::RequireAny(PermissionSet::EMPTY)));
    }

    #[test]
    fn initialize_capabilities_enforces_origin_and_semantic_permissions() {
        let daemon_read = Some(PermissionSet::singleton(DaemonPermission::DaemonRead));
        let daemon_manage = Some(PermissionSet::singleton(DaemonPermission::DaemonManage));
        let ws_read = Some(PermissionSet::singleton(DaemonPermission::WorkspaceRead));
        let ws_write = Some(PermissionSet::singleton(DaemonPermission::WorkspaceWrite));
        let hub_exec = Some(PermissionSet::singleton(DaemonPermission::HubExecute));
        let all = Some(PermissionSet::ALL);

        // Unprivileged handshake succeeds regardless of origin/permissions (subsequent RPCs fail closed).
        assert!(authorize_initialize_capabilities(Origin::Relay, None, None));
        assert!(authorize_initialize_capabilities(Origin::Relay, None, Some(&InitializeCapabilities::default())));

        // modelProxy requires Origin::Local + DaemonManage.
        let model_proxy = InitializeCapabilities { model_proxy: Some(true), ..Default::default() };
        assert!(authorize_initialize_capabilities(Origin::Local, daemon_manage, Some(&model_proxy)));
        assert!(authorize_initialize_capabilities(Origin::Local, all, Some(&model_proxy)));
        assert!(!authorize_initialize_capabilities(Origin::Relay, all, Some(&model_proxy)));
        assert!(!authorize_initialize_capabilities(Origin::Ssh, all, Some(&model_proxy)));
        assert!(!authorize_initialize_capabilities(Origin::Local, ws_read, Some(&model_proxy)));
        assert!(!authorize_initialize_capabilities(Origin::Local, None, Some(&model_proxy)));

        // host capabilities require Origin::Local + DaemonManage.
        let host_media = InitializeCapabilities { host: Some(HostCapabilities { media: true, ..Default::default() }), ..Default::default() };
        assert!(authorize_initialize_capabilities(Origin::Local, daemon_manage, Some(&host_media)));
        assert!(!authorize_initialize_capabilities(Origin::Relay, all, Some(&host_media)));
        assert!(!authorize_initialize_capabilities(Origin::Ssh, all, Some(&host_media)));
        assert!(!authorize_initialize_capabilities(Origin::Local, ws_read, Some(&host_media)));
        assert!(!authorize_initialize_capabilities(Origin::Local, None, Some(&host_media)));

        // approvalsInbox requires Some(perms) with WorkspaceRead, WorkspaceWrite, or HubExecute.
        let inbox = InitializeCapabilities { approvals_inbox: Some(true), ..Default::default() };
        assert!(authorize_initialize_capabilities(Origin::Local, ws_read, Some(&inbox)));
        assert!(authorize_initialize_capabilities(Origin::Relay, ws_read, Some(&inbox)));
        assert!(authorize_initialize_capabilities(Origin::Local, ws_write, Some(&inbox)));
        assert!(authorize_initialize_capabilities(Origin::Local, hub_exec, Some(&inbox)));
        assert!(authorize_initialize_capabilities(Origin::Relay, all, Some(&inbox)));
        assert!(!authorize_initialize_capabilities(Origin::Local, None, Some(&inbox)));
        assert!(!authorize_initialize_capabilities(Origin::Relay, None, Some(&inbox)));
        assert!(!authorize_initialize_capabilities(Origin::Local, Some(PermissionSet::EMPTY), Some(&inbox)));
        assert!(!authorize_initialize_capabilities(Origin::Local, daemon_read, Some(&inbox)));
        assert!(!authorize_initialize_capabilities(Origin::Relay, daemon_read, Some(&inbox)));
        assert!(!authorize_initialize_capabilities(Origin::Local, daemon_manage, Some(&inbox)));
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
