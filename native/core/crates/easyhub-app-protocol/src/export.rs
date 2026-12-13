//! Generation of the golden files: JSON Schema under `schema/` and the
//! domain-namespaced TypeScript types, method maps, and method table under
//! `packages/protocol/src/` (re-exported through `packages/protocol/src/index.ts`).
//! Both are derived from the Rust types and tables of this crate only.

use std::any::TypeId;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::collections::HashSet;

use schemars::JsonSchema;
use schemars::r#gen::SchemaGenerator;
use schemars::r#gen::SchemaSettings;
use serde_json::Value;
use serde_json::json;
use ts_rs::TS;
use ts_rs::TypeVisitor;

use crate::error;
use crate::inventory::INVENTORY;
use crate::limits::CloseCode;
use crate::limits::Limits;

/// Visits the params and result types of every row (schema and TS export).
pub trait MethodTypeVisitor {
    fn visit<P, R>(&mut self, method: &'static str)
    where
        P: JsonSchema + TS + 'static,
        R: JsonSchema + TS + 'static;
}

/// Visits the params type of every notification row.
pub trait NotificationTypeVisitor {
    fn visit<P>(&mut self, method: &'static str)
    where
        P: JsonSchema + TS + 'static;
}

/// One generated file: path relative to the crate's `schema/` directory or
/// `packages/protocol/src/` (see `GeneratedFile::kind`), and its content.
pub struct GeneratedFile {
    pub kind: FileKind,
    pub name: &'static str,
    pub content: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Schema,
    TypeScript,
}

/// Object keys in sorted order, so a golden does not depend on whether
/// `serde_json/preserve_order` is enabled somewhere in the workspace.
fn sorted(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let ordered: BTreeMap<_, _> = map.iter().map(|(k, v)| (k.clone(), sorted(v))).collect();
            Value::Object(ordered.into_iter().collect())
        }
        Value::Array(items) => Value::Array(items.iter().map(sorted).collect()),
        other => other.clone(),
    }
}

fn pretty(value: &Value) -> String {
    let mut text = serde_json::to_string_pretty(&sorted(value)).expect("schema serializes");
    text.push('\n');
    text
}

fn generator() -> SchemaGenerator {
    SchemaSettings::draft07().into_generator()
}

fn root<T: JsonSchema>() -> String {
    pretty(&serde_json::to_value(generator().into_root_schema_for::<T>()).expect("schema"))
}

struct SchemaPairs<'a> {
    generator: &'a mut SchemaGenerator,
    rows: BTreeMap<&'static str, Value>,
}

impl MethodTypeVisitor for SchemaPairs<'_> {
    fn visit<P, R>(&mut self, method: &'static str)
    where
        P: JsonSchema + TS + 'static,
        R: JsonSchema + TS + 'static,
    {
        let params = self.generator.subschema_for::<P>();
        let result = self.generator.subschema_for::<R>();
        self.rows.insert(method, json!({ "params": params, "result": result }));
    }
}

