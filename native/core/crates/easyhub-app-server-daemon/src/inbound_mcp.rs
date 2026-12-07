//! Daemon inbound orchestration MCP server.
//!
//! Reuses `easyhub_acp::mcp_loopback` (loopback HTTP+Bearer + `Origin` refusal + body/batch caps)
//! and `easyhub_acp::mcp_bridge` (stdio transport) while enforcing P0-2 semantic daemon permissions
//! (`AccessPolicyStore` service tokens + attenuation-only `SessionGrant`s) fail-closed on both
//! `tools/list` visibility and `tools/call` execution.

use std::sync::Arc;

use async_trait::async_trait;
use easyhub_acp::mcp_loopback::AuthReject;
use easyhub_acp::mcp_loopback::LoopbackMcpHandler;
use easyhub_acp::mcp_loopback::LoopbackMcpServer;
use easyhub_acp::mcp_loopback::negotiate_protocol_version;
use easyhub_acp::preset::Command;
use easyhub_app_protocol::v2::feed::ResumeWindow;
use easyhub_app_protocol::v2::params::UsageGetUsageStatsParams;
use easyhub_app_protocol::v2::thread::NewTaskDraft;
use easyhub_app_protocol::v2::thread::ThreadListParams;
use easyhub_app_protocol::v2::thread::ThreadReadParams;
use easyhub_app_protocol::v2::thread::ThreadStartKind;
use easyhub_app_protocol::v2::thread::ThreadStartParams;
use easyhub_app_protocol::v2::thread::TurnInput;
use easyhub_app_protocol::v2::thread::TurnInterruptParams;
use easyhub_app_protocol::v2::thread::TurnStartParams;
use easyhub_app_server_client::CallOptions;
use easyhub_app_server_client::ProtocolClient;
use easyhub_protocol::DaemonPermission;
use easyhub_protocol::ModelSelection;
use easyhub_protocol::OpId;
use easyhub_protocol::PermissionSet;
use easyhub_protocol::PromptContent;
use easyhub_protocol::ThreadId;
use easyhub_protocol::TurnId;
use easyhub_remote::access::AccessError;
use easyhub_remote::access::AccessPolicyStore;
use easyhub_remote::access::SessionGrant;
use serde_json::Value;
use serde_json::json;

/// MCP server identifier advertised in `initialize`.
pub const INBOUND_MCP_SERVER_NAME: &str = "easyhub-daemon";

// WHY: fail-closed upper bounds on untrusted MCP tool arguments and serialized tool replies.
pub const MAX_THREAD_ID_BYTES: usize = 128;
pub const MAX_PATH_BYTES: usize = 1024;
pub const MAX_SEARCH_TERM_BYTES: usize = 256;
pub const MAX_PROMPT_BYTES: usize = 64 * 1024;
pub const MAX_LIST_LIMIT: u32 = 100;
pub const DEFAULT_LIST_LIMIT: u32 = 25;
pub const MAX_READ_ITEMS: u16 = 50;
pub const DEFAULT_READ_ITEMS: u16 = 20;
pub const MAX_TOOL_RESPONSE_BYTES: usize = 32 * 1024;

const JSONRPC_INVALID_PARAMS: i64 = -32602;
const JSONRPC_METHOD_NOT_FOUND: i64 = -32601;
const JSONRPC_PERMISSION_DENIED: i64 = -32003;

/// Closed catalog of daemon inbound orchestration tools. Unknown tool names fail closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InboundTool {
    DaemonStatus,
    ThreadList,
    ThreadStatus,
    ThreadStart,
    ThreadSend,
    ThreadStop,
    UsageSummary,
}

impl InboundTool {
    pub const ALL: [Self; 7] =
        [Self::DaemonStatus, Self::ThreadList, Self::ThreadStatus, Self::ThreadStart, Self::ThreadSend, Self::ThreadStop, Self::UsageSummary];

