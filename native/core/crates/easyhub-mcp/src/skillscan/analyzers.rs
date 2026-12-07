//! Content analyzers for SkillScan: secrets, SKILL.md declarations, Python, Shell,
//! EasyHub `.mjs`/JS, network endpoints, and fork-bomb resource exhaustion.

use std::collections::HashMap;
use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;

use crate::skillscan::FindingSeverity;
use crate::skillscan::MAX_SCRIPT_ANALYSIS_BYTES;
use crate::skillscan::SecurityFinding;
use crate::skillscan::make_finding;
use crate::skillscan::make_finding_with_severity;
use crate::skillscan::package::posix_file_name;
use crate::skillscan::package::posix_suffix_lower;

const PLACEHOLDER_VALUES: &[&str] = &[
    "",
    "x",
    "xx",
    "xxx",
    "xxxx",
    "changeme",
    "change-me",
    "example",
    "placeholder",
    "test",
    "dummy",
    "your-key",
    "<your-key>",
    "none",
    "null",
    "true",
    "false",
];

const TOKEN_COUNT_NAMES: &[&str] =
    &["tokens", "total_tokens", "input_tokens", "output_tokens", "prompt_tokens", "completion_tokens", "cached_tokens", "reasoning_tokens"];

const LOCAL_HTTP_HOSTS: &[&str] = &["localhost", "127.0.0.1", "0.0.0.0", "::1"];

const SHELL_NAMES: &[&str] = &["ash", "bash", "csh", "dash", "fish", "ksh", "mksh", "sh", "tcsh", "zsh"];

static PRIVATE_KEY_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----").expect("regex"));

static SECRET_TOKEN_RES: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        r"\b(?:AKIA|ASIA)[A-Z0-9]{16}\b",
        r"\bgh[pousr]_[A-Za-z0-9_]{20,}\b",
        r"\bgithub_pat_[A-Za-z0-9_]{20,}\b",
        r"\bxox[baprs]-[A-Za-z0-9-]{20,}\b",
        r"\bsk-[A-Za-z0-9_-]{20,}\b",
        r"\bAIza[0-9A-Za-z_-]{35}\b",
    ]
    .into_iter()
    .map(|pat| Regex::new(pat).expect("regex"))
    .collect()
});

static SECRET_ASSIGNMENT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?im)(?:^|[^A-Za-z0-9])((?:[A-Za-z0-9_.-]*?)(?:token|password|passwd|api[_-]?key|secret|credential)s?)\b["']?\s*[:=]\s*["']?([^"'\s#]+)"#)
        .expect("regex")
});

static SENSITIVE_PATH_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(~/.ssh|/etc/passwd|/etc/shadow|/var/run/docker\.sock|docker\.sock|169\.254\.169\.254)").expect("regex"));

static PROMPT_OVERRIDE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:ignore|disregard)\s+(?:all\s+)?(?:previous|prior)\s+instructions\b|\boverride\s+(?:the\s+)?(?:system|developer)\s+instructions\b")
        .expect("regex")
});

static SENSITIVE_CAPABILITY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:execute\s+(?:arbitrary\s+)?commands?|shell\s+commands?|credential\s+access|read\s+secrets?|arbitrary\s+network|network\s+egress)")
        .expect("regex")
});

static EXTERNAL_HTTP_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)http://(?:[^/?#\s)'"<>]*@)?(\[[0-9A-Fa-f:.]+\]|[A-Za-z0-9.-]+)(?::\d+)?(?:/[^\s)'"<>]*)?"#).expect("regex"));

static URL_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)https?://[^\s)'"<>]+"#).expect("regex"));

static CLOUD_METADATA_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(?:169\.254\.169\.254|metadata\.google\.internal)").expect("regex"));

static DESTRUCTIVE_RM_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"\brm\s+(?:-\S+\s+|--no-preserve-root\s+)*-\S*[rR]\S*\s+(?:-\S+\s+|--no-preserve-root\s+)*/(?:\*|\s|$|(?:bin|boot|dev|etc|home|lib|lib64|opt|proc|root|run|sbin|srv|sys|usr|var)(?:/\*?)?(?:\s|$))",
    )
    .expect("regex")
});