fn method_pairs(visit: impl FnOnce(&mut SchemaPairs<'_>)) -> String {
    let mut generator = generator();
    let mut pairs = SchemaPairs { generator: &mut generator, rows: BTreeMap::new() };
    visit(&mut pairs);
    let rows = pairs.rows;
    let definitions = generator.definitions().clone();
    pretty(&json!({
        "$schema": "http://json-schema.org/draft-07/schema#",
        "methods": rows,
        "definitions": definitions,
    }))
}

fn tables() -> Value {
    json!({
        "clientMethods": crate::methods::CLIENT_METHODS,
        "serverRequests": crate::server_requests::SERVER_REQUESTS,
        "serverNotifications": crate::notifications::SERVER_NOTIFICATIONS,
        "clientNotifications": crate::notifications::CLIENT_NOTIFICATIONS,
    })
}

fn operations_map() -> String {
    let rows: Vec<Value> = INVENTORY.iter().map(|(list, name, target)| json!({ "list": list, "name": name, "target": target })).collect();
    pretty(&json!({ "inventory": rows }))
}

/// The sentences of the connection code by stable code: `client` is what the desktop's own side says, `server` what the server
/// program says. The interface needs a locale text for each; the English is the fallback for logs and unknown codes.
fn ssh_messages() -> Value {
    let list = |texts: &[crate::message::Text]| -> Vec<Value> { texts.iter().map(|text| json!({ "code": text.code, "english": text.english })).collect() };
    json!({ "client": list(crate::message::client::ALL), "server": list(crate::message::server::ALL) })
}

fn constants() -> String {
    let sections: Vec<Value> = easyhub_protocol::SectionName::ALL
        .iter()
        .map(|name| {
            json!({
                "section": name.wire(),
                "notification": name.notification_method(),
                "feed": name.feed(),
                "keyed": name.keyed(),
            })
        })
        .collect();
    let close: Vec<Value> = CloseCode::ALL.iter().map(|code| json!({ "code": code.code(), "reason": code.reason() })).collect();
    pretty(&json!({
        "limits": Limits::default(),
        "inlineMax": easyhub_protocol::INLINE_MAX,
        "maxBlobBytes": easyhub_protocol::MAX_BLOB_BYTES,
        "errorCodes": {
            "invalidRequest": error::INVALID_REQUEST,
            "methodNotFound": error::METHOD_NOT_FOUND,
            "invalidParams": error::INVALID_PARAMS,
            "internalError": error::INTERNAL_ERROR,
            "overloaded": error::OVERLOADED,
        },
        "closeCodes": close,
        "mediaFrame": crate::media::layout_description(),
        "sections": sections,
        "appFeedId": crate::v2::feed::APP_FEED_ID,
        "sshMessages": ssh_messages(),
    }))
}

const TS_HEADER: &str = "// Generated from the Rust crates easyhub-protocol and easyhub-app-protocol\n\
// (cargo test -p easyhub-app-protocol with EASYHUB_UPDATE_PROTOCOL_GOLDEN=1). Do not edit.\n\n";

/// Domain namespace files emitted under `packages/protocol/src/`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum TsNamespace {
    Account,
    Agent,
    Browser,
    Common,
    Computer,
    Config,
    Connections,
    Desktop,
    Git,
    Host,
    Media,
    Remote,
    Rpc,
    Thread,
    Workspace,
}

impl TsNamespace {
    const ALL: &[Self] = &[
        Self::Account,
        Self::Agent,
        Self::Browser,
        Self::Common,
        Self::Computer,
        Self::Config,
        Self::Connections,
        Self::Desktop,
        Self::Git,
        Self::Host,
        Self::Media,
        Self::Remote,
        Self::Rpc,
        Self::Thread,
        Self::Workspace,
    ];

    const fn file_name(self) -> &'static str {
        match self {
            Self::Account => "account.ts",
            Self::Agent => "agent.ts",
            Self::Browser => "browser.ts",
            Self::Common => "common.ts",
            Self::Computer => "computer.ts",
            Self::Config => "config.ts",
            Self::Connections => "connections.ts",
            Self::Desktop => "desktop.ts",
            Self::Git => "git.ts",
            Self::Host => "host.ts",
            Self::Media => "media.ts",
            Self::Remote => "remote.ts",
            Self::Rpc => "rpc.ts",
            Self::Thread => "thread.ts",
            Self::Workspace => "workspace.ts",
        }
    }
}