    pub const fn name(self) -> &'static str {
        match self {
            Self::DaemonStatus => "easyhub_daemon_status",
            Self::ThreadList => "easyhub_thread_list",
            Self::ThreadStatus => "easyhub_thread_status",
            Self::ThreadStart => "easyhub_thread_start",
            Self::ThreadSend => "easyhub_thread_send",
            Self::ThreadStop => "easyhub_thread_stop",
            Self::UsageSummary => "easyhub_usage_summary",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "easyhub_daemon_status" => Some(Self::DaemonStatus),
            "easyhub_thread_list" => Some(Self::ThreadList),
            "easyhub_thread_status" => Some(Self::ThreadStatus),
            "easyhub_thread_start" => Some(Self::ThreadStart),
            "easyhub_thread_send" => Some(Self::ThreadSend),
            "easyhub_thread_stop" => Some(Self::ThreadStop),
            "easyhub_usage_summary" => Some(Self::UsageSummary),
            _ => None,
        }
    }

    pub const fn required_permission(self) -> DaemonPermission {
        match self {
            Self::DaemonStatus | Self::UsageSummary => DaemonPermission::DaemonRead,
            Self::ThreadList | Self::ThreadStatus => DaemonPermission::WorkspaceRead,
            Self::ThreadStart | Self::ThreadSend | Self::ThreadStop => DaemonPermission::WorkspaceWrite,
        }
    }

    pub fn descriptor(self) -> Value {
        let (description, schema) = match self {
            Self::DaemonStatus => (
                "Return EasyHub daemon identity, server version, and authenticated caller permission summary.",
                json!({
                    "type": "object",
                    "properties": {},
                    "additionalProperties": false
                }),
            ),
            Self::ThreadList => (
                "List EasyHub sessions/threads with optional workspace path, search term, archived filter, and limit (1..=100).",
                json!({
                    "type": "object",
                    "properties": {
                        "limit": { "type": "integer", "minimum": 1, "maximum": MAX_LIST_LIMIT },
                        "cwd": { "type": "string", "maxLength": MAX_PATH_BYTES },
                        "searchTerm": { "type": "string", "maxLength": MAX_SEARCH_TERM_BYTES },
                        "archived": { "type": "boolean" },
                        "cursor": { "type": "string", "maxLength": MAX_SEARCH_TERM_BYTES }
                    },
                    "additionalProperties": false
                }),
            ),
            Self::ThreadStatus => (
                "Read a thread's summary, runtime status, and recent transcript items (bounded to 1..=50 items).",
                json!({
                    "type": "object",
                    "required": ["threadId"],
                    "properties": {
                        "threadId": { "type": "string", "minLength": 1, "maxLength": MAX_THREAD_ID_BYTES },
                        "lastItems": { "type": "integer", "minimum": 1, "maximum": MAX_READ_ITEMS },
                        "includeTurns": { "type": "boolean" }
                    },
                    "additionalProperties": false
                }),
            ),
            Self::ThreadStart => (
                "Start a new EasyHub thread, optionally targeting a project path, model route, and initial prompt.",
                json!({
                    "type": "object",
                    "properties": {
                        "projectPath": { "type": "string", "maxLength": MAX_PATH_BYTES },
                        "prompt": { "type": "string", "maxLength": MAX_PROMPT_BYTES },
                        "provider": { "type": "string", "maxLength": MAX_THREAD_ID_BYTES },
                        "model": { "type": "string", "maxLength": MAX_THREAD_ID_BYTES },
                        "effort": { "type": "string", "maxLength": 64 }
                    },
                    "additionalProperties": false
                }),
            ),
            Self::ThreadSend => (
                "Send a prompt turn to an existing EasyHub thread.",
                json!({
                    "type": "object",
                    "required": ["threadId", "prompt"],
                    "properties": {
                        "threadId": { "type": "string", "minLength": 1, "maxLength": MAX_THREAD_ID_BYTES },
                        "prompt": { "type": "string", "minLength": 1, "maxLength": MAX_PROMPT_BYTES }
                    },
                    "additionalProperties": false
                }),
            ),
            Self::ThreadStop => (
                "Interrupt the active turn of an EasyHub thread.",
                json!({
                    "type": "object",
                    "required": ["threadId"],
                    "properties": {
                        "threadId": { "type": "string", "minLength": 1, "maxLength": MAX_THREAD_ID_BYTES },
                        "turnId": { "type": "string", "minLength": 1, "maxLength": MAX_THREAD_ID_BYTES }
                    },
                    "additionalProperties": false
                }),
            ),
            Self::UsageSummary => (
                "Read EasyHub usage statistics globally or scoped to one thread.",
                json!({
                    "type": "object",
                    "properties": {
                        "threadId": { "type": "string", "minLength": 1, "maxLength": MAX_THREAD_ID_BYTES }
                    },
                    "additionalProperties": false
                }),
            ),
        };
        json!({
            "name": self.name(),
            "description": description,
            "inputSchema": schema,
        })
    }
}

/// Authentication strategy for inbound orchestration MCP requests.
pub enum InboundMcpAuth {
    /// Authenticates revocable bearer service tokens against P0-2's `AccessPolicyStore`,
    /// optionally attenuating every session to `session_ceiling` (fail-closed on escalation).
    PolicyStore { store: Arc<AccessPolicyStore>, session_ceiling: Option<PermissionSet>, now_ms: Arc<dyn Fn() -> u64 + Send + Sync> },
    /// Authenticates one scoped loopback bearer token bound to a pre-resolved `SessionGrant`.
    ScopedBearer { token: String, grant: SessionGrant },
}

impl InboundMcpAuth {
    pub fn authenticate(&self, bearer_token: &str) -> Result<SessionGrant, AuthReject> {
        match self {
            Self::PolicyStore { store, session_ceiling, now_ms } => {
                let resolved = store.authenticate_cached_service_token(bearer_token, (now_ms)()).map_err(|_| AuthReject::Unauthorized)?;
                resolved.open_session(*session_ceiling).map_err(|err| match err {
                    AccessError::EscalationDenied(_) => AuthReject::Forbidden,
                    _ => AuthReject::Unauthorized,
                })
            }
            Self::ScopedBearer { token, grant } => {
                if ct_eq(bearer_token.as_bytes(), token.as_bytes()) {
                    Ok(grant.clone())
                } else {
                    Err(AuthReject::Unauthorized)
                }
            }
        }
    }
}

/// Daemon operations invoked by the inbound MCP dispatcher after authorization and input validation.
#[async_trait]
pub trait DaemonControlBackend: Send + Sync + 'static {
    async fn daemon_status(&self) -> Result<Value, String>;
    async fn thread_list(&self, params: ThreadListParams) -> Result<Value, String>;
    async fn thread_read(&self, params: ThreadReadParams) -> Result<Value, String>;
    async fn thread_start(&self, params: ThreadStartParams) -> Result<Value, String>;
    async fn turn_start(&self, params: TurnStartParams) -> Result<Value, String>;
    async fn turn_interrupt(&self, params: TurnInterruptParams) -> Result<Value, String>;
    async fn usage_stats(&self, params: UsageGetUsageStatsParams) -> Result<Value, String>;
}

