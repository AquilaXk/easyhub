//! The tool half of a round: guards that answer a call without running it,
//! the policy and approval wait, concurrent execution, and the ordered commit
//! of results.
//!
//! Calls start together unless one of the ordering barriers holds a call back
//! ([`crate::barriers`]); results are committed in the assistant's call order, so the
//! transcript never depends on which call finished first.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use std::time::Instant;

use base64::Engine;
use easyhub_core_api::domain::approval::ApprovalGate;
use easyhub_core_api::domain::common::AbsPath;
use easyhub_core_api::domain::fs::FileService;
use easyhub_core_api::domain::process::ProcessManager;
use easyhub_core_api::domain::provider::BinarySource;
use easyhub_core_api::domain::provider::Content;
use easyhub_core_api::domain::provider::ContentPart;
use easyhub_core_api::domain::provider::ImageSource;
use easyhub_core_api::domain::provider::ScopedCacheSource;
use easyhub_core_api::domain::provider::ToolCall;
use easyhub_core_api::domain::provider::ToolDefinition;
use easyhub_core_api::domain::tool::CallOptions;
use easyhub_core_api::domain::tool::EditOccurrence;
use easyhub_core_api::domain::tool::ImageData;
use easyhub_core_api::domain::tool::ProgressSink;
use easyhub_core_api::domain::tool::SurfaceKind;
use easyhub_core_api::domain::tool::Tool;
use easyhub_core_api::domain::tool::ToolContext;
use easyhub_core_api::domain::tool::ToolError;
use easyhub_core_api::domain::tool::ToolErrorCode;
use easyhub_core_api::domain::tool::ToolIo;
use easyhub_core_api::domain::tool::ToolNotify;
use easyhub_core_api::domain::tool::ToolOutcome;
use easyhub_core_api::domain::tool::ToolOutput;
use easyhub_core_api::domain::tool::ToolPart;
use easyhub_core_api::domain::tool::ToolSpec;
use easyhub_protocol::ApprovalResolution;
use easyhub_protocol::JsonValue;
use easyhub_protocol::ThreadId;
use easyhub_protocol::ToolCallId;
use easyhub_protocol::TurnId;
use easyhub_rt::Scope;
use easyhub_rt::Scoped;
use easyhub_rt::TaskClass;
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

use crate::env::Clock;
use crate::env::GateAsk;
use crate::env::GateCall;
use crate::env::GateDecision;
use crate::env::RunEvent;
use crate::env::Stage;
use crate::env::ToolBatch;
use crate::env::ToolBatchCall;
use crate::env::ToolGate;
use crate::env::TurnGuards;
use crate::env::or_cancelled;
use crate::limits;
use crate::message::AgentMessage;
use crate::message::Source;
use crate::message::ToolKind;
use crate::message::ToolTiming;
use crate::response::ModelResponse;
use crate::response::tool_call_message;
use crate::run::AgentError;
use crate::run::Run;

/// Consecutive identical-and-failing calls tolerated before the loop refuses
/// to re-execute and steers the model to change approach.
pub const REPEAT_FAIL_LIMIT: u32 = 3;

// WHY: halts infinite identical-output success loops after 5 repeats while
// tolerating normal 2-4x verification or polling checks.
pub const NO_PROGRESS_REPEAT_LIMIT: u32 = 5;

// WHY: bounds sliding-window memory and scan cost to 20 observations while
// detecting 1..4-call repeating no-progress cycles.
const NO_PROGRESS_WINDOW: usize = 20;

// WHY: scans only the recent tail of failed tool output so multi-megabyte build
// logs never incur slow regex scans.
const MAX_ERROR_DIAGNOSTIC_SCAN_BYTES: usize = 50_000;

// WHY: bounds pre-write syntax validation latency and memory on large data files.
const MAX_SYNTAX_CHECK_BYTES: usize = 2 * 1024 * 1024;

// WHY: fingerprints large tool results in O(1) bounded work by hashing the head,
// total byte length, and tail.
const MAX_OUTPUT_DIGEST_EDGE_BYTES: usize = 65_536;

// ---------------------------------------------------------------------------
// Per-tool loading policy (immediate vs on-demand)
// ---------------------------------------------------------------------------

/// Controls whether a tool's full schema is sent immediately in the initial tool list
/// or loaded on demand via tool search (`defer_loading: true`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolLoadMode {
    Immediate,
    OnDemand,
}

/// Per-tool loading policy combining built-in defaults with user/session overrides.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ToolLoadingPolicy {
    defaults: HashMap<String, ToolLoadMode>,
    overrides: HashMap<String, ToolLoadMode>,
}

impl ToolLoadingPolicy {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_default(mut self, tool_name: impl Into<String>, mode: ToolLoadMode) -> Self {
        self.defaults.insert(tool_name.into(), mode);
        self
    }

    pub fn set_override(&mut self, tool_name: impl Into<String>, mode: ToolLoadMode) {
        self.overrides.insert(tool_name.into(), mode);
    }

    pub fn clear_override(&mut self, tool_name: &str) {
        self.overrides.remove(tool_name);
    }

    /// Resolves effective loading mode for `tool_name`: explicit override beats default,
    /// falling back to `fallback` (or `Immediate` when unconfigured).
    pub fn resolve(&self, tool_name: &str, fallback: ToolLoadMode) -> ToolLoadMode {
        self.overrides.get(tool_name).or_else(|| self.defaults.get(tool_name)).copied().unwrap_or(fallback)
    }

    /// Applies this policy to a slice of tool definitions, setting `defer_loading` cleanly.
    pub fn apply_to_definitions(&self, defs: &mut [ToolDefinition]) {
        for def in defs {
            let fallback = if def.defer_loading { ToolLoadMode::OnDemand } else { ToolLoadMode::Immediate };
            def.defer_loading = self.resolve(&def.name, fallback) == ToolLoadMode::OnDemand;
        }
    }
}

// ---------------------------------------------------------------------------
// Tool set and environment
// ---------------------------------------------------------------------------

/// The tools of a surface, looked up by canonical name or declared alias. An
/// unknown name is unknown: nothing is fuzzy-matched.
#[derive(Clone)]
pub struct ToolSet {
    tools: Arc<Vec<Arc<dyn Tool>>>,
    index: Arc<HashMap<String, usize>>,
    /// The declared aliases by their lower-case spelling: the names of other agent CLIs are answered in any case
    /// (`isExternalAdapterTool` lower-cases the name it is given).
    folded: Arc<HashMap<String, usize>>,
    /// Names typo aliases, case variants and did-you-mean suggestions are
    /// drawn from (the builtin tools; other tools match exactly only).
    builtin: Arc<Vec<String>>,
    /// The set is a delegated agent's: a tool with an agent text (`Tool::agent_spec`) shows that.
    agent: bool,
    /// Where a call to a tool the surface does not offer is looked up (see [`ToolSet::with_registry`]).
    registry: Option<Registry>,
    /// Catalog tools nothing registered runs, with why: a call to one is answered with the reason, not as unknown.
    unavailable: Arc<HashMap<String, String>>,
}

#[derive(Clone)]
struct Registry {
    resolver: Arc<dyn easyhub_tools::policy::ToolResolver>,
    scope: Option<String>,
}

impl ToolSet {
    pub fn new(tools: Vec<Arc<dyn Tool>>) -> Self {
        let builtin = tools.iter().map(|t| t.spec().name.clone()).collect();
        Self::with_builtins(tools, builtin)
    }

    pub fn with_builtins(tools: Vec<Arc<dyn Tool>>, builtin: Vec<String>) -> Self {
        let mut index = HashMap::new();
        let mut folded = HashMap::new();
        for (i, tool) in tools.iter().enumerate() {
            let spec = tool.spec();
            index.insert(spec.name.clone(), i);
            for alias in &spec.aliases {
                index.entry(alias.clone()).or_insert(i);
                folded.entry(alias.to_lowercase()).or_insert(i);
            }
        }
        Self {
            tools: Arc::new(tools),
            index: Arc::new(index),
            folded: Arc::new(folded),
            builtin: Arc::new(builtin),
            agent: false,
            registry: None,
            unavailable: Arc::default(),
        }
    }

    /// The catalog tools this session cannot run (`name` to reason), so a call to one says so.
    #[must_use]
    pub fn with_unavailable(mut self, unavailable: HashMap<String, String>) -> Self {
        self.unavailable = Arc::new(unavailable);
        self
    }

    /// The text a call to `name` is answered with when [`Self::resolve`] finds no tool.
    pub fn unknown_message(&self, name: &str) -> String {
        match self.unavailable.get(name) {
            Some(reason) => crate::text::unavailable_tool_message(name, reason),
            None => crate::text::unknown_tool_message(name, &self.builtin_names()),
        }
    }

    /// A call to a tool the surface does not offer (a deferred tool of a bridge session, reached by
    /// `call_tool` or called by its name) runs the tool the registry knows under that name. The surface's own
    /// refusals (allowlist, denied tools, read-only) are the gate's and come before this.
    #[must_use]
    pub fn with_registry(mut self, resolver: Arc<dyn easyhub_tools::policy::ToolResolver>, scope: Option<String>) -> Self {
        self.registry = Some(Registry { resolver, scope });
        self
    }

    /// The set a delegated agent's session is sent (`bindAgentOwner`).
    #[must_use]
    pub fn for_agent(mut self, agent: bool) -> Self {
        self.agent = agent;
        self
    }

    /// A tool of the surface.
    pub fn get(&self, name: &str) -> Option<&Arc<dyn Tool>> {
        self.index.get(name).or_else(|| self.folded.get(&name.to_lowercase())).map(|i| &self.tools[*i])
    }

    /// The tool a call runs: one of the surface, else the registry's.
    pub fn resolve(&self, name: &str) -> Option<Arc<dyn Tool>> {
        let hit = self.get(name);
        // A name the surface reaches only through another tool's alias (`terminal` is an alias of the foreign `run` adapter)
        // yields to a registered tool of exactly that name: a deferred tool called by its name runs, it is not refused as foreign.
        if let Some(tool) = hit
            && tool.spec().name == name
        {
            return Some(tool.clone());
        }
        let registered = self.registry.as_ref().and_then(|r| r.resolver.resolve(r.scope.as_deref(), name));
        match (hit, registered) {
            (_, Some(tool)) if tool.spec().name == name => Some(tool),
            (Some(tool), _) => Some(tool.clone()),
            (None, registered) => registered,
        }
    }

    /// What a call to `call_tool` stands for, when the surface carries a projecting tool under that
    /// name (a bridge session): the call of its target, or the text the call is answered with.
    pub(crate) fn project(&self, thread: &easyhub_protocol::ThreadId, call: &ToolCall) -> Projection {
        // A call the provider could not parse is never projected: it is answered with the retry notice as it stands.
        if call.name != "call_tool" || is_invalid_args_marker(&call.arguments) {
            return Projection::Plain;
        }
        let Some(projection) = self.get("call_tool").and_then(|tool| tool.projection()) else {
            return Projection::Plain;
        };
        match projection.project(thread, &call.arguments) {
            Ok((name, arguments)) => Projection::Target(ToolCall { id: call.id.clone(), name, arguments, native_type: None }),
            Err(text) => Projection::Refused(text),
        }
    }

    pub fn builtin_names(&self) -> Vec<&str> {
        self.builtin.iter().map(String::as_str).collect()
    }

    pub(crate) fn reuse_invocation(&self, call: &ToolCall) -> Option<ToolCall> {
        let tool = self.resolve(&call.name)?;
        let mut call = call.clone();
        crate::coerce::coerce_args_to_schema(&mut call.arguments, &self.spec_of(&tool).input_schema);
        Some(call)
    }

    /// A typo alias or case variant of a surface tool name, as the canonical
    /// name; the name itself otherwise.
    pub fn canonical(&self, name: &str) -> String {
        crate::text::canonical_name(name, self.builtin.iter().map(String::as_str)).unwrap_or(name).to_owned()
    }

    /// Whether the tool declares every call of it read-only (`readOnlyHint`).
    pub(crate) fn declares_read_only(&self, name: &str) -> bool {
        self.resolve(name).is_some_and(|t| t.spec().annotations.read_only_hint == Some(true))
    }

    /// Whether the call changes nothing: its tool declares every call read-only, or its arguments name one of the reading
    /// operations of a tool that has writing ones too ([`operation_reads`]).
    pub(crate) fn call_read_only(&self, name: &str, args: &JsonValue) -> bool {
        self.resolve(name).is_some_and(|tool| tool.spec().annotations.read_only_hint == Some(true) || operation_reads(&tool.spec().name, args))
    }

    /// Whether the call can record an argument-validation failure ([`RepeatGuards::record`]): its arguments, coerced as it
    /// runs with them, break its tool's declared input schema. Known from the call alone before its tool runs; a call whose
    /// tool or schema validator cannot be had can, and one whose arguments did not parse never reaches a tool.
    pub(crate) fn may_fail_validation(&self, call: &ToolCall) -> bool {
        if is_invalid_args_marker(&call.arguments) {
            return false;
        }
        let Some(tool) = self.resolve(&call.name) else {
            return true;
        };
        let schema = &self.spec_of(&tool).input_schema;
        let mut args = call.arguments.clone();
        crate::coerce::coerce_args_to_schema(&mut args, schema);
        !jsonschema::validator_for(schema).is_ok_and(|validator| validator.is_valid(&args))
    }

    /// The definition of `tool` on this set's surface: a delegated agent's own text and schema where
    /// the tool has them (`bindAgentOwner`), the Lead's otherwise. The model is sent it, and a call's
    /// arguments are coerced to it.
    pub(crate) fn spec_of<'a>(&self, tool: &'a Arc<dyn Tool>) -> &'a ToolSpec {
        if self.agent { tool.agent_spec().unwrap_or_else(|| tool.spec()) } else { tool.spec() }
    }

    /// What the model is sent. A `public: false` tool stays in the set (a rewritten call reaches it by
    /// name) but is never listed.
    pub fn definitions(&self) -> Vec<ToolDefinition> {
        self.tools
            .iter()
            .filter(|tool| tool.spec().public)
            .map(|tool| {
                let spec = self.spec_of(tool);
                ToolDefinition {
                    name: spec.name.clone(),
                    description: spec.description.clone(),
                    input_schema: spec.input_schema.clone(),
                    defer_loading: false,
                    freeform: tool.freeform().cloned(),
                }
            })
            .collect()
    }

    /// A read-only result may stand in for an identical call in the same turn
    /// (`isToolCallDedupEligible`): the call is read-only ([`Self::call_read_only`]), and the
    /// loaders (`load_tool`, `tool_search`) are read-only but must run to report state.
    pub(crate) fn dedup_eligible(&self, name: &str, args: &JsonValue) -> bool {
        !matches!(name, "load_tool" | "tool_search") && self.call_read_only(name, args)
    }
}

/// Whether a call of the tool `name`, whose other calls write, names one of its reading operations, as the tool classifies
/// its own operations.
fn operation_reads(name: &str, args: &JsonValue) -> bool {
    match name {
        "git" => !easyhub_tools::git::git_call_mutates(args),
        "github" => !easyhub_tools::github::github_call_mutates(args),
        "agent" => !easyhub_tools::orch::agent::agent_call_mutates(args),
        "todo" => !easyhub_tools::state::todo::todo_call_mutates(args),
        "task" => !easyhub_tools::exec::task_call_mutates(args),
        "browser" => !easyhub_tools::desktop::browser::browser_call_mutates(args),
        "memory" => !easyhub_tools::orch::service::memory_call_mutates(args),
        "tidy" => !easyhub_tools::orch::service::tidy_call_mutates(args),
        "media" => !easyhub_tools::orch::service::media_call_mutates(args),
        _ => false,
    }
}

/// What a call is, once a projecting tool has had its say ([`ToolSet::project`]).
pub(crate) enum Projection {
    /// The call is its own: nothing projects it.
    Plain,
    /// The call of the tool a wire `call_tool` names, under the wire call's id.
    Target(ToolCall),
    /// The wire call names no tool: it is answered with this text and nothing runs.
    Refused(String),
}

/// How long a tool call may run, from its spec.
pub type DeadlineFn = Arc<dyn Fn(&ToolSpec) -> Option<Duration> + Send + Sync>;

/// The session's folder as it stands now (`resolveLiveToolCwd`: the session's own `cwd`, which a Project switch inside the
/// turn updates in place); none when the session holds none, and a call then starts in the folder its turn began in.
pub type LiveCwd = Arc<dyn Fn() -> Option<AbsPath> + Send + Sync>;

/// What every tool call of a run shares.
#[derive(Clone)]
pub struct ToolEnv {
    pub thread_id: ThreadId,
    pub turn_id: TurnId,
    pub cwd: AbsPath,
    pub surface: SurfaceKind,
    pub io: ToolIo,
    pub approvals: Arc<dyn ApprovalGate>,
    pub files: Arc<dyn FileService>,
    pub processes: Arc<dyn ProcessManager>,
    pub progress: Arc<dyn ProgressSink>,
    /// The per-call deadline of a tool (read-only I/O), if any.
    pub deadline_of: Option<DeadlineFn>,
    /// A worker turn's own completion hook (`AgentTurn.hooks.notify`, Node `notifyFn`): every
    /// call carries it in its options, and background work the call leaves running reports its
    /// completion through it before falling back to the owner's default delivery.
    pub notify: Option<ToolNotify>,
    /// The turn review the edit tools publish their per-call card diff to (`registerEditToolUiDiff`).
    pub review: Option<Arc<dyn easyhub_core_api::turn_review::TurnReviewApi>>,
}

// ---------------------------------------------------------------------------
// Signatures and the repeat-failure guards
// ---------------------------------------------------------------------------