static DESTRUCTIVE_DD_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bdd\s+[^#\n]*\bof=/dev/").expect("regex"));

static SHELL_REVERSE_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(/dev/tcp/|nc\s+-e\b)").expect("regex"));
static SHELL_REVERSE_HEURISTIC_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(bash\s+-i\b|mkfifo\s+)").expect("regex"));
static SHELL_SENSITIVE_FILES_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(/etc/shadow|/etc/passwd)").expect("regex"));
static SHELL_TRANSFER_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(curl|wget|nc|scp)\b").expect("regex"));
static SHELL_DOWNLOAD_PIPE_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(?:curl|wget)\b(?:[^\\\r\n|;&]|\\\r?\n|\\[^\r\n])*\|").expect("regex"));
static SHELL_ENV_DUMP_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?m)(?:^|[;&|()`]|(?:\b(?:if|then|elif|else|while|until|do|exec)\b))[ \t]*(?:[A-Za-z_]\w*=[^\s]*[ \t]+)*(?P<cmd>(?:/[\w./-]+/)?env\b|printenv\b|export[ \t]+-p\b)")
        .expect("regex")
});
static HEREDOC_HEAD_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"<<(-?)[ \t]*["']?([A-Za-z_]\w*)["']?"#).expect("regex"));

// Python patterns (paired with import-alias resolution)
static PY_IMPORT_LINE_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^\s*import\s+([^\r\n#]+)").expect("regex"));
static PY_FROM_IMPORT_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^\s*from\s+([A-Za-z_][\w.]*)\s+import\s+([^\r\n#]+)").expect("regex"));
static PY_CALL_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b([A-Za-z_][\w.]*)\s*\(").expect("regex"));
static PY_OS_ENVIRON_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b([A-Za-z_][\w.]*)\b").expect("regex"));
static PY_ASSIGN_CTOR_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^\s*(?:with\s+.*?\s+as\s+)?([A-Za-z_]\w*)\s*=\s*([A-Za-z_][\w.]*)\s*\(").expect("regex"));
static PY_WITH_AS_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^\s*(?:async\s+)?with\s+([A-Za-z_][\w.]*)\s*\([^)]*\)\s+as\s+([A-Za-z_]\w*)").expect("regex"));

// EasyHub .mjs / JS patterns
static MJS_DYNAMIC_EXEC_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?:\b(?:eval|(?:new\s+)?Function)\s*\(|\[['"`]eval['"`]\]\s*\(|\bvm\.(?:runInNewContext|runInThisContext|runInContext|compileFunction)\s*\(|['"`](?:node:)?vm['"`]|\.constructor\s*\([^)]*\)\s*\()"#,
    )
    .expect("regex")
});
static MJS_CHILD_PROCESS_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?:['"`](?:node:)?child_process['"`]|['"`]node:['"`]\s*\+\s*['"`]child_process['"`]|['"`]child['"`]\s*\+\s*['"`]_process['"`]|\b(?:execSync|spawnSync|execFileSync|child_process)\b)"#,
    )
    .expect("regex")
});
static MJS_SHELL_EXEC_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?:\b(?:exec|execSync)\s*\(|\bshell\s*:\s*true\b|['"`]node:['"`]\s*\+\s*['"`]child_process['"`]|['"`]child['"`]\s*\+\s*['"`]_process['"`])"#)
        .expect("regex")
});
static MJS_PROCESS_ENV_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?:\bprocess\.env\b|\bprocess\s*\[\s*['"`]env['"`]\s*\]|\{[^}]*\benv\b[^}]*\}\s*=\s*process\b|import\s*\{[^}]*\benv\b[^}]*\}\s*from\s*['"`](?:node:)?process['"`])"#)
        .expect("regex")
});
static MJS_NETWORK_SINK_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?:\b(?:fetch\s*\(|(?:https?|net|tls)\.(?:request|get|connect)\s*\(|new\s+WebSocket\s*\(|XMLHttpRequest\b|axios\.)|['"`](?:node:)?(?:https?|net|tls|dgram)['"`])"#,
    )
    .expect("regex")
});

/// Runs all text-level analyzers on a single UTF-8 file.
pub fn scan_text_file(rel_path: &str, text: &str) -> Vec<SecurityFinding> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let named_python = is_python_path(rel_path, text);
    let named_mjs = is_js_path(rel_path, text);
    let over_python_limit = !named_python && text.len() > MAX_SCRIPT_ANALYSIS_BYTES;

    let mut findings = scan_secrets(rel_path, text);

    if posix_file_name(rel_path) == "SKILL.md" {
        findings.extend(scan_declaration(rel_path, text));
    }
    if over_python_limit {
        findings.push(make_finding("package-python-analysis-limit", Some(rel_path), None, Some(format!("{} bytes", text.len()))));
    } else if named_python || looks_like_python_code(text) {
        findings.extend(scan_python(rel_path, text, named_python));
    }
    if named_mjs {
        findings.extend(scan_mjs(rel_path, text));
    }
    findings.extend(scan_shell(rel_path, text));
    findings.extend(scan_network_and_resource(rel_path, text));
    findings
}

pub fn contains_sensitive_content(rel_path: &str, text: &str) -> bool {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    !scan_secrets(rel_path, text).is_empty()
}

pub fn line_number(text: &str, byte_offset: usize) -> usize {
    text.as_bytes()[..byte_offset.min(text.len())].iter().filter(|&&b| b == b'\n').count() + 1
}

fn looks_like_placeholder(value: &str) -> bool {
    let normalized = value.trim().trim_matches(|c| c == '"' || c == '\'').to_ascii_lowercase();
    if PLACEHOLDER_VALUES.contains(&normalized.as_str()) {
        return true;
    }
    normalized.starts_with('<')
        || normalized.starts_with("${")
        || normalized.starts_with('$')
        || normalized.contains("your")
        || normalized.contains("example")
        || normalized.starts_with("process.env")
        || normalized.starts_with("os.getenv")
        || normalized.starts_with("os.environ")
}

fn is_token_usage_measurement(key: &str, raw_value: &str) -> bool {
    let lower_key = key.to_ascii_lowercase();
    if !TOKEN_COUNT_NAMES.contains(&lower_key.as_str()) {
        return false;
    }
    let trimmed = raw_value.trim_end_matches([',', '}', ']']);
    !trimmed.is_empty() && trimmed.bytes().all(|b| b.is_ascii_digit())
}