/// Concrete [`DaemonControlBackend`] backed by a connected `easyhub-app-server-client` [`ProtocolClient`].
pub struct RpcDaemonControlBackend {
    client: Arc<dyn ProtocolClient>,
}

impl RpcDaemonControlBackend {
    pub fn new(client: Arc<dyn ProtocolClient>) -> Self {
        Self { client }
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        self.client.call_raw(method, params, CallOptions::default()).await.map_err(|err| err.to_string())
    }
}

#[async_trait]
impl DaemonControlBackend for RpcDaemonControlBackend {
    async fn daemon_status(&self) -> Result<Value, String> {
        let server = self.client.server();
        Ok(json!({
            "serverInstanceId": server.server_instance_id,
            "serverVersion": server.server_version,
            "platformOs": server.platform_os,
        }))
    }

    async fn thread_list(&self, params: ThreadListParams) -> Result<Value, String> {
        let payload = serde_json::to_value(params).map_err(|e| e.to_string())?;
        self.call("thread/list", payload).await
    }

    async fn thread_read(&self, params: ThreadReadParams) -> Result<Value, String> {
        let payload = serde_json::to_value(params).map_err(|e| e.to_string())?;
        self.call("thread/read", payload).await
    }

    async fn thread_start(&self, params: ThreadStartParams) -> Result<Value, String> {
        let payload = serde_json::to_value(params).map_err(|e| e.to_string())?;
        self.call("thread/start", payload).await
    }

    async fn turn_start(&self, params: TurnStartParams) -> Result<Value, String> {
        let payload = serde_json::to_value(params).map_err(|e| e.to_string())?;
        self.call("turn/start", payload).await
    }

    async fn turn_interrupt(&self, params: TurnInterruptParams) -> Result<Value, String> {
        let payload = serde_json::to_value(params).map_err(|e| e.to_string())?;
        self.call("turn/interrupt", payload).await
    }

    async fn usage_stats(&self, params: UsageGetUsageStatsParams) -> Result<Value, String> {
        let payload = serde_json::to_value(params).map_err(|e| e.to_string())?;
        self.call("usage/getUsageStats", payload).await
    }
}

/// Core JSON-RPC MCP message dispatcher shared between HTTP loopback and stdio transports.
pub struct InboundMcpDispatcher {
    auth: InboundMcpAuth,
    backend: Arc<dyn DaemonControlBackend>,
}

impl InboundMcpDispatcher {
    pub fn new(auth: InboundMcpAuth, backend: Arc<dyn DaemonControlBackend>) -> Self {
        Self { auth, backend }
    }