/// `_intraTurnSig`: the arguments as JSON with their top-level keys sorted; nested objects keep the order they came in.
pub(crate) fn call_signature(name: &str, args: &JsonValue) -> String {
    let body = match args {
        JsonValue::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
            let members: Vec<String> = keys
                .into_iter()
                .map(|key| format!("{}:{}", easyhub_js::json_stringify(&JsonValue::String(key.clone())), easyhub_js::json_stringify(&map[key])))
                .collect();
            format!("{{{}}}", members.join(","))
        }
        other => easyhub_js::json_stringify(other),
    };
    format!("{name}:{body}")
}

const FAILURE_PATH_KEYS: [&str; 9] = ["base_path", "cwd", "dir", "dir_path", "directory", "file_path", "files", "path", "paths"];

/// Node `path.resolve(cwd, value)`: the path against `cwd`, with `.` and `..` removed and no file system consulted.
pub(crate) fn resolve_lexically(value: &str, cwd: &std::path::Path) -> String {
    let path = std::path::Path::new(value);
    let joined = if path.is_absolute() { path.to_path_buf() } else { cwd.join(path) };
    let mut clean = std::path::PathBuf::new();
    for component in joined.components() {
        match component {
            std::path::Component::ParentDir => {
                clean.pop();
            }
            std::path::Component::CurDir => {}
            other => clean.push(other.as_os_str()),
        }
    }
    clean.to_string_lossy().into_owned()
}

const MCP_TOOL_PREFIX: &str = "mcp__plugin_easyhub_easyhub__";

pub(crate) fn arg_shape(value: &JsonValue) -> String {
    match value {
        JsonValue::Null => "null".into(),
        JsonValue::Array(items) => format!("array[{}]", items.iter().map(arg_shape).collect::<Vec<_>>().join(",")),
        JsonValue::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
            format!("{{{}}}", keys.into_iter().map(|k| format!("{k}:{}", arg_shape(&map[k]))).collect::<Vec<_>>().join(","))
        }
        JsonValue::Bool(_) => "boolean".into(),
        JsonValue::Number(_) => "number".into(),
        JsonValue::String(_) => "string".into(),
    }
}

/// The cycle length when `signature` would continue a 1..5-call pattern that
/// already repeated `limit` times in `history` (executed failures only);
/// otherwise 0.
fn pattern_would_continue(history: &[String], signature: &str, limit: u32) -> usize {
    let n = history.len();
    let limit = limit as usize;
    if limit == 0 {
        return 0;
    }
    for cycle_len in 1..=5 {
        let required = cycle_len * limit;
        if n < required {
            continue;
        }
        let start = n - required;
        let cycle = &history[start..start + cycle_len];
        if (0..required).all(|i| history[start + i] == cycle[i % cycle_len]) && signature == cycle[0] {
            return cycle_len;
        }
    }
    0
}

/// Returns `(count, cycle_len)` when `sig` would continue a no-progress success
/// loop in `window`: either the same `(sig, latest_digest)` appeared `>= limit`
/// times in the window, or a 2..=4-call `(sig, digest)` cycle repeated at least
/// `REPEAT_FAIL_LIMIT` times at the tail and starts with `sig`.
fn no_progress_would_continue(window: &[(String, [u8; 16], bool)], sig: &str, limit: u32) -> (u32, usize) {
    let Some((_, latest_digest, _)) = window.iter().rev().find(|(s, _, _)| s == sig) else {
        return (0, 0);
    };
    let same_count = window.iter().filter(|(s, d, _)| s == sig && d == latest_digest).count() as u32;
    if same_count >= limit {
        return (same_count, 1);
    }
    let n = window.len();
    let cycle_limit = REPEAT_FAIL_LIMIT as usize;
    for cycle_len in 2..=4 {
        let required = cycle_len * cycle_limit;
        if n < required {
            continue;
        }
        let start = n - required;
        let cycle = &window[start..start + cycle_len];
        if (0..required).all(|i| window[start + i].0 == cycle[i % cycle_len].0 && window[start + i].1 == cycle[i % cycle_len].1) && cycle[0].0 == sig {
            return (REPEAT_FAIL_LIMIT, cycle_len);
        }
    }
    (0, 0)
}

/// Bounded 128-bit SHA-256 fingerprint of a tool result's content for
/// no-progress loop detection (hashes head + total length + tail).
pub(crate) fn content_digest(content: &Content) -> [u8; 16] {
    fn feed_bounded(hasher: &mut Sha256, bytes: &[u8]) {
        hasher.update((bytes.len() as u64).to_le_bytes());
        if bytes.len() <= MAX_OUTPUT_DIGEST_EDGE_BYTES * 2 {
            hasher.update(bytes);
        } else {
            hasher.update(&bytes[..MAX_OUTPUT_DIGEST_EDGE_BYTES]);
            hasher.update(&bytes[bytes.len() - MAX_OUTPUT_DIGEST_EDGE_BYTES..]);
        }
    }
    let mut hasher = Sha256::new();
    match content {
        Content::Text(text) => {
            hasher.update(b"T");
            feed_bounded(&mut hasher, text.as_bytes());
        }
        Content::Parts(parts) => {
            hasher.update(b"P");
            hasher.update((parts.len() as u64).to_le_bytes());
            for part in parts {
                match part {
                    ContentPart::Text(text, _) => {
                        hasher.update(b"t");
                        feed_bounded(&mut hasher, text.as_bytes());
                    }
                    ContentPart::Image(ImageSource::Base64 { mime_type, data, .. }) => {
                        hasher.update(b"ib");
                        feed_bounded(&mut hasher, mime_type.as_bytes());
                        feed_bounded(&mut hasher, data.as_bytes());
                    }
                    ContentPart::Image(ImageSource::Url(url)) => {
                        hasher.update(b"iu");
                        feed_bounded(&mut hasher, url.as_bytes());
                    }
                    ContentPart::Image(ImageSource::FileId(id)) => {
                        hasher.update(b"if");
                        feed_bounded(&mut hasher, id.as_bytes());
                    }
                    ContentPart::File { source, mime_type, filename, text } => {
                        hasher.update(b"f");
                        match source {
                            BinarySource::Base64(data) => {
                                hasher.update(b"b");
                                feed_bounded(&mut hasher, data.as_bytes());
                            }
                            BinarySource::AttachmentRef(reference) => {
                                hasher.update(b"r");
                                feed_bounded(&mut hasher, reference.as_bytes());
                            }
                        }
                        feed_bounded(&mut hasher, mime_type.as_bytes());
                        if let Some(name) = filename {
                            feed_bounded(&mut hasher, name.as_bytes());
                        }
                        if let Some(t) = text
                            && let Some(kind) = &t.kind
                        {
                            feed_bounded(&mut hasher, kind.as_bytes());
                        }
                    }
                    ContentPart::Document { source, title } => {
                        hasher.update(b"d");
                        if let Some(title) = title {
                            feed_bounded(&mut hasher, title.as_bytes());
                        }
                        match source {
                            easyhub_core_api::domain::provider::DocumentSource::Base64 { media_type, data } => {
                                hasher.update(b"b");
                                feed_bounded(&mut hasher, media_type.as_bytes());
                                feed_bounded(&mut hasher, data.as_bytes());
                            }
                            easyhub_core_api::domain::provider::DocumentSource::Text { media_type, data } => {
                                hasher.update(b"t");
                                if let Some(mt) = media_type {
                                    feed_bounded(&mut hasher, mt.as_bytes());
                                }
                                feed_bounded(&mut hasher, data.as_bytes());
                            }
                            easyhub_core_api::domain::provider::DocumentSource::Content(val) => {
                                hasher.update(b"c");
                                let s = easyhub_js::json_stringify(val);
                                feed_bounded(&mut hasher, s.as_bytes());
                            }
                        }
                    }
                }
            }
        }
    }
    let digest = hasher.finalize();
    let mut out = [0u8; 16];
    out.copy_from_slice(&digest[..16]);
    out
}

/// Cross-iteration repeat-failure, no-progress success, and error-signature
/// guards. Distinct from the intra-turn dedup: when the model re-issues an
/// identical normalized call that already failed [`REPEAT_FAIL_LIMIT`] times in
/// a row, or repeats a succeeding call with unchanged output
/// [`NO_PROGRESS_REPEAT_LIMIT`] times without workspace mutation, stop
/// re-executing — the result will not change and each retry burns a full model
/// round trip.
#[derive(Clone, Default, Debug, PartialEq, Eq, Hash)]
pub struct RepeatGuards {
    last: Option<(String, u32)>,
    history: Vec<String>,
    shape: Option<(String, u32)>,
    /// Bounded in-memory window of `(call_sig, output_digest, mutates_workspace)`
    /// for succeeding calls; never persisted to session records.
    no_progress: Vec<(String, [u8; 16], bool)>,
    /// Consecutive identical classified error signatures across tool calls;
    /// cleared on any success.
    error_sig: Option<(String, u32)>,
    /// A tool batch has recorded an outcome (or the session record carried the keys): Node's
    /// `session._repeat*` fields exist from then on.
    kept: bool,
}

/// Which guard answers a call ([`RepeatGuards::skip`]).
enum Answer {
    /// The same normalized call failed in a row, or continues a repeated failure pattern of `cycle` calls.
    Repeat { cycle: usize },
    /// Equivalent malformed arguments failed validation `count` times in a row.
    Shape { count: u32 },
    /// Identical succeeding call(s) repeated with unchanged output and no workspace progress.
    NoProgress { count: u32, cycle: usize },
}

/// Parameters for [`RepeatGuards::record_outcome`].
pub(crate) struct CallOutcome<'a> {
    pub(crate) failed: bool,
    pub(crate) sig: String,
    pub(crate) shape_sig: String,
    pub(crate) arg_failure: bool,
    pub(crate) output_digest: Option<[u8; 16]>,
    pub(crate) mutates_workspace: bool,
    pub(crate) error_sig: Option<&'a str>,
}
/// A call of a batch before the one judged, whose outcome is not recorded yet ([`RepeatGuards::could_answer`]).
pub(crate) enum Earlier {
    /// The batch answers it without running it, whatever the guards hold: it records nothing.
    Unrun,
    /// It runs and records its outcome under its guard keys; `guarded` when the repeat guards are asked first and may
    /// answer it instead, `malformed` when it can record a failed validation ([`ToolSet::may_fail_validation`]).
    Runs { sig: String, shape_sig: String, guarded: bool, malformed: bool },
}

impl RepeatGuards {
    /// The guards a session record carries (`_repeatFailGuard`, `_repeatFailHistory`, `_repeatArgShapeFailGuard`).
    pub fn from_saved(saved: &serde_json::Map<String, serde_json::Value>) -> Self {
        let guard = |key: &str| {
            let value = saved.get(key)?;
            Some((value.get("sig")?.as_str()?.to_owned(), u32::try_from(value.get("count")?.as_u64()?).ok()?))
        };
        let history = saved
            .get("_repeatFailHistory")
            .and_then(serde_json::Value::as_array)
            .map(|items| items.iter().filter_map(|item| item.as_str().map(str::to_owned)).collect())
            .unwrap_or_default();
        let kept = ["_repeatFailGuard", "_repeatFailHistory", "_repeatArgShapeFailGuard"].iter().any(|key| saved.contains_key(*key));
        Self { last: guard("_repeatFailGuard"), history, shape: guard("_repeatArgShapeFailGuard"), no_progress: Vec::new(), error_sig: None, kept }
    }

    /// The session record's `_repeat*` fields; empty until a tool batch recorded an outcome.
    pub fn to_saved(&self) -> serde_json::Map<String, serde_json::Value> {
        let mut saved = serde_json::Map::new();
        if !self.kept {
            return saved;
        }
        let guard = |slot: &Option<(String, u32)>| match slot {
            Some((sig, count)) => serde_json::json!({ "sig": sig, "count": count }),
            None => serde_json::Value::Null,
        };
        saved.insert("_repeatFailGuard".into(), guard(&self.last));
        saved.insert("_repeatFailHistory".into(), serde_json::json!(self.history));
        saved.insert("_repeatArgShapeFailGuard".into(), guard(&self.shape));
        saved
    }

    /// Whether a guard could answer the call keyed `(sig, shape_sig)` when its batch reaches it, once `earlier` (the calls
    /// of the batch before it whose outcomes are not recorded yet) have recorded theirs. Every state the guards can then
    /// be in is judged as [`Self::skip`] judges: each earlier call that runs is recorded by [`Self::record`] as a success,
    /// a failure or, when it is malformed, a failed validation, and one the batch answers unrun, or a guard answers in that
    /// state, records nothing.
    pub(crate) fn could_answer(&self, earlier: &[Earlier], sig: &str, shape_sig: &str) -> bool {
        if self.answer(sig, shape_sig).is_some() {
            return true;
        }
        // Conservative check for the no-progress success guard: simulate earlier
        // unrecorded calls succeeding with their previously observed digests so
        // both single-call streaks and 2..=4-call cycles wait for serial batch
        // recording instead of racing eagerly.
        if !self.no_progress.is_empty() || earlier.len() >= NO_PROGRESS_REPEAT_LIMIT as usize {
            let mut simulated = self.no_progress.clone();
            for call in earlier {
                let Earlier::Runs { sig: call_sig, .. } = call else { continue };
                let digest = simulated.iter().rev().find(|(s, _, _)| s == call_sig).map_or([0u8; 16], |(_, d, _)| *d);
                simulated.push((call_sig.clone(), digest, false));
                if simulated.len() > NO_PROGRESS_WINDOW {
                    let excess = simulated.len() - NO_PROGRESS_WINDOW;
                    simulated.drain(..excess);
                }
            }
            if no_progress_would_continue(&simulated, sig, NO_PROGRESS_REPEAT_LIMIT).0 > 0 {
                return true;
            }
        }
        let mut states = std::collections::HashSet::from([self.clone()]);
        for call in earlier {
            let Earlier::Runs { sig: call_sig, shape_sig: call_shape, guarded, malformed } = call else { continue };
            let outcomes: &[(bool, bool)] = if *malformed { &[(false, false), (true, false), (true, true)] } else { &[(false, false), (true, false)] };
            states = states
                .into_iter()
                .flat_map(|state| {
                    if *guarded && state.answer(call_sig, call_shape).is_some() {
                        return vec![state];
                    }
                    outcomes
                        .iter()
                        .map(|&(failed, arg_failure)| {
                            let mut next = state.clone();
                            next.record(failed, call_sig.clone(), call_shape.clone(), arg_failure);
                            next
                        })
                        .collect()
                })
                .collect();
        }
        states.iter().any(|state| state.answer(sig, shape_sig).is_some())
    }

    /// The guard that answers the call keyed `(sig, shape_sig)` in this state, if one does.
    fn answer(&self, sig: &str, shape_sig: &str) -> Option<Answer> {
        let cycle = pattern_would_continue(&self.history, sig, REPEAT_FAIL_LIMIT);
        let same = self.last.as_ref().is_some_and(|(last, count)| last == sig && *count >= REPEAT_FAIL_LIMIT);
        if same || cycle > 0 {
            return Some(Answer::Repeat { cycle });
        }
        if let Some((_, count)) = self.shape.as_ref().filter(|(s, count)| s == shape_sig && *count >= REPEAT_FAIL_LIMIT) {
            return Some(Answer::Shape { count: *count });
        }
        let (count, np_cycle) = no_progress_would_continue(&self.no_progress, sig, NO_PROGRESS_REPEAT_LIMIT);
        (count > 0).then_some(Answer::NoProgress { count, cycle: np_cycle })
    }

    pub(crate) fn skip(&self, name: &str, sig: &str, shape_sig: &str) -> Option<String> {
        Some(match self.answer(sig, shape_sig)? {
            Answer::Repeat { cycle } => {
                let detail = if cycle > 1 {
                    format!("A {cycle}-call normalized failure pattern repeated {REPEAT_FAIL_LIMIT} times")
                } else {
                    format!("Identical normalized `{name}` call failed {} times", self.last.as_ref().map_or(REPEAT_FAIL_LIMIT, |(_, c)| *c))
                };
                format!("[repeat-failure-guard] {detail}; not re-executed. Retry only after its inputs or subject change; otherwise leave it unresolved.")
            }
            Answer::Shape { count } => format!(
                "[repeat-argument-shape-guard] Equivalent malformed `{name}` arguments failed validation {count} times; not re-executed. Correct required fields or types before retrying."
            ),
            Answer::NoProgress { count, cycle } => {
                let detail = if cycle > 1 {
                    format!("A {cycle}-call no-progress loop repeated {count} times with unchanged outputs")
                } else {
                    format!("Identical `{name}` call succeeded {count} times with unchanged output")
                };
                format!("[no-progress-loop-guard] {detail}; not re-executed. Change inputs or approach, or stop calling tools and return your final answer.")
            }
        })
    }

    pub(crate) fn record(&mut self, failed: bool, sig: String, shape_sig: String, arg_failure: bool) {
        let _ = self.record_outcome(CallOutcome { failed, sig, shape_sig, arg_failure, output_digest: None, mutates_workspace: false, error_sig: None });
    }