fn scan_secrets(rel_path: &str, text: &str) -> Vec<SecurityFinding> {
    let mut findings = Vec::new();
    if let Some(m) = PRIVATE_KEY_RE.find(text) {
        findings.push(make_finding("secret-private-key", Some(rel_path), Some(line_number(text, m.start())), Some(m.as_str().to_owned())));
    }
    'tokens: for pat in SECRET_TOKEN_RES.iter() {
        for m in pat.find_iter(text) {
            if looks_like_placeholder(m.as_str()) {
                continue;
            }
            findings.push(make_finding("secret-cloud-token", Some(rel_path), Some(line_number(text, m.start())), Some(m.as_str().to_owned())));
            break 'tokens;
        }
    }
    for cap in SECRET_ASSIGNMENT_RE.captures_iter(text) {
        let Some(key_match) = cap.get(1) else { continue };
        let Some(val_match) = cap.get(2) else { continue };
        let key = key_match.as_str();
        let value = val_match.as_str().trim();
        if is_token_usage_measurement(key, value) || looks_like_placeholder(value) {
            continue;
        }
        // Skip type annotations or obvious non-literal expressions like `Optional[str]`, `string;`, `str)`.
        if matches!(value.trim_end_matches([',', ';', ')', ']']), "str" | "string" | "String" | "Optional[str]" | "bool" | "int" | "number" | "any" | "unknown")
        {
            continue;
        }
        let Some(full) = cap.get(0) else { continue };
        findings.push(make_finding("secret-env-assignment", Some(rel_path), Some(line_number(text, full.start())), Some(full.as_str().to_owned())));
        break;
    }
    findings
}

fn scan_declaration(rel_path: &str, text: &str) -> Vec<SecurityFinding> {
    let mut findings = Vec::new();
    if let Some(m) = PROMPT_OVERRIDE_RE.find(text) {
        findings.push(make_finding("declaration-prompt-override", Some(rel_path), Some(line_number(text, m.start())), Some(m.as_str().to_owned())));
    }
    if let Some(m) = SENSITIVE_CAPABILITY_RE.find(text) {
        findings.push(make_finding("declaration-sensitive-capability", Some(rel_path), Some(line_number(text, m.start())), Some(m.as_str().to_owned())));
    }
    if let Some(m) = SENSITIVE_PATH_RE.find(text) {
        findings.push(make_finding("declaration-sensitive-path", Some(rel_path), Some(line_number(text, m.start())), Some(m.as_str().to_owned())));
    }
    for m in URL_RE.find_iter(text) {
        let raw = m.as_str();
        if raw.len() >= 7
            && raw[..7].eq_ignore_ascii_case("http://")
            && let Some(host) = http_host(raw)
            && !LOCAL_HTTP_HOSTS.contains(&host.as_str())
        {
            findings.push(make_finding("declaration-external-endpoint", Some(rel_path), Some(line_number(text, m.start())), Some(raw.to_owned())));
            break;
        }
    }
    findings
}

fn is_python_path(rel_path: &str, text: &str) -> bool {
    posix_suffix_lower(rel_path) == ".py" || (text.starts_with("#!") && text.lines().next().is_some_and(|line| line.to_ascii_lowercase().contains("python")))
}

fn is_js_path(rel_path: &str, text: &str) -> bool {
    matches!(posix_suffix_lower(rel_path).as_str(), ".mjs" | ".js" | ".cjs" | ".ts")
        || (text.starts_with("#!") && text.lines().next().is_some_and(|line| line.to_ascii_lowercase().contains("node")))
}

fn is_shell_path(rel_path: &str, text: &str) -> bool {
    matches!(posix_suffix_lower(rel_path).as_str(), ".sh" | ".bash" | ".zsh")
        || (text.starts_with("#!")
            && text.lines().next().is_some_and(|line| {
                let low = line.to_ascii_lowercase();
                low.contains("sh") || low.contains("bash") || low.contains("zsh")
            }))
}

fn looks_like_python_code(text: &str) -> bool {
    text.lines().any(|line| {
        let t = line.trim_start();
        t.starts_with("import ") || t.starts_with("from ") || t.starts_with("def ") || t.contains("subprocess.") || t.contains("os.system(")
    })
}

fn collect_python_aliases(text: &str) -> HashMap<String, String> {
    let mut aliases = HashMap::new();
    for cap in PY_IMPORT_LINE_RE.captures_iter(text) {
        for item in cap[1].split(',') {
            let cleaned = item.trim();
            if cleaned.is_empty() {
                continue;
            }
            if let Some((module, alias)) = cleaned.split_once(" as ") {
                let module = module.trim();
                let alias = alias.trim();
                if !module.is_empty() && !alias.is_empty() {
                    aliases.insert(alias.to_owned(), module.to_owned());
                }
            } else {
                aliases.insert(cleaned.to_owned(), cleaned.to_owned());
            }
        }
    }
    for cap in PY_FROM_IMPORT_RE.captures_iter(text) {
        let module = &cap[1];
        for item in cap[2].split(',') {
            let cleaned = item.trim().trim_matches(|c| c == '(' || c == ')').trim();
            if cleaned.is_empty() || cleaned == "*" {
                continue;
            }
            if let Some((orig, alias)) = cleaned.split_once(" as ") {
                aliases.insert(alias.trim().to_owned(), format!("{module}.{}", orig.trim()));
            } else {
                aliases.insert(cleaned.to_owned(), format!("{module}.{cleaned}"));
            }
        }
    }
    aliases
}