    /// Dispatches one JSON-RPC line under an already-authenticated `grant` (for stdio MCP transport).
    pub async fn dispatch_line(&self, grant: &SessionGrant, line: &str) -> Option<String> {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return None;
        }
        if trimmed.len() > easyhub_acp::mcp_loopback::MAX_MCP_BODY_BYTES {
            return Some(
                json!({
                    "jsonrpc": "2.0",
                    "id": null,
                    "error": { "code": -32600, "message": "request exceeds maximum byte size" }
                })
                .to_string(),
            );
        }
        let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
            return Some(
                json!({
                    "jsonrpc": "2.0",
                    "id": null,
                    "error": { "code": -32700, "message": "the line is not valid JSON" }
                })
                .to_string(),
            );
        };
        self.dispatch_message(grant, &value).await.map(|reply| reply.to_string())
    }

    /// Dispatches one parsed JSON-RPC MCP message under `grant`.
    pub async fn dispatch_message(&self, grant: &SessionGrant, message: &Value) -> Option<Value> {
        let Some(obj) = message.as_object() else {
            return Some(rpc_error(Value::Null, -32600, "JSON-RPC message must be an object"));
        };
        let id = match obj.get("id") {
            None => return None,
            Some(Value::Null) => {
                return if obj.get("method").and_then(Value::as_str).is_some() {
                    None
                } else {
                    Some(rpc_error(Value::Null, -32600, "missing JSON-RPC method"))
                };
            }
            Some(id @ (Value::String(_) | Value::Number(_))) => id.clone(),
            Some(_) => return Some(rpc_error(Value::Null, -32600, "JSON-RPC id must be a string, number, or null")),
        };
        let Some(method) = obj.get("method").and_then(Value::as_str) else {
            return Some(rpc_error(id, -32600, "missing JSON-RPC method"));
        };
        let params = obj.get("params").unwrap_or(&Value::Null);
        match method {
            "initialize" => {
                let version = negotiate_protocol_version(params.get("protocolVersion").and_then(Value::as_str));
                Some(rpc_result(
                    id,
                    json!({
                        "protocolVersion": version,
                        "capabilities": { "tools": { "listChanged": false } },
                        "serverInfo": {
                            "name": INBOUND_MCP_SERVER_NAME,
                            "title": "EasyHub Daemon Orchestration",
                            "version": env!("CARGO_PKG_VERSION"),
                        },
                    }),
                ))
            }
            "ping" => Some(rpc_result(id, json!({}))),
            "tools/list" => {
                let tools: Vec<Value> =
                    InboundTool::ALL.iter().copied().filter(|tool| grant.allows(tool.required_permission())).map(InboundTool::descriptor).collect();
                Some(rpc_result(id, json!({ "tools": tools })))
            }
            "tools/call" => Some(self.handle_tool_call(id, grant, params).await),
            _ => Some(rpc_error(id, JSONRPC_METHOD_NOT_FOUND, format!("unknown MCP method `{method}`"))),
        }
    }

    async fn handle_tool_call(&self, id: Value, grant: &SessionGrant, params: &Value) -> Value {
        let Some(name) = params.get("name").and_then(Value::as_str) else {
            return rpc_error(id, JSONRPC_INVALID_PARAMS, "tools/call requires string `name`");
        };
        let Some(tool) = InboundTool::from_name(name) else {
            return rpc_error(id, JSONRPC_METHOD_NOT_FOUND, format!("unknown tool `{name}`"));
        };
        let required = tool.required_permission();
        if !grant.allows(required) {
            return rpc_error(id, JSONRPC_PERMISSION_DENIED, format!("permission denied: tool `{name}` requires `{}`", required.as_str()));
        }
        let args = params.get("arguments").unwrap_or(&Value::Null);
        if !args.is_null() && !args.is_object() {
            return rpc_error(id, JSONRPC_INVALID_PARAMS, "tool arguments must be a JSON object");
        }
        match self.execute_tool(tool, grant, args).await {
            Ok(payload) => rpc_result(id, mcp_tool_text(payload, false)),
            Err(ToolFailure::InvalidInput(msg)) => rpc_error(id, JSONRPC_INVALID_PARAMS, msg),
            Err(ToolFailure::Backend(msg)) => rpc_result(id, mcp_tool_text(json!({ "error": msg }), true)),
        }
    }

    async fn execute_tool(&self, tool: InboundTool, grant: &SessionGrant, args: &Value) -> Result<Value, ToolFailure> {
        match tool {
            InboundTool::DaemonStatus => {
                reject_unknown_keys(args, &[])?;
                let mut status = self.backend.daemon_status().await.map_err(ToolFailure::Backend)?;
                let perms: Vec<&'static str> = DaemonPermission::ALL.iter().copied().filter(|p| grant.allows(*p)).map(DaemonPermission::as_str).collect();
                if let Some(obj) = status.as_object_mut() {
                    obj.insert("principalId".to_owned(), json!(grant.principal_id));
                    obj.insert("credentialId".to_owned(), json!(grant.credential_id));
                    obj.insert("permissions".to_owned(), json!(perms));
                }
                Ok(status)
            }
            InboundTool::ThreadList => {
                reject_unknown_keys(args, &["limit", "cwd", "searchTerm", "archived", "cursor"])?;
                let limit = optional_u32_bounded(args, "limit", 1, MAX_LIST_LIMIT)?.unwrap_or(DEFAULT_LIST_LIMIT);
                let cwd = optional_non_empty_bounded_string(args, "cwd", MAX_PATH_BYTES)?;
                let search_term = optional_non_empty_bounded_string(args, "searchTerm", MAX_SEARCH_TERM_BYTES)?;
                let cursor = optional_non_empty_bounded_string(args, "cursor", MAX_SEARCH_TERM_BYTES)?;
                let archived = optional_bool(args, "archived")?;
                let params = ThreadListParams { cursor, limit: Some(limit), sort_key: None, sort_direction: None, archived, cwd, search_term };
                self.backend.thread_list(params).await.map_err(ToolFailure::Backend)
            }
            InboundTool::ThreadStatus => {
                reject_unknown_keys(args, &["threadId", "lastItems", "includeTurns"])?;
                let thread_id = required_identifier(args, "threadId", MAX_THREAD_ID_BYTES)?;
                let last_items = optional_u32_bounded(args, "lastItems", 1, u32::from(MAX_READ_ITEMS))?.map(|v| v as u16).unwrap_or(DEFAULT_READ_ITEMS);
                let include_turns = optional_bool(args, "includeTurns")?;
                let params = ThreadReadParams { thread_id: ThreadId::from(thread_id), window: Some(ResumeWindow::LastItems { last_items }), include_turns };
                self.backend.thread_read(params).await.map_err(ToolFailure::Backend)
            }
            InboundTool::ThreadStart => {
                reject_unknown_keys(args, &["projectPath", "prompt", "provider", "model", "effort"])?;
                let project_path = optional_non_empty_bounded_string(args, "projectPath", MAX_PATH_BYTES)?;
                let prompt = optional_prompt(args, "prompt")?;
                let provider = optional_identifier(args, "provider", MAX_THREAD_ID_BYTES)?;
                let model = optional_identifier(args, "model", MAX_THREAD_ID_BYTES)?;
                let effort = optional_identifier(args, "effort", 64)?;
                let route = match (provider, model) {
                    (Some(provider), Some(model)) => Some(ModelSelection {
                        provider,
                        model,
                        effort,
                        fast: None,
                        auto_effort: None,
                        effort_auto: None,
                        model_parameters: None,
                        context_percent: None,
                        context_tokens: None,
                        fallbacks: None,
                        only_if_empty: None,
                    }),
                    (None, None) => {
                        if effort.is_some() {
                            return Err(ToolFailure::InvalidInput("`effort` requires both `provider` and `model`".to_owned()));
                        }
                        None
                    }
                    _ => return Err(ToolFailure::InvalidInput("both `provider` and `model` must be supplied together".to_owned())),
                };
                let draft = if route.is_some() || project_path.is_some() {
                    Some(NewTaskDraft { project_path: project_path.clone(), route, workflow_id: None, orchestration_mode: None, worktree: None })
                } else {
                    None
                };
                let initial_input = prompt.map(|text| TurnInput { prompt: PromptContent::Text(text), options: None });
                let kind = if project_path.is_some() { ThreadStartKind::ProjectTask } else { ThreadStartKind::Task };
                let params = ThreadStartParams { op_id: OpId::from(uuid::Uuid::now_v7().to_string()), kind, project_path, draft, initial_input, session: None };
                self.backend.thread_start(params).await.map_err(ToolFailure::Backend)
            }
            InboundTool::ThreadSend => {
                reject_unknown_keys(args, &["threadId", "prompt"])?;
                let thread_id = required_identifier(args, "threadId", MAX_THREAD_ID_BYTES)?;
                let prompt = required_prompt(args, "prompt")?;
                let params = TurnStartParams {
                    thread_id: ThreadId::from(thread_id),
                    op_id: OpId::from(uuid::Uuid::now_v7().to_string()),
                    input: TurnInput { prompt: PromptContent::Text(prompt), options: None },
                };
                self.backend.turn_start(params).await.map_err(ToolFailure::Backend)
            }
            InboundTool::ThreadStop => {
                reject_unknown_keys(args, &["threadId", "turnId"])?;
                let thread_id = required_identifier(args, "threadId", MAX_THREAD_ID_BYTES)?;
                let turn_id = optional_identifier(args, "turnId", MAX_THREAD_ID_BYTES)?.map(TurnId::from);
                let params = TurnInterruptParams { thread_id: ThreadId::from(thread_id), turn_id, restore_prompt: None, submission_id: None };
                self.backend.turn_interrupt(params).await.map_err(ToolFailure::Backend)
            }
            InboundTool::UsageSummary => {
                reject_unknown_keys(args, &["threadId"])?;
                let thread_id = optional_identifier(args, "threadId", MAX_THREAD_ID_BYTES)?.map(ThreadId::from);
                let params = UsageGetUsageStatsParams { thread_id, options: None };
                self.backend.usage_stats(params).await.map_err(ToolFailure::Backend)
            }
        }
    }
}