    /// Records a call outcome together with its bounded result fingerprint and
    /// optional classified error signature. Returns `Some((sig, count))` when
    /// the same classified error signature has occurred `>= REPEAT_FAIL_LIMIT`
    /// times consecutively.
    pub(crate) fn record_outcome(&mut self, outcome: CallOutcome<'_>) -> Option<(String, u32)> {
        fn bump(slot: &Option<(String, u32)>, sig: &str) -> (String, u32) {
            match slot {
                Some((s, c)) if s == sig => (s.clone(), c + 1),
                _ => (sig.to_owned(), 1),
            }
        }
        let CallOutcome { failed, sig, shape_sig, arg_failure, output_digest, mutates_workspace, error_sig } = outcome;
        self.kept = true;
        if failed {
            self.last = Some(bump(&self.last, &sig));
            self.history.push(sig);
            if self.history.len() > 25 {
                let excess = self.history.len() - 25;
                self.history.drain(..excess);
            }
            self.shape = arg_failure.then(|| bump(&self.shape, &shape_sig));
            self.error_sig = error_sig.map(|esig| bump(&self.error_sig, esig));
            return self.error_sig.clone().filter(|(_, count)| *count >= REPEAT_FAIL_LIMIT);
        }

        self.last = None;
        self.history.clear();
        self.shape = None;
        self.error_sig = None;
        if let Some(digest) = output_digest {
            let prev_same = self.no_progress.iter().rev().find(|(s, _, _)| s == &sig).map(|(_, d, _)| *d == digest);
            if mutates_workspace {
                // A workspace mutation with new inputs/output invalidates prior
                // read observations, while retaining mutating observations so
                // alternating mutating no-progress cycles (e.g. shell A <-> B)
                // still get detected; an identical repeated write clears nothing.
                if prev_same != Some(true) {
                    self.no_progress.retain(|(_, _, was_mutating)| *was_mutating);
                    if prev_same == Some(false) {
                        self.no_progress.retain(|(s, _, _)| s != &sig);
                    }
                }
            } else if prev_same == Some(false) {
                // Same call produced different output: real progress, reset its streak.
                self.no_progress.retain(|(s, _, _)| s != &sig);
            }
            self.no_progress.push((sig, digest, mutates_workspace));
            if self.no_progress.len() > NO_PROGRESS_WINDOW {
                let excess = self.no_progress.len() - NO_PROGRESS_WINDOW;
                self.no_progress.drain(..excess);
            }
        }
        None
    }
}