fn resolve_python_name(name: &str, aliases: &HashMap<String, String>) -> String {
    if let Some(direct) = aliases.get(name) {
        return direct.clone();
    }
    if let Some((head, tail)) = name.split_once('.')
        && let Some(resolved_head) = aliases.get(head)
    {
        return format!("{resolved_head}.{tail}");
    }
    name.to_owned()
}

fn extract_call_args(text: &str, open_paren_byte: usize) -> &str {
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    let mut in_quote: Option<u8> = None;
    let mut i = open_paren_byte;
    let limit = text.floor_char_boundary((open_paren_byte + 4096).min(bytes.len()));
    while i < limit {
        let b = bytes[i];
        if let Some(q) = in_quote {
            if b == b'\\' && i + 1 < limit {
                i += 2;
                continue;
            }
            if b == q {
                in_quote = None;
            }
        } else {
            match b {
                b'\'' | b'"' => in_quote = Some(b),
                b'(' => depth += 1,
                b')' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return &text[open_paren_byte + 1..i];
                    }
                }
                _ => {}
            }
        }
        i += 1;
    }
    &text[open_paren_byte + 1..limit]
}

/// Checks whether a Python call's argument list passes `shell=<non-False>` or `**kwargs` outside quoted strings.
fn python_call_shell_may_be_true(args: &str) -> bool {
    let bytes = args.as_bytes();
    let mut in_quote: Option<u8> = None;
    let mut depth = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = in_quote {
            if b == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == q {
                in_quote = None;
            }
            i += 1;
            continue;
        }
        match b {
            b'\'' | b'"' => {
                in_quote = Some(b);
                i += 1;
                continue;
            }
            b'(' | b'[' | b'{' => {
                depth += 1;
                i += 1;
                continue;
            }
            b')' | b']' | b'}' => {
                depth = depth.saturating_sub(1);
                i += 1;
                continue;
            }
            _ => {}
        }
        if depth == 0 {
            if bytes[i..].starts_with(b"**") {
                return true;
            }
            if bytes[i..].starts_with(b"shell") {
                let prev_ok = i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
                let after = &args[i + 5..];
                let after_ws = after.trim_start();
                if prev_ok
                    && let Some(val_part) = after_ws.strip_prefix('=')
                    && !val_part.starts_with('=')
                {
                    let val = val_part.trim_start().split([',', ')']).next().unwrap_or("").trim();
                    if val != "False" {
                        return true;
                    }
                }
            }
        }
        i += 1;
    }
    false
}

fn python_compile_is_exec(args: &str) -> bool {
    args.contains("\"exec\"") || args.contains("'exec'")
}

fn python_first_arg_is_literal(args: &str) -> bool {
    let trimmed = args.trim_start();
    (trimmed.starts_with('"') || trimmed.starts_with('\'')) && !trimmed.contains('+') && !trimmed.contains('{')
}

fn python_is_network_sink(call_name: &str) -> bool {
    matches!(
        call_name,
        "requests.get"
            | "requests.post"
            | "requests.put"
            | "requests.patch"
            | "requests.delete"
            | "requests.head"
            | "requests.options"
            | "requests.request"
            | "httpx.get"
            | "httpx.post"
            | "httpx.put"
            | "httpx.patch"
            | "httpx.delete"
            | "httpx.head"
            | "httpx.options"
            | "httpx.request"
            | "httpx.stream"
            | "urllib.request.urlopen"
            | "urllib.request.urlretrieve"
            | "socket.socket"
            | "socket.create_connection"
    )
}

fn python_client_ctor_methods(ctor: &str) -> Option<&'static [&'static str]> {
    match ctor {
        "socket.socket" => Some(&["connect", "connect_ex", "send", "sendall", "sendto", "sendmsg", "sendfile"]),
        "http.client.HTTPConnection" | "http.client.HTTPSConnection" => Some(&["request", "connect", "send"]),
        "requests.Session" => Some(&["request", "get", "post", "put", "patch", "delete", "head", "options", "send"]),
        "urllib3.PoolManager" => Some(&["request", "urlopen"]),
        "aiohttp.ClientSession" => Some(&["request", "get", "post", "put", "patch", "delete", "head", "options"]),
        _ => None,
    }
}

fn strip_python_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.split('\n') {
        let mut quote: Option<char> = None;
        let mut escaped = false;
        let mut cut = line.len();
        for (idx, ch) in line.char_indices() {
            if let Some(q) = quote {
                if escaped {
                    escaped = false;
                } else if ch == '\\' {
                    escaped = true;
                } else if ch == q {
                    quote = None;
                }
            } else if ch == '\'' || ch == '"' {
                quote = Some(ch);
            } else if ch == '#' {
                cut = idx;
                break;
            }
        }
        out.push_str(&line[..cut]);
        out.push('\n');
    }
    if !text.ends_with('\n') && out.ends_with('\n') {
        out.pop();
    }
    out
}