#[async_trait]
impl LoopbackMcpHandler for InboundMcpDispatcher {
    type AuthContext = SessionGrant;

    async fn authenticate(&self, bearer_token: &str) -> Result<Self::AuthContext, AuthReject> {
        self.auth.authenticate(bearer_token)
    }

    async fn handle_message(&self, auth: &Self::AuthContext, message: &Value) -> Option<Value> {
        self.dispatch_message(auth, message).await
    }
}

/// Running loopback HTTP+Bearer daemon inbound orchestration MCP server.
pub struct InboundMcpServer {
    loopback: LoopbackMcpServer,
}

impl InboundMcpServer {
    pub async fn start(auth: InboundMcpAuth, backend: Arc<dyn DaemonControlBackend>) -> std::io::Result<Self> {
        let dispatcher = Arc::new(InboundMcpDispatcher::new(auth, backend));
        let loopback = LoopbackMcpServer::start(dispatcher).await?;
        Ok(Self { loopback })
    }

    pub fn port(&self) -> u16 {
        self.loopback.port()
    }

    pub fn url(&self) -> String {
        self.loopback.url()
    }

    pub fn stop(&self) {
        self.loopback.stop();
    }

    /// Formats an MCP client stdio bridge descriptor reusing `easyhub_acp::mcp_bridge`.
    pub fn bridge_entry(&self, bridge: &Command, bearer_token: &str) -> Value {
        json!({
            "name": INBOUND_MCP_SERVER_NAME,
            "command": bridge.program,
            "args": bridge.args,
            "env": [
                { "name": easyhub_acp::mcp_bridge::PORT_ENV, "value": self.port().to_string() },
                { "name": easyhub_acp::mcp_bridge::TOKEN_ENV, "value": bearer_token },
            ],
        })
    }
}

enum ToolFailure {
    InvalidInput(String),
    Backend(String),
}

fn rpc_result(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn rpc_error(id: Value, code: i64, message: impl Into<String>) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message.into() } })
}

fn mcp_tool_text(payload: Value, is_error: bool) -> Value {
    let mut text = payload.to_string();
    if text.len() > MAX_TOOL_RESPONSE_BYTES {
        let total = text.len();
        // Reserve enough bytes for the suffix so final text.len() <= MAX_TOOL_RESPONSE_BYTES strictly.
        let worst_suffix_len = format!("\n[truncated {total} bytes]").len();
        let budget = MAX_TOOL_RESPONSE_BYTES.saturating_sub(worst_suffix_len);
        let end = text.floor_char_boundary(budget);
        let omitted = total.saturating_sub(end);
        text.truncate(end);
        text.push_str(&format!("\n[truncated {omitted} bytes]"));
    }
    json!({
        "content": [{ "type": "text", "text": text }],
        "isError": is_error,
    })
}

fn reject_unknown_keys(args: &Value, allowed: &[&str]) -> Result<(), ToolFailure> {
    let Some(map) = args.as_object() else { return Ok(()) };
    for key in map.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(ToolFailure::InvalidInput(format!("unknown argument `{key}`")));
        }
    }
    Ok(())
}

fn required_identifier(args: &Value, field: &str, max_bytes: usize) -> Result<String, ToolFailure> {
    optional_identifier(args, field, max_bytes)?.ok_or_else(|| ToolFailure::InvalidInput(format!("`{field}` is required")))
}

fn optional_identifier(args: &Value, field: &str, max_bytes: usize) -> Result<Option<String>, ToolFailure> {
    let Some(raw) = args.get(field).filter(|v| !v.is_null()) else { return Ok(None) };
    let value = raw.as_str().ok_or_else(|| ToolFailure::InvalidInput(format!("`{field}` must be a string")))?.trim();
    if value.is_empty() {
        return Err(ToolFailure::InvalidInput(format!("`{field}` must not be empty")));
    }
    if value.len() > max_bytes || value.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err(ToolFailure::InvalidInput(format!("`{field}` exceeds {max_bytes} bytes or contains control characters")));
    }
    Ok(Some(value.to_owned()))
}