fn classify_ts_namespace(type_name: &str, ident: &str) -> TsNamespace {
    // Envelope and top-level RPC unions live together in `rpc.ts`.
    if type_name.contains("::rpc::")
        || type_name.contains("::methods::")
        || type_name.contains("::server_requests::")
        || type_name.contains("::notifications::")
        || type_name.contains("::media::MediaFrame")
    {
        return TsNamespace::Rpc;
    }
    if type_name.contains("::error::") || type_name.contains("::limits::") || type_name.contains("::common::") {
        return TsNamespace::Common;
    }
    if type_name.contains("::v2::params::account::") || type_name.contains("::v2::model_proxy::") {
        return TsNamespace::Account;
    }
    if type_name.contains("::v2::params::agent::") {
        return TsNamespace::Agent;
    }
    if type_name.contains("::v2::browser_engine::") {
        return TsNamespace::Browser;
    }
    if type_name.contains("::v2::computer_host::") || type_name.contains("::v2::takeover::") || type_name.contains("::v2::takeover_state::") {
        return TsNamespace::Computer;
    }
    if type_name.contains("::v2::config::")
        || type_name.contains("::v2::params::config::")
        || type_name.contains("::v2::params::extensions::")
        || type_name.contains("::v2::import_progress::")
    {
        return TsNamespace::Config;
    }
    if type_name.contains("::v2::connections::") {
        return TsNamespace::Connections;
    }
    if type_name.contains("::v2::params::runtime::") {
        if ident.starts_with("Browser") {
            return TsNamespace::Browser;
        }
        if ident.starts_with("Visualize") || ident.starts_with("Notify") {
            return TsNamespace::Desktop;
        }
        return TsNamespace::Workspace;
    }
    if type_name.contains("::v2::desktop_") || type_name.contains("::v2::migrate_profile::") || type_name.contains("::v2::screen_indicator::") {
        return TsNamespace::Desktop;
    }
    if type_name.contains("::v2::params::git::") {
        return TsNamespace::Git;
    }
    if type_name.contains("::v2::host::") || type_name.contains("::v2::host_notification::") {
        return TsNamespace::Host;
    }
    if type_name.contains("::v2::params::media::") {
        return TsNamespace::Media;
    }
    if type_name.contains("::v2::params::remote::") || type_name.contains("::v2::pc_access::") || type_name.contains("::v2::relay_payload::") {
        return TsNamespace::Remote;
    }
    if type_name.contains("::v1::")
        || type_name.contains("::v2::thread::")
        || type_name.contains("::v2::feed::")
        || type_name.contains("::v2::op::")
        || type_name.contains("::v2::approval::")
        || type_name.contains("::v2::statusline::")
        || type_name.contains("::v2::params::thread::")
    {
        return TsNamespace::Thread;
    }
    if type_name.contains("::v2::params::workspace::") || type_name.contains("::v2::server_download::") {
        return TsNamespace::Workspace;
    }
    if type_name.contains("::v2::domain::") {
        if ident.starts_with("Channel") {
            return TsNamespace::Config;
        }
        if ident.starts_with("Git") {
            return TsNamespace::Git;
        }
        if ident.starts_with("Browser") {
            return TsNamespace::Browser;
        }
    }
    // Shared wire primitives from `easyhub-protocol` stay in `common.ts`.
    if matches!(
        ident,
        "BlobDescriptor"
            | "DomainErrorDetail"
            | "ItemId"
            | "JsonValue"
            | "MaybeBlob"
            | "OpId"
            | "ProviderId"
            | "SectionUpdate"
            | "ThreadId"
            | "ToolCallId"
            | "TurnId"
    ) {
        return TsNamespace::Common;
    }
    if ident.starts_with("Account") || ident.starts_with("LocalProvider") || ident.starts_with("Proxy") {
        return TsNamespace::Account;
    }
    if ident.starts_with("Agent") || ident.starts_with("Room") || ident.starts_with("Instructions") {
        return TsNamespace::Agent;
    }
    if ident.starts_with("Browser") {
        return TsNamespace::Browser;
    }
    if ident.starts_with("Computer") || ident.starts_with("Takeover") {
        return TsNamespace::Computer;
    }
    if ident.starts_with("Config") || ident.starts_with("Mcp") || ident.starts_with("Channel") || ident.starts_with("ToolModule") {
        return TsNamespace::Config;
    }
    if ident.starts_with("Ssh") || ident.starts_with("Connection") || ident.starts_with("Placement") {
        return TsNamespace::Connections;
    }
    if ident.starts_with("Desktop") || ident.starts_with("Visualize") || ident.starts_with("Ui") {
        return TsNamespace::Desktop;
    }
    if ident.starts_with("Git") {
        return TsNamespace::Git;
    }
    if ident.starts_with("Host") {
        return TsNamespace::Host;
    }
    if ident.starts_with("Media") {
        return TsNamespace::Media;
    }
    if ident.starts_with("Remote") || ident.starts_with("PcAccess") {
        return TsNamespace::Remote;
    }
    if ident.starts_with("Thread")
        || ident.starts_with("Turn")
        || ident.starts_with("Prompt")
        || ident.starts_with("Approval")
        || ident.starts_with("UserRow")
        || ident.starts_with("Model")
        || ident.starts_with("Submit")
        || ident.starts_with("Feed")
    {
        return TsNamespace::Thread;
    }
    if ident.starts_with("Project")
        || ident.starts_with("Transfer")
        || ident.starts_with("Terminal")
        || ident.starts_with("Process")
        || ident.starts_with("Lsp")
        || ident.starts_with("Search")
    {
        return TsNamespace::Workspace;
    }
    TsNamespace::Common
}

