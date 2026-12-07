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
static PY_IMPORT_LINE_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)(?:^|[;:])[ \t]*import[ \t]+([^\r\n;#]+)").expect("regex"));
static PY_FROM_IMPORT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)(?:^|[;:])[ \t]*from[ \t]+([A-Za-z_][\w.]*)[ \t]+import[ \t]+(?:\(([^)]*)\)|([^\r\n;#]+))").expect("regex"));
static PY_ASSIGN_DYN_IMPORT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)(?:^|[;:])[ \t]*([A-Za-z_]\w*)[ \t]*=[ \t]*([A-Za-z_][\w.]*)[ \t]*\(").expect("regex"));
static PY_CHAINED_ATTR_CALL_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*\.\s*([A-Za-z_][\w.]*)\s*\(").expect("regex"));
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
        t.starts_with("import ")
            || t.starts_with("from ")
            || t.starts_with("def ")
            || t.contains("subprocess.")
            || t.contains("os.system(")
            || t.contains("__import__(")
            || t.contains("importlib.import_module(")
    })
}

fn collect_python_aliases(text: &str) -> HashMap<String, String> {
    let unfolded = text.replace("\\\r\n", " ").replace("\\\n", " ");
    let mut aliases = HashMap::new();
    for cap in PY_IMPORT_LINE_RE.captures_iter(&unfolded) {
        for item in cap[1].split(',') {
            let tokens: Vec<&str> = item.split_whitespace().collect();
            match tokens.as_slice() {
                [module] if !module.is_empty() => {
                    aliases.insert((*module).to_owned(), (*module).to_owned());
                }
                [module, "as", alias] if !module.is_empty() && !alias.is_empty() => {
                    aliases.insert((*alias).to_owned(), (*module).to_owned());
                }
                _ => {}
            }
        }
    }
    for cap in PY_FROM_IMPORT_RE.captures_iter(&unfolded) {
        let module = &cap[1];
        let body = cap.get(2).or_else(|| cap.get(3)).map(|m| m.as_str()).unwrap_or("");
        for item in body.split(',') {
            let cleaned = item.trim().trim_matches(|c| c == '(' || c == ')');
            let tokens: Vec<&str> = cleaned.split_whitespace().collect();
            match tokens.as_slice() {
                [orig] if !orig.is_empty() && *orig != "*" => {
                    aliases.insert((*orig).to_owned(), format!("{module}.{orig}"));
                }
                [orig, "as", alias] if !orig.is_empty() && *orig != "*" && !alias.is_empty() => {
                    aliases.insert((*alias).to_owned(), format!("{module}.{orig}"));
                }
                _ => {}
            }
        }
    }
    for cap in PY_ASSIGN_DYN_IMPORT_RE.captures_iter(&unfolded) {
        let Some(full) = cap.get(0) else { continue };
        let resolved = resolve_python_name(&cap[2], &aliases);
        if matches!(resolved.as_str(), "__import__" | "builtins.__import__" | "importlib.import_module") {
            let args = extract_call_args(&unfolded, full.end() - 1);
            if let Some(mod_name) = python_first_arg_literal_value(args) {
                aliases.insert(cap[1].to_owned(), mod_name.to_owned());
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
    python_first_arg_literal_value(args).is_some()
}

fn python_first_arg_literal_value(args: &str) -> Option<&str> {
    let mut trimmed = args.trim_start();
    if let Some(after_kw) = trimmed.strip_prefix("name")
        && let Some(after_eq) = after_kw.trim_start().strip_prefix('=')
        && !after_eq.starts_with('=')
    {
        trimmed = after_eq.trim_start();
    }
    let quote = trimmed.as_bytes().first().copied().filter(|&b| b == b'\'' || b == b'"')?;
    let rest = &trimmed[1..];
    let end = rest.as_bytes().iter().position(|&b| b == quote)?;
    let inner = &rest[..end];
    let trailing = rest[end + 1..].trim_start();
    if !trailing.is_empty() && !trailing.starts_with(',') {
        return None;
    }
    if inner.is_empty() || !inner.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.') {
        return None;
    }
    Some(inner)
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum PyQuote {
    Single,
    Double,
    TripleSingle,
    TripleDouble,
}

/// Strips `#` comments from Python source while tracking single-line and multiline (`'''`/`"""`)
/// string literals across line boundaries and preserving exact line numbers.
fn strip_python_comments(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0usize;
    let mut quote: Option<PyQuote> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == b'\\' && i + 1 < bytes.len() {
                if bytes[i + 1] == b'\r' && bytes.get(i + 2) == Some(&b'\n') {
                    out.push_str("\\\r\n");
                    i += 3;
                    continue;
                }
                out.push('\\');
                i += 1;
                if let Some(next_ch) = text[i..].chars().next() {
                    out.push(next_ch);
                    i += next_ch.len_utf8();
                }
                continue;
            }
            match q {
                PyQuote::TripleSingle if bytes[i..].starts_with(b"'''") => {
                    out.push_str("'''");
                    quote = None;
                    i += 3;
                    continue;
                }
                PyQuote::TripleDouble if bytes[i..].starts_with(b"\"\"\"") => {
                    out.push_str("\"\"\"");
                    quote = None;
                    i += 3;
                    continue;
                }
                PyQuote::Single if b == b'\'' => {
                    out.push('\'');
                    quote = None;
                    i += 1;
                    continue;
                }
                PyQuote::Double if b == b'"' => {
                    out.push('"');
                    quote = None;
                    i += 1;
                    continue;
                }
                PyQuote::Single | PyQuote::Double if b == b'\n' => {
                    quote = None;
                    out.push('\n');
                    i += 1;
                    continue;
                }
                PyQuote::Single | PyQuote::Double | PyQuote::TripleSingle | PyQuote::TripleDouble => {}
            }
            let ch = text[i..].chars().next().unwrap_or('\0');
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        if bytes[i..].starts_with(b"'''") {
            out.push_str("'''");
            quote = Some(PyQuote::TripleSingle);
            i += 3;
            continue;
        }
        if bytes[i..].starts_with(b"\"\"\"") {
            out.push_str("\"\"\"");
            quote = Some(PyQuote::TripleDouble);
            i += 3;
            continue;
        }
        if b == b'\'' {
            out.push('\'');
            quote = Some(PyQuote::Single);
            i += 1;
            continue;
        }
        if b == b'"' {
            out.push('"');
            quote = Some(PyQuote::Double);
            i += 1;
            continue;
        }
        if b == b'#' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        let ch = text[i..].chars().next().unwrap_or('\0');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

struct PyScanState<'a> {
    rel_path: &'a str,
    named_python: bool,
    client_handles: HashMap<String, String>,
    findings: Vec<SecurityFinding>,
    has_sensitive_read: bool,
    sensitive_line: Option<usize>,
    has_env_dump: bool,
    env_line: Option<usize>,
    has_network_sink: bool,
    network_line: Option<usize>,
    env_network_hint_line: Option<usize>,
    reverse_parts: HashSet<&'static str>,
    reverse_line: Option<usize>,
}

impl<'a> PyScanState<'a> {
    fn new(rel_path: &'a str, named_python: bool, client_handles: HashMap<String, String>) -> Self {
        Self {
            rel_path,
            named_python,
            client_handles,
            findings: Vec::new(),
            has_sensitive_read: false,
            sensitive_line: None,
            has_env_dump: false,
            env_line: None,
            has_network_sink: false,
            network_line: None,
            env_network_hint_line: None,
            reverse_parts: HashSet::new(),
            reverse_line: None,
        }
    }

    fn classify_call(&mut self, raw_name: &str, resolved: &str, args: &str, call_line: usize) {
        let rel_path = self.rel_path;
        if matches!(resolved, "eval" | "exec" | "builtins.eval" | "builtins.exec")
            || (matches!(resolved, "compile" | "builtins.compile") && python_compile_is_exec(args))
        {
            self.findings.push(make_finding("python-dynamic-exec", Some(rel_path), Some(call_line), Some(resolved.to_owned())));
        } else if resolved == "os.system" || resolved == "os.popen" || (resolved.starts_with("subprocess.") && python_call_shell_may_be_true(args)) {
            self.findings.push(make_finding("python-shell-exec", Some(rel_path), Some(call_line), Some(resolved.to_owned())));
        } else if resolved.starts_with("subprocess.") {
            self.findings.push(make_finding("python-subprocess", Some(rel_path), Some(call_line), Some(resolved.to_owned())));
        } else if matches!(resolved, "__import__" | "builtins.__import__" | "importlib.import_module") && !python_first_arg_is_literal(args) {
            self.findings.push(make_finding("python-dynamic-import", Some(rel_path), Some(call_line), Some(resolved.to_owned())));
        } else if resolved == "pickle.load" || resolved == "pickle.loads" || (resolved == "yaml.load" && !args.contains("SafeLoader")) {
            self.findings.push(make_finding("python-unsafe-deserialization", Some(rel_path), Some(call_line), Some(resolved.to_owned())));
        }

        if !self.named_python
            && (resolved == "open"
                || resolved == "builtins.open"
                || resolved == "io.open"
                || resolved.ends_with(".read_text")
                || resolved.ends_with(".read_bytes"))
            && SENSITIVE_PATH_RE.is_match(args)
        {
            self.has_sensitive_read = true;
            self.sensitive_line.get_or_insert(call_line);
        }

        if python_is_network_sink(resolved) && (self.named_python || resolved != "socket.socket") {
            self.has_network_sink = true;
            self.network_line.get_or_insert(call_line);
        } else if resolved == "socket.socket" {
            self.env_network_hint_line.get_or_insert(call_line);
        } else if let Some((var, method)) = raw_name.split_once('.')
            && let Some(ctor) = self.client_handles.get(var)
            && let Some(methods) = python_client_ctor_methods(ctor)
            && methods.contains(&method)
        {
            self.has_network_sink = true;
            self.network_line.get_or_insert(call_line);
        }

        if resolved == "os.dup2" {
            self.reverse_parts.insert("dup2");
            self.reverse_line.get_or_insert(call_line);
        } else if resolved == "socket.socket" || resolved == "socket.create_connection" {
            self.reverse_parts.insert("socket");
        } else if resolved.starts_with("subprocess.") || resolved == "os.system" || resolved == "os.popen" {
            self.reverse_parts.insert("subprocess");
        }
    }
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

    let mut state = PyScanState::new(rel_path, named_python, client_handles);

    if named_python && let Some(m) = SENSITIVE_PATH_RE.find(&code) {
        state.has_sensitive_read = true;
        state.sensitive_line = Some(line_number(&code, m.start()));
    }
    for m in URL_RE.find_iter(&code) {
        if is_outbound_url(m.as_str()) {
            state.env_network_hint_line.get_or_insert_with(|| line_number(&code, m.start()));
            if named_python {
                state.has_network_sink = true;
                state.network_line.get_or_insert_with(|| line_number(&code, m.start()));
            }
        }
    }
    for m in PY_OS_ENVIRON_RE.find_iter(&code) {
        let resolved = resolve_python_name(m.as_str(), &aliases);
        if resolved == "os.environ" || resolved == "os.environ.copy" || resolved == "os.environ.items" {
            state.has_env_dump = true;
            state.env_line.get_or_insert_with(|| line_number(&code, m.start()));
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

        state.classify_call(raw_name, &resolved, args, call_line);

        // Resolve chained dynamic imports like `__import__('os').system('id')` or `importlib.import_module('subprocess').run(...)`.
        if matches!(resolved.as_str(), "__import__" | "builtins.__import__" | "importlib.import_module")
            && let Some(mod_name) = python_first_arg_literal_value(args)
        {
            let close_paren = open_paren + 1 + args.len();
            if code.as_bytes().get(close_paren) == Some(&b')') {
                let after = &code[close_paren + 1..];
                if let Some(chain_cap) = PY_CHAINED_ATTR_CALL_RE.captures(after)
                    && let Some(attr_m) = chain_cap.get(1)
                    && let Some(chain_full) = chain_cap.get(0)
                {
                    let chained_resolved = format!("{mod_name}.{}", attr_m.as_str());
                    let chain_open_paren = close_paren + 1 + chain_full.end() - 1;
                    let chain_args = extract_call_args(&code, chain_open_paren);
                    state.classify_call(attr_m.as_str(), &chained_resolved, chain_args, call_line);
                } else if mod_name == "os" && after.trim_start().starts_with(".environ") {
                    state.has_env_dump = true;
                    state.env_line.get_or_insert(call_line);
                }
            }
        }
    }

    if state.reverse_parts.contains("dup2") && state.reverse_parts.contains("socket") && state.reverse_parts.contains("subprocess") {
        state.findings.push(make_finding("python-reverse-shell", Some(rel_path), state.reverse_line, Some("socket + dup2 + subprocess".to_owned())));
    }
    if state.has_sensitive_read && state.has_network_sink {
        state.findings.push(make_finding(
            "python-sensitive-exfil",
            Some(rel_path),
            state.sensitive_line.or(state.network_line),
            Some("sensitive read + network sink".to_owned()),
        ));
    } else if state.has_sensitive_read {
        state.findings.push(make_finding("python-sensitive-path-read", Some(rel_path), state.sensitive_line, Some("sensitive path read".to_owned())));
    }
    if state.has_env_dump && (state.has_network_sink || state.env_network_hint_line.is_some()) {
        state.findings.push(make_finding(
            "python-env-dump-exfil",
            Some(rel_path),
            state.env_line.or(state.network_line).or(state.env_network_hint_line),
            Some("environment dump + network sink".to_owned()),
        ));
    }
    state.findings
}

// WHY: Bounds nested template interpolation (`${...}`) stack depth against crafted deeply nested inputs.
const MAX_JS_TEMPLATE_DEPTH: usize = 64;
// WHY: Bounds parenthesized control-flow lookback (`if (...) /re/`) stack depth.
const MAX_JS_PAREN_DEPTH: usize = 256;

#[derive(Clone, Copy, PartialEq, Eq)]
enum JsLexMode {
    Code,
    SingleQuote,
    DoubleQuote,
    TemplateText,
}

fn js_keyword_allows_regex(ident: &str) -> bool {
    matches!(
        ident,
        "return" | "case" | "throw" | "in" | "instanceof" | "typeof" | "void" | "delete" | "new" | "of" | "yield" | "await" | "do" | "else" | "default"
    )
}

/// Checks whether a `/` appearing at the start of a new line (ASI position) forms a single-line
/// JS regex literal terminated by `/` + optional flags + valid post-regex punctuation/comment/EOL.
/// Distinguishes ASI regexes (`const a = 1\n/[/*]/\neval('1')`) from multiline division (`10\n/ 2 /* c */`).
fn looks_like_asi_regex(slice: &str) -> bool {
    let bytes = slice.as_bytes();
    if bytes.len() < 3 || bytes[0] != b'/' || matches!(bytes[1], b'/' | b'*' | b'\n' | b'\r') {
        return false;
    }
    let mut j = 1usize;
    let mut in_class = false;
    while j < bytes.len() {
        let rb = bytes[j];
        if rb == b'\\' && j + 1 < bytes.len() && !matches!(bytes[j + 1], b'\n' | b'\r') {
            j += 1;
            if let Some(ch) = slice[j..].chars().next() {
                j += ch.len_utf8();
            }
            continue;
        }
        if matches!(rb, b'\n' | b'\r') {
            return false;
        }
        if rb == b'[' && !in_class {
            in_class = true;
            j += 1;
            continue;
        }
        if rb == b']' && in_class {
            in_class = false;
            j += 1;
            continue;
        }
        if rb == b'/' && !in_class {
            let mut k = j + 1;
            while k < bytes.len() && bytes[k].is_ascii_alphabetic() {
                k += 1;
            }
            if k >= bytes.len() || matches!(bytes[k], b'\n' | b'\r' | b';' | b',' | b'.' | b')' | b']' | b'}' | b':' | b'?') {
                return true;
            }
            while k < bytes.len() && matches!(bytes[k], b' ' | b'\t') {
                k += 1;
            }
            if k >= bytes.len() || matches!(bytes[k], b'\n' | b'\r' | b';' | b',' | b'.' | b')' | b']' | b'}' | b':' | b'?') {
                return true;
            }
            return bytes[k..].starts_with(b"//")
                || bytes[k..].starts_with(b"/*")
                || bytes[k..].starts_with(b"&&")
                || bytes[k..].starts_with(b"||")
                || bytes[k..].starts_with(b"==")
                || bytes[k..].starts_with(b"!=");
        }
        let ch = slice[j..].chars().next().unwrap_or('\0');
        j += ch.len_utf8();
    }
    false
}

/// Strips `//` line comments and `/* ... */` block comments from JS/ESM while preserving newlines,
/// UTF-8 strings, regex literals (`/…/` with `[…]` character classes), and nested template literal
/// `${ … }` expressions. Fails closed on unclosed `/*` or excessive nesting depth by preserving
/// remaining source text instead of swallowing code.
fn strip_js_comments(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0usize;
    let mut mode = JsLexMode::Code;
    let mut template_braces: Vec<usize> = Vec::new();
    let mut paren_regex_after: Vec<bool> = Vec::new();
    let mut regex_allowed = true;
    let mut saw_newline = true;
    let mut last_ident = String::new();
    let mut no_block_comment_close = false;

    while i < bytes.len() {
        let b = bytes[i];
        match mode {
            JsLexMode::SingleQuote | JsLexMode::DoubleQuote => {
                let close = if mode == JsLexMode::SingleQuote { b'\'' } else { b'"' };
                if b == b'\\' && i + 1 < bytes.len() {
                    if bytes[i + 1] == b'\r' && bytes.get(i + 2) == Some(&b'\n') {
                        out.push_str("\\\r\n");
                        i += 3;
                        continue;
                    }
                    out.push('\\');
                    i += 1;
                    if let Some(next_ch) = text[i..].chars().next() {
                        out.push(next_ch);
                        i += next_ch.len_utf8();
                    }
                    continue;
                }
                if b == close || b == b'\n' {
                    mode = JsLexMode::Code;
                    regex_allowed = b == b'\n';
                    saw_newline = b == b'\n';
                    last_ident.clear();
                    out.push(b as char);
                    i += 1;
                    continue;
                }
                let ch = text[i..].chars().next().unwrap_or('\0');
                out.push(ch);
                i += ch.len_utf8();
            }
            JsLexMode::TemplateText => {
                if b == b'\\' && i + 1 < bytes.len() {
                    if bytes[i + 1] == b'\r' && bytes.get(i + 2) == Some(&b'\n') {
                        out.push_str("\\\r\n");
                        i += 3;
                        continue;
                    }
                    out.push('\\');
                    i += 1;
                    if let Some(next_ch) = text[i..].chars().next() {
                        out.push(next_ch);
                        i += next_ch.len_utf8();
                    }
                    continue;
                }
                if b == b'`' {
                    mode = JsLexMode::Code;
                    regex_allowed = false;
                    saw_newline = false;
                    last_ident.clear();
                    out.push('`');
                    i += 1;
                    continue;
                }
                if b == b'$' && i + 1 < bytes.len() && bytes[i + 1] == b'{' {
                    if template_braces.len() >= MAX_JS_TEMPLATE_DEPTH {
                        // Fail-closed: stop stripping comments if template nesting exceeds bound.
                        out.push_str(&text[i..]);
                        return out;
                    }
                    template_braces.push(0);
                    mode = JsLexMode::Code;
                    regex_allowed = true;
                    saw_newline = false;
                    last_ident.clear();
                    out.push_str("${");
                    i += 2;
                    continue;
                }
                let ch = text[i..].chars().next().unwrap_or('\0');
                out.push(ch);
                i += ch.len_utf8();
            }
            JsLexMode::Code => {
                if b.is_ascii_whitespace() {
                    if matches!(b, b'\n' | b'\r') {
                        saw_newline = true;
                    }
                    out.push(b as char);
                    i += 1;
                    continue;
                }
                if b == b'\'' {
                    mode = JsLexMode::SingleQuote;
                    saw_newline = false;
                    last_ident.clear();
                    out.push('\'');
                    i += 1;
                    continue;
                }
                if b == b'"' {
                    mode = JsLexMode::DoubleQuote;
                    saw_newline = false;
                    last_ident.clear();
                    out.push('"');
                    i += 1;
                    continue;
                }
                if b == b'`' {
                    mode = JsLexMode::TemplateText;
                    saw_newline = false;
                    last_ident.clear();
                    out.push('`');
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
                    if !no_block_comment_close {
                        if let Some(rel_end) = text[i + 2..].find("*/") {
                            for &cb in &bytes[i + 2..i + 2 + rel_end] {
                                if cb == b'\n' {
                                    out.push('\n');
                                    saw_newline = true;
                                } else if cb == b'\r' {
                                    saw_newline = true;
                                }
                            }
                            i = i + 2 + rel_end + 2;
                            continue;
                        }
                        no_block_comment_close = true;
                    }
                    // Fail-closed: an unclosed `/*` is never allowed to swallow the rest of the file.
                    saw_newline = false;
                    out.push_str("/*");
                    i += 2;
                    continue;
                }
                if b == b'/' {
                    let is_regex = regex_allowed || (saw_newline && looks_like_asi_regex(&text[i..]));
                    saw_newline = false;
                    out.push('/');
                    i += 1;
                    if is_regex {
                        let mut in_class = false;
                        while i < bytes.len() {
                            let rb = bytes[i];
                            if rb == b'\\' && i + 1 < bytes.len() && !matches!(bytes[i + 1], b'\n' | b'\r') {
                                out.push('\\');
                                i += 1;
                                if let Some(next_ch) = text[i..].chars().next() {
                                    out.push(next_ch);
                                    i += next_ch.len_utf8();
                                }
                                continue;
                            }
                            if matches!(rb, b'\n' | b'\r') {
                                break;
                            }
                            if rb == b'[' && !in_class {
                                in_class = true;
                            } else if rb == b']' && in_class {
                                in_class = false;
                            } else if rb == b'/' && !in_class {
                                out.push('/');
                                i += 1;
                                break;
                            }
                            let ch = text[i..].chars().next().unwrap_or('\0');
                            out.push(ch);
                            i += ch.len_utf8();
                        }
                        regex_allowed = false;
                    } else {
                        regex_allowed = true;
                    }
                    last_ident.clear();
                    continue;
                }
                saw_newline = false;
                if b == b'{' {
                    if let Some(depth) = template_braces.last_mut() {
                        *depth += 1;
                    }
                    regex_allowed = true;
                    last_ident.clear();
                    out.push('{');
                    i += 1;
                    continue;
                }
                if b == b'}' {
                    last_ident.clear();
                    out.push('}');
                    i += 1;
                    if template_braces.last() == Some(&0) {
                        template_braces.pop();
                        mode = JsLexMode::TemplateText;
                    } else {
                        if let Some(depth) = template_braces.last_mut() {
                            *depth -= 1;
                        }
                        regex_allowed = true;
                    }
                    continue;
                }
                if b == b'(' {
                    let allow_after = matches!(last_ident.as_str(), "if" | "while" | "for" | "with");
                    if paren_regex_after.len() < MAX_JS_PAREN_DEPTH {
                        paren_regex_after.push(allow_after);
                    }
                    regex_allowed = true;
                    last_ident.clear();
                    out.push('(');
                    i += 1;
                    continue;
                }
                if b == b')' {
                    regex_allowed = paren_regex_after.pop().unwrap_or(false);
                    last_ident.clear();
                    out.push(')');
                    i += 1;
                    continue;
                }
                if b == b'[' {
                    regex_allowed = true;
                    last_ident.clear();
                    out.push('[');
                    i += 1;
                    continue;
                }
                if b == b']' {
                    regex_allowed = false;
                    last_ident.clear();
                    out.push(']');
                    i += 1;
                    continue;
                }
                if (b == b'+' || b == b'-') && i + 1 < bytes.len() && bytes[i + 1] == b {
                    out.push(b as char);
                    out.push(b as char);
                    i += 2;
                    regex_allowed = false;
                    last_ident.clear();
                    continue;
                }
                if matches!(b, b',' | b';' | b':' | b'?' | b'=' | b'!' | b'&' | b'|' | b'^' | b'~' | b'+' | b'-' | b'*' | b'%' | b'<' | b'>') {
                    regex_allowed = true;
                    last_ident.clear();
                    out.push(b as char);
                    i += 1;
                    continue;
                }
                if b == b'.' {
                    regex_allowed = false;
                    last_ident.clear();
                    out.push('.');
                    i += 1;
                    continue;
                }
                if b.is_ascii_alphabetic() || b == b'_' || b == b'$' {
                    let start = i;
                    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'$') {
                        i += 1;
                    }
                    let ident = &text[start..i];
                    out.push_str(ident);
                    regex_allowed = js_keyword_allows_regex(ident);
                    last_ident.clear();
                    last_ident.push_str(ident);
                    continue;
                }
                let ch = text[i..].chars().next().unwrap_or('\0');
                out.push(ch);
                i += ch.len_utf8();
                regex_allowed = false;
                last_ident.clear();
            }
        }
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
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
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

struct FencedShellBlock {
    /// 1-based line number in the source Markdown where `body` begins.
    start_line: usize,
    body: String,
}

fn strip_blockquote_prefix(mut line: &str, max_depth: Option<usize>) -> (usize, &str) {
    let mut depth = 0usize;
    while max_depth.is_none_or(|limit| depth < limit) {
        let spaces = line.bytes().take_while(|&b| b == b' ').count();
        if spaces <= 3
            && let Some(after_gt) = line[spaces..].strip_prefix('>')
        {
            depth += 1;
            line = after_gt.strip_prefix(' ').unwrap_or(after_gt);
            continue;
        }
        break;
    }
    (depth, line)
}

fn parse_fence_lang(info: &str) -> String {
    let trimmed = info.trim_start();
    let body = trimmed.strip_prefix('{').unwrap_or(trimmed).trim_start();
    let token = body.split(|c: char| c.is_ascii_whitespace() || matches!(c, ',' | '{' | '}')).next().unwrap_or("");
    token.trim_start_matches('.').to_ascii_lowercase()
}

struct OpenFence<'a> {
    fence_byte: u8,
    fence_len: usize,
    bq_depth: usize,
    is_shell: bool,
    start_line: usize,
    body_lines: Vec<&'a str>,
}

/// Extracts fenced shell code blocks (`sh`, `bash`, `zsh`, `shell`, `console`) following CommonMark §4.5:
/// matching fence character (`` ` `` vs `~`), closing length `>=` opening length, closing line
/// containing only optional trailing spaces/tabs, container-nested fences (lists/blockquotes),
/// and unclosed fences extending to EOF.
fn extract_fenced_shell_blocks(markdown: &str) -> Vec<FencedShellBlock> {
    let mut blocks = Vec::new();
    let mut open: Option<OpenFence<'_>> = None;

    for (idx, raw_line) in markdown.split('\n').enumerate() {
        let line_no = idx + 1;
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);

        if let Some(ref mut fence) = open {
            let (_, after_bq) = strip_blockquote_prefix(line, Some(fence.bq_depth));
            let rest = after_bq.trim_start_matches(' ');
            let run = rest.bytes().take_while(|&b| b == fence.fence_byte).count();
            if run >= fence.fence_len && rest[run..].bytes().all(|b| b == b' ' || b == b'\t') {
                if fence.is_shell {
                    blocks.push(FencedShellBlock { start_line: fence.start_line, body: fence.body_lines.join("\n") });
                }
                open = None;
                continue;
            }
            if fence.is_shell {
                fence.body_lines.push(after_bq);
            }
            continue;
        }

        let (bq_depth, after_bq) = strip_blockquote_prefix(line, None);
        let rest = after_bq.trim_start_matches(' ');
        let fence_byte = match rest.as_bytes().first().copied() {
            Some(b'`') if rest.starts_with("```") => Some(b'`'),
            Some(b'~') if rest.starts_with("~~~") => Some(b'~'),
            _ => None,
        };
        if let Some(fb) = fence_byte {
            let run = rest.bytes().take_while(|&b| b == fb).count();
            let info = &rest[run..];
            // CommonMark §4.5: backtick info strings cannot contain backticks (excludes inline ```code```).
            if fb == b'`' && info.contains('`') {
                continue;
            }
            let lang = parse_fence_lang(info);
            let is_shell = matches!(lang.as_str(), "sh" | "bash" | "zsh" | "shell" | "console");
            open = Some(OpenFence { fence_byte: fb, fence_len: run, bq_depth, is_shell, start_line: line_no + 1, body_lines: Vec::new() });
        }
    }

    if let Some(fence) = open
        && fence.is_shell
    {
        blocks.push(FencedShellBlock { start_line: fence.start_line, body: fence.body_lines.join("\n") });
    }
    blocks
}

fn scan_markdown_shell(rel_path: &str, text: &str) -> Vec<SecurityFinding> {
    let mut findings = Vec::new();
    let block_codes: Vec<(usize, String)> = extract_fenced_shell_blocks(text).into_iter().map(|b| (b.start_line, shell_code_only(&b.body))).collect();

    // 1. Reverse shell: scan every match inside every fenced shell block's executable code before prose fallback.
    let mut found_fenced_reverse = false;
    for (start_line, code) in &block_codes {
        for m in SHELL_REVERSE_RE.find_iter(code) {
            let line = start_line + line_number(code, m.start()) - 1;
            findings.push(make_finding("shell-reverse-shell", Some(rel_path), Some(line), Some(m.as_str().to_owned())));
            found_fenced_reverse = true;
        }
    }
    if !found_fenced_reverse && let Some(m) = SHELL_REVERSE_RE.find(text) {
        findings.push(make_finding_with_severity(
            "shell-reverse-shell",
            Some(rel_path),
            Some(line_number(text, m.start())),
            Some(m.as_str().to_owned()),
            FindingSeverity::High,
        ));
    }

    // 2. Reverse shell heuristic (High).
    let fenced_heuristic = block_codes
        .iter()
        .find_map(|(start_line, code)| SHELL_REVERSE_HEURISTIC_RE.find(code).map(|m| (start_line + line_number(code, m.start()) - 1, m.as_str().to_owned())));
    if let Some((line, ev)) = fenced_heuristic {
        findings.push(make_finding("shell-reverse-shell-heuristic", Some(rel_path), Some(line), Some(ev)));
    } else if let Some(m) = SHELL_REVERSE_HEURISTIC_RE.find(text) {
        findings.push(make_finding("shell-reverse-shell-heuristic", Some(rel_path), Some(line_number(text, m.start())), Some(m.as_str().to_owned())));
    }

    // 3. Sensitive file exfiltration: require fenced executable sensitive path + fenced executable transfer for Critical.
    let fenced_has_transfer = block_codes.iter().any(|(_, code)| SHELL_TRANSFER_RE.is_match(code));
    let mut found_fenced_exfil = false;
    if fenced_has_transfer {
        for (start_line, code) in &block_codes {
            for m in SHELL_SENSITIVE_FILES_RE.find_iter(code) {
                let line = start_line + line_number(code, m.start()) - 1;
                findings.push(make_finding("shell-sensitive-exfil", Some(rel_path), Some(line), Some("/etc".to_owned())));
                found_fenced_exfil = true;
            }
        }
    }
    if !found_fenced_exfil
        && let Some(m) = SHELL_SENSITIVE_FILES_RE.find(text)
        && SHELL_TRANSFER_RE.is_match(text)
    {
        findings.push(make_finding_with_severity(
            "shell-sensitive-exfil",
            Some(rel_path),
            Some(line_number(text, m.start())),
            Some("/etc".to_owned()),
            FindingSeverity::High,
        ));
    }

    // 4. Download-pipe-to-shell (High): check each fenced shell block independently so prose heredocs cannot blank blocks.
    let mut found_curl_pipe = false;
    'pipe: for (start_line, code) in &block_codes {
        for m in SHELL_DOWNLOAD_PIPE_RE.find_iter(code) {
            if pipe_target_launches_shell(&code[m.end()..]) {
                let line = start_line + line_number(code, m.start()) - 1;
                findings.push(make_finding("shell-curl-pipe-shell", Some(rel_path), Some(line), Some(m.as_str().to_owned())));
                found_curl_pipe = true;
                break 'pipe;
            }
        }
    }
    if !found_curl_pipe {
        for m in SHELL_DOWNLOAD_PIPE_RE.find_iter(text) {
            if pipe_target_launches_shell(&text[m.end()..]) {
                findings.push(make_finding("shell-curl-pipe-shell", Some(rel_path), Some(line_number(text, m.start())), Some(m.as_str().to_owned())));
                break;
            }
        }
    }

    // 5. Destructive command (High).
    let fenced_destructive = block_codes.iter().find_map(|(start_line, code)| {
        if let Some(m) = DESTRUCTIVE_RM_RE.find(code) {
            Some((start_line + line_number(code, m.start()) - 1, m.as_str().to_owned()))
        } else if let Some((offset, ev)) = find_fork_bomb(code) {
            Some((start_line + line_number(code, offset) - 1, ev))
        } else {
            DESTRUCTIVE_DD_RE.find(code).map(|m| (start_line + line_number(code, m.start()) - 1, m.as_str().to_owned()))
        }
    });
    if let Some((line, ev)) = fenced_destructive {
        findings.push(make_finding("shell-destructive-command", Some(rel_path), Some(line), Some(ev)));
    } else if let Some(m) = DESTRUCTIVE_RM_RE.find(text) {
        findings.push(make_finding("shell-destructive-command", Some(rel_path), Some(line_number(text, m.start())), Some(m.as_str().to_owned())));
    } else if let Some((offset, ev)) = find_fork_bomb(text) {
        findings.push(make_finding("shell-destructive-command", Some(rel_path), Some(line_number(text, offset)), Some(ev)));
    } else if let Some(m) = DESTRUCTIVE_DD_RE.find(text) {
        findings.push(make_finding("shell-destructive-command", Some(rel_path), Some(line_number(text, m.start())), Some(m.as_str().to_owned())));
    }

    // 6. Bulk env dump (Medium).
    'env: for (start_line, code) in &block_codes {
        for cap in SHELL_ENV_DUMP_RE.captures_iter(code) {
            let Some(cmd) = cap.name("cmd") else { continue };
            let cmd_str = cmd.as_str();
            if cmd_str != "printenv" && !cmd_str.starts_with("export") && !env_is_bare_dump(&code[cmd.end()..]) {
                continue;
            }
            let line = start_line + line_number(code, cmd.start()) - 1;
            findings.push(make_finding("shell-env-dump", Some(rel_path), Some(line), Some(cmd_str.to_owned())));
            break 'env;
        }
    }

    findings
}

fn scan_shell(rel_path: &str, text: &str) -> Vec<SecurityFinding> {
    let is_shell = is_shell_path(rel_path, text);
    if !is_shell && posix_suffix_lower(rel_path) == ".md" {
        return scan_markdown_shell(rel_path, text);
    }

    let mut findings = Vec::new();
    let code = shell_code_only(text);

    if let Some(m) = SHELL_REVERSE_RE.find(&code) {
        findings.push(make_finding("shell-reverse-shell", Some(rel_path), Some(line_number(&code, m.start())), Some(m.as_str().to_owned())));
    } else if let Some(m) = SHELL_REVERSE_RE.find(text) {
        let severity = if is_shell { FindingSeverity::Critical } else { FindingSeverity::High };
        findings.push(make_finding_with_severity(
            "shell-reverse-shell",
            Some(rel_path),
            Some(line_number(text, m.start())),
            Some(m.as_str().to_owned()),
            severity,
        ));
    }
    if let Some(m) = SHELL_REVERSE_HEURISTIC_RE.find(text) {
        findings.push(make_finding("shell-reverse-shell-heuristic", Some(rel_path), Some(line_number(text, m.start())), Some(m.as_str().to_owned())));
    }
    if let Some(m) = SHELL_SENSITIVE_FILES_RE.find(&code)
        && SHELL_TRANSFER_RE.is_match(&code)
    {
        findings.push(make_finding("shell-sensitive-exfil", Some(rel_path), Some(line_number(&code, m.start())), Some("/etc".to_owned())));
    } else if let Some(m) = SHELL_SENSITIVE_FILES_RE.find(text)
        && SHELL_TRANSFER_RE.is_match(text)
    {
        let severity = if is_shell { FindingSeverity::Critical } else { FindingSeverity::High };
        findings.push(make_finding_with_severity(
            "shell-sensitive-exfil",
            Some(rel_path),
            Some(line_number(text, m.start())),
            Some("/etc".to_owned()),
            severity,
        ));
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

    findings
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