fn optional_non_empty_bounded_string(args: &Value, field: &str, max_bytes: usize) -> Result<Option<String>, ToolFailure> {
    let Some(raw) = args.get(field).filter(|v| !v.is_null()) else { return Ok(None) };
    let value = raw.as_str().ok_or_else(|| ToolFailure::InvalidInput(format!("`{field}` must be a string")))?.trim();
    if value.is_empty() {
        return Err(ToolFailure::InvalidInput(format!("`{field}` must not be empty")));
    }
    if value.len() > max_bytes || value.bytes().any(|b| b == 0) {
        return Err(ToolFailure::InvalidInput(format!("`{field}` exceeds {max_bytes} bytes or contains NUL bytes")));
    }
    Ok(Some(value.to_owned()))
}

fn optional_prompt(args: &Value, field: &str) -> Result<Option<String>, ToolFailure> {
    let Some(raw) = args.get(field).filter(|v| !v.is_null()) else { return Ok(None) };
    let value = raw.as_str().ok_or_else(|| ToolFailure::InvalidInput(format!("`{field}` must be a string")))?;
    if value.trim().is_empty() {
        return Err(ToolFailure::InvalidInput(format!("`{field}` must not be empty")));
    }
    if value.len() > MAX_PROMPT_BYTES {
        return Err(ToolFailure::InvalidInput(format!("`{field}` exceeds maximum size of {MAX_PROMPT_BYTES} bytes")));
    }
    Ok(Some(value.to_owned()))
}

fn required_prompt(args: &Value, field: &str) -> Result<String, ToolFailure> {
    optional_prompt(args, field)?.ok_or_else(|| ToolFailure::InvalidInput(format!("`{field}` is required")))
}

fn optional_u32_bounded(args: &Value, field: &str, min: u32, max: u32) -> Result<Option<u32>, ToolFailure> {
    let Some(raw) = args.get(field).filter(|v| !v.is_null()) else { return Ok(None) };
    let value = raw.as_u64().ok_or_else(|| ToolFailure::InvalidInput(format!("`{field}` must be an integer")))?;
    let value = u32::try_from(value).map_err(|_| ToolFailure::InvalidInput(format!("`{field}` out of range ({min}..={max})")))?;
    if value < min || value > max {
        return Err(ToolFailure::InvalidInput(format!("`{field}` must be between {min} and {max}")));
    }
    Ok(Some(value))
}