/// Scans TypeScript declaration text (skipping comments and string literals) and collects every
/// PascalCase identifier present in `owners`.
fn collect_referenced_types(text: &str, owners: &BTreeMap<String, TsNamespace>, out: &mut BTreeSet<String>) {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'*' => {
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                i = (i + 2).min(bytes.len());
            }
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'/' => {
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            quote @ (b'"' | b'\'') => {
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == b'\\' {
                        i = (i + 2).min(bytes.len());
                    } else if bytes[i] == quote {
                        i += 1;
                        break;
                    } else {
                        i += 1;
                    }
                }
            }
            b'A'..=b'Z' => {
                let preceded_by_ident = i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_' || bytes[i - 1] == b'$');
                let start = i;
                i += 1;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'$') {
                    i += 1;
                }
                if !preceded_by_ident {
                    let ident = &text[start..i];
                    if owners.contains_key(ident) {
                        out.insert(ident.to_owned());
                    }
                }
            }
            _ => i += 1,
        }
    }
}

fn format_type_imports(refs: &BTreeSet<String>, owners: &BTreeMap<String, TsNamespace>, exclude: Option<TsNamespace>) -> String {
    let mut by_ns: BTreeMap<TsNamespace, Vec<&str>> = BTreeMap::new();
    for ident in refs {
        if let Some(&ns) = owners.get(ident)
            && Some(ns) != exclude
        {
            by_ns.entry(ns).or_default().push(ident.as_str());
        }
    }
    let mut imports = String::new();
    for (ns, names) in by_ns {
        imports.push_str("import type { ");
        imports.push_str(&names.join(", "));
        imports.push_str(" } from \"./");
        imports.push_str(ns.file_name());
        imports.push_str("\";\n");
    }
    if !imports.is_empty() {
        imports.push('\n');
    }
    imports
}

/// Collects TypeScript declarations of every reachable named type, tagged with its domain namespace.
#[derive(Default)]
struct TsCollector {
    seen: HashSet<TypeId>,
    decls: BTreeMap<String, (TsNamespace, String)>,
}

impl TypeVisitor for TsCollector {
    fn visit<T: TS + 'static + ?Sized>(&mut self) {
        if !self.seen.insert(TypeId::of::<T>()) {
            return;
        }
        if <T as TS>::output_path().is_some() {
            let mut decl = String::new();
            if let Some(docs) = <T as TS>::docs() {
                decl.push_str(&docs);
                if !docs.ends_with('\n') {
                    decl.push('\n');
                }
            }
            decl.push_str("export ");
            decl.push_str(&<T::WithoutGenerics as TS>::decl());
            let ident = <T as TS>::ident();
            let ns = classify_ts_namespace(std::any::type_name::<T>(), &ident);
            // Two Rust types exporting one TS name would silently shadow each other.
            if let Some((_, existing)) = self.decls.get(&ident) {
                assert_eq!(existing, &decl, "two types export the TS name {ident}");
            }
            self.decls.insert(ident, (ns, decl));
        }
        <T as TS>::visit_dependencies(self);
        <T as TS>::visit_generics(self);
    }
}

struct TsMethodMap<'a> {
    collector: &'a mut TsCollector,
    lines: Vec<String>,
}

impl MethodTypeVisitor for TsMethodMap<'_> {
    fn visit<P, R>(&mut self, method: &'static str)
    where
        P: JsonSchema + TS + 'static,
        R: JsonSchema + TS + 'static,
    {
        self.collector.visit::<P>();
        self.collector.visit::<R>();
        self.lines.push(format!("  \"{method}\": {{ params: {}; result: {} }};", P::name(), R::name()));
    }
}

impl NotificationTypeVisitor for TsMethodMap<'_> {
    fn visit<P>(&mut self, method: &'static str)
    where
        P: JsonSchema + TS + 'static,
    {
        self.collector.visit::<P>();
        self.lines.push(format!("  \"{method}\": {};", P::name()));
    }
}