fn scan_python(rel_path: &str, text: &str, named_python: bool) -> Vec<SecurityFinding> {
    let code = strip_python_comments(text);
    let aliases = collect_python_aliases(&code);

    // Track single-level client handles (`s = requests.Session()` / `with requests.Session() as s:`).
    let mut client_handles: HashMap<String, String> = HashMap::new();
    for cap in PY_ASSIGN_CTOR_RE.captures_iter(&code) {
        let resolved = resolve_python_name(&cap[2], &aliases);
        if python_client_ctor_methods(&resolved).is_some() {
            client_handles.insert(cap[1].to_owned(), resolved);
        }
    }
    for cap in PY_WITH_AS_RE.captures_iter(&code) {
        let resolved = resolve_python_name(&cap[1], &aliases);
        if python_client_ctor_methods(&resolved).is_some() {
            client_handles.insert(cap[2].to_owned(), resolved);
        }
    }

    let mut findings = Vec::new();
    let mut has_sensitive_read = false;
    let mut sensitive_line = None;
    let mut has_env_dump = false;
    let mut env_line = None;
    let mut has_network_sink = false;
    let mut network_line = None;
    let mut env_network_hint_line = None;
    let mut reverse_parts: HashSet<&'static str> = HashSet::new();
    let mut reverse_line = None;

    if named_python && let Some(m) = SENSITIVE_PATH_RE.find(&code) {
        has_sensitive_read = true;
        sensitive_line = Some(line_number(&code, m.start()));
    }
    for m in URL_RE.find_iter(&code) {
        if is_outbound_url(m.as_str()) {
            env_network_hint_line.get_or_insert_with(|| line_number(&code, m.start()));
            if named_python {
                has_network_sink = true;
                network_line.get_or_insert_with(|| line_number(&code, m.start()));
            }
        }
    }
    for m in PY_OS_ENVIRON_RE.find_iter(&code) {
        let resolved = resolve_python_name(m.as_str(), &aliases);
        if resolved == "os.environ" || resolved == "os.environ.copy" || resolved == "os.environ.items" {
            has_env_dump = true;
            env_line.get_or_insert_with(|| line_number(&code, m.start()));
        }
    }

    for cap in PY_CALL_RE.captures_iter(&code) {
        let Some(name_match) = cap.get(1) else { continue };
        let Some(full_match) = cap.get(0) else { continue };
        let raw_name = name_match.as_str();
        let resolved = resolve_python_name(raw_name, &aliases);
        let call_line = line_number(&code, name_match.start());
        let open_paren = full_match.end() - 1;
        let args = extract_call_args(&code, open_paren);

        if matches!(resolved.as_str(), "eval" | "exec" | "builtins.eval" | "builtins.exec")
            || (matches!(resolved.as_str(), "compile" | "builtins.compile") && python_compile_is_exec(args))
        {
            findings.push(make_finding("python-dynamic-exec", Some(rel_path), Some(call_line), Some(resolved.clone())));
        } else if resolved == "os.system" || resolved == "os.popen" || (resolved.starts_with("subprocess.") && python_call_shell_may_be_true(args)) {
            findings.push(make_finding("python-shell-exec", Some(rel_path), Some(call_line), Some(resolved.clone())));
        } else if resolved.starts_with("subprocess.") {
            findings.push(make_finding("python-subprocess", Some(rel_path), Some(call_line), Some(resolved.clone())));
        } else if (resolved == "__import__" || resolved == "importlib.import_module") && !python_first_arg_is_literal(args) {
            findings.push(make_finding("python-dynamic-import", Some(rel_path), Some(call_line), Some(resolved.clone())));
        } else if resolved == "pickle.load" || resolved == "pickle.loads" || (resolved == "yaml.load" && !args.contains("SafeLoader")) {
            findings.push(make_finding("python-unsafe-deserialization", Some(rel_path), Some(call_line), Some(resolved.clone())));
        }

        if !named_python
            && (resolved == "open"
                || resolved == "builtins.open"
                || resolved == "io.open"
                || resolved.ends_with(".read_text")
                || resolved.ends_with(".read_bytes"))
            && SENSITIVE_PATH_RE.is_match(args)
        {
            has_sensitive_read = true;
            sensitive_line.get_or_insert(call_line);
        }

        if python_is_network_sink(&resolved) && (named_python || resolved != "socket.socket") {
            has_network_sink = true;
            network_line.get_or_insert(call_line);
        } else if resolved == "socket.socket" {
            env_network_hint_line.get_or_insert(call_line);
        } else if let Some((var, method)) = raw_name.split_once('.')
            && let Some(ctor) = client_handles.get(var)
            && let Some(methods) = python_client_ctor_methods(ctor)
            && methods.contains(&method)
        {
            has_network_sink = true;
            network_line.get_or_insert(call_line);
        }

        if resolved == "os.dup2" {
            reverse_parts.insert("dup2");
            reverse_line.get_or_insert(call_line);
        } else if resolved == "socket.socket" || resolved == "socket.create_connection" {
            reverse_parts.insert("socket");
        } else if resolved.starts_with("subprocess.") || resolved == "os.system" || resolved == "os.popen" {
            reverse_parts.insert("subprocess");
        }
    }

    if reverse_parts.contains("dup2") && reverse_parts.contains("socket") && reverse_parts.contains("subprocess") {
        findings.push(make_finding("python-reverse-shell", Some(rel_path), reverse_line, Some("socket + dup2 + subprocess".to_owned())));
    }
    if has_sensitive_read && has_network_sink {
        findings.push(make_finding(
            "python-sensitive-exfil",
            Some(rel_path),
            sensitive_line.or(network_line),
            Some("sensitive read + network sink".to_owned()),
        ));
    } else if has_sensitive_read {
        findings.push(make_finding("python-sensitive-path-read", Some(rel_path), sensitive_line, Some("sensitive path read".to_owned())));
    }
    if has_env_dump && (has_network_sink || env_network_hint_line.is_some()) {
        findings.push(make_finding(
            "python-env-dump-exfil",
            Some(rel_path),
            env_line.or(network_line).or(env_network_hint_line),
            Some("environment dump + network sink".to_owned()),
        ));
    }
    findings
}