fn optional_bool(args: &Value, field: &str) -> Result<Option<bool>, ToolFailure> {
    let Some(raw) = args.get(field).filter(|v| !v.is_null()) else { return Ok(None) };
    raw.as_bool().map(Some).ok_or_else(|| ToolFailure::InvalidInput(format!("`{field}` must be a boolean")))
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering};

    use easyhub_fsio::Unlaned;
    use easyhub_remote::access::PrincipalKind;

    use super::*;

    #[derive(Default)]
    struct MockBackend {
        calls: Mutex<Vec<String>>,
    }

    impl MockBackend {
        fn record(&self, name: &str) {
            self.calls.lock().unwrap().push(name.to_owned());
        }

        fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl DaemonControlBackend for MockBackend {
        async fn daemon_status(&self) -> Result<Value, String> {
            self.record("daemon_status");
            Ok(json!({ "serverVersion": "0.1.0", "serverInstanceId": "inst-1" }))
        }

        async fn thread_list(&self, params: ThreadListParams) -> Result<Value, String> {
            self.record("thread_list");
            Ok(json!({ "data": [{ "id": "t-1", "title": "demo" }], "limit": params.limit }))
        }

        async fn thread_read(&self, params: ThreadReadParams) -> Result<Value, String> {
            self.record("thread_read");
            Ok(json!({ "thread": { "id": params.thread_id.as_str(), "status": "idle" }, "items": [] }))
        }

        async fn thread_start(&self, params: ThreadStartParams) -> Result<Value, String> {
            self.record("thread_start");
            Ok(json!({ "thread": { "id": "t-new", "projectPath": params.project_path } }))
        }

        async fn turn_start(&self, params: TurnStartParams) -> Result<Value, String> {
            self.record("turn_start");
            Ok(json!({ "kind": "started", "threadId": params.thread_id.as_str(), "turnId": "turn-1" }))
        }

        async fn turn_interrupt(&self, params: TurnInterruptParams) -> Result<Value, String> {
            self.record("turn_interrupt");
            Ok(json!({ "cancelRequested": true, "threadId": params.thread_id.as_str() }))
        }

        async fn usage_stats(&self, _params: UsageGetUsageStatsParams) -> Result<Value, String> {
            self.record("usage_stats");
            Ok(json!({ "totalTokens": 1234 }))
        }
    }

    async fn bridge_post(port: u16, token: &str, body: Value) -> Result<Option<Value>, String> {
        let token = token.to_owned();
        let text = body.to_string();
        let (tx, rx) = tokio::sync::oneshot::channel();
        std::thread::spawn(move || {
            let res = easyhub_acp::mcp_bridge::post(port, &token, &text).map_err(|e| e.to_string());
            let _ = tx.send(res);
        });
        let raw = rx.await.map_err(|e| e.to_string())??;
        Ok(raw.map(|s| serde_json::from_str(&s).expect("valid JSON reply")))
    }

    #[tokio::test]
    async fn policy_store_enforces_least_privilege_attenuation_revocation_and_expiry() {
        let _ = easyhub_rt::testing::tokens();
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(AccessPolicyStore::new(dir.path()));
        let clock = Arc::new(AtomicU64::new(1_000));

        // Principal 1: Read-only (DaemonRead + WorkspaceRead).
        let read_perms = PermissionSet::singleton(DaemonPermission::DaemonRead).union(PermissionSet::singleton(DaemonPermission::WorkspaceRead));
        store.create_principal(&Unlaned, Some("svc-reader".to_owned()), PrincipalKind::Service, "Reader", read_perms, 1_000).unwrap();
        let (reader_cred, reader_token) = store.issue_service_token(&Unlaned, "svc-reader", "reader-tok", None, Some(5_000), 1_000).unwrap();

        // Principal 2: Read + Write, with credential attenuated to Read+Write.
        let rw_perms = read_perms.union(PermissionSet::singleton(DaemonPermission::WorkspaceWrite));
        store.create_principal(&Unlaned, Some("svc-orch".to_owned()), PrincipalKind::Service, "Orchestrator", rw_perms, 1_000).unwrap();
        let (_orch_cred, orch_token) = store.issue_service_token(&Unlaned, "svc-orch", "orch-tok", None, None, 1_000).unwrap();

        let backend = Arc::new(MockBackend::default());
        let clock_for_auth = clock.clone();
        let server = InboundMcpServer::start(
            InboundMcpAuth::PolicyStore { store: store.clone(), session_ceiling: None, now_ms: Arc::new(move || clock_for_auth.load(Ordering::SeqCst)) },
            backend.clone(),
        )
        .await
        .unwrap();
        let port = server.port();

        // Initialize + tools/list with read-only token: ONLY read tools appear.
        let init =
            bridge_post(port, &reader_token, json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18" } }))
                .await
                .unwrap()
                .unwrap();
        assert_eq!(init["result"]["serverInfo"]["name"], INBOUND_MCP_SERVER_NAME);

        let listed = bridge_post(port, &reader_token, json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" })).await.unwrap().unwrap();
        let tool_names: Vec<&str> = listed["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(tool_names, ["easyhub_daemon_status", "easyhub_thread_list", "easyhub_thread_status", "easyhub_usage_summary"]);

        // Read-only token attempting write tool fails closed with -32003 and never invokes backend.
        let denied = bridge_post(
            port,
            &reader_token,
            json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": { "name": "easyhub_thread_send", "arguments": { "threadId": "t-1", "prompt": "hi" } } }),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(denied["error"]["code"], JSONRPC_PERMISSION_DENIED);
        assert!(backend.calls().is_empty(), "denied write must never invoke backend");

        // Orchestrator token sees all 7 tools and can list, start, send, status, stop, and query usage.
        let all_listed = bridge_post(port, &orch_token, json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/list" })).await.unwrap().unwrap();
        assert_eq!(all_listed["result"]["tools"].as_array().unwrap().len(), InboundTool::ALL.len());

        for (req_id, tool_name, arguments) in [
            (10, "easyhub_daemon_status", json!({})),
            (11, "easyhub_thread_list", json!({ "limit": 10 })),
            (12, "easyhub_thread_start", json!({ "projectPath": "/tmp/ws", "prompt": "hello" })),
            (13, "easyhub_thread_send", json!({ "threadId": "t-1", "prompt": "continue" })),
            (14, "easyhub_thread_status", json!({ "threadId": "t-1", "lastItems": 5 })),
            (15, "easyhub_thread_stop", json!({ "threadId": "t-1" })),
            (16, "easyhub_usage_summary", json!({})),
        ] {
            let reply = bridge_post(
                port,
                &orch_token,
                json!({ "jsonrpc": "2.0", "id": req_id, "method": "tools/call", "params": { "name": tool_name, "arguments": arguments } }),
            )
            .await
            .unwrap()
            .unwrap();
            assert_eq!(reply["result"]["isError"], false, "{tool_name} failed: {reply}");
        }
        assert_eq!(backend.calls(), ["daemon_status", "thread_list", "thread_start", "turn_start", "thread_read", "turn_interrupt", "usage_stats"]);

        // Malicious / out-of-bounds inputs fail closed with -32602 without invoking backend.
        let before_invalid = backend.calls().len();
        let bad_cases = [
            json!({ "name": "easyhub_thread_list", "arguments": { "limit": 999 } }),
            json!({ "name": "easyhub_thread_list", "arguments": { "cwd": "   " } }),
            json!({ "name": "easyhub_thread_list", "arguments": { "unknownKey": true } }),
            json!({ "name": "easyhub_daemon_status", "arguments": { "extra": 1 } }),
            json!({ "name": "easyhub_thread_send", "arguments": { "threadId": "", "prompt": "hi" } }),
            json!({ "name": "easyhub_thread_send", "arguments": { "threadId": "t-1", "prompt": "x".repeat(MAX_PROMPT_BYTES + 1) } }),
            json!({ "name": "easyhub_thread_start", "arguments": { "provider": "openai" } }),
            json!({ "name": "easyhub_thread_start", "arguments": { "effort": "high" } }),
            json!({ "name": "easyhub_thread_start", "arguments": { "provider": "  ", "model": "gpt-5" } }),
        ];
        for (idx, params) in bad_cases.into_iter().enumerate() {
            let reply =
                bridge_post(port, &orch_token, json!({ "jsonrpc": "2.0", "id": 100 + idx, "method": "tools/call", "params": params })).await.unwrap().unwrap();
            assert_eq!(reply["error"]["code"], JSONRPC_INVALID_PARAMS, "case {idx}: {reply}");
        }
        assert_eq!(backend.calls().len(), before_invalid);

        // Revoking credential immediately rejects subsequent requests (HTTP 401).
        store.revoke_credential(&Unlaned, &reader_cred.id).unwrap();
        let revoked_err = bridge_post(port, &reader_token, json!({ "jsonrpc": "2.0", "id": 200, "method": "ping" })).await.unwrap_err();
        assert!(revoked_err.contains("401"), "revoked token must return 401: {revoked_err}");

        // Expired token immediately returns 401.
        let (_exp_cred, exp_token) = store.issue_service_token(&Unlaned, "svc-orch", "exp-tok", None, Some(2_000), 1_000).unwrap();
        clock.store(2_000, Ordering::SeqCst);
        let expired_err = bridge_post(port, &exp_token, json!({ "jsonrpc": "2.0", "id": 201, "method": "ping" })).await.unwrap_err();
        assert!(expired_err.contains("401"), "expired token must return 401: {expired_err}");
    }

    #[tokio::test]
    async fn session_ceiling_attenuates_permissions_and_rejects_escalation_fail_closed() {
        let _ = easyhub_rt::testing::tokens();
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(AccessPolicyStore::new(dir.path()));
        let rw = PermissionSet::singleton(DaemonPermission::WorkspaceRead).union(PermissionSet::singleton(DaemonPermission::WorkspaceWrite));
        store.create_principal(&Unlaned, Some("svc-a".to_owned()), PrincipalKind::Service, "A", rw, 100).unwrap();
        let (_cred, token) = store.issue_service_token(&Unlaned, "svc-a", "tok-a", None, None, 100).unwrap();

        // Attenuating session_ceiling to WorkspaceRead only hides and denies WorkspaceWrite.
        let attenuated = InboundMcpServer::start(
            InboundMcpAuth::PolicyStore {
                store: store.clone(),
                session_ceiling: Some(PermissionSet::singleton(DaemonPermission::WorkspaceRead)),
                now_ms: Arc::new(|| 100),
            },
            Arc::new(MockBackend::default()),
        )
        .await
        .unwrap();
        let listed = bridge_post(attenuated.port(), &token, json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" })).await.unwrap().unwrap();
        let names: Vec<&str> = listed["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["easyhub_thread_list", "easyhub_thread_status"]);

        // Requesting a session_ceiling above principal ceiling (DaemonManage) fails closed with HTTP 403.
        let escalated = InboundMcpServer::start(
            InboundMcpAuth::PolicyStore { store, session_ceiling: Some(PermissionSet::singleton(DaemonPermission::DaemonManage)), now_ms: Arc::new(|| 100) },
            Arc::new(MockBackend::default()),
        )
        .await
        .unwrap();
        let err = bridge_post(escalated.port(), &token, json!({ "jsonrpc": "2.0", "id": 2, "method": "ping" })).await.unwrap_err();
        assert!(err.contains("403"), "escalation attempt must return 403: {err}");
    }

    #[tokio::test]
    async fn stdio_dispatch_line_enforces_bounds_and_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(AccessPolicyStore::new(dir.path()));
        let perms = PermissionSet::singleton(DaemonPermission::DaemonRead);
        store.create_principal(&Unlaned, Some("svc-stdio".to_owned()), PrincipalKind::Service, "Stdio", perms, 100).unwrap();
        let (_cred, token) = store.issue_service_token(&Unlaned, "svc-stdio", "tok", None, None, 100).unwrap();
        let grant = store.authenticate_cached_service_token(&token, 100).unwrap().open_session(None).unwrap();
        let dispatcher = InboundMcpDispatcher::new(InboundMcpAuth::ScopedBearer { token, grant: grant.clone() }, Arc::new(MockBackend::default()));

        let ok_line = dispatcher
            .dispatch_line(&grant, r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"easyhub_daemon_status","arguments":{}}}"#)
            .await
            .unwrap();
        let ok_json: Value = serde_json::from_str(&ok_line).unwrap();
        assert_eq!(ok_json["result"]["isError"], false);

        let denied_line = dispatcher
            .dispatch_line(&grant, r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"easyhub_thread_stop","arguments":{"threadId":"t-1"}}}"#)
            .await
            .unwrap();
        let denied_json: Value = serde_json::from_str(&denied_line).unwrap();
        assert_eq!(denied_json["error"]["code"], JSONRPC_PERMISSION_DENIED);

        // Non-object JSON-RPC message and invalid `id` types fail closed with -32600 (never silent 202).
        let non_obj: Value = serde_json::from_str(&dispatcher.dispatch_line(&grant, "123").await.unwrap()).unwrap();
        assert_eq!(non_obj["error"]["code"], -32600);
        let bad_id: Value = serde_json::from_str(&dispatcher.dispatch_line(&grant, r#"{"jsonrpc":"2.0","id":{},"method":"ping"}"#).await.unwrap()).unwrap();
        assert_eq!(bad_id["error"]["code"], -32600);

        // Oversized tool reply strictly fits within MAX_TOOL_RESPONSE_BYTES including its truncation marker.
        let giant = mcp_tool_text(json!({ "blob": "A".repeat(MAX_TOOL_RESPONSE_BYTES * 2) }), false);
        let rendered = giant["content"][0]["text"].as_str().unwrap();
        assert!(rendered.len() <= MAX_TOOL_RESPONSE_BYTES, "rendered len {} exceeded cap {MAX_TOOL_RESPONSE_BYTES}", rendered.len());
        assert!(rendered.contains("[truncated "));
    }
}