// ---------------------------------------------------------------------------
// Error output signature classification & diagnostic hints
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ErrorCategory {
    ModuleNotFound,
    CommandNotFound,
    FileNotFound,
    SyntaxError,
    PermissionDenied,
    PortInUse,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ErrorDiagnostic {
    pub category: ErrorCategory,
    pub entity: String,
    pub signature: String,
    pub hint: String,
}

fn tail_slice_utf8(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut start = text.len() - max_bytes;
    while start < text.len() && !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}

/// Classifies classic deterministic failure signatures in a failed tool's
/// output (bounded tail scan) and returns an actionable diagnostic hint.
pub fn classify_error_signature(text: &str) -> Option<ErrorDiagnostic> {
    use regex::Regex;
    use std::sync::LazyLock;

    static IMPORT_FROM_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"ImportError:\s+cannot import name\s+['"][^'"]+['"]\s+from\s+['"]([^'"]+)['"]"#).expect("valid regex"));
    static MODULE_NOT_FOUND_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?:(?:ModuleNotFoundError|ImportError):\s+No module named\s+['"]([^'"]+)['"]|Cannot find module\s+['"]([^'"]+)['"]|unresolved import\s+`([^`]+)`)"#)
            .expect("valid regex")
    });
    static CMD_NOT_FOUND_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"(?:(?:/bin/sh|sh|bash|zsh):\s+(?:line\s+\d+:\s+)?)?([A-Za-z0-9_.\-]+):\s+command not found|['"]?([A-Za-z0-9_.\-]+)['"]?\s+is not recognized as an internal or external command"#,
        )
        .expect("valid regex")
    });
    static FILE_NOT_FOUND_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"(?:FileNotFoundError:\s+\[Errno 2\]\s+No such file or directory:\s+['"]([^'"]+)['"]|(?:cat|ls|head|tail):\s+['"]?([^:'"\n]+)['"]?:\s+No such file or directory|ENOENT:\s+no such file or directory(?:,\s+\w+\s+['"]([^'"]+)['"])?)"#,
        )
        .expect("valid regex")
    });
    static SYNTAX_LINE_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bline\s+(\d+)").expect("valid regex"));
    static SYNTAX_MSG_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"SyntaxError:\s*([^\n\r]+)").expect("valid regex"));
    static PERM_DENIED_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"(?:PermissionError:\s+\[Errno 13\]\s+Permission denied:\s+['"]([^'"]+)['"]|(?:bash|sh|zsh):\s+([^:\n]+):\s+Permission denied|EACCES:\s+permission denied(?:,\s+\w+\s+['"]([^'"]+)['"])?)"#,
        )
        .expect("valid regex")
    });
    static PORT_IN_USE_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?:Address already in use|EADDRINUSE|port\s+\d+\s+already in use|Errno 98)").expect("valid regex"));

    if text.is_empty() {
        return None;
    }
    let sample = tail_slice_utf8(text, MAX_ERROR_DIAGNOSTIC_SCAN_BYTES);

    if let Some(caps) = IMPORT_FROM_RE.captures(sample) {
        let pkg = caps[1].split('.').next().unwrap_or(&caps[1]).to_owned();
        return Some(ErrorDiagnostic {
            category: ErrorCategory::ModuleNotFound,
            signature: format!("MODULE_NOT_FOUND:{pkg}"),
            hint: format!(
                "[diagnostic-hint] Missing dependency or symbol '{pkg}'. Inspect the active interpreter, source imports, and dependency declarations before choosing a fix."
            ),
            entity: pkg,
        });
    }
    if let Some(caps) = MODULE_NOT_FOUND_RE.captures(sample) {
        let raw = caps.get(1).or_else(|| caps.get(2)).or_else(|| caps.get(3)).map(|m| m.as_str()).unwrap_or("unknown");
        let pkg = raw.split(['.', '/']).next().unwrap_or(raw).to_owned();
        return Some(ErrorDiagnostic {
            category: ErrorCategory::ModuleNotFound,
            signature: format!("MODULE_NOT_FOUND:{pkg}"),
            hint: format!("[diagnostic-hint] Missing module or crate '{pkg}'. Inspect the runtime environment and manifest dependencies before retrying."),
            entity: pkg,
        });
    }
    if let Some(caps) = CMD_NOT_FOUND_RE.captures(sample) {
        let cmd = caps.get(1).or_else(|| caps.get(2)).map(|m| m.as_str()).unwrap_or("unknown").to_owned();
        return Some(ErrorDiagnostic {
            category: ErrorCategory::CommandNotFound,
            signature: format!("COMMAND_NOT_FOUND:{cmd}"),
            hint: format!("[diagnostic-hint] Command '{cmd}' was not found in PATH. Check installed tools or invoke an available equivalent."),
            entity: cmd,
        });
    }
    if let Some(caps) = FILE_NOT_FOUND_RE.captures(sample) {
        let path = caps.get(1).or_else(|| caps.get(2)).or_else(|| caps.get(3)).map(|m| m.as_str().trim()).unwrap_or("unknown").to_owned();
        return Some(ErrorDiagnostic {
            category: ErrorCategory::FileNotFound,
            signature: format!("FILE_NOT_FOUND:{path}"),
            hint: format!("[diagnostic-hint] File '{path}' does not exist. Verify the path and working directory before retrying."),
            entity: path,
        });
    }
    if sample.contains("SyntaxError:") {
        let line = SYNTAX_LINE_RE.captures(sample).and_then(|c| c.get(1)).map(|m| m.as_str()).unwrap_or("?");
        let msg = SYNTAX_MSG_RE.captures(sample).and_then(|c| c.get(1)).map(|m| m.as_str().trim()).unwrap_or("invalid syntax");
        return Some(ErrorDiagnostic {
            category: ErrorCategory::SyntaxError,
            entity: line.to_owned(),
            signature: format!("SYNTAX_ERROR:line_{line}"),
            hint: format!("[diagnostic-hint] SyntaxError detected near line {line}: '{msg}'. Inspect the source around that line before editing."),
        });
    }
    if let Some(caps) = PERM_DENIED_RE.captures(sample) {
        let path = caps.get(1).or_else(|| caps.get(2)).or_else(|| caps.get(3)).map(|m| m.as_str().trim()).unwrap_or("unknown").to_owned();
        return Some(ErrorDiagnostic {
            category: ErrorCategory::PermissionDenied,
            signature: format!("PERMISSION_DENIED:{path}"),
            hint: format!("[diagnostic-hint] Permission denied on '{path}'. Check file permissions, ownership, or use an allowed path."),
            entity: path,
        });
    }
    if PORT_IN_USE_RE.is_match(sample) {
        return Some(ErrorDiagnostic {
            category: ErrorCategory::PortInUse,
            entity: "port".to_owned(),
            signature: "PORT_IN_USE".to_owned(),
            hint: "[diagnostic-hint] Network address/port is already in use. Inspect active listeners or bind to an ephemeral port.".to_owned(),
        });
    }
    None
}

/// Appends a diagnostic hint to a failed tool result when one applies and has
/// not already been provided by the tool itself.
pub(crate) fn append_error_diagnostic(content: &mut Content) -> Option<ErrorDiagnostic> {
    let text = match content {
        Content::Text(t) => t.as_str(),
        Content::Parts(parts) => parts.iter().find_map(|p| match p {
            ContentPart::Text(t, _) => Some(t.as_str()),
            _ => None,
        })?,
    };
    let diagnostic = classify_error_signature(text)?;
    let already_hinted = text.contains("[diagnostic-hint]")
        || (diagnostic.category == ErrorCategory::FileNotFound && (text.contains("Siblings:") || text.contains("relative paths resolve from")));
    if !already_hinted {
        append_text_to_content(content, &diagnostic.hint);
    }
    Some(diagnostic)
}

pub(crate) fn append_text_to_content(content: &mut Content, extra: &str) {
    match content {
        Content::Text(text) => {
            let mut next = text.to_string();
            if !next.is_empty() {
                next.push('\n');
            }
            next.push_str(extra);
            *content = Content::Text(next.into());
        }
        Content::Parts(parts) => {
            parts.push(ContentPart::Text(extra.to_owned(), None));
        }
    }
}

// ---------------------------------------------------------------------------
// Pre-write / pre-edit syntax verification
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum SyntaxFormat {
    Json,
    Xml,
}

fn syntax_format_for_path(file_path: &str) -> Option<SyntaxFormat> {
    let norm = file_path.replace('\\', "/");
    let file_name = norm.rsplit('/').next()?.to_ascii_lowercase();
    if file_name.ends_with(".json") {
        // tsconfig/jsconfig commonly use JSONC (comments and trailing commas).
        if file_name.starts_with("tsconfig") || file_name.starts_with("jsconfig") {
            return None;
        }
        return Some(SyntaxFormat::Json);
    }
    if [".xml", ".svg", ".plist", ".csproj", ".xhtml"].iter().any(|ext| file_name.ends_with(ext)) {
        return Some(SyntaxFormat::Xml);
    }
    None
}

/// Validates syntax for supported structured file formats (`.json`, `.xml`,
/// `.svg`, `.plist`, `.csproj`, `.xhtml`) within [`MAX_SYNTAX_CHECK_BYTES`].
/// Returns `Some(diagnostic)` when syntax is invalid, or `None` when valid or
/// unsupported/oversized.
pub fn verify_written_syntax(file_path: &str, content: &str) -> Option<String> {
    if file_path.is_empty() || content.trim().is_empty() || content.len() > MAX_SYNTAX_CHECK_BYTES {
        return None;
    }
    match syntax_format_for_path(file_path)? {
        SyntaxFormat::Json => {
            serde_json::from_str::<serde_json::Value>(content).err().map(|err| format!("Invalid JSON at line {}, column {}: {err}", err.line(), err.column()))
        }
        SyntaxFormat::Xml => crate::offload_synopsis::scan_xml_structure(content).err().map(|err| format!("Invalid XML: {err}")),
    }
}

async fn check_write_syntax(execution_name: &str, args: &JsonValue, ctx: &ToolContext) -> Option<(String, String)> {
    let raw_path = ["file_path", "path", "file"].iter().find_map(|key| args.get(*key).filter(|v| !v.is_null())).and_then(JsonValue::as_str)?;
    let path = easyhub_js::js_trim(raw_path);
    if path.is_empty() || syntax_format_for_path(path).is_none() {
        return None;
    }
    match execution_name {
        "write" => {
            // Match `WriteTool::call`, which accepts `contents`, `content`, or `file_text`.
            let content = ["contents", "content", "file_text"].iter().find_map(|key| args.get(*key).filter(|v| !v.is_null())).and_then(JsonValue::as_str)?;
            verify_written_syntax(path, content).map(|err| (path.to_owned(), err))
        }
        "edit" => {
            // Match `EditTool::string_args`: bail out on ambiguous canonical+alias
            // mismatch so `EditTool` emits its own ambiguity diagnostic.
            let mut chosen: [Option<&JsonValue>; 2] = [None, None];
            for (slot, (canonical, alias)) in [("old_string", "old_str"), ("new_string", "new_str")].into_iter().enumerate() {
                let (c, a) = (args.get(canonical), args.get(alias));
                if let (Some(c), Some(a)) = (c, a)
                    && c != a
                {
                    return None;
                }
                chosen[slot] = c.or(a);
            }
            let [Some(JsonValue::String(old_str)), Some(JsonValue::String(new_str))] = chosen else {
                return None;
            };
            let abs = AbsPath::new(std::path::PathBuf::from(resolve_lexically(path, ctx.cwd.as_path())))?;
            if old_str.is_empty() {
                // `EditTool` creates a missing file from `new_string` when `old_string == ""`.
                let missing =
                    matches!(ctx.files.stat(ctx.io.interactive, abs).await, Err(err) if err.kind == easyhub_core_api::domain::fs::FsErrorKind::NotFound);
                return if missing { verify_written_syntax(path, new_str).map(|err| (path.to_owned(), err)) } else { None };
            }
            let replace_all = match args.get("replace_all") {
                Some(JsonValue::Bool(b)) => *b,
                Some(JsonValue::String(s)) => s.eq_ignore_ascii_case("true"),
                _ => false,
            };
            let file_bytes = ctx
                .files
                .read(ctx.io.interactive, abs, easyhub_core_api::domain::fs::ReadRange { offset: 0, max_len: Some((MAX_SYNTAX_CHECK_BYTES + 1) as u64) })
                .await
                .ok()?;
            if file_bytes.bytes.len() > MAX_SYNTAX_CHECK_BYTES {
                return None;
            }
            let current = std::str::from_utf8(&file_bytes.bytes).ok()?;
            // Never block edits to a file that is already syntax-broken.
            if verify_written_syntax(path, current).is_some() {
                return None;
            }
            let spliced = if replace_all {
                let match_count = current.match_indices(old_str).count();
                if match_count == 0 {
                    return None;
                }
                // Check expanded byte length before allocating to prevent amplification DoS.
                let removed = match_count.saturating_mul(old_str.len());
                let added = match_count.saturating_mul(new_str.len());
                let predicted_len = current.len().saturating_sub(removed).saturating_add(added);
                if predicted_len > MAX_SYNTAX_CHECK_BYTES {
                    return None;
                }
                current.replace(old_str, new_str)
            } else {
                // Only validate unambiguous single-occurrence edits; let `edit`
                // report not-found or ambiguity conflicts itself.
                let mut matches = current.match_indices(old_str);
                let (pos, _) = matches.next()?;
                if matches.next().is_some() {
                    return None;
                }
                let predicted_len = current.len().saturating_sub(old_str.len()).saturating_add(new_str.len());
                if predicted_len > MAX_SYNTAX_CHECK_BYTES {
                    return None;
                }
                let mut out = String::with_capacity(predicted_len);
                out.push_str(&current[..pos]);
                out.push_str(new_str);
                out.push_str(&current[pos + old_str.len()..]);
                out
            };
            verify_written_syntax(path, &spliced).map(|err| (path.to_owned(), err))
        }
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// One call
// ---------------------------------------------------------------------------

pub(crate) struct Executed {
    pub(crate) message: AgentMessage,
    pub(crate) failed: bool,
    pub(crate) arg_failure: bool,
    /// The tool reported an ambiguous edit (`Conflict` with two matches or more: `isAmbiguousEditFailure`'s
    /// `old_string found N times`, never the `Conflict` of an anchor not found).
    pub(crate) conflict: bool,
    pub(crate) follow_ups: Vec<AgentMessage>,
    /// Served from the result cache: the id of the call that first delivered
    /// the body.
    pub(crate) cache_hit: Option<(String, crate::env::ReuseKind)>,
    pub(crate) reuse_write: Option<Box<dyn crate::env::ReuseWrite>>,
    /// The tool's result minus its `parts` and follow-ups (already in
    /// `message` / `follow_ups`); `None` for a call that did not run a tool.
    pub(crate) output: Option<ToolOutput>,
    /// The executor returned this text rather than throwing (a gate or hook denial): Node's early notice calls such
    /// a settled call a normal result, not an error.
    pub(crate) returned: bool,
    /// Dispatch to settle in ms (Node's `toolEndedAt - toolStartedAt`, the failure log's `tool_ms`); 0 for a
    /// call that did not run.
    pub(crate) tool_ms: i64,
    /// Every run of the call as (started, completed) ms when it ran more than once (Node's `executionIntervals`: an
    /// ambiguous edit's batch-group retry adds its run, failed or not); empty for one run, whose interval is its timing's.
    pub(crate) execution_intervals: Vec<(i64, i64)>,
}

impl Executed {
    pub(crate) fn error(call_id: &str, text: String) -> Self {
        Self {
            message: AgentMessage::tool_text(call_id, text, ToolKind::Error),
            failed: true,
            arg_failure: false,
            conflict: false,
            follow_ups: Vec::new(),
            cache_hit: None,
            reuse_write: None,
            output: None,
            returned: false,
            tool_ms: 0,
            execution_intervals: Vec::new(),
        }
    }

    /// The (started, completed) ms of each run of the call.
    pub(crate) fn intervals(&self) -> Vec<(i64, i64)> {
        if !self.execution_intervals.is_empty() {
            return self.execution_intervals.clone();
        }
        self.message.tool_timing.map(|t| vec![(t.execution_started_at, t.execution_completed_at)]).unwrap_or_default()
    }

    /// A call skipped, not run, because the earlier mutation it depends on failed (`waitForPreceding`).
    pub(crate) fn skipped(call_id: &str, text: String) -> Self {
        Self { message: AgentMessage::tool_text(call_id, text, ToolKind::Skipped), failed: false, ..Self::error(call_id, String::new()) }
    }

    /// A failure Node's executor returns as text (`return denial`): the call failed for the transcript, but it did
    /// not throw.
    pub(crate) fn returned(call_id: &str, text: String) -> Self {
        Self { returned: true, ..Self::error(call_id, text) }
    }
}

fn render_output(parts: Vec<ToolPart>) -> Content {
    let mut text_only = true;
    let mut rendered: Vec<ContentPart> = Vec::new();
    for part in parts {
        match part {
            ToolPart::Text(text) => rendered.push(ContentPart::Text(text, None)),
            ToolPart::Json(value) => rendered.push(ContentPart::Text(value.to_string(), None)),
            ToolPart::Image { mime, data, width, height } => {
                text_only = false;
                let source = match data {
                    ImageData::Bytes(bytes) => {
                        ImageSource::Base64 { data: base64::engine::general_purpose::STANDARD.encode(bytes), mime_type: mime, width, height }
                    }
                    ImageData::Blob(digest) => ImageSource::FileId(digest.as_str().to_owned()),
                };
                rendered.push(ContentPart::Image(source));
            }
            ToolPart::Document { mime, data } => {
                text_only = false;
                rendered.push(ContentPart::File {
                    source: BinarySource::Base64(base64::engine::general_purpose::STANDARD.encode(data)),
                    mime_type: mime,
                    filename: None,
                    text: None,
                });
            }
            ToolPart::File { mime, data, filename } => {
                text_only = false;
                rendered.push(ContentPart::File {
                    source: BinarySource::Base64(base64::engine::general_purpose::STANDARD.encode(data)),
                    mime_type: mime,
                    filename,
                    text: None,
                });
            }
        }
    }
    if text_only {
        let joined = rendered
            .into_iter()
            .filter_map(|part| match part {
                ContentPart::Text(text, _) => Some(text),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        Content::Text(joined.into())
    } else {
        Content::Parts(rendered)
    }
}

fn result_text_failed(content: &Content, name: &str, explicit_success: bool) -> bool {
    !explicit_success
        && matches!(content, Content::Text(body)
        if crate::result_kind::classify_result_kind(body, name) == crate::result_kind::ResultKind::Error)
}

fn denial_for_unapproved(name: &str, detail: &str) -> String {
    let detail = detail.trim_end_matches(|c: char| c == '.' || easyhub_js::is_js_space(c));
    format!("Error: tool \"{name}\" was not approved: {detail}. Do not retry it or reach the same result another way; report it.")
}

/// `isInvalidToolArgsMarker` (`providers/lib/openai-tool-args.mjs`).
pub(crate) fn is_invalid_args_marker(arguments: &JsonValue) -> bool {
    arguments.get("__invalidToolArgs").and_then(JsonValue::as_bool) == Some(true)
}

/// Every call that went through `executeBatchCall` is a completed call and its result carries a `toolTiming`\n/// (`completedToolResult`, `tool-batch/finalize.mjs:295`), a refusal, an invalid-argument notice or a skip included; only a call the\n/// batch answers beforehand (a duplicate, a guard, a limit) has none. A call that ran has its own marks already.
pub(crate) fn stamp_timing(mut executed: Executed, dispatch_started_at: i64, clock: &dyn Clock) -> Executed {
    if executed.message.tool_timing.is_none() {
        let now = clock.now_ms();
        executed.message.tool_timing = Some(ToolTiming {
            dispatch_started_at,
            execution_started_at: now,
            execution_completed_at: now,
            postprocess_started_at: now,
            result_completed_at: now,
        });
    }
    executed
}

/// How long an ended call keeps to hand back its partial output after its own signal fired
/// (Node `READ_ONLY_IO_PARTIAL_GRACE_MS`, `tool-exec/read-only-deadline.mjs`).
const TOOL_GRACE: Duration = Duration::from_millis(1_500);

/// The tools Node runs inside `runReadOnlyIoWithDeadline` (`READ_ONLY_IO_TOOL_NAMES`, `tool-exec/read-only-deadline.mjs:6`).
const READ_ONLY_IO_TOOL_NAMES: [&str; 12] = ["read", "head", "tail", "wc", "summary", "hex", "grep", "glob", "find", "find_files", "list", "tree"];

/// `READ_ONLY_IO_TIMEOUT_MS` (`read-only-deadline.mjs:20`).
const READ_ONLY_IO_TIMEOUT: Duration = Duration::from_millis(20_000);

/// The largest delay a JavaScript timer keeps (`setTimeout` fires a longer one after 1 ms).
const TIMER_MAX_MS: f64 = 2_147_483_647.0;

/// `readOnlyIoTimeoutMs` on the variable's text. A value past the timer's range departs from Node: Node's `setTimeout` fires
/// such a timer after 1 ms (a `TimeoutOverflowWarning`), so every read-only call times out; here it is no deadline, as the
/// deadline instant would overflow.
fn io_timeout_from(raw: &str) -> Option<Duration> {
    let raw = easyhub_js::js_trim(raw);
    if raw == "0" {
        return None;
    }
    let configured = easyhub_js::string_to_number(raw);
    if !(configured.is_finite() && configured > 0.0) {
        return Some(READ_ONLY_IO_TIMEOUT);
    }
    let ms = configured.floor().max(1.0);
    (ms <= TIMER_MAX_MS).then(|| Duration::from_millis(ms as u64))
}

/// The outer deadline establishes that no result was returned, not which phase consumed the budget.
fn read_only_io_timeout(name: &str, timeout: Option<Duration>) -> ToolError {
    ToolError::new(
        ToolErrorCode::DeadlineExceeded { partial: false },
        format!("Error: read-only I/O tool \"{name}\" exceeded its {}ms deadline with no result returned.", timeout.map_or(0, |t| t.as_millis())),
    )
}

/// What a read-only I/O call that settled inside the grace after its deadline gives back (`read-only-deadline.mjs:99-107`): a result
/// with text, that text and the deadline notice (`withReadOnlyIoDeadlineNotice`); a structured result (one with an image or a
/// document) as it is; an empty result or a failure, the timeout.
fn graced(outcome: ToolOutcome, name: &str, timeout: Option<Duration>) -> ToolOutcome {
    let mut output = outcome.map_err(|_| read_only_io_timeout(name, timeout))?;
    output.meta.get_or_insert_with(|| serde_json::json!({}))["complete"] = JsonValue::Bool(false);
    if output.parts.iter().any(|part| matches!(part, ToolPart::Image { .. } | ToolPart::Document { .. } | ToolPart::File { .. })) {
        return Ok(output);
    }
    let Content::Text(text) = render_output(std::mem::take(&mut output.parts)) else {
        unreachable!("a result without images or documents renders as text");
    };
    if text.is_empty() {
        return Err(read_only_io_timeout(name, timeout));
    }
    let ms = timeout.map_or(0, |t| t.as_millis());
    output.parts = vec![ToolPart::Text(format!(
        "{text}\n[warning] read-only I/O tool \"{name}\" exceeded its {ms}ms deadline; output was returned, but completeness is unknown."
    ))];
    Ok(output)
}

/// A hook runs even once the run is cancelled, as in Node (best effort): a PostToolUseFailure
/// hook is how an aborted call is reported. A hook still running `TOOL_GRACE` after the cancel is dropped.
async fn hooked<T>(cancel: &CancellationToken, hook: impl Future<Output = T>) -> Option<T> {
    let mut hook = Box::pin(hook);
    Scope::new().cancel(cancel).run_with_grace(&mut hook, TOOL_GRACE, || {}).await.done()
}

/// The failure of a call that gave nothing back after the dispatcher ended the wait: its run was
/// cancelled (`cancelled` is that text), or the tool's deadline passed (Node `runReadOnlyIoWithDeadline`'s timeout text).
fn ended_error<T>(name: &str, ended: &Scoped<T>, timeout: Option<Duration>, cancelled: String) -> ToolError {
    match ended {
        Scoped::DeadlineExceeded => read_only_io_timeout(name, timeout),
        _ => ToolError::new(ToolErrorCode::Cancelled, cancelled),
    }
}

/// What a call the turn's abort ended reads: the eager entry's `Error: <message>` of the abort (`eager-dispatch/entry.mjs:44`), whose
/// message is the signal's reason (`SessionClosedError`'s text for a session's turn).
fn cancelled_text(signal: &crate::cancel::Cancel) -> String {
    format!("Error: {}", signal.reason())
}

/// Aborts a spawned task when its waiter stops waiting for it: a tool task's dispatcher, whether it
/// ended the wait (cancel, deadline) or was itself dropped by the batch, or an [`on_own_task`](crate::one_shot::on_own_task) caller.
pub(crate) struct AbortOnDrop(pub(crate) tokio::task::AbortHandle);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

// ---------------------------------------------------------------------------
// The batch
// ---------------------------------------------------------------------------

/// Calls whose identical read-only twin appeared earlier in the same turn:
/// index → first call id. A non-eligible call between them breaks the run.
pub(crate) fn intra_turn_duplicates(calls: &[ToolCall], tools: &ToolSet) -> HashMap<usize, String> {
    let mut first_by_sig: HashMap<String, String> = HashMap::new();
    let mut duplicates = HashMap::new();
    for (i, call) in calls.iter().enumerate() {
        if call.id.is_empty() {
            continue;
        }
        if !tools.dedup_eligible(&call.name, &call.arguments) {
            first_by_sig.clear();
            continue;
        }
        let sig = call_signature(&call.name, &call.arguments);
        match first_by_sig.get(&sig) {
            None => {
                first_by_sig.insert(sig, call.id.clone());
            }
            Some(first) => {
                duplicates.insert(i, first.clone());
            }
        }
    }
    duplicates
}

/// The array inputs of the tools that take several targets in one call (`ARRAY_INPUTS`, `tool-batch-trace.mjs:6`), each dimension
/// counted on its own.
fn array_inputs(tool: &str) -> Option<&'static [&'static str]> {
    match tool {
        "read" => Some(&["file_path", "path"]),
        "grep" => Some(&["pattern", "path"]),
        "glob" => Some(&["pattern"]),
        "git" => Some(&["command"]),
        "code_graph" => Some(&["files", "symbols"]),
        _ => None,
    }
}

/// `recordToolBatch`'s record of a batch of execution calls.
fn tool_batch(iteration: u32, calls: &[ToolCall]) -> ToolBatch {
    ToolBatch {
        iteration,
        calls: calls
            .iter()
            .map(|call| ToolBatchCall {
                tool_call_id: call.id.clone(),
                tool_name: call.name.clone(),
                array_lengths: array_inputs(&call.name).map(|fields| {
                    fields
                        .iter()
                        .filter_map(|field| call.arguments.get(*field).and_then(|value| value.as_array()).map(|items| ((*field).to_owned(), items.len())))
                        .collect()
                }),
            })
            .collect(),
    }
}
pub(crate) type CallFuture = Pin<Box<dyn Future<Output = (usize, Executed)> + Send>>;

/// `isSleepLikeToolCall` (`session/loop/tool-phase.mjs:18`): a sleep tool (any server or namespace
/// prefix) grants the drain after its batch the `later` priority. A constant of the loop.
pub(crate) fn is_sleep_like(name: &str) -> bool {
    let name = name.to_lowercase();
    name == "sleep" || name.ends_with("/sleep") || name.ends_with(".sleep")
}
#[cfg(test)]
#[path = "tools_browser_media_tests.rs"]
mod browser_media_tests;

#[cfg(test)]
mod tests {
    /// An image the tool reported the size of reaches the model-bound block with it (Node's `{ type: 'image', width, height, source }`); one
    /// with no known size has none.
    #[test]
    fn an_image_keeps_the_size_its_tool_reported() {
        let image = |width, height| ToolPart::Image { mime: "image/jpeg".into(), data: ImageData::Bytes(vec![1, 2, 3]), width, height };
        let Content::Parts(parts) = super::render_output(vec![ToolPart::Text("t".into()), image(Some(1280), Some(720)), image(None, None)]) else {
            panic!("parts")
        };
        let sizes: Vec<_> = parts
            .iter()
            .filter_map(|part| match part {
                ContentPart::Image(ImageSource::Base64 { width, height, .. }) => Some((*width, *height)),
                _ => None,
            })
            .collect();
        assert_eq!(sizes, [(Some(1280), Some(720)), (None, None)]);
    }

    #[test]
    fn a_sleep_tool_with_any_prefix_grants_the_later_flush() {
        for name in ["sleep", "Sleep", "srv/sleep", "ns.SLEEP"] {
            assert!(super::is_sleep_like(name), "{name}");
        }
        for name in ["sleeper", "asleep", "sleep_now", "bash"] {
            assert!(!super::is_sleep_like(name), "{name}");
        }
    }

    use super::*;

    /// Answers only when released; signals when it starts and when it is dropped. With `honours`
    /// it returns partial output once its token fires, otherwise it ignores the token.
    struct Stuck {
        honours: bool,
        spec: ToolSpec,
        started: Arc<tokio::sync::Notify>,
        signalled: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
        dropped: std::sync::Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    }

    struct Plain {
        spec: ToolSpec,
        agent: Option<ToolSpec>,
    }

    #[async_trait::async_trait]
    impl Tool for Plain {
        fn spec(&self) -> &ToolSpec {
            &self.spec
        }
        fn agent_spec(&self) -> Option<&ToolSpec> {
            self.agent.as_ref()
        }
        async fn call(&self, _: &ToolContext, _: JsonValue) -> ToolOutcome {
            Ok(ToolOutput::default())
        }
    }

    fn plain(name: &str, description: &str, public: bool, agent: Option<&str>) -> Arc<dyn Tool> {
        let spec = ToolSpec {
            name: name.into(),
            title: None,
            trigger: None,
            public,
            aliases: Vec::new(),
            description: description.into(),
            input_schema: serde_json::json!({"type": "object"}),
            annotations: Default::default(),
            parallel_safe: true,
            exclusive_with: Vec::new(),
        };
        let agent = agent.map(|text| ToolSpec { description: text.into(), ..spec.clone() });
        Arc::new(Plain { spec, agent })
    }

    /// A deferred tool called by its name beats an alias of another tool that spells the same: `terminal` is an alias of
    /// the foreign `run` adapter, and the registry's `terminal` tool is what a call of that name runs.
    #[test]
    fn a_registered_tool_of_the_called_name_outranks_an_alias_of_another_tool() {
        struct Registry(Vec<Arc<dyn Tool>>);
        impl easyhub_tools::policy::ToolResolver for Registry {
            fn resolve(&self, _: Option<&str>, name: &str) -> Option<Arc<dyn Tool>> {
                self.0.iter().find(|tool| tool.spec().name == name).cloned()
            }
        }
        let run: Arc<dyn Tool> =
            Arc::new(Plain { spec: ToolSpec { aliases: vec!["terminal".into()], ..plain("run", "", false, None).spec().clone() }, agent: None });
        let terminal = plain("terminal", "side terminal", true, None);
        let surface = ToolSet::new(vec![run.clone()]).with_registry(Arc::new(Registry(vec![run.clone(), terminal])), None);
        assert_eq!(surface.resolve("terminal").unwrap().spec().name, "terminal");
        assert_eq!(surface.resolve("run").unwrap().spec().name, "run");
        let alone = ToolSet::new(vec![run.clone()]);
        assert_eq!(alone.resolve("terminal").unwrap().spec().name, "run", "with no registered terminal the foreign name stays refused by the adapter");
    }

    /// A `public: false` tool is in the set (a rewritten call finds it by name) but never in what the
    /// model is sent; a delegated agent is sent a tool's agent text.
    #[test]
    fn definitions_leave_out_unlisted_tools_and_follow_the_agent_text() {
        let set = ToolSet::new(vec![
            plain("web_fetch", "fetch", true, None),
            plain("local_fetch", "loopback", false, None),
            plain("task", "lead text", true, Some("agent text")),
        ]);
        let sent = |set: &ToolSet| set.definitions().into_iter().map(|d| (d.name, d.description)).collect::<Vec<_>>();
        assert!(set.get("local_fetch").is_some());
        assert_eq!(sent(&set), [("web_fetch".to_owned(), "fetch".to_owned()), ("task".to_owned(), "lead text".to_owned())]);
        assert_eq!(sent(&set.clone().for_agent(true)), [("web_fetch".to_owned(), "fetch".to_owned()), ("task".to_owned(), "agent text".to_owned())]);
    }

    /// A delegated agent's call is coerced to and timed by the agent's definition (Node's `git` and
    /// `task` differ for it in schema and text), the Lead's by the Lead's.
    #[test]
    fn a_call_is_judged_by_the_definition_of_its_surface() {
        let task = plain("task", "lead text", true, Some("agent text"));
        let set = ToolSet::new(vec![task.clone()]);
        assert_eq!(set.spec_of(&task).description, "lead text");
        assert_eq!(set.clone().for_agent(true).spec_of(&task).description, "agent text");
        let git = plain("git", "same", true, None);
        assert_eq!(set.for_agent(true).spec_of(&git).description, "same");
    }

    struct NoClock;

    struct OnDrop(Option<tokio::sync::oneshot::Sender<()>>);
    impl Drop for OnDrop {
        fn drop(&mut self) {
            if let Some(tx) = self.0.take() {
                let _ = tx.send(());
            }
        }
    }

    #[async_trait::async_trait]
    impl Tool for Stuck {
        fn spec(&self) -> &ToolSpec {
            &self.spec
        }
        async fn call(&self, ctx: &ToolContext, _args: JsonValue) -> ToolOutcome {
            let _guard = OnDrop(self.dropped.lock().unwrap().take());
            self.started.notify_one();
            if self.honours {
                ctx.cancel.cancelled().await;
                return Ok(ToolOutput { parts: vec![ToolPart::Text("partial".into())], ..ToolOutput::default() });
            }
            // It sees its signal and goes on regardless, until it is released.
            ctx.cancel.cancelled().await;
            self.signalled.notify_one();
            self.release.notified().await;
            Ok(ToolOutput { parts: vec![ToolPart::Text("ran".into())], ..ToolOutput::default() })
        }
    }

    fn stuck_call(name: &str) -> ToolCall {
        ToolCall { id: "c1".into(), name: name.into(), arguments: serde_json::json!({}), native_type: None }
    }

    type Seen = Arc<std::sync::Mutex<Vec<(&'static str, Option<std::path::PathBuf>)>>>;

    /// Says which folder each stage of one call used.
    struct Witness {
        seen: Seen,
        live: Arc<std::sync::Mutex<AbsPath>>,
        spec: ToolSpec,
    }

    #[async_trait::async_trait]
    impl Tool for Witness {
        fn spec(&self) -> &ToolSpec {
            &self.spec
        }
        async fn call(&self, ctx: &ToolContext, _: JsonValue) -> ToolOutcome {
            self.seen.lock().unwrap().push(("run", Some(ctx.cwd.as_path().to_path_buf())));
            Ok(ToolOutput { parts: vec![ToolPart::Text("ok".into())], ..ToolOutput::default() })
        }
    }

    #[async_trait::async_trait]
    impl ToolGate for Witness {
        async fn check_call(&self, _: &str, call: &GateCall) -> GateDecision {
            self.seen.lock().unwrap().push(("approve", call.cwd.clone()));
            GateDecision::Allow
        }
    }

    struct Starts;
    impl crate::agent_tool::flow::seams::TaskStarts for Starts {
        fn record(&self, _: &str, _: &str) {}
        fn take(&self, call: &str) -> Vec<String> {
            if call == "c_agent" { vec!["task_1".into()] } else { Vec::new() }
        }
    }

    use easyhub_core_api::domain::approval::ApprovalAsk;

    struct AskEveryCall;
    #[async_trait::async_trait]
    impl ToolGate for AskEveryCall {
        async fn check_call(&self, _call_id: &str, call: &GateCall) -> GateDecision {
            use easyhub_core_api::domain::approval::ApprovalKind;
            GateDecision::Ask(Box::new(GateAsk {
                reason: "needs a person".into(),
                ask: ApprovalAsk {
                    kind: ApprovalKind::Tool,
                    call_id: None,
                    tool: Some(call.name.clone()),
                    action_kind: None,
                    reason: Some("needs a person".into()),
                    payload: call.args.clone(),
                    remember: Vec::new(),
                    expires_after: None,
                },
                call: None,
            }))
        }
    }

    /// The person approves in the same step as the turn is cancelled: the answer and the cancel are both there before the call goes on.
    struct ApprovesAsTheTurnIsCancelled(CancellationToken);
    #[async_trait::async_trait]
    impl ApprovalGate for ApprovesAsTheTurnIsCancelled {
        async fn request(&self, _ask: ApprovalAsk) -> ApprovalResolution {
            self.0.cancel();
            ApprovalResolution::Decided {
                decision: easyhub_protocol::ToolApprovalDecision {
                    approved: true,
                    reason: None,
                    answers: None,
                    reply: None,
                    response: None,
                    edited_args: None,
                    remember: None,
                    scope: None,
                },
                device: "desk".into(),
                connection_kind: easyhub_protocol::ConnectionKind::Desktop,
                at: 0,
            }
        }
    }

    /// Fails as ambiguous until it is called as a same-anchor batch member, then edits.
    struct AmbiguousUntilOccupied {
        spec: ToolSpec,
        seen: std::sync::Mutex<Vec<Option<EditOccurrence>>>,
    }

    #[async_trait::async_trait]
    impl Tool for AmbiguousUntilOccupied {
        fn spec(&self) -> &ToolSpec {
            &self.spec
        }
        async fn call(&self, ctx: &ToolContext, _: JsonValue) -> ToolOutcome {
            self.seen.lock().unwrap().push(ctx.options.edit_occurrence);
            match ctx.options.edit_occurrence {
                Some(_) => Ok(ToolOutput { parts: vec![ToolPart::Text("Updated a.txt (1 replacement)".into())], ..ToolOutput::default() }),
                None => Err(ToolError::new(ToolErrorCode::Conflict { matches: 2 }, "Error: edit failed (old_string found 2 times)")),
            }
        }
    }

    struct Ticking(std::sync::atomic::AtomicI64);

    /// `readOnlyIoTimeoutMs` on the variable's text: `0` none, a negative or non-numeric value the default, a positive one its whole
    /// ms; a value past a JavaScript timer's range is none, not a deadline whose instant overflows.
    #[test]
    fn the_io_timeout_variable_is_read_as_node_reads_it() {
        assert_eq!(io_timeout_from(""), Some(READ_ONLY_IO_TIMEOUT));
        assert_eq!(io_timeout_from(" 0 "), None);
        assert_eq!(io_timeout_from("-5"), Some(READ_ONLY_IO_TIMEOUT));
        assert_eq!(io_timeout_from("abc"), Some(READ_ONLY_IO_TIMEOUT));
        assert_eq!(io_timeout_from("Infinity"), Some(READ_ONLY_IO_TIMEOUT));
        assert_eq!(io_timeout_from("0.4"), Some(Duration::from_millis(1)));
        assert_eq!(io_timeout_from("1500.9"), Some(Duration::from_millis(1500)));
        assert_eq!(io_timeout_from("2147483647"), Some(Duration::from_millis(2_147_483_647)));
        assert_eq!(io_timeout_from("2147483648"), None);
        assert_eq!(io_timeout_from("1e30"), None);
    }

    #[test]
    fn repeat_failure_cycles_are_detected() {
        let h = |items: &[&str]| items.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(pattern_would_continue(&h(&["a", "a", "a"]), "a", 3), 1);
        assert_eq!(pattern_would_continue(&h(&["a", "a"]), "a", 3), 0);
        let cycle = h(&["a", "b", "a", "b", "a", "b"]);
        assert_eq!(pattern_would_continue(&cycle, "a", 3), 2);
        assert_eq!(pattern_would_continue(&cycle, "b", 3), 0);
    }

    #[test]
    fn a_success_clears_the_failure_chain() {
        let mut guards = RepeatGuards::default();
        for _ in 0..3 {
            guards.record(true, "read:{}".into(), "read:{}".into(), false);
        }
        assert!(guards.skip("read", "read:{}", "read:{}").is_some());
        guards.record(false, "grep:{}".into(), "grep:{}".into(), false);
        assert!(guards.skip("read", "read:{}", "read:{}").is_none());
    }

    #[test]
    fn no_progress_success_loop_guard_blocks_unchanged_repeats_and_resets_on_progress() {
        let mut guards = RepeatGuards::default();
        let same_out = content_digest(&Content::Text("same output".to_owned().into()));
        let new_out = content_digest(&Content::Text("updated output".to_owned().into()));

        for _ in 0..NO_PROGRESS_REPEAT_LIMIT {
            assert!(guards.skip("read", "read:{\"path\":\"a.rs\"}", "read:{path:string}").is_none());
            guards.record_outcome(CallOutcome {
                failed: false,
                sig: "read:{\"path\":\"a.rs\"}".into(),
                shape_sig: "read:{path:string}".into(),
                arg_failure: false,
                output_digest: Some(same_out),
                mutates_workspace: false,
                error_sig: None,
            });
        }
        let blocked = guards.skip("read", "read:{\"path\":\"a.rs\"}", "read:{path:string}").expect("blocked after 5 unchanged repeats");
        assert!(blocked.starts_with("[no-progress-loop-guard]"), "{blocked}");

        // A changed output for the same call clears its no-progress streak.
        guards.record_outcome(CallOutcome {
            failed: false,
            sig: "read:{\"path\":\"a.rs\"}".into(),
            shape_sig: "read:{path:string}".into(),
            arg_failure: false,
            output_digest: Some(new_out),
            mutates_workspace: false,
            error_sig: None,
        });
        assert!(guards.skip("read", "read:{\"path\":\"a.rs\"}", "read:{path:string}").is_none());

        // A workspace mutation resets prior read observations.
        for _ in 0..NO_PROGRESS_REPEAT_LIMIT {
            guards.record_outcome(CallOutcome {
                failed: false,
                sig: "read:{\"path\":\"a.rs\"}".into(),
                shape_sig: "read:{path:string}".into(),
                arg_failure: false,
                output_digest: Some(same_out),
                mutates_workspace: false,
                error_sig: None,
            });
        }
        assert!(guards.skip("read", "read:{\"path\":\"a.rs\"}", "read:{path:string}").is_some());
        let edit_out = content_digest(&Content::Text("edited".to_owned().into()));
        guards.record_outcome(CallOutcome {
            failed: false,
            sig: "edit:{\"path\":\"a.rs\"}".into(),
            shape_sig: "edit:{path:string}".into(),
            arg_failure: false,
            output_digest: Some(edit_out),
            mutates_workspace: true,
            error_sig: None,
        });
        assert!(guards.skip("read", "read:{\"path\":\"a.rs\"}", "read:{path:string}").is_none());
    }

    #[test]
    fn no_progress_success_cycle_detects_alternating_unchanged_calls() {
        let mut guards = RepeatGuards::default();
        let out_a = content_digest(&Content::Text("a-res".to_owned().into()));
        let out_b = content_digest(&Content::Text("b-res".to_owned().into()));
        for _ in 0..REPEAT_FAIL_LIMIT {
            guards.record_outcome(CallOutcome {
                failed: false,
                sig: "read:a".into(),
                shape_sig: "read:s".into(),
                arg_failure: false,
                output_digest: Some(out_a),
                mutates_workspace: false,
                error_sig: None,
            });
            guards.record_outcome(CallOutcome {
                failed: false,
                sig: "grep:b".into(),
                shape_sig: "grep:s".into(),
                arg_failure: false,
                output_digest: Some(out_b),
                mutates_workspace: false,
                error_sig: None,
            });
        }
        let blocked = guards.skip("read", "read:a", "read:s").expect("2-call no-progress cycle blocked");
        assert!(blocked.contains("2-call no-progress loop"), "{blocked}");
        assert!(guards.skip("grep", "grep:b", "grep:s").is_none());

        // Alternating mutating calls (e.g. shell cmd_a <-> cmd_b) must NOT wipe each other out.
        let mut mut_guards = RepeatGuards::default();
        for _ in 0..REPEAT_FAIL_LIMIT {
            mut_guards.record_outcome(CallOutcome {
                failed: false,
                sig: "shell:cmd_a".into(),
                shape_sig: "shell:s".into(),
                arg_failure: false,
                output_digest: Some(out_a),
                mutates_workspace: true,
                error_sig: None,
            });
            mut_guards.record_outcome(CallOutcome {
                failed: false,
                sig: "shell:cmd_b".into(),
                shape_sig: "shell:s".into(),
                arg_failure: false,
                output_digest: Some(out_b),
                mutates_workspace: true,
                error_sig: None,
            });
        }
        let mut_blocked = mut_guards.skip("shell", "shell:cmd_a", "shell:s").expect("alternating mutating no-progress cycle blocked");
        assert!(mut_blocked.contains("2-call no-progress loop"), "{mut_blocked}");

        // `could_answer` predicts a 2-call no-progress cycle when one earlier unrecorded call would complete it.
        let mut partial = RepeatGuards::default();
        for _ in 0..(REPEAT_FAIL_LIMIT - 1) {
            partial.record_outcome(CallOutcome {
                failed: false,
                sig: "read:a".into(),
                shape_sig: "read:s".into(),
                arg_failure: false,
                output_digest: Some(out_a),
                mutates_workspace: false,
                error_sig: None,
            });
            partial.record_outcome(CallOutcome {
                failed: false,
                sig: "grep:b".into(),
                shape_sig: "grep:s".into(),
                arg_failure: false,
                output_digest: Some(out_b),
                mutates_workspace: false,
                error_sig: None,
            });
        }
        partial.record_outcome(CallOutcome {
            failed: false,
            sig: "read:a".into(),
            shape_sig: "read:s".into(),
            arg_failure: false,
            output_digest: Some(out_a),
            mutates_workspace: false,
            error_sig: None,
        });
        assert!(partial.skip("read", "read:a", "read:s").is_none());
        assert!(partial.could_answer(
            &[Earlier::Runs { sig: "grep:b".into(), shape_sig: "grep:s".into(), guarded: true, malformed: false }],
            "read:a",
            "read:s",
        ));
    }

    #[test]
    fn error_signature_classifier_and_syntax_checker_cover_known_patterns() {
        let mod_err = classify_error_signature("ModuleNotFoundError: No module named 'pandas.core'").expect("module");
        assert_eq!(mod_err.category, ErrorCategory::ModuleNotFound);
        assert_eq!(mod_err.signature, "MODULE_NOT_FOUND:pandas");

        let cmd_err = classify_error_signature("/bin/sh: line 1: jq: command not found").expect("cmd");
        assert_eq!(cmd_err.category, ErrorCategory::CommandNotFound);
        assert_eq!(cmd_err.signature, "COMMAND_NOT_FOUND:jq");

        let port_err = classify_error_signature("OSError: [Errno 98] Address already in use").expect("port");
        assert_eq!(port_err.category, ErrorCategory::PortInUse);
        assert_eq!(port_err.signature, "PORT_IN_USE");

        let syn_err = classify_error_signature("File \"app.py\", line 42\nSyntaxError: invalid syntax").expect("syntax");
        assert_eq!(syn_err.category, ErrorCategory::SyntaxError);
        assert_eq!(syn_err.signature, "SYNTAX_ERROR:line_42");

        // Write syntax validation: invalid JSON & XML fail; valid JSON, XML, and tsconfig JSONC pass.
        assert!(verify_written_syntax("config.json", "{\"a\": 1,}").is_some());
        assert!(verify_written_syntax("config.json", "{\"a\": 1}").is_none());
        assert!(verify_written_syntax("tsconfig.json", "{ /* jsonc comment */ \"strict\": true, }").is_none());
        assert!(verify_written_syntax("layout.xml", "<root><child></root>").is_some());
        assert!(verify_written_syntax("layout.xml", "<root><child/></root>").is_none());
        // Adversarial deeply nested XML fails closed.
        let deep_xml = format!("{}x{}", "<a>".repeat(200), "</a>".repeat(200));
        assert!(verify_written_syntax("deep.xml", &deep_xml).is_some());
        // Malformed declaration, missing attribute whitespace, duplicate attribute fail; Unicode XML passes.
        assert!(verify_written_syntax("bad.xml", "<root><!- broken comment --></root>").is_some());
        assert!(verify_written_syntax("bad.xml", "<root a=\"1\"b=\"2\"/>").is_some());
        assert!(verify_written_syntax("bad.xml", "<root a=\"1\" a=\"2\"/>").is_some());
        assert!(verify_written_syntax("unicode.xml", "<항목 이름=\"값\"/>").is_none());
    }

    #[test]
    fn signatures_ignore_top_level_key_order() {
        let a = serde_json::json!({"b": 1, "a": [1, {"y": 2, "x": 3}]});
        let b = serde_json::json!({"a": [1, {"y": 2, "x": 3}], "b": 1});
        assert_eq!(call_signature("t", &a), call_signature("t", &b));
        assert_eq!(arg_shape(&a), "{a:array[number,{x:number,y:number}],b:number}");
    }

    impl crate::env::Clock for NoClock {
        fn now_ms(&self) -> i64 {
            0
        }
    }
    struct Held {
        env: CallEnv,
        started: Arc<tokio::sync::Notify>,
        signalled: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
        dropped: tokio::sync::oneshot::Receiver<()>,
    }
    fn stuck_env(deadline: Option<Duration>, honours: bool, name: &str) -> Held {
        use easyhub_core_api::domain::mock::{MockApprovalGate, MockFileService, MockProcessManager, MockProgress};
        let started = Arc::new(tokio::sync::Notify::new());
        let signalled = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let (tx, dropped) = tokio::sync::oneshot::channel();
        let tool = Arc::new(Stuck {
            honours,
            signalled: signalled.clone(),
            release: release.clone(),
            spec: ToolSpec {
                name: name.into(),
                title: None,
                trigger: None,
                public: true,
                aliases: Vec::new(),
                description: "stuck".into(),
                input_schema: serde_json::json!({"type": "object"}),
                annotations: Default::default(),
                parallel_safe: true,
                exclusive_with: Vec::new(),
            },
            started: started.clone(),
            dropped: std::sync::Mutex::new(Some(tx)),
        });
        let tokens = easyhub_rt::testing::tokens();
        let cancel = CancellationToken::new();
        let env = CallEnv {
            reuse: None,
            tools: ToolSet::new(vec![tool]),
            gate: Arc::new(crate::env::AllowAll),
            hooks: None,
            observer: Arc::new(crate::env::NullObserver),
            guards: Arc::new(crate::env::NoGuards),
            mcp: None,
            prepared: false,
            bypass_reuse: false,
            native_pdf: false,
            sees_images: false,
            outside: false,
            answer_by: Default::default(),
            computer_coordinate_space: Default::default(),
            live_cwd: None,
            clock: Arc::new(NoClock),
            tool_env: ToolEnv {
                thread_id: ThreadId::from("t"),
                turn_id: TurnId::from("r"),
                cwd: AbsPath::new(std::env::temp_dir()).unwrap(),
                surface: SurfaceKind::Lead,
                io: ToolIo { interactive: tokens.interactive_io, durability: tokens.durability_io, maintenance: tokens.maintenance_io },
                approvals: Arc::new(MockApprovalGate::default()),
                files: Arc::new(MockFileService::default()),
                processes: Arc::new(MockProcessManager::default()),
                progress: Arc::new(MockProgress::default()),
                deadline_of: deadline.map(|d| Arc::new(move |_: &ToolSpec| Some(d)) as DeadlineFn),
                notify: None,
                review: None,
            },
            signal: crate::cancel::Cancel::from_token(&cancel),
            cancel,
            user_messages: Vec::new(),
        };
        Held { env, started, signalled, release, dropped }
    }
    #[async_trait::async_trait]
    impl crate::env::ToolHooks for Witness {
        async fn after_tool(&self, _: &str, call: &GateCall, _: &str) -> Option<String> {
            self.seen.lock().unwrap().push(("report", call.cwd.clone()));
            None
        }
    }
    /// The Project switch completes while the call awaits its catalog refresh.
    #[async_trait::async_trait]
    impl crate::env::McpCatalog for Witness {
        async fn refresh(&self) {
            *self.live.lock().unwrap() = AbsPath::new(std::env::temp_dir().join("b")).unwrap();
        }
    }
    /// `prepareToolCall` reads the session's folder once per call: a switch that lands during the call's first await moves neither
    /// its approval, its run nor its PostToolUse report, which all name the folder the call was prepared in.
    #[tokio::test]
    async fn a_switch_during_the_catalog_refresh_moves_no_stage_of_the_call() {
        let a = AbsPath::new(std::env::temp_dir().join("a")).unwrap();
        let live = Arc::new(std::sync::Mutex::new(a.clone()));
        let seen: Seen = Arc::default();
        let witness = Arc::new(Witness {
            seen: seen.clone(),
            live: live.clone(),
            spec: ToolSpec {
                name: "probe".into(),
                title: None,
                trigger: None,
                public: true,
                aliases: Vec::new(),
                description: "probe".into(),
                input_schema: serde_json::json!({"type": "object"}),
                annotations: Default::default(),
                parallel_safe: true,
                exclusive_with: Vec::new(),
            },
        });
        let mut env = stuck_env(None, true, "probe").env;
        env.tools = ToolSet::new(vec![witness.clone()]);
        env.gate = witness.clone();
        env.hooks = Some(witness.clone());
        env.mcp = Some(witness.clone());
        env.live_cwd = Some(Arc::new({
            let live = live.clone();
            move || Some(live.lock().unwrap().clone())
        }));
        let executed = execute_call(stuck_call("probe"), Arc::new(env)).await;
        assert!(!executed.failed, "{}", executed.message.text());
        let a = Some(a.as_path().to_path_buf());
        assert_eq!(*seen.lock().unwrap(), [("approve", a.clone()), ("run", a.clone()), ("report", a)]);
    }
    /// An `agent` call's result names the jobs it started (`agentTaskIds`, `[]` for none); another tool's result carries none.
    #[tokio::test]
    async fn an_agent_calls_result_names_the_jobs_it_started() {
        crate::agent_tool::flow::seams::bind_call_starts(Arc::new(Starts));
        let spec = |name: &str| ToolSpec {
            name: name.into(),
            title: None,
            trigger: None,
            public: true,
            aliases: Vec::new(),
            description: "probe".into(),
            input_schema: serde_json::json!({"type": "object"}),
            annotations: Default::default(),
            parallel_safe: true,
            exclusive_with: Vec::new(),
        };
        let witness = |name: &str| {
            Arc::new(Witness { seen: Arc::default(), live: Arc::new(std::sync::Mutex::new(AbsPath::new(std::env::temp_dir()).unwrap())), spec: spec(name) })
        };
        let mut env = stuck_env(None, true, "agent").env;
        env.tools = ToolSet::new(vec![witness("agent"), witness("probe")]);
        let env = Arc::new(env);
        let call = |id: &str, name: &str| ToolCall { id: id.into(), name: name.into(), arguments: serde_json::json!({}), native_type: None };
        let started = execute_call(call("c_agent", "agent"), env.clone()).await;
        let none = execute_call(call("c_other", "agent"), env.clone()).await;
        let other = execute_call(call("c_probe", "probe"), env).await;
        assert_eq!(started.message.agent_task_ids, Some(vec!["task_1".to_owned()]));
        assert_eq!(none.message.agent_task_ids, Some(Vec::new()));
        assert_eq!(other.message.agent_task_ids, None);
    }
    /// Node's read-only I/O wrapper rejects the moment the parent signal aborts (`read-only-deadline.mjs:65`): no grace.
    #[tokio::test(start_paused = true)]
    async fn a_read_only_io_tool_is_released_the_moment_the_run_is_cancelled() {
        let held = stuck_env(None, false, "read");
        let cancel = held.env.cancel.clone();
        let call = tokio::spawn(execute_call(stuck_call("read"), Arc::new(held.env)));
        held.started.notified().await;
        let at = tokio::time::Instant::now();
        cancel.cancel();
        let executed = call.await.unwrap();
        assert!(executed.failed);
        // A bare abort's reason (no session close named one): Node's `AbortError` message.
        assert_eq!(executed.message.text(), format!("Error: {}", crate::cancel::ABORTED));
        assert_eq!(at.elapsed(), Duration::ZERO, "no grace on a cancel");
        held.dropped.await.expect("the tool task was aborted, not left running");
    }
    /// Any other tool runs outside that wrapper (`runReadOnlyIoWithDeadline`, `:47`): the cancel reaches it through its token and the
    /// call waits for it, past the grace a read-only I/O tool gets at its deadline, and takes what it returns.
    #[tokio::test(start_paused = true)]
    async fn another_tool_is_waited_for_after_the_cancel_until_it_settles() {
        let held = stuck_env(None, false, "probe_write");
        let cancel = held.env.cancel.clone();
        let call = tokio::spawn(execute_call(stuck_call("probe_write"), Arc::new(held.env)));
        held.started.notified().await;
        cancel.cancel();
        // The tool has seen its signal: whatever the call waits on now is armed. Past a read-only I/O tool's grace, it is released.
        held.signalled.notified().await;
        tokio::time::advance(TOOL_GRACE * 2).await;
        held.release.notify_one();
        let executed = call.await.unwrap();
        assert!(!executed.failed);
        assert_eq!(executed.message.text(), "ran");
    }
    #[tokio::test(start_paused = true)]
    async fn a_tool_that_answers_its_signal_keeps_its_partial_output() {
        let held = stuck_env(None, true, "stuck");
        let cancel = held.env.cancel.clone();
        let call = tokio::spawn(execute_call(stuck_call("stuck"), Arc::new(held.env)));
        held.started.notified().await;
        cancel.cancel();
        let executed = call.await.unwrap();
        assert!(!executed.failed);
        assert_eq!(executed.message.text(), "partial");
    }
    /// Node checks the abort once the decision is in (`tool-exec.mjs:105`): an approval that settles with the cancel never runs the tool.
    #[tokio::test(start_paused = true)]
    async fn an_approval_that_settles_with_the_cancel_never_runs_the_tool() {
        let mut held = stuck_env(None, false, "probe_write");
        held.env.gate = Arc::new(AskEveryCall);
        held.env.tool_env.approvals = Arc::new(ApprovesAsTheTurnIsCancelled(held.env.cancel.clone()));
        // A dispatched tool would hold the call (it waits for a release that never comes); its start ends the test first.
        let started = held.started.clone();
        let executed = tokio::select! {
            executed = execute_call(stuck_call("probe_write"), Arc::new(held.env)) => executed,
            () = started.notified() => panic!("the tool ran after an approval that settled with the cancel"),
        };
        assert_eq!(executed.message.text(), format!("Error: {}", crate::cancel::ABORTED));
        assert_eq!(held.dropped.try_recv(), Err(tokio::sync::oneshot::error::TryRecvError::Closed), "the tool never started");
    }
    #[tokio::test(start_paused = true)]
    async fn a_tool_that_outlives_its_deadline_is_released_and_aborted() {
        let Held { env, dropped, .. } = stuck_env(Some(Duration::ZERO), false, "stuck");
        let env = Arc::new(env);
        let executed = execute_call(stuck_call("stuck"), env).await;
        assert!(executed.failed);
        assert_eq!(executed.message.text(), "Error: read-only I/O tool \"stuck\" exceeded its 0ms deadline with no result returned.");
        // The task may not have started before the deadline fired; either way it ends.
        let _ = dropped.await;
    }
    /// `runReadOnlyIoWithDeadline` (`read-only-deadline.mjs:96-104`): a tool that hands back text within the grace after its deadline
    /// keeps it, with the deadline notice after it.
    #[tokio::test(start_paused = true)]
    async fn a_read_only_io_tool_that_answers_its_deadline_keeps_its_partial_output_with_the_notice() {
        let held = stuck_env(Some(Duration::from_millis(20_000)), true, "grep");
        let call = tokio::spawn(execute_call(stuck_call("grep"), Arc::new(held.env)));
        held.started.notified().await;
        tokio::time::advance(Duration::from_millis(20_000)).await;
        let executed = call.await.unwrap();
        assert!(!executed.failed);
        assert_eq!(
            executed.message.text(),
            "partial\n[warning] read-only I/O tool \"grep\" exceeded its 20000ms deadline; output was returned, but completeness is unknown."
        );
    }
    impl crate::env::Clock for Ticking {
        fn now_ms(&self) -> i64 {
            self.0.fetch_add(10, std::sync::atomic::Ordering::Relaxed)
        }
    }
    /// `rerunAmbiguousEdit` (`tool-batch/execute-call.mjs:219,263`): the retry is told how many occurrences remain through the call's
    /// options, and the call keeps the run that failed as ambiguous beside the retry's.
    #[tokio::test]
    async fn an_ambiguous_edit_retried_in_its_group_keeps_both_runs() {
        let mut held = stuck_env(None, false, "edit");
        let tool = Arc::new(AmbiguousUntilOccupied { spec: plain("edit", "edit", true, None).spec().clone(), seen: Default::default() });
        held.env.tools = ToolSet::new(vec![tool.clone() as Arc<dyn Tool>]);
        held.env.clock = Arc::new(Ticking(std::sync::atomic::AtomicI64::new(0)));
        let env = Arc::new(held.env);
        let call = stuck_call("edit");
        let first = execute_call(call.clone(), Arc::clone(&env)).await;
        assert!(first.conflict);
        let group: crate::batch::EditGroup = Arc::new(std::sync::Mutex::new(crate::batch::EditGroupState { total: 2, done: 0, skip: 0 }));
        let executed = crate::batch::retry_in_group(call, env, Some(group), first).await;
        assert!(!executed.failed);
        assert_eq!(*tool.seen.lock().unwrap(), [None, Some(EditOccurrence { expected: 2, skip: 0 })]);
        let runs = executed.intervals();
        assert_eq!(runs.len(), 2, "{runs:?}");
        assert!(runs[0].1 <= runs[1].0, "the failed run, then the retry: {runs:?}");
    }

    struct FailingRerun {
        spec: ToolSpec,
        calls: std::sync::atomic::AtomicU32,
    }

    #[async_trait::async_trait]
    impl Tool for FailingRerun {
        fn spec(&self) -> &ToolSpec {
            &self.spec
        }
        async fn call(&self, _: &ToolContext, _: JsonValue) -> ToolOutcome {
            let n = self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if n == 0 {
                Err(ToolError::new(ToolErrorCode::Conflict { matches: 2 }, "Error: edit failed (stale first run)"))
            } else {
                Err(ToolError::new(ToolErrorCode::Conflict { matches: 3 }, "Error: edit failed (fresh rerun)"))
            }
        }
    }

    #[tokio::test]
    async fn failed_group_rerun_returns_fresh_error() {
        let mut held = stuck_env(None, false, "edit");
        let tool = Arc::new(FailingRerun { spec: plain("edit", "edit", true, None).spec().clone(), calls: std::sync::atomic::AtomicU32::new(0) });
        held.env.tools = ToolSet::new(vec![tool as Arc<dyn Tool>]);
        held.env.clock = Arc::new(Ticking(std::sync::atomic::AtomicI64::new(0)));
        let env = Arc::new(held.env);
        let call = stuck_call("edit");
        let first = execute_call(call.clone(), Arc::clone(&env)).await;
        assert!(first.conflict);
        let group: crate::batch::EditGroup = Arc::new(std::sync::Mutex::new(crate::batch::EditGroupState { total: 2, done: 0, skip: 0 }));
        let executed = crate::batch::retry_in_group(call, env, Some(group), first).await;
        assert!(executed.failed);
        assert_eq!(executed.message.text(), "Error: edit failed (fresh rerun)");
    }
}

/// Lexical `normalize`/`resolve` of a path value against `cwd`, lowercased on
/// Windows and with `/` separators, so two spellings of one path agree.
fn normalize_failure_path(value: &str, cwd: &std::path::Path) -> String {
    let has_scheme = value.split_once("://").is_some_and(|(scheme, _)| {
        let mut chars = scheme.chars();
        chars.next().is_some_and(|c| c.is_ascii_alphabetic()) && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
    });
    if value.is_empty() || has_scheme {
        return value.to_owned();
    }
    // An absolute value (on Windows also one rooted without a drive, `/x`) is normalized where it stands, not placed under `cwd`.
    let mut out = if easyhub_js::nodepath::is_absolute_host(value) {
        easyhub_js::nodepath::normalize_host(value)
    } else {
        easyhub_js::nodepath::resolve_host(&[&cwd.to_string_lossy(), value])
    };
    if cfg!(windows) {
        out = out.to_lowercase();
    }
    out.replace('\\', "/")
}
fn canonical_failure(value: &JsonValue, key: &str, cwd: &std::path::Path, out: &mut String) {
    match value {
        JsonValue::String(s) if FAILURE_PATH_KEYS.contains(&key.to_lowercase().as_str()) => {
            out.push_str(&JsonValue::String(normalize_failure_path(s, cwd)).to_string());
        }
        JsonValue::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                canonical_failure(item, key, cwd, out);
            }
            out.push(']');
        }
        JsonValue::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
            out.push('{');
            for (i, k) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&JsonValue::String(k.clone()).to_string());
                out.push(':');
                canonical_failure(&map[k], k, cwd, out);
            }
            out.push('}');
        }
        other => out.push_str(&easyhub_js::json_stringify(other)),
    }
}
/// The repeat-failure signature: the call with path-valued arguments
/// normalized against `cwd`.
pub(crate) fn failure_signature(name: &str, args: &JsonValue, cwd: &std::path::Path) -> String {
    let bare = name.strip_prefix(MCP_TOOL_PREFIX).unwrap_or(name);
    let mut out = format!("{bare}:");
    canonical_failure(args, "", cwd, &mut out);
    out
}
pub(crate) struct CallEnv {
    pub(crate) reuse: Option<Arc<dyn crate::env::ResultReuse>>,
    pub(crate) tools: ToolSet,
    pub(crate) gate: Arc<dyn ToolGate>,
    pub(crate) hooks: Option<Arc<dyn crate::env::ToolHooks>>,
    pub(crate) observer: Arc<dyn crate::env::RunObserver>,
    pub(crate) guards: Arc<dyn TurnGuards>,
    pub(crate) tool_env: ToolEnv,
    /// Each call reads the session's folder when it starts, not the turn's (`prepareToolCall`, `call-prep.mjs:69`).
    pub(crate) live_cwd: Option<LiveCwd>,
    pub(crate) cancel: CancellationToken,
    /// The run's abort signal over `cancel`: a call its abort ends reads its reason.
    pub(crate) signal: crate::cancel::Cancel,
    /// The run's clock, for a call's `toolTiming`.
    pub(crate) clock: Arc<dyn crate::env::Clock>,
    /// The session's MCP catalog, refreshed around the call (`prepareToolCall`, `executeTool`).
    pub(crate) mcp: Option<Arc<dyn crate::env::McpCatalog>>,
    /// The call's preparation refresh already ran when the call was started (a streamed call with nothing to wait for).
    pub(crate) prepared: bool,
    /// Skip result-reuse lookup and fill because an earlier reuse-invalidating call in this batch has not finished.
    pub(crate) bypass_reuse: bool,
    /// The run's provider takes a PDF as a native document block (`providerNativePdf`), which a call carries to `read`.
    pub(crate) native_pdf: bool,
    /// The run's model sees images (`pdfReadModes`' `seesImages`), which a call carries to `read`.
    pub(crate) sees_images: bool,
    /// The calls are an outside agent's ([`crate::handed`]): its model does not read the session's rows.
    pub(crate) outside: bool,
    /// When that agent must have the calls' answers ([`CallOptions::answer_by`]), read as each call's tool starts.
    pub(crate) answer_by: AnswerBy,
    /// Pointer coordinate convention declared for the active model/route on `computer` calls.
    pub(crate) computer_coordinate_space: easyhub_core_api::domain::computer::CoordinateSpace,
    /// Recent actual user instructions extracted for pre-approval review.
    pub(crate) user_messages: Vec<String>,
}
/// When an agent outside the loop must have the answer to the call it waits on ([`CallOptions::answer_by`]), shared by a run
/// and its calls: cleared for a call that agent no longer waits on, which a tool that has not started yet then never sees.
pub(crate) type AnswerBy = Arc<std::sync::Mutex<Option<Instant>>>;
impl CallEnv {
    /// The folder a call starts in: the session's live one, else the turn's.
    pub(crate) fn cwd_now(&self) -> AbsPath {
        self.live_cwd.as_ref().and_then(|live| live()).unwrap_or_else(|| self.tool_env.cwd.clone())
    }
}
/// Policy, approval wait, then the tool task. Awaiting the approval is a
/// cancel-safe wait: the run's token ends it from outside.
#[cfg(test)]
async fn execute_call(call: ToolCall, env: Arc<CallEnv>) -> Executed {
    execute_call_occupying(call, env, None).await
}
/// `execute_call` with the caller's `options.editOccurrence` (a same-anchor batch retry), passed beside the model's arguments as
/// Node passes it, never through them.
pub(crate) async fn execute_call_occupying(call: ToolCall, env: Arc<CallEnv>, edit_occurrence: Option<EditOccurrence>) -> Executed {
    let cwd = env.cwd_now();
    execute_call_at(call, env, cwd, edit_occurrence, None, None).await
}
/// `prepareToolCall`'s one read of the session's folder, made by the caller and carried: the gate, the approval, the tool, the hooks
/// and the call's report all use `cwd`, and nothing after this reads the session's folder again for the call. The tool
/// reports as `execution`, begun by a caller that may end it first, or as one begun where the tool starts; either is over
/// when the tool returns or this is left.
pub(crate) async fn execute_call_at(
    call: ToolCall,
    env: Arc<CallEnv>,
    cwd: AbsPath,
    edit_occurrence: Option<EditOccurrence>,
    dispatch_started_at: Option<i64>,
    execution: Option<crate::execution::Execution>,
) -> Executed {
    let dispatch_started_at = dispatch_started_at.unwrap_or_else(|| env.clock.now_ms());
    // A `call_tool` whose arguments did not parse is a projection failure (`tool-call-resolution.mjs:43`): refused before dispatch, so
    // it is no completed call and has no timing.
    let refused_before_dispatch = call.name == "call_tool" && is_invalid_args_marker(&call.arguments);
    let (call_id, is_agent) = (call.id.clone(), env.tools.canonical(&call.name) == "agent");
    let mut executed = execute_call_inner(call, Arc::clone(&env), cwd, edit_occurrence, dispatch_started_at, execution).await;
    if refused_before_dispatch {
        return executed;
    }
    // Every agent call's result names the jobs it started (none: `[]`), so a task session's report follows exactly its own
    // agents' results (`completedToolResult`, `tool-batch/finalize.mjs`).
    if is_agent {
        executed.message.agent_task_ids = Some(crate::agent_tool::flow::seams::take_call_starts(&call_id));
    }
    stamp_timing(executed, dispatch_started_at, env.clock.as_ref())
}
async fn execute_call_inner(
    call: ToolCall,
    env: Arc<CallEnv>,
    cwd: AbsPath,
    edit_occurrence: Option<EditOccurrence>,
    dispatch_started_at: i64,
    execution: Option<crate::execution::Execution>,
) -> Executed {
    // `executeBatchCall`'s invalid-args guard (`session/tool-batch/execute-call.mjs`): a call whose arguments the provider
    // could not parse is answered with the retry notice and never dispatched, whatever its name (a `call_tool` included).
    if is_invalid_args_marker(&call.arguments) {
        let detail = call.arguments.get("__parseError").and_then(JsonValue::as_str).filter(|d| !d.is_empty()).unwrap_or("arguments were not valid JSON");
        let name = if call.name.is_empty() { "tool" } else { call.name.as_str() };
        return Executed::error(
            &call.id,
            format!(
                "The arguments provided to `{name}` are invalid JSON and could not be parsed: {detail}. Re-issue this tool call with valid JSON arguments."
            ),
        );
    }
    let started = env.clock.now_ms();
    let mut executed = execute_gated(&call, &env, &cwd, edit_occurrence, dispatch_started_at, execution).await;
    if executed.cache_hit.is_none() {
        executed.tool_ms = (env.clock.now_ms() - started).max(0);
    }
    // PostToolUseFailure: a tool that resolved to a failure fires the hook;
    // it never breaks the loop.
    if executed.failed
        && let Some(hooks) = &env.hooks
    {
        hooked(
            &env.cancel,
            hooks.after_failure(&call.id, &GateCall::new(call.name.clone(), call.arguments.clone()).at(cwd.as_path()), &executed.message.text()),
        )
        .await;
    }
    executed
}
fn unapproved_detail(resolution: &ApprovalResolution, reason: &str) -> String {
    let given = match resolution {
        ApprovalResolution::Decided { decision, .. } => decision.reason.clone(),
        ApprovalResolution::TimedOut { .. } => Some("approval timed out".to_owned()),
        _ => None,
    };
    given.map(|r| easyhub_js::js_trim(&r).to_owned()).filter(|r| !r.is_empty()).unwrap_or_else(|| {
        let reason = easyhub_js::js_trim(reason);
        if reason.is_empty() { "not approved".to_owned() } else { reason.to_owned() }
    })
}

/// The gate, the approval wait and the final surface judgement of one call: the call to
/// dispatch, or the model-visible refusal.
pub(crate) async fn authorize(
    call_id: &str,
    target: GateCall,
    cwd: &std::path::Path,
    gate: &dyn ToolGate,
    approvals: &dyn ApprovalGate,
    observer: &dyn crate::env::RunObserver,
    guards: &dyn TurnGuards,
) -> Result<GateCall, String> {
    let decision = gate.check_call(call_id, &target).await;
    let name = target.name.clone();
    finish_authorize(&name, (target, decision), cwd, gate, approvals, observer, guards).await
}

pub(crate) async fn authorize_outside(
    call_id: &str,
    target: GateCall,
    cwd: &std::path::Path,
    gate: &dyn ToolGate,
    approvals: &dyn ApprovalGate,
    observer: &dyn crate::env::RunObserver,
    guards: &dyn TurnGuards,
) -> Option<Result<GateCall, String>> {
    let decision = gate.check_outside_call(call_id, &target).await?;
    let name = target.name.clone();
    Some(finish_authorize(&name, (target, decision), cwd, gate, approvals, observer, guards).await)
}

async fn finish_authorize(
    name: &str,
    (mut target, decision): (GateCall, GateDecision),
    cwd: &std::path::Path,
    gate: &dyn ToolGate,
    approvals: &dyn ApprovalGate,
    observer: &dyn crate::env::RunObserver,
    guards: &dyn TurnGuards,
) -> Result<GateCall, String> {
    match decision {
        GateDecision::Allow => {}
        GateDecision::Rewrite(rewritten) => target = rewritten,
        GateDecision::Deny(text) => return Err(text),
        GateDecision::Ask(ask) => {
            let GateAsk { reason, ask, call: rewritten } = *ask;
            if let Some(rewritten) = rewritten {
                target = rewritten;
            }
            observer.event(RunEvent::Stage(Stage::ApprovalWait { waiting: true }));
            let resolution = approvals.request(ask).await;
            observer.event(RunEvent::Stage(Stage::ApprovalWait { waiting: false }));
            match resolution {
                ApprovalResolution::Decided { decision, .. } if decision.approved => {
                    target = gate.apply_approval(&target, &decision);
                }
                other => {
                    guards.note_user_wait();
                    return Err(denial_for_unapproved(name, &unapproved_detail(&other, &reason)));
                }
            }
        }
    }
    target.cwd = Some(cwd.to_path_buf());
    crate::web_route::route_web_fetch(&mut target);
    match gate.pre_dispatch_deny(&target) {
        Some(text) => Err(text),
        None => Ok(target),
    }
}
/// What a tool that dispatches another tool (`call_tool`) runs the target through: the same
/// gate, hooks, observer and guards a direct call of that target would meet.
pub struct Pipeline {
    pub gate: Arc<dyn ToolGate>,
    pub hooks: Option<Arc<dyn crate::env::ToolHooks>>,
    pub observer: Arc<dyn crate::env::RunObserver>,
    pub guards: Arc<dyn TurnGuards>,
    /// The calling thread's MCP catalog, refreshed once a nested MCP call has passed its gate.
    pub mcp: Option<Arc<dyn crate::env::McpCatalog>>,
}
/// One call made from inside a running tool, through the ordinary pipeline: the gate and
/// approval wait, `web_fetch` routing, the surface judgement, argument coercion, the tool itself
/// with the caller's context (its cancel, deadline, approvals and lane tokens) and PostToolUse /
/// PostToolUseFailure. A refusal is the error whose model text is the refusal.
pub async fn run_nested(
    pipeline: &Pipeline,
    tools: &dyn easyhub_tools::policy::ToolResolver,
    scope: Option<&str>,
    ctx: &ToolContext,
    name: &str,
    arguments: JsonValue,
) -> ToolOutcome {
    let refused = |text: String| ToolError::new(ToolErrorCode::DeniedByPolicy { rule: "pipeline".to_owned() }, text);
    let target = authorize(
        ctx.call_id.as_str(),
        GateCall::new(name, arguments).at(ctx.cwd.as_path()),
        ctx.cwd.as_path(),
        pipeline.gate.as_ref(),
        ctx.approvals.as_ref(),
        pipeline.observer.as_ref(),
        pipeline.guards.as_ref(),
    )
    .await
    .map_err(refused)?;
    if target.name.starts_with("mcp__")
        && let Some(mcp) = &pipeline.mcp
    {
        mcp.refresh().await;
    }
    if let Some(text) = pipeline.gate.deferred_call_denial(&target) {
        return Err(refused(text));
    }
    let Some(tool) = tools.resolve(scope, &target.name) else {
        return Err(refused(crate::text::unknown_tool_message(&target.name, &[])));
    };
    let spec = if ctx.surface == easyhub_core_api::domain::tool::SurfaceKind::Agent { tool.agent_spec().unwrap_or_else(|| tool.spec()) } else { tool.spec() };
    let nested = ToolContext {
        call_id: ctx.call_id.clone(),
        thread_id: ctx.thread_id.clone(),
        turn_id: ctx.turn_id.clone(),
        tool: spec.name.clone(),
        cwd: ctx.cwd.clone(),
        surface: ctx.surface,
        cancel: ctx.cancel.child_token(),
        deadline: ctx.deadline,
        progress: Arc::clone(&ctx.progress),
        io: ctx.io,
        approvals: Arc::clone(&ctx.approvals),
        files: Arc::clone(&ctx.files),
        processes: Arc::clone(&ctx.processes),
        options: CallOptions { connector_account: target.connector_account.clone(), ..ctx.options.clone() },
        review: ctx.review.clone(),
    };
    let mut args = target.args.clone();
    crate::coerce::coerce_args_to_schema(&mut args, &spec.input_schema);
    let hook_call = GateCall {
        name: target.name.clone(),
        args: args.clone(),
        schema_name: target.schema_name.clone(),
        cwd: target.cwd.clone(),
        connector_account: target.connector_account.clone(),
        user_messages: target.user_messages.clone(),
    };
    let timeout = ctx.deadline.map(|d| d.saturating_duration_since(Instant::now()));
    let mut running = Box::pin(easyhub_rt::in_tool_call(easyhub_rt::tool_label(&spec.name), tool.call(&nested, args)));
    let waited = Scope::new().cancel(&ctx.cancel).deadline(nested.deadline).run_with_grace(&mut running, TOOL_GRACE, || nested.cancel.cancel()).await;
    let outcome = match waited {
        Scoped::Done(outcome) => outcome,
        ended => Err(ended_error(&spec.name, &ended, timeout, "Error: tool call cancelled".to_owned())),
    };
    match outcome {
        Ok(mut output) => {
            if let (Some(hooks), Content::Text(visible)) = (&pipeline.hooks, render_output(output.parts.clone()))
                && let Some(Some(updated)) = hooked(&ctx.cancel, hooks.after_tool(ctx.call_id.as_str(), &hook_call, &visible)).await
            {
                output.parts = vec![ToolPart::Text(updated)];
            }
            Ok(output)
        }
        Err(error) => {
            if let Some(hooks) = &pipeline.hooks {
                hooked(&ctx.cancel, hooks.after_failure(ctx.call_id.as_str(), &hook_call, &error.message_for_model)).await;
            }
            Err(error)
        }
    }
}
/// The deadline every run's read-only I/O calls get: `READ_ONLY_IO_TIMEOUT`, or what
/// `EASYHUB_IO_TOOL_TIMEOUT_MS` sets, read at each call:
/// `0` is no deadline, a positive number its whole milliseconds (at least 1), anything else the default. Other tools have none.
pub fn read_only_io_deadline() -> DeadlineFn {
    Arc::new(|spec: &ToolSpec| {
        if !READ_ONLY_IO_TOOL_NAMES.contains(&spec.name.as_str()) {
            return None;
        }
        let raw = std::env::var_os("EASYHUB_IO_TOOL_TIMEOUT_MS").map(|raw| raw.to_string_lossy().into_owned()).unwrap_or_default();
        io_timeout_from(&raw)
    })
}
/// A reused result as the call's answer: PostToolUse may rewrite it, a failed-looking body is an error, and a scoped hit carries
/// its source for the wire owner.
async fn cache_hit_result(env: &Arc<CallEnv>, call: &ToolCall, name: &str, args: &JsonValue, cwd: &std::path::Path, hit: crate::env::Reused) -> Executed {
    let cancelled = || Executed::error(&call.id, cancelled_text(&env.signal));
    if env.cancel.is_cancelled() {
        return cancelled();
    }
    let mut message = AgentMessage::tool_text(&call.id, hit.content, ToolKind::CacheHit);
    let mut rewritten = false;
    if let (Some(hooks), Content::Text(body)) = (&env.hooks, &message.message.content) {
        let hook_call = GateCall::new(name, args.clone()).at(cwd);
        if let Some(Some(updated)) = hooked(&env.cancel, hooks.after_tool(&call.id, &hook_call, body)).await
            && *body != updated
        {
            message.message.content = Content::Text(updated.into());
            rewritten = true;
        }
    }
    if env.cancel.is_cancelled() {
        return cancelled();
    }
    let failed = result_text_failed(&message.message.content, name, hit.explicit_success);
    if failed {
        message.tool_kind = Some(ToolKind::Error);
        message.message.is_error = true;
    }
    // The wire owner decides whether this exact source is present and
    // suitable for a receipt. Always keep the recoverable full body.
    if !failed
        && !rewritten
        && matches!(hit.kind, crate::env::ReuseKind::Scoped)
        && !hit.first_tool_use_id.is_empty()
        && let Content::Text(body) = &message.message.content
    {
        message.message.scoped_cache_source =
            Some(ScopedCacheSource { call_id: hit.first_tool_use_id.clone(), body_sha256: format!("{:x}", Sha256::digest(body.as_bytes())) });
    }
    Executed { message, failed, cache_hit: Some((hit.first_tool_use_id, hit.kind)), ..Executed::error(&call.id, String::new()) }
}

/// The tool's context: the call's folder, deadline, capability handles and options.
fn tool_context(
    env: &Arc<CallEnv>,
    call_id: &str,
    spec: &ToolSpec,
    cwd: AbsPath,
    timeout: Option<Duration>,
    target: &GateCall,
    edit_occurrence: Option<EditOccurrence>,
) -> ToolContext {
    ToolContext {
        call_id: ToolCallId::from(call_id),
        thread_id: env.tool_env.thread_id.clone(),
        turn_id: env.tool_env.turn_id.clone(),
        tool: spec.name.clone(),
        cwd,
        surface: env.tool_env.surface,
        // Tool tokens are children of the run's token.
        cancel: env.cancel.child_token(),
        deadline: timeout.map(|d| Instant::now() + d),
        progress: Arc::clone(&env.tool_env.progress),
        io: env.tool_env.io,
        approvals: Arc::clone(&env.tool_env.approvals),
        files: Arc::clone(&env.tool_env.files),
        processes: Arc::clone(&env.tool_env.processes),
        options: CallOptions {
            connector_account: target.connector_account.clone(),
            notify: env.tool_env.notify.clone(),
            edit_occurrence,
            // Only `shell` asks which tools replace what it would run.
            offered_tools: (spec.name == "shell").then(|| {
                Arc::new(easyhub_tools::exec::COVERING_TOOLS.iter().filter(|name| env.tools.resolve(name).is_some()).map(|name| (*name).to_owned()).collect())
            }),
            pdf_native_document: env.native_pdf,
            pdf_page_images: env.sees_images,
            pdf_page_ocr: !env.sees_images,
            called_as: (target.name != spec.name).then(|| target.name.clone()),
            outside_context: env.outside,
            answer_by: *env.answer_by.lock().unwrap_or_else(std::sync::PoisonError::into_inner),
            computer_coordinate_space: env.computer_coordinate_space,
        },
        review: env.tool_env.review.clone(),
    }
}

async fn execute_gated(
    call: &ToolCall,
    env: &Arc<CallEnv>,
    cwd: &AbsPath,
    edit_occurrence: Option<EditOccurrence>,
    dispatch_started_at: i64,
    execution: Option<crate::execution::Execution>,
) -> Executed {
    // `cwd` is the folder `prepareToolCall` read before anything of the call awaited (the catalog refresh below included): the
    // approval, the tool and the hooks all use it, whatever a Project switch does meanwhile.
    let cwd = cwd.clone();
    let call = call.clone();
    let name = call.name.clone();
    // A call the turn's abort ends settles with the abort's text.
    let cancelled = || Executed::error(&call.id, cancelled_text(&env.signal));
    if !env.prepared
        && let Some(mcp) = &env.mcp
        && hooked(&env.cancel, mcp.refresh()).await.is_none()
    {
        return cancelled();
    }
    let initial = GateCall::new(&name, call.arguments.clone()).at(cwd.as_path()).with_user_messages(env.user_messages.clone());
    let authorized = or_cancelled(
        &env.cancel,
        authorize(&call.id, initial, cwd.as_path(), env.gate.as_ref(), env.tool_env.approvals.as_ref(), env.observer.as_ref(), env.guards.as_ref()),
    )
    .await;
    let target = match authorized {
        None => return cancelled(),
        Some(Ok(target)) => target,
        Some(Err(text)) => return Executed::returned(&call.id, text),
    };
    if env.cancel.is_cancelled() {
        return cancelled();
    }
    if target.name.starts_with("mcp__")
        && let Some(mcp) = &env.mcp
        && hooked(&env.cancel, mcp.refresh()).await.is_none()
    {
        return cancelled();
    }
    if let Some(text) = env.gate.deferred_call_denial(&target) {
        return Executed::returned(&call.id, text);
    }
    let Some(tool) = env.tools.resolve(&target.name) else {
        let text = env.tools.unknown_message(&target.name);
        // The executor returns this text, so PostToolUse sees it like any other result (`applyAfterToolHook`).
        let updated = match &env.hooks {
            Some(hooks) => hooked(&env.cancel, hooks.after_tool(&call.id, &target, &text)).await.flatten(),
            None => None,
        };
        return Executed::returned(&call.id, updated.unwrap_or(text));
    };
    let spec = env.tools.spec_of(&tool);
    let timeout = env.tool_env.deadline_of.as_ref().and_then(|f| f(spec));
    let execution = execution.unwrap_or_else(|| crate::execution::Execution::start(&env.tool_env.progress, &call.id));
    let mut ctx = tool_context(env, &call.id, spec, cwd, timeout, &target, edit_occurrence);
    ctx.progress = execution.reports();
    let unchanged = name == target.name && call.arguments == target.args && target.schema_name.is_none() && target.connector_account.is_none();
    let mut args = target.args;
    crate::coerce::coerce_args_to_schema(&mut args, &spec.input_schema);
    let target_args_for_hook = args.clone();
    let (tool_cancel, deadline) = (ctx.cancel.clone(), ctx.deadline);
    let read_only_io = READ_ONLY_IO_TOOL_NAMES.contains(&spec.name.as_str());
    // A rewritten invocation must not fill the original call's key, and a call running behind an unfinished
    // reuse invalidator in the same batch must not be served from (or populate) the reuse cache.
    let mut reuse_write = if !env.bypass_reuse
        && let Some(reuse) = &env.reuse
        && unchanged
    {
        let invocation = ToolCall { arguments: args.clone(), ..call.clone() };
        if let Some(Some(hit)) = or_cancelled(&env.cancel, reuse.lookup(&invocation, ctx.cwd.as_path(), true)).await
            && (env.hooks.is_none() || !crate::offload::is_offloaded(&hit.content))
        {
            return cache_hit_result(env, &call, &name, &target_args_for_hook, ctx.cwd.as_path(), hit).await;
        }
        or_cancelled(&env.cancel, reuse.prepare(&invocation, ctx.cwd.as_path())).await.flatten()
    } else {
        None
    };
    let execution_name = spec.name.clone();
    if env.cancel.is_cancelled() {
        return cancelled();
    }
    if let Some((path, err)) = check_write_syntax(&execution_name, &args, &ctx).await {
        return Executed::error(
            &call.id,
            format!("Error: [write-syntax-guard] Syntax validation failed for '{path}': {err}. The file was not written; fix the syntax and retry."),
        );
    }
    let mutation = env.reuse.as_ref().filter(|_| crate::barriers::invalidates_reuse(&execution_name, &args));
    let execution_cwd = ctx.cwd.clone();
    let mutation_guard = mutation.and_then(|reuse| reuse.mutation_guard());
    let execution_started_at = env.clock.now_ms();
    // The call's lane jobs name the tool when one waits past the lanes' slow-wait threshold.
    let label = easyhub_rt::tool_label(&execution_name);
    let turn = env.cancel.clone();
    let mut handle = easyhub_rt::spawn("agent.tool", TaskClass::Work, async move {
        // Over as the tool returns, before anything waits to learn of it, or as this task is dropped.
        let _execution = execution;
        crate::compact::blob_reads::within_turn(turn, easyhub_rt::in_tool_call(label, tool.call(&ctx, args))).await
    });
    let _abort = AbortOnDrop(handle.abort_handle());
    let (waited, past_deadline) = wait_for_tool(&mut handle, read_only_io, &env.cancel, deadline, &tool_cancel).await;
    let execution_completed_at = env.clock.now_ms();
    let timing = |postprocess_started_at: i64| ToolTiming {
        dispatch_started_at,
        execution_started_at,
        execution_completed_at,
        postprocess_started_at,
        result_completed_at: env.clock.now_ms(),
    };
    let outcome: ToolOutcome = match waited {
        Scoped::Done(Ok(outcome)) if past_deadline => graced(outcome, &name, timeout),
        Scoped::Done(Ok(outcome)) => outcome,
        Scoped::Done(Err(_)) if past_deadline => Err(read_only_io_timeout(&name, timeout)),
        Scoped::Done(Err(_)) => Err(ToolError::new(ToolErrorCode::Internal { incident_id: "tool-task".to_owned() }, "Error: tool task failed")),
        ended => Err(ended_error(&name, &ended, timeout, cancelled_text(&env.signal))),
    };
    // Invalidate where the write ran, even if the batch is no longer collecting it.
    if let Some(reuse) = mutation {
        let failed = match &outcome {
            Err(_) => true,
            Ok(out) => {
                !out.explicit_success
                    && matches!(render_output(out.parts.clone()), Content::Text(text)
                    if crate::result_kind::classify_result_kind(&text, &execution_name) == crate::result_kind::ResultKind::Error)
            }
        };
        reuse.after_call(&execution_name, &target_args_for_hook, execution_cwd.as_path(), failed).await;
    }
    drop(mutation_guard);
    match outcome {
        Ok(mut output) => {
            let parts = std::mem::take(&mut output.parts);
            let follow_up_messages = std::mem::take(&mut output.follow_up_messages);
            let postprocess_started_at = env.clock.now_ms();
            let mut content = render_output(parts);
            let mut hook_rewrote = false;
            // PostToolUse may override the model-visible text, never the
            // follow-up message channel.
            if let (Some(hooks), Content::Text(visible)) = (&env.hooks, &content)
                && let Some(Some(updated)) = hooked(
                    &env.cancel,
                    hooks.after_tool(
                        &call.id,
                        &GateCall {
                            name: target.name.clone(),
                            args: target_args_for_hook,
                            schema_name: target.schema_name.clone(),
                            cwd: target.cwd.clone(),
                            connector_account: target.connector_account.clone(),
                            user_messages: target.user_messages.clone(),
                        },
                        visible,
                    ),
                )
                .await
            {
                content = Content::Text(updated.into());
                hook_rewrote = true;
                // A hook response depends on the current invocation, not
                // just on the arguments and filesystem dependency proof.
                reuse_write = None;
            }
            // A tool that answers `Error: …` instead of failing (an MCP tool, `agent`, `Skill`) failed as a hook's refusal does.
            let failed = result_text_failed(&content, &name, output.explicit_success);
            if failed {
                let _ = append_error_diagnostic(&mut content);
            }
            let kind = if failed { ToolKind::Error } else { ToolKind::Normal };
            let mut message = AgentMessage::tool_result(&call.id, content, kind);
            message.tool_timing = Some(timing(postprocess_started_at));
            message.ui_diff = output.meta.as_ref().and_then(|m| m.get("uiDiff")).and_then(|d| d.as_str()).map(str::to_owned);
            // A meta that names a `code` is the result's `toolMeta`; the other metas (`uiDiff`, telemetry) are not.
            message.tool_meta = output.meta.as_ref().filter(|m| m.get("code").and_then(|c| c.as_str()).is_some_and(|c| !c.is_empty())).cloned();
            Executed {
                message,
                failed,
                arg_failure: false,
                conflict: false,
                // `isValidNewMessage` (`tool-envelope.mjs`): an empty follow-up is no message.
                follow_ups: follow_up_messages
                    .into_iter()
                    .filter(|m| !easyhub_js::js_trim(&m.text).is_empty())
                    .map(|m| AgentMessage::sourced(Source::Skill, m.text))
                    .collect(),
                cache_hit: None,
                reuse_write,
                output: Some(output),
                // The tool's own error text is a result it returned, not a throw (`early_result`).
                returned: failed && !hook_rewrote,
                tool_ms: 0,
                execution_intervals: Vec::new(),
            }
        }
        Err(error) => {
            // A tool that fails gives the model `Error: <message>` (`execute-call.mjs:69`), once.
            let mut executed = Executed::error(&call.id, crate::agent_tool::dispatch::error_line(&error.message_for_model));
            // Fetch transports already include the failure in their ordered partial output. Keep
            // its image/text parts without changing the result's error classification.
            if matches!(execution_name.as_str(), "local_fetch" | "image_fetch")
                && let Some(output) = error.partial
            {
                executed.message.message.content = render_output(output.parts);
            }
            executed.message.tool_timing = Some(timing(execution_completed_at));
            executed.arg_failure = matches!(error.code, ToolErrorCode::InvalidArgs { .. });
            executed.conflict = matches!(error.code, ToolErrorCode::Conflict { matches } if matches >= 2);
            let _ = append_error_diagnostic(&mut executed.message.message.content);
            executed
        }
    }
}
/// A read-only I/O tool's wait ends the moment the run is aborted, and a deadline fires the tool's signal and leaves it
/// `TOOL_GRACE` to hand back what it collected, which an abort then no longer ends. Every other tool is reached by the abort
/// through its own token and the wait lasts until it settles. The flag says the deadline passed.
async fn wait_for_tool(
    handle: &mut tokio::task::JoinHandle<ToolOutcome>,
    read_only_io: bool,
    cancel: &CancellationToken,
    deadline: Option<Instant>,
    tool_cancel: &CancellationToken,
) -> (Scoped<Result<ToolOutcome, tokio::task::JoinError>>, bool) {
    if !read_only_io {
        return (Scope::new().deadline(deadline).run_with_grace(handle, TOOL_GRACE, || tool_cancel.cancel()).await, false);
    }
    match Scope::new().cancel(cancel).deadline(deadline).run(&mut *handle).await {
        Scoped::DeadlineExceeded => {
            tool_cancel.cancel();
            let waited = match Scope::new().within(TOOL_GRACE).run(handle).await {
                Scoped::Done(waited) => Scoped::Done(waited),
                _ => Scoped::DeadlineExceeded,
            };
            (waited, true)
        }
        ended => (ended, false),
    }
}

impl Run {
    pub(crate) async fn run_tool_phase(&mut self, response: ModelResponse) -> Result<(), AgentError> {
        let calls = response.tool_calls.clone();
        self.no_tool.note_tool_call_turn();
        // A capped turn: calls past its cap are answered unrun, and a batch
        // after it was told to reply ends it.
        let allowed = limits::calls_allowed(self.turn_limits(), self.turn_limit_noticed, self.tool_calls_total, self.env.clock.now_ms());
        let overrun = self.turn_limit_noticed;
        self.tool_calls_total += calls.len() as u64;
        // Mid-turn assistant text (a preamble before a tool call) is surfaced
        // for providers that return it only in the final response.
        if !easyhub_js::js_trim(&response.content).is_empty() {
            self.emit(RunEvent::AssistantText { text: response.content.clone(), committed: false });
        }
        // The audit records what runs: a bridged `call_tool` as its target (the wire calls stay the transcript's).
        let (execution, _, _) = self.execution_view(&calls);
        if let Some(first) = execution.first() {
            self.reach_call(first, &crate::batch::edit_groups(&execution));
        }
        self.settle_gate.send_replace(true);
        let batch = tool_batch(self.iterations, &execution);
        if let Some(log) = &self.env.failures {
            log.batch(&batch);
        }
        self.emit(RunEvent::ToolBatch(batch));
        self.emit(RunEvent::ExecutionCalls(execution));
        self.emit(RunEvent::ToolCalls { iteration: self.iterations, calls: calls.clone() });
        let mut assistant = tool_call_message(&response);
        assistant.message.tool_calls = crate::stored_args::compact_calls(&calls);
        assistant.turn_reminder = self.last_reminder.clone();
        let ticket = self.push(assistant).await?;
        or_cancelled(&self.cancel, self.env.sink.accepted(ticket)).await.ok_or(AgentError::Aborted)?;
        self.emit(RunEvent::ToolPhase(crate::env::ToolPhase::Started));
        let tools_started_ms = self.env.clock.now_ms();
        let results_from = self.messages.len();
        self.process_tool_batch(&calls, allowed).await?;
        self.record_batch_receipts(&calls, results_from);
        // A turn recovered from a stream cut that dropped an in-flight tool
        // call carries a notice for the model, delivered after its results.
        if let Some(notice) = response.recovery_notice {
            self.push(notice).await?;
        }
        self.settle_turn_limits(overrun).await?;
        let tools_ended_ms = self.env.clock.now_ms();
        let elapsed_ms = u64::try_from(tools_ended_ms - tools_started_ms).unwrap_or(0);
        self.last_tool_batch_ended_ms = Some(tools_ended_ms);
        self.last_batch_later = calls.iter().any(|call| is_sleep_like(&call.name));
        self.tool_batch_just_completed = true;
        self.note_tool_batch_completed(&calls, &response.content, results_from).await?;
        self.mark_step_effort(&calls, results_from);
        // The batch completes after its results are shown: a result reaches the thread through the sink's own queue and this
        // event through the observer's, so only a result already on disk (and with it accepted, in order) is ahead of the
        // event. The next request waits for the same ticket before it is sent.
        if let Some(ticket) = self.unsaved.take() {
            self.until_durable(ticket).await?;
        }
        self.trace("rows-committed", format_args!("rows={} calls={} batch_ms={elapsed_ms}", self.messages.len().saturating_sub(results_from), calls.len()));
        self.emit(RunEvent::ToolPhase(crate::env::ToolPhase::Completed { iteration: self.iterations, calls: calls.len(), elapsed_ms }));
        Ok(())
    }

    /// Stamps deterministic [`easyhub_tools::orch::receipts::ToolReceipt`] records for every tool result
    /// committed during the batch just completed.
    fn record_batch_receipts(&mut self, calls: &[ToolCall], results_from: usize) {
        let now_ms = u64::try_from(self.env.clock.now_ms()).unwrap_or(0);
        let calls_by_id: std::collections::HashMap<&str, &ToolCall> = calls.iter().map(|c| (c.id.as_str(), c)).collect();
        for entry in &self.messages[results_from..] {
            if entry.message.role != easyhub_core_api::domain::provider::Role::Tool {
                continue;
            }
            let Some(call_id) = entry.message.tool_call_id.as_deref() else {
                continue;
            };
            let Some(call) = calls_by_id.get(call_id) else {
                continue;
            };
            let status = match entry.tool_kind {
                Some(ToolKind::Error | ToolKind::Skipped) => easyhub_tools::orch::receipts::ReceiptStatus::Error,
                Some(ToolKind::Normal | ToolKind::CacheHit) | None => {
                    if entry.message.is_error {
                        easyhub_tools::orch::receipts::ReceiptStatus::Error
                    } else {
                        easyhub_tools::orch::receipts::ReceiptStatus::Success
                    }
                }
            };
            let output_text = crate::message::content_text(&entry.message.content);
            self.receipts.record(call.id.clone(), call.name.clone(), status, &call.arguments, &output_text, now_ms);
            if call.name == "shell"
                && let Some(cmd) = call.arguments.get("command").and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty())
            {
                // WHY: Bounds stored shell output per recorded command while preserving both leading headers and trailing test summaries.
                const MAX_RECORDED_CMD_OUTPUT_BYTES: usize = 64 * 1024;
                const TRUNCATION_MARKER: &str = "\n...[truncated]...\n";
                const RECORDED_CMD_HEAD_BYTES: usize = (MAX_RECORDED_CMD_OUTPUT_BYTES - TRUNCATION_MARKER.len()) / 2;
                const RECORDED_CMD_TAIL_BYTES: usize = MAX_RECORDED_CMD_OUTPUT_BYTES - TRUNCATION_MARKER.len() - RECORDED_CMD_HEAD_BYTES;
                let bounded_output = if output_text.len() > MAX_RECORDED_CMD_OUTPUT_BYTES {
                    let head_end = output_text.floor_char_boundary(RECORDED_CMD_HEAD_BYTES);
                    let tail_start = output_text.ceil_char_boundary(output_text.len().saturating_sub(RECORDED_CMD_TAIL_BYTES));
                    let mut combined = String::with_capacity(head_end + TRUNCATION_MARKER.len() + (output_text.len() - tail_start));
                    combined.push_str(&output_text[..head_end]);
                    combined.push_str(TRUNCATION_MARKER);
                    combined.push_str(&output_text[tail_start..]);
                    combined
                } else {
                    output_text
                };
                self.recorded_commands.push(easyhub_tools::orch::acceptance::RecordedCommand { command: cmd.to_owned(), status, output: bounded_output });
            }
        }
    }
}

#[cfg(test)]
mod loading_policy_tests {
    use super::*;

    fn def(name: &str, defer_loading: bool) -> ToolDefinition {
        ToolDefinition { name: name.to_owned(), description: String::new(), input_schema: serde_json::json!({"type": "object"}), defer_loading, freeform: None }
    }

    #[test]
    fn tool_loading_policy_applies_defaults_and_overrides() {
        let mut policy = ToolLoadingPolicy::new().with_default("shell", ToolLoadMode::Immediate).with_default("mcp_heavy", ToolLoadMode::OnDemand);
        policy.set_override("mcp_heavy", ToolLoadMode::Immediate);
        policy.set_override("read", ToolLoadMode::OnDemand);

        let mut defs = vec![def("shell", true), def("mcp_heavy", true), def("read", false), def("grep", false)];
        policy.apply_to_definitions(&mut defs);
        assert!(!defs[0].defer_loading, "default immediate clears defer_loading");
        assert!(!defs[1].defer_loading, "override immediate beats on-demand default");
        assert!(defs[2].defer_loading, "override on-demand sets defer_loading");
        assert!(!defs[3].defer_loading, "unconfigured tool preserves fallback");

        policy.clear_override("mcp_heavy");
        policy.apply_to_definitions(&mut defs);
        assert!(defs[1].defer_loading, "clearing override restores on-demand default");
    }
}