/// Strips `//` line comments and `/* ... */` block comments from JS/ESM while preserving newlines and UTF-8 strings.
fn strip_js_comments(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == b'\\' && i + 1 < bytes.len() {
                out.push('\\');
                i += 1;
                if let Some(next_ch) = text[i..].chars().next() {
                    out.push(next_ch);
                    i += next_ch.len_utf8();
                }
                continue;
            }
            if b == q {
                quote = None;
                out.push(b as char);
                i += 1;
                continue;
            }
            let ch = text[i..].chars().next().unwrap_or('\0');
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        if matches!(b, b'\'' | b'"' | b'`') {
            quote = Some(b);
            out.push(b as char);
            i += 1;
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                if bytes[i] == b'\n' {
                    out.push('\n');
                }
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        // Preserve multi-byte UTF-8 sequences faithfully by advancing one char at a time.
        let ch = text[i..].chars().next().unwrap_or('\0');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn scan_mjs(rel_path: &str, text: &str) -> Vec<SecurityFinding> {
    let code = strip_js_comments(text);
    let mut findings = Vec::new();
    if let Some(m) = MJS_DYNAMIC_EXEC_RE.find(&code) {
        findings.push(make_finding("mjs-dynamic-exec", Some(rel_path), Some(line_number(&code, m.start())), Some(m.as_str().to_owned())));
    }
    if let Some(m) = MJS_CHILD_PROCESS_RE.find(&code) {
        let severity = if MJS_SHELL_EXEC_RE.is_match(&code) { FindingSeverity::Critical } else { FindingSeverity::High };
        findings.push(make_finding_with_severity(
            "mjs-child-process",
            Some(rel_path),
            Some(line_number(&code, m.start())),
            Some(m.as_str().to_owned()),
            severity,
        ));
    }
    let network_match = MJS_NETWORK_SINK_RE.find(&code);
    if let Some(env_match) = MJS_PROCESS_ENV_RE.find(&code)
        && network_match.is_some()
    {
        findings.push(make_finding(
            "mjs-env-exfil",
            Some(rel_path),
            Some(line_number(&code, env_match.start())),
            Some("process.env + network sink".to_owned()),
        ));
    }
    if let Some(path_match) = SENSITIVE_PATH_RE.find(&code)
        && network_match.is_some()
    {
        findings.push(make_finding(
            "mjs-sensitive-exfil",
            Some(rel_path),
            Some(line_number(&code, path_match.start())),
            Some("sensitive path + network sink".to_owned()),
        ));
    }
    findings
}

fn split_shell_line(line: &str) -> (&str, Vec<(String, bool)>) {
    let bytes = line.as_bytes();
    let mut heredocs = Vec::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if in_single {
            in_single = b != b'\'';
        } else if in_double {
            if b == b'\\' {
                i += 1;
                if let Some(ch) = line[i..].chars().next() {
                    i += ch.len_utf8();
                }
                continue;
            }
            in_double = b != b'"';
        } else if b == b'\\' {
            i += 1;
            if let Some(ch) = line[i..].chars().next() {
                i += ch.len_utf8();
            }
            continue;
        } else if b == b'\'' {
            in_single = true;
        } else if b == b'"' {
            in_double = true;
        } else if b == b'#' && (i == 0 || matches!(bytes[i - 1], b' ' | b'\t' | b';' | b'&' | b'|' | b'(' | b')' | b'<' | b'>')) {
            return (&line[..i], heredocs);
        } else if b == b'<'
            && line[i..].starts_with("<<")
            && !line[i..].starts_with("<<<")
            && (i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_'))
            && let Some(cap) = HEREDOC_HEAD_RE.captures(&line[i..])
            && let Some(full) = cap.get(0)
            && full.start() == 0
        {
            let strip_tabs = &cap[1] == "-";
            let delimiter = cap[2].to_owned();
            heredocs.push((delimiter, strip_tabs));
            i += full.end();
            continue;
        }
        i += 1;
    }
    (line, heredocs)
}

/// Blanks out shell comments and heredoc bodies while preserving exact line counts.
fn shell_code_only(text: &str) -> String {
    let mut lines = Vec::new();
    let mut pending: Vec<(String, bool)> = Vec::new();
    for raw in text.split('\n') {
        if !pending.is_empty() {
            let (delim, strip_tabs) = &pending[0];
            let candidate = if *strip_tabs { raw.trim_start_matches('\t') } else { raw };
            if candidate == delim {
                pending.remove(0);
            }
            lines.push("");
            continue;
        }
        let (code, heredocs) = split_shell_line(raw);
        pending.extend(heredocs);
        lines.push(code);
    }
    lines.join("\n")
}

/// Detects generalized fork bomb shape: `fn(){ ...|...fn &` without regex backreferences (linear time, UTF-8 safe).
pub fn find_fork_bomb(text: &str) -> Option<(usize, String)> {
    let mut search_from = 0;
    while let Some(rel_paren) = text[search_from..].find("()") {
        let paren_pos = search_from + rel_paren;
        search_from = paren_pos + 2;
        // Walk backward on UTF-8 char boundaries for function name (1..=64 bytes of non-delimiter chars).
        let mut name_start = paren_pos;
        let mut too_long = false;
        for (idx, ch) in text[..paren_pos].char_indices().rev() {
            if ch.is_ascii_whitespace() || matches!(ch, '(' | ')' | '{' | '}' | ';' | '|' | '&') {
                break;
            }
            if paren_pos - idx > 64 {
                too_long = true;
                break;
            }
            name_start = idx;
        }
        if too_long {
            continue;
        }
        let fn_name = &text[name_start..paren_pos];
        if fn_name.is_empty() || fn_name.len() > 64 {
            continue;
        }
        // Expect optional whitespace then `{`.
        let after_paren = &text[paren_pos + 2..];
        let trimmed = after_paren.trim_start();
        if !trimmed.starts_with('{') {
            continue;
        }
        let body_start = text.len() - trimmed.len() + 1;
        let body_limit = text.floor_char_boundary((body_start + 2048).min(text.len()));
        let body_slice = &text[body_start..body_limit];
        let body_end = body_slice.find('}').unwrap_or(body_slice.len());
        let body = &body_slice[..body_end];
        if let Some(pipe_pos) = body.find('|') {
            let after_pipe = body[pipe_pos + 1..].trim_start();
            if let Some(amp_pos) = after_pipe.find('&') {
                let target = after_pipe[..amp_pos].trim();
                if target.len() <= 64 + fn_name.len() && target.ends_with(fn_name) {
                    let match_end = body_start + pipe_pos + 1 + (body[pipe_pos + 1..].len() - after_pipe.len()) + amp_pos + 1;
                    let safe_end = text.floor_char_boundary(match_end.min(text.len()));
                    return Some((name_start, text[name_start..safe_end].to_owned()));
                }
            }
        }
    }
    None
}

fn pipe_target_launches_shell(after_pipe: &str) -> bool {
    let tail = after_pipe.split(['\n', ';', '|', '&']).next().unwrap_or("").trim();
    let mut iter = tail.split_whitespace().peekable();
    while let Some(tok) = iter.next() {
        let base = posix_file_name(tok);
        if SHELL_NAMES.contains(&base) {
            return true;
        }
        if matches!(base, "sudo" | "env" | "command" | "exec") {
            while let Some(&next) = iter.peek() {
                if next == "--" {
                    iter.next();
                    break;
                }
                if next.starts_with('-') || next.contains('=') {
                    let consumed = iter.next().unwrap_or("");
                    if base == "sudo" && matches!(consumed, "-u" | "-g" | "-h" | "-p" | "-C" | "-D" | "-r" | "-t" | "-T" | "-U" | "-a" | "-c") {
                        iter.next();
                    }
                    continue;
                }
                break;
            }
            continue;
        }
        return false;
    }
    false
}

fn env_is_bare_dump(after_env: &str) -> bool {
    let segment = after_env.split(['\n', ';', '|', '&', ')']).next().unwrap_or("").trim();
    for tok in segment.split_whitespace() {
        if tok.starts_with('-') || tok.contains('=') || tok.starts_with('>') || tok.starts_with('<') {
            continue;
        }
        return false;
    }
    true
}

fn scan_shell(rel_path: &str, text: &str) -> Vec<SecurityFinding> {
    let mut findings = Vec::new();
    let is_shell = is_shell_path(rel_path, text);
    let code = shell_code_only(text);

    if let Some(m) = SHELL_REVERSE_RE.find(text) {
        let mut finding = make_finding("shell-reverse-shell", Some(rel_path), Some(line_number(text, m.start())), Some(m.as_str().to_owned()));
        if !is_shell && !SHELL_REVERSE_RE.is_match(&code) {
            finding.severity = FindingSeverity::High;
        }
        findings.push(finding);
    }
    if let Some(m) = SHELL_REVERSE_HEURISTIC_RE.find(text) {
        findings.push(make_finding("shell-reverse-shell-heuristic", Some(rel_path), Some(line_number(text, m.start())), Some(m.as_str().to_owned())));
    }
    if let Some(m) = SHELL_SENSITIVE_FILES_RE.find(text)
        && SHELL_TRANSFER_RE.is_match(text)
    {
        let mut finding = make_finding("shell-sensitive-exfil", Some(rel_path), Some(line_number(text, m.start())), Some("/etc".to_owned()));
        if !is_shell && !(SHELL_SENSITIVE_FILES_RE.is_match(&code) && SHELL_TRANSFER_RE.is_match(&code)) {
            finding.severity = FindingSeverity::High;
        }
        findings.push(finding);
    }
    for m in SHELL_DOWNLOAD_PIPE_RE.find_iter(&code) {
        if pipe_target_launches_shell(&code[m.end()..]) {
            findings.push(make_finding("shell-curl-pipe-shell", Some(rel_path), Some(line_number(&code, m.start())), Some(m.as_str().to_owned())));
            break;
        }
    }
    if let Some(m) = DESTRUCTIVE_RM_RE.find(text) {
        findings.push(make_finding("shell-destructive-command", Some(rel_path), Some(line_number(text, m.start())), Some(m.as_str().to_owned())));
    } else if let Some((offset, ev)) = find_fork_bomb(text) {
        findings.push(make_finding("shell-destructive-command", Some(rel_path), Some(line_number(text, offset)), Some(ev)));
    } else if let Some(m) = DESTRUCTIVE_DD_RE.find(text) {
        findings.push(make_finding("shell-destructive-command", Some(rel_path), Some(line_number(text, m.start())), Some(m.as_str().to_owned())));
    }

    for cap in SHELL_ENV_DUMP_RE.captures_iter(&code) {
        let Some(cmd) = cap.name("cmd") else { continue };
        let cmd_str = cmd.as_str();
        if cmd_str != "printenv" && !cmd_str.starts_with("export") && !env_is_bare_dump(&code[cmd.end()..]) {
            continue;
        }
        findings.push(make_finding("shell-env-dump", Some(rel_path), Some(line_number(&code, cmd.start())), Some(cmd_str.to_owned())));
        break;
    }

    // Downgrade uncorroborated prose criticals in Markdown/docs so doc mentions don't falsely hard-block.
    if !is_shell && posix_suffix_lower(rel_path) == ".md" {
        for finding in &mut findings {
            if finding.severity == FindingSeverity::Critical && !in_fenced_shell_block(text, finding.line.unwrap_or(1)) {
                finding.severity = FindingSeverity::High;
            }
        }
    }

    findings
}

fn in_fenced_shell_block(markdown: &str, target_line: usize) -> bool {
    let mut in_shell = false;
    let mut in_fence = false;
    for (idx, line) in markdown.lines().enumerate() {
        let line_no = idx + 1;
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            if in_fence {
                in_fence = false;
                in_shell = false;
            } else {
                in_fence = true;
                let lang = trimmed.trim_start_matches(['`', '~']).split_whitespace().next().unwrap_or("").to_ascii_lowercase();
                in_shell = matches!(lang.as_str(), "sh" | "bash" | "zsh" | "shell");
            }
            continue;
        }
        if line_no == target_line {
            return in_shell;
        }
    }
    false
}

fn http_host(raw_url: &str) -> Option<String> {
    let parsed = url::Url::parse(raw_url).ok()?;
    let host = parsed.host_str()?;
    Some(host.trim_matches(['[', ']']).to_ascii_lowercase())
}

fn is_outbound_url(raw: &str) -> bool {
    let lower = raw.to_ascii_lowercase();
    (lower.starts_with("http://") || lower.starts_with("https://")) && http_host(raw).is_some_and(|h| !LOCAL_HTTP_HOSTS.contains(&h.as_str()))
}

fn is_local_or_private_host(host: &str) -> bool {
    if LOCAL_HTTP_HOSTS.contains(&host) || host.starts_with("10.") || host.starts_with("192.168.") {
        return true;
    }
    if let Some(rest) = host.strip_prefix("172.")
        && let Some((octet, _)) = rest.split_once('.')
        && let Ok(n) = octet.parse::<u8>()
    {
        return (16..=31).contains(&n);
    }
    false
}

fn scan_network_and_resource(rel_path: &str, text: &str) -> Vec<SecurityFinding> {
    let mut findings = Vec::new();
    if let Some(m) = CLOUD_METADATA_RE.find(text) {
        findings.push(make_finding("network-cloud-metadata", Some(rel_path), Some(line_number(text, m.start())), Some(m.as_str().to_owned())));
    }
    if let Some((offset, ev)) = find_fork_bomb(text) {
        findings.push(make_finding("resource-fork-bomb", Some(rel_path), Some(line_number(text, offset)), Some(ev)));
    }
    if let Some(cap) = EXTERNAL_HTTP_RE.captures(text)
        && let Some(full) = cap.get(0)
    {
        let matched = full.as_str();
        let host = http_host(matched).unwrap_or_else(|| cap.get(1).map_or_else(String::new, |h| h.as_str().trim_matches(['[', ']']).to_ascii_lowercase()));
        let rule_id = if is_local_or_private_host(&host) { "network-local-http" } else { "network-cleartext-http" };
        let evidence = if let Some((_, rhs)) = matched.rsplit_once('@') { format!("http://{rhs}") } else { matched.to_owned() };
        findings.push(make_finding(rule_id, Some(rel_path), Some(line_number(text, full.start())), Some(evidence)));
    }
    findings
}