fn typescript_files() -> Vec<GeneratedFile> {
    let mut collector = TsCollector::default();
    collector.visit::<crate::rpc::JsonRpcMessage>();
    collector.visit::<crate::methods::ClientRequest>();
    collector.visit::<crate::server_requests::ServerRequest>();
    collector.visit::<crate::notifications::ServerNotification>();
    collector.visit::<crate::notifications::ClientNotification>();
    collector.visit::<crate::error::ErrorData>();
    collector.visit::<crate::limits::CloseCode>();
    collector.visit::<crate::media::MediaFrameHeader>();
    collector.visit::<crate::common::RequestClass>();
    collector.visit::<crate::common::Mutation>();
    collector.visit::<crate::common::Delivery>();
    collector.visit::<crate::common::Origin>();
    collector.visit::<easyhub_protocol::ComputerSection>();
    collector.visit::<easyhub_protocol::ComputerSessionSection>();
    collector.visit::<easyhub_protocol::ToolCallId>();
    collector.visit::<easyhub_protocol::ProviderId>();
    collector.visit::<easyhub_protocol::NotificationPreferences>();
    collector.visit::<easyhub_protocol::RemotePairCode>();
    collector.visit::<easyhub_protocol::ToolModuleSettings>();
    // The error data of a failed `model/proxy/*` call; no method result reaches it.
    collector.visit::<crate::v2::model_proxy::ProxyFailure>();

    let mut client = TsMethodMap { collector: &mut collector, lines: Vec::new() };
    crate::methods::visit_client_methods(&mut client);
    let client_lines = client.lines;
    let mut server = TsMethodMap { collector: &mut collector, lines: Vec::new() };
    crate::server_requests::visit_server_requests(&mut server);
    let server_lines = server.lines;
    let mut notes = TsMethodMap { collector: &mut collector, lines: Vec::new() };
    crate::notifications::visit_server_notifications(&mut notes);
    let note_lines = notes.lines;

    let owners: BTreeMap<String, TsNamespace> = collector.decls.iter().map(|(ident, (ns, _))| (ident.clone(), *ns)).collect();
    let mut by_ns: BTreeMap<TsNamespace, Vec<(&str, String)>> = BTreeMap::new();
    for (ident, (ns, decl)) in &collector.decls {
        // ts-rs leaves a space before the newline that precedes a documented field.
        let cleaned = decl.lines().map(str::trim_end).collect::<Vec<_>>().join("\n");
        by_ns.entry(*ns).or_default().push((ident.as_str(), cleaned));
    }

    let ts = |name, content| GeneratedFile { kind: FileKind::TypeScript, name, content };
    let mut files = Vec::new();
    let mut emitted_namespaces = Vec::new();

    for &ns in TsNamespace::ALL {
        let Some(entries) = by_ns.get(&ns) else {
            continue;
        };
        emitted_namespaces.push(ns);
        let mut refs = BTreeSet::new();
        for (_, decl) in entries {
            collect_referenced_types(decl, &owners, &mut refs);
        }
        let mut out = String::from(TS_HEADER);
        out.push_str(&format_type_imports(&refs, &owners, Some(ns)));
        for (idx, (_, decl)) in entries.iter().enumerate() {
            out.push_str(decl);
            if idx + 1 < entries.len() {
                out.push_str("\n\n");
            } else {
                out.push('\n');
            }
        }
        files.push(ts(ns.file_name(), out));
    }

    // Method map types (`ClientMethods`, `ServerRequestMethods`, `ServerNotificationMethods`).
    let mut methods_body = String::new();
    methods_body.push_str("/** Params and result of every client method. */\nexport type ClientMethods = {\n");
    methods_body.push_str(&client_lines.join("\n"));
    methods_body.push_str("\n};\n\nexport type ClientMethod = keyof ClientMethods;\n\n");
    methods_body.push_str("/** Params and result of every server request (core → client). */\nexport type ServerRequestMethods = {\n");
    methods_body.push_str(&server_lines.join("\n"));
    methods_body.push_str("\n};\n\n/** Params of every server notification. */\nexport type ServerNotificationMethods = {\n");
    methods_body.push_str(&note_lines.join("\n"));
    methods_body.push_str("\n};\n");

    let mut method_refs = BTreeSet::new();
    collect_referenced_types(&methods_body, &owners, &mut method_refs);
    let mut methods_out = String::from(TS_HEADER);
    methods_out.push_str(&format_type_imports(&method_refs, &owners, None));
    methods_out.push_str(&methods_body);
    files.push(ts("methods.ts", methods_out));

    // Runtime method table split by domain under `method-table/` and reassembled in `method-table.ts`.
    let mut offset = 0usize;
    for &(file_name, export_ident, count) in crate::methods::CLIENT_METHOD_DOMAINS {
        let slice = &crate::methods::CLIENT_METHODS[offset..offset + count];
        offset += count;
        let mut part = String::from(TS_HEADER);
        part.push_str("export const ");
        part.push_str(export_ident);
        part.push_str(" = ");
        part.push_str(pretty(&json!(slice)).trim_end());
        part.push_str(" as const;\n");
        files.push(ts(file_name, part));
    }
    assert_eq!(offset, crate::methods::CLIENT_METHODS.len(), "CLIENT_METHOD_DOMAINS must cover CLIENT_METHODS");

    let mut notif_out = String::from(TS_HEADER);
    notif_out.push_str("export const clientNotifications = ");
    notif_out.push_str(pretty(&json!(crate::notifications::CLIENT_NOTIFICATIONS)).trim_end());
    notif_out.push_str(" as const;\n\nexport const serverNotifications = ");
    notif_out.push_str(pretty(&json!(crate::notifications::SERVER_NOTIFICATIONS)).trim_end());
    notif_out.push_str(" as const;\n");
    files.push(ts("method-table/notifications.ts", notif_out));

    let mut srv_req_out = String::from(TS_HEADER);
    srv_req_out.push_str("export const serverRequests = ");
    srv_req_out.push_str(pretty(&json!(crate::server_requests::SERVER_REQUESTS)).trim_end());
    srv_req_out.push_str(" as const;\n");
    files.push(ts("method-table/server-requests.ts", srv_req_out));

    let mut table_out = String::from(TS_HEADER);
    for &(file_name, export_ident, _) in crate::methods::CLIENT_METHOD_DOMAINS {
        table_out.push_str("import { ");
        table_out.push_str(export_ident);
        table_out.push_str(" } from \"./");
        table_out.push_str(file_name);
        table_out.push_str("\";\n");
    }
    table_out.push_str("import { clientNotifications, serverNotifications } from \"./method-table/notifications.ts\";\n");
    table_out.push_str("import { serverRequests } from \"./method-table/server-requests.ts\";\n\n");
    table_out.push_str(
        "/** The method tables (same content as `schema/method_table.json`): per client\n \
         * method its scope, class, mutation, opScope and origins, with wire field paths. */\n\
         export const methodTable = {\n  clientMethods: [\n",
    );
    for &(_, export_ident, _) in crate::methods::CLIENT_METHOD_DOMAINS {
        table_out.push_str("    ...");
        table_out.push_str(export_ident);
        table_out.push_str(",\n");
    }
    table_out.push_str(
        "  ],\n  clientNotifications,\n  serverNotifications,\n  serverRequests,\n} as const;\n\n\
         export type MethodTable = typeof methodTable;\n\
         export type MethodSpec = MethodTable[\"clientMethods\"][number];\n",
    );
    files.push(ts("method-table.ts", table_out));

    // Runtime SSH connection message catalog (`sshMessages`).
    let mut ssh_out = String::from(TS_HEADER);
    ssh_out.push_str(
        "/** The sentences of the connection code by stable code (same content as `schema/constants.json` `sshMessages`). */\n\
         export const sshMessages = ",
    );
    ssh_out.push_str(pretty(&ssh_messages()).trim_end());
    ssh_out.push_str(" as const;\n");
    files.push(ts("ssh-messages.ts", ssh_out));

    // Barrel `index.ts` re-exporting every domain namespace, method map, and runtime table.
    let mut index_out = String::from(TS_HEADER);
    for ns in emitted_namespaces {
        index_out.push_str("export type * from \"./");
        index_out.push_str(ns.file_name());
        index_out.push_str("\";\n");
    }
    index_out.push_str("export type * from \"./methods.ts\";\n");
    index_out.push_str("export { methodTable } from \"./method-table.ts\";\n");
    index_out.push_str("export type { MethodSpec, MethodTable } from \"./method-table.ts\";\n");
    index_out.push_str("export { sshMessages } from \"./ssh-messages.ts\";\n");
    files.push(ts("index.ts", index_out));

    files
}

/// Every golden file, in a fixed order.
pub fn generate() -> Vec<GeneratedFile> {
    let schema = |name, content| GeneratedFile { kind: FileKind::Schema, name, content };
    let mut files = vec![
        schema("jsonrpc.json", root::<crate::rpc::JsonRpcMessage>()),
        schema("client_request.json", root::<crate::methods::ClientRequest>()),
        schema("client_notification.json", root::<crate::notifications::ClientNotification>()),
        schema("server_request.json", root::<crate::server_requests::ServerRequest>()),
        schema("server_notification.json", root::<crate::notifications::ServerNotification>()),
        schema("error_data.json", root::<crate::error::ErrorData>()),
        schema("notification_preferences.json", root::<easyhub_protocol::NotificationPreferences>()),
        schema("initialize.json", root::<crate::v1::InitializeResponse>()),
        schema("client_methods.json", method_pairs(|v| crate::methods::visit_client_methods(v))),
        schema("server_request_methods.json", method_pairs(|v| crate::server_requests::visit_server_requests(v))),
        schema("method_table.json", pretty(&tables())),
        schema("operations_map.json", operations_map()),
        schema("constants.json", constants()),
    ];
    files.extend(typescript_files());
    files
}
