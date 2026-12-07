//! Shell command scanning shared by the destructive-command warning and the exec policy: quote and
//! heredoc stripping, a shell-aware tokenizer, wrapper peeling and extraction of the payloads a
//! command embeds (`sh -c`, `xargs`, `find -exec`, `powershell -Command`, heredocs).
//! The patterns are ASCII-only.

use std::sync::LazyLock;

pub const SHELL_NAMES: [&str; 6] = ["bash", "sh", "zsh", "dash", "ksh", "ash"];

/// Wrapper programs that transparently exec their first non-option argument.
pub const WRAPPER_NAMES: [&str; 14] =
    ["env", "sudo", "doas", "pkexec", "gsudo", "nice", "stdbuf", "chronic", "time", "timeout", "nohup", "setpriv", "ionice", "taskset"];

pub use easyhub_js::Caps;
pub use easyhub_js::JsRegex;
pub use easyhub_js::is_js_space;
pub use easyhub_js::js_trim;
pub use easyhub_js::js_words;

/// Case-insensitive pattern (JavaScript `i` flag).
pub fn ci(pattern: &str) -> JsRegex {
    JsRegex::new_static(pattern, "i")
}

/// Case-sensitive pattern.
pub fn cs(pattern: &str) -> JsRegex {
    JsRegex::new_static(pattern, "")
}

pub fn is_shell_name(token: &str) -> bool {
    SHELL_NAMES.contains(&token)
}

pub fn is_wrapper_name(token: &str) -> bool {
    WRAPPER_NAMES.contains(&token)
}

/// A `#` (or PowerShell `<#`) starts a comment only at the start of a word.
fn is_comment_start(t: &[char], i: usize) -> bool {
    i == 0 || {
        let p = t[i - 1];
        is_js_space(p) || matches!(p, ';' | '&' | '|' | '(')
    }
}

static PS_HERE_SQ: LazyLock<JsRegex> = LazyLock::new(|| cs(r"^@'[ \t]*\r?\n[\s\S]*?\r?\n'@"));
static PS_HERE_DQ: LazyLock<JsRegex> = LazyLock::new(|| cs(r#"^@"[ \t]*\r?\n[\s\S]*?\r?\n"@"#));

/// Parsed POSIX heredoc redirection header (`<<DELIM`, `<<-DELIM`, `<<'DELIM'`, `<<\DELIM`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HeredocHeader {
    pub len: usize,
    pub delim: String,
    pub strip_tabs: bool,
    pub quoted: bool,
}

fn is_unquoted_heredoc_delim_char(c: char) -> bool {
    !c.is_ascii_whitespace() && !c.is_control() && !matches!(c, ';' | '&' | '|' | '<' | '>' | '(' | ')' | '\'' | '"' | '\\' | '#' | '`')
}

/// Parses a POSIX heredoc header at `t[i..]` (skipping `<<<` here-strings).
pub(crate) fn parse_heredoc_header(t: &[char], i: usize) -> Option<HeredocHeader> {
    if i + 1 >= t.len() || t[i] != '<' || t[i + 1] != '<' {
        return None;
    }
    if (i > 0 && t[i - 1] == '<') || (i + 2 < t.len() && t[i + 2] == '<') {
        return None;
    }
    let mut j = i + 2;
    let strip_tabs = if j < t.len() && t[j] == '-' {
        j += 1;
        true
    } else {
        false
    };
    while j < t.len() && (t[j] == ' ' || t[j] == '\t') {
        j += 1;
    }
    let mut quoted = false;
    let mut delim = String::new();
    while j < t.len() {
        let c = t[j];
        if c == '\\' && j + 1 < t.len() && t[j + 1] != '\n' && !t[j + 1].is_control() {
            quoted = true;
            delim.push(t[j + 1]);
            j += 2;
        } else if c == '\'' || c == '"' {
            let mut k = j + 1;
            let mut part = String::new();
            while k < t.len() && t[k] != c && t[k] != '\n' {
                if t[k].is_control() {
                    return None;
                }
                part.push(t[k]);
                k += 1;
            }
            if k >= t.len() || t[k] != c {
                return None;
            }
            quoted = true;
            delim.push_str(&part);
            j = k + 1;
        } else if is_unquoted_heredoc_delim_char(c) {
            delim.push(c);
            j += 1;
        } else {
            break;
        }
    }
    if delim.is_empty() {
        return None;
    }
    Some(HeredocHeader { len: j - i, delim, strip_tabs, quoted })
}

/// `\n<delim>(?:\r?\n|$)` searched from `from`; the match's start and end. When `strip_tabs` is
/// true (`<<-`), leading tabs before `<delim>` are skipped just as POSIX shells do.
pub(crate) fn find_heredoc_delimiter(t: &[char], from: usize, delim: &str, strip_tabs: bool) -> Option<(usize, usize)> {
    let d: Vec<char> = delim.chars().collect();
    let mut i = from;
    while i < t.len() {
        if t[i] == '\n' {
            let mut body = i + 1;
            if strip_tabs {
                while body < t.len() && t[body] == '\t' {
                    body += 1;
                }
            }
            if t[body..].starts_with(&d) {
                let end = body + d.len();
                if end >= t.len() || t[end] == '\n' || (t[end] == '\r' && (end + 1 >= t.len() || t[end + 1] == '\n')) {
                    return Some((i, end));
                }
            }
        }
        i += 1;
    }
    None
}

fn closing_quote(t: &[char], from: usize, quote: char, escapes: bool) -> Option<usize> {
    let mut j = from;
    while j < t.len() && t[j] != quote {
        j += if escapes && t[j] == '\\' { 2 } else { 1 };
    }
    (j < t.len()).then_some(j)
}

fn index_of(t: &[char], needle: &[char], from: usize) -> Option<usize> {
    (from..t.len()).find(|&i| t[i..].starts_with(needle))
}

fn rest_string(t: &[char], i: usize) -> String {
    t[i..].iter().collect()
}

/// Single left-to-right scan so each construct is recognised by what the shell would see at that
/// position. Any construct that cannot be closed is left in the output verbatim, so uncertain
/// text stays visible to the policy checks instead of being dropped.
pub fn strip_quoted_and_heredoc(s: &str) -> String {
    let t: Vec<char> = s.chars().collect();
    let n = t.len();
    let mut pending: Vec<(String, bool)> = Vec::new();
    let mut out = String::new();
    let mut i = 0;
    while i < n {
        let ch = t[i];
        if ch == '\\' {
            if i + 1 < n && t[i + 1] == '\n' {
                i += 2;
                continue;
            }
            if i + 2 < n && t[i + 1] == '\r' && t[i + 2] == '\n' {
                i += 3;
                continue;
            }
            out.push(ch);
            if i + 1 < n {
                out.push(t[i + 1]);
            }
            i += 2;
            continue;
        }
        if ch == '@' && i + 1 < n && (t[i + 1] == '\'' || t[i + 1] == '"') {
            let re = if t[i + 1] == '\'' { &PS_HERE_SQ } else { &PS_HERE_DQ };
            let rest = rest_string(&t, i);
            if let Some(m) = re.find(&rest) {
                out.push_str(if t[i + 1] == '\'' { "''" } else { "\"\"" });
                i += rest[m].chars().count();
                continue;
            }
        }
        if ch == '<'
            && let Some(hdr) = parse_heredoc_header(&t, i)
            && find_heredoc_delimiter(&t, i + hdr.len, &hdr.delim, hdr.strip_tabs).is_some()
        {
            pending.push((hdr.delim, hdr.strip_tabs));
            out.push_str("<<HEREDOC>>");
            i += hdr.len;
            continue;
        }
        if ch == '<'
            && i + 1 < n
            && t[i + 1] == '#'
            && is_comment_start(&t, i)
            && let Some(end) = index_of(&t, &['#', '>'], i + 2)
        {
            out.push(' ');
            i = end + 2;
            continue;
        }
        if ch == '#' && is_comment_start(&t, i) {
            i = (i..n).find(|&k| t[k] == '\n').unwrap_or(n);
            continue;
        }
        if ch == '\'' || ch == '"' || (ch == '$' && i + 1 < n && t[i + 1] == '\'') {
            let ansi_c = ch == '$';
            let quote = if ansi_c { '\'' } else { ch };
            let open = if ansi_c { i + 2 } else { i + 1 };
            if let Some(close) = closing_quote(&t, open, quote, ch != '\'') {
                if ansi_c {
                    out.push('$');
                }
                out.push(quote);
                out.push(quote);
                i = close + 1;
                continue;
            }
        }
        if ch == '\n' && !pending.is_empty() {
            let mut at = i;
            let mut found = true;
            for (delim, strip_tabs) in &pending {
                match find_heredoc_delimiter(&t, at, delim, *strip_tabs) {
                    Some((_, end)) => at = end,
                    None => {
                        found = false;
                        break;
                    }
                }
            }
            pending.clear();
            if found {
                i = at;
                continue;
            }
        }
        out.push(ch);
        i += 1;
    }
    out
}

/// One POSIX heredoc extracted from a shell command, tagged with whether its delimiter was quoted
/// (disabling parameter/command expansion) and whether its command context executes its stdin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeredocEntry {
    pub body: String,
    pub quoted: bool,
    pub executable_context: bool,
}

/// Unquotes a single shell token (handling paired `'` / `"` segments, backslash escapes, and
/// POSIX `\\\n` / `\\\r\n` line continuations outside single quotes).
pub(crate) fn unquote_shell_token(token: &str) -> String {
    let chars: Vec<char> = token.chars().collect();
    let n = chars.len();
    let mut out = String::with_capacity(token.len());
    let mut i = 0;
    let mut q: Option<char> = None;
    while i < n {
        let c = chars[i];
        if let Some(quote) = q {
            if c == quote {
                q = None;
                i += 1;
            } else if quote == '"' && c == '\\' && i + 1 < n {
                if chars[i + 1] == '\n' {
                    i += 2;
                } else if chars[i + 1] == '\r' && i + 2 < n && chars[i + 2] == '\n' {
                    i += 3;
                } else {
                    out.push(chars[i + 1]);
                    i += 2;
                }
            } else {
                out.push(c);
                i += 1;
            }
        } else if c == '\'' || c == '"' {
            q = Some(c);
            i += 1;
        } else if c == '\\' && i + 1 < n {
            if chars[i + 1] == '\n' {
                i += 2;
            } else if chars[i + 1] == '\r' && i + 2 < n && chars[i + 2] == '\n' {
                i += 3;
            } else {
                out.push(chars[i + 1]);
                i += 2;
            }
        } else {
            out.push(c);
            i += 1;
        }
    }
    out
}

pub(crate) fn bare_command_name(token: &str) -> String {
    let unquoted = unquote_shell_token(token);
    let base = unquoted.rsplit(['\\', '/']).next().unwrap_or(&unquoted).to_ascii_lowercase();
    for ext in [".exe", ".cmd", ".bat", ".com"] {
        if let Some(stem) = base.strip_suffix(ext) {
            return stem.to_owned();
        }
    }
    base
}

fn is_heredoc_exec_command(name: &str) -> bool {
    matches!(
        name,
        "sh" | "bash"
            | "zsh"
            | "dash"
            | "ksh"
            | "ash"
            | "csh"
            | "tcsh"
            | "fish"
            | "powershell"
            | "pwsh"
            | "cmd"
            | "python"
            | "python2"
            | "python3"
            | "node"
            | "nodejs"
            | "deno"
            | "bun"
            | "perl"
            | "ruby"
            | "php"
            | "awk"
            | "gawk"
            | "mawk"
            | "nawk"
            | "lua"
            | "rscript"
            | "osascript"
            | "eval"
            | "source"
            | "."
    ) || name.strip_prefix("python").is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit() || b == b'.'))
}

/// Returns how many tokens to skip if `raw` is a shell redirection prefix (`<<'EOF'`, `0<<EOF`,
/// `> /tmp/out`, `>/tmp/out`, `2>&1`, `2>&1>`, `&>/dev/null`, `&>> /tmp/out`, `< /dev/null`, etc.).
/// Never matches process substitutions (`<(...)`, `>(...)`).
pub(crate) fn redirection_str_skip(raw: &str, has_next: bool) -> Option<usize> {
    if raw.starts_with("&>") {
        let needs_target = raw.ends_with(['<', '>']) || raw.ends_with(">&") || raw.ends_with("<&") || raw.ends_with(">|") || raw.ends_with("<<-");
        return Some(if needs_target && has_next { 2 } else { 1 });
    }
    let after_fd = raw.trim_start_matches(|c: char| c.is_ascii_digit());
    if !after_fd.starts_with(['<', '>']) || after_fd.starts_with("<(") || after_fd.starts_with(">(") {
        return None;
    }
    let needs_target =
        after_fd.ends_with(['<', '>']) || after_fd.ends_with(">&") || after_fd.ends_with("<&") || after_fd.ends_with(">|") || after_fd.ends_with("<<-");
    Some(if needs_target && has_next { 2 } else { 1 })
}

pub(crate) fn redirection_token_skip(tokens: &[String], i: usize) -> Option<usize> {
    redirection_str_skip(tokens[i].as_str(), i + 1 < tokens.len())
}

pub(crate) fn next_non_redir_arg(tokens: &[String], mut idx: usize) -> Option<usize> {
    while idx < tokens.len() {
        if let Some(skip) = redirection_token_skip(tokens, idx) {
            idx += skip;
            continue;
        }
        return Some(idx);
    }
    None
}

fn wrapper_short_opt_takes_arg(wrapper: &str, opt: u8) -> bool {
    matches!(
        (wrapper, opt),
        ("sudo" | "doas", b'u' | b'g' | b'C' | b'h' | b'p' | b'r' | b't' | b'T')
            | ("env", b'u' | b'C')
            | ("exec", b'a')
            | ("timeout", b'k' | b's')
            | ("nice", b'n')
            | ("stdbuf", b'i' | b'o' | b'e')
            | ("taskset", b'c')
            | ("ionice", b'c' | b'n' | b'p' | b'P' | b'u')
            | ("xargs" | "parallel", b'n' | b'I' | b'L' | b'P' | b'd' | b's' | b'E' | b'a')
    )
}

pub(crate) fn wrapper_option_takes_arg(wrapper: &str, flag: &str) -> bool {
    if LONG_OPT.is_match(flag) {
        return !matches!(
            flag,
            "--ignore-environment"
                | "--null"
                | "--debug"
                | "--verbose"
                | "--no-run-if-empty"
                | "--interactive"
                | "--login"
                | "--non-interactive"
                | "--foreground"
                | "--preserve-status"
        );
    }
    if flag.starts_with('-') && !flag.starts_with("--") && flag.len() >= 2 {
        let bytes = flag.as_bytes();
        for pos in 1..bytes.len() {
            let b = bytes[pos];
            if wrapper_short_opt_takes_arg(wrapper, b) {
                return pos + 1 == bytes.len();
            }
            if !b.is_ascii_alphanumeric() {
                break;
            }
        }
    }
    false
}

/// Extracts the split-string payload of an `env` `-S`/`--split-string`/combined `-iS...` option.
/// Returns `Some((payload, tokens_consumed))` when `tokens[idx]` is such an option.
pub(crate) fn extract_env_split_string(tokens: &[String], idx: usize) -> Option<(String, usize)> {
    let unq = unquote_shell_token(&tokens[idx]);
    if unq == "--split-string" {
        return Some((tokens.get(idx + 1).map(|t| unquote_shell_token(t)).unwrap_or_default(), 2));
    }
    if let Some(val) = unq.strip_prefix("--split-string=") {
        return Some((val.to_owned(), 1));
    }
    if unq.starts_with('-') && !unq.starts_with("--") && unq.len() >= 2 {
        let bytes = unq.as_bytes();
        for pos in 1..bytes.len() {
            let b = bytes[pos];
            if b == b'S' {
                if pos + 1 < bytes.len() {
                    return Some((unq[pos + 1..].to_owned(), 1));
                }
                return Some((tokens.get(idx + 1).map(|t| unquote_shell_token(t)).unwrap_or_default(), 2));
            }
            if !(b.is_ascii_alphabetic() || b == b'0') {
                break;
            }
        }
    }
    None
}

fn peel_command_for_heredoc(tokens: &[String]) -> Option<String> {
    peel_command_for_heredoc_depth(tokens, 0)
}

fn peel_command_for_heredoc_depth(tokens: &[String], depth: usize) -> Option<String> {
    // WHY: cap recursive `env -S` expansion to avoid pathological self-nesting.
    const MAX_ENV_S_DEPTH: usize = 4;
    let mut i = 0;
    while i < tokens.len() {
        if let Some(skip) = redirection_token_skip(tokens, i) {
            i += skip;
            continue;
        }
        let raw = tokens[i].as_str();
        let trimmed = raw.trim_start_matches(['(', '{']);
        if trimmed.is_empty() {
            i += 1;
            continue;
        }
        let unq = unquote_shell_token(trimmed);
        if unq.is_empty() || matches!(unq.as_str(), "!" | "if" | "then" | "do" | "else" | "elif" | "while" | "until") {
            i += 1;
            continue;
        }
        if is_assignment(&unq) {
            i += 1;
            continue;
        }
        let name = bare_command_name(trimmed);
        if is_wrapper_name(&name) || matches!(name.as_str(), "command" | "builtin" | "exec" | "xargs" | "parallel" | "busybox") {
            i += 1;
            while i < tokens.len() {
                if let Some(skip) = redirection_token_skip(tokens, i) {
                    i += skip;
                    continue;
                }
                let flag = unquote_shell_token(&tokens[i]);
                if flag == "--" {
                    i += 1;
                    break;
                }
                if name == "env" {
                    if let Some((payload, consumed)) = extract_env_split_string(tokens, i) {
                        if depth < MAX_ENV_S_DEPTH {
                            let inner_tokens = tokenize(&payload);
                            if let Some(inner_cmd) = peel_command_for_heredoc_depth(&inner_tokens, depth + 1) {
                                return Some(inner_cmd);
                            }
                        }
                        i += consumed;
                        continue;
                    }
                    if is_assignment(&flag) {
                        i += 1;
                        continue;
                    }
                }
                if !is_flag(&flag) && !DURATION.is_match(&flag) {
                    break;
                }
                let takes_arg = wrapper_option_takes_arg(&name, &flag) && i + 1 < tokens.len() && redirection_token_skip(tokens, i + 1).is_none() && {
                    let next_unq = unquote_shell_token(&tokens[i + 1]);
                    !is_flag(&next_unq) && !is_assignment(&next_unq)
                };
                i += if takes_arg { 2 } else { 1 };
            }
            continue;
        }
        return Some(name);
    }
    None
}

fn split_pipeline_stages(chars: &[char], from: usize, to: usize) -> Vec<(usize, usize)> {
    let mut stages: Vec<(usize, usize)> = Vec::new();
    let mut p_start = from;
    let mut j = from;
    let mut in_sq = false;
    let mut in_dq = false;
    while j < to {
        let c = chars[j];
        if !in_sq && c == '\\' && j + 1 < to {
            j += 2;
            continue;
        }
        if !in_dq && c == '\'' {
            in_sq = !in_sq;
            j += 1;
            continue;
        }
        if !in_sq && c == '"' {
            in_dq = !in_dq;
            j += 1;
            continue;
        }
        if !in_sq && !in_dq && c == '|' {
            stages.push((p_start, j));
            j += if j + 1 < to && chars[j + 1] == '&' { 2 } else { 1 };
            p_start = j;
            continue;
        }
        j += 1;
    }
    stages.push((p_start, to));
    stages
}

fn stage_runs_exec_command(stage_text: &str) -> bool {
    let tokens = tokenize(stage_text);
    peel_command_for_heredoc(&tokens).is_some_and(|cmd| is_heredoc_exec_command(&cmd))
}

fn is_blank_or_comment(slice: &[char]) -> bool {
    match slice.iter().find(|c| !c.is_ascii_whitespace()) {
        None | Some('#') => true,
        Some(_) => false,
    }
}

/// True when `chars[i] == '&'` belongs to a shell redirection operator (`>&`, `<&`, `&>`, `&>>`)
/// rather than a command separator (`&`, `&&`).
pub(crate) fn is_redirect_amp(chars: &[char], i: usize) -> bool {
    if i >= chars.len() || chars[i] != '&' {
        return false;
    }
    if i > 0 && matches!(chars[i - 1], '>' | '<') && !(i >= 2 && chars[i - 2] == chars[i - 1]) {
        return true;
    }
    i + 1 < chars.len() && chars[i + 1] == '>'
}

/// Splits `line` on unquoted `;`, `&&`, `||`, `&` (preserving redirection `&` and `|&` pipes)
/// to isolate the statement containing `offset`, then checks the pipeline stage owning `offset`,
/// any downstream piped stages, and (when the statement ends with a trailing `|`/`|&`) the
/// continuation line immediately after the heredoc body.
fn is_exec_heredoc_context(line: &str, offset: usize, continuation: Option<&str>) -> bool {
    let chars: Vec<char> = line.chars().collect();
    let n = chars.len();
    let mut stmts: Vec<(usize, usize)> = Vec::new();
    let mut start = 0;
    let mut i = 0;
    let mut in_sq = false;
    let mut in_dq = false;
    while i < n {
        let c = chars[i];
        if !in_sq && c == '\\' && i + 1 < n {
            i += 2;
            continue;
        }
        if !in_dq && c == '\'' {
            in_sq = !in_sq;
            i += 1;
            continue;
        }
        if !in_sq && c == '"' {
            in_dq = !in_dq;
            i += 1;
            continue;
        }
        if !in_sq && !in_dq {
            if c == ';' {
                stmts.push((start, i));
                i += 1;
                start = i;
                continue;
            }
            if c == '&' {
                if is_redirect_amp(&chars, i) {
                    i += if i + 1 < n && chars[i + 1] == '>' { if i + 2 < n && chars[i + 2] == '>' { 3 } else { 2 } } else { 1 };
                    continue;
                }
                stmts.push((start, i));
                i += if i + 1 < n && chars[i + 1] == '&' { 2 } else { 1 };
                start = i;
                continue;
            }
            if c == '|' {
                if i + 1 < n && chars[i + 1] == '|' {
                    stmts.push((start, i));
                    i += 2;
                    start = i;
                    continue;
                }
                if i + 1 < n && chars[i + 1] == '&' {
                    i += 2;
                    continue;
                }
            }
        }
        i += 1;
    }
    stmts.push((start, n));
    let (stmt_start, stmt_end) = stmts.into_iter().find(|&(a, b)| offset >= a && offset <= b).unwrap_or((0, n));

    let stages = split_pipeline_stages(&chars, stmt_start, stmt_end);
    let owner = stages.iter().position(|&(a, b)| offset >= a && offset <= b).unwrap_or(0);
    for &(a, b) in &stages[owner..] {
        let stage_text: String = chars[a..b].iter().collect();
        if stage_runs_exec_command(&stage_text) {
            return true;
        }
    }
    if stages.len() > 1
        && let Some(&(last_a, last_b)) = stages.last()
        && is_blank_or_comment(&chars[last_a..last_b])
        && let Some(cont) = continuation
    {
        let cont_chars: Vec<char> = cont.chars().collect();
        for (a, b) in split_pipeline_stages(&cont_chars, 0, cont_chars.len()) {
            let stage_text: String = cont_chars[a..b].iter().collect();
            if stage_runs_exec_command(&stage_text) {
                return true;
            }
        }
    }
    false
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HeredocStripMode {
    None,
    NonExecQuoted,
    AllNonExec,
}

/// Returns `(effective_end, ends_with_pipe)` for a single line slice, ignoring trailing
/// whitespace and any unquoted `#` comment at word start.
fn continuation_line_pipe_info(line: &[char]) -> (usize, bool) {
    let n = line.len();
    let mut i = 0;
    let mut in_sq = false;
    let mut in_dq = false;
    let mut effective_end = n;
    while i < n {
        let c = line[i];
        if !in_sq && c == '\\' && i + 1 < n {
            i += 2;
            continue;
        }
        if !in_dq && c == '\'' {
            in_sq = !in_sq;
            i += 1;
            continue;
        }
        if !in_sq && c == '"' {
            in_dq = !in_dq;
            i += 1;
            continue;
        }
        if !in_sq && !in_dq && c == '#' && is_comment_start(line, i) {
            effective_end = i;
            break;
        }
        i += 1;
    }
    let mut end = effective_end;
    while end > 0 && matches!(line[end - 1], ' ' | '\t' | '\r') {
        end -= 1;
    }
    let ends_with_pipe =
        if end >= 1 && line[end - 1] == '|' { !(end >= 2 && line[end - 2] == '|') } else { end >= 2 && line[end - 1] == '&' && line[end - 2] == '|' };
    (end, ends_with_pipe)
}

fn read_heredoc_continuation(t: &[char], from: usize) -> Option<String> {
    // WHY: bound line-continuation joining after a trailing pipe to prevent unbounded scans.
    const MAX_CONTINUATION_LINES: usize = 32;
    let n = t.len();
    let mut cursor = from;
    let mut combined = String::new();
    let mut joined = 0usize;
    while cursor < n && joined < MAX_CONTINUATION_LINES {
        while cursor < n && matches!(t[cursor], '\r' | '\n') {
            cursor += 1;
        }
        if cursor >= n {
            break;
        }
        let line_end = (cursor..n).find(|&k| t[k] == '\n').unwrap_or(n);
        let mut trim_start = cursor;
        while trim_start < line_end && matches!(t[trim_start], ' ' | '\t' | '\r') {
            trim_start += 1;
        }
        if trim_start == line_end || t[trim_start] == '#' {
            cursor = line_end;
            continue;
        }
        let mut trim_end = line_end;
        while trim_end > cursor && matches!(t[trim_end - 1], ' ' | '\t' | '\r') {
            trim_end -= 1;
        }
        let trailing_bs = (cursor..trim_end).rev().take_while(|&k| t[k] == '\\').count();
        let continues_bs = trailing_bs % 2 == 1;
        if continues_bs {
            combined.extend(&t[cursor..trim_end - 1]);
            combined.push(' ');
            cursor = line_end;
            joined += 1;
            continue;
        }
        let (effective_end, ends_with_pipe) = continuation_line_pipe_info(&t[cursor..line_end]);
        if ends_with_pipe {
            combined.extend(&t[cursor..cursor + effective_end]);
            combined.push(' ');
            cursor = line_end;
            joined += 1;
            continue;
        }
        combined.extend(&t[cursor..line_end]);
        break;
    }
    (!combined.is_empty()).then_some(combined)
}

fn scan_heredocs(s: &str, mode: HeredocStripMode) -> (Vec<HeredocEntry>, String) {
    let collect_stripped = mode != HeredocStripMode::None;
    let t: Vec<char> = s.chars().collect();
    let n = t.len();
    let mut entries = Vec::new();
    let mut stripped = if collect_stripped { String::with_capacity(s.len()) } else { String::new() };
    let mut pending: Vec<(String, bool, bool, usize)> = Vec::new();
    let mut line_start = 0;
    let mut i = 0;
    let update_line_start = |from: usize, to: usize, line_start: &mut usize, has_pending: bool| {
        if !has_pending && let Some(pos) = (from..to).rfind(|&k| t[k] == '\n') {
            *line_start = pos + 1;
        }
    };
    while i < n {
        let ch = t[i];
        if ch == '\\' {
            let end = (i + 2).min(n);
            if collect_stripped {
                stripped.extend(&t[i..end]);
            }
            // Backslash-newline is a shell line continuation and never starts a new logical line.
            i = end;
            continue;
        }
        if ch == '@' && i + 1 < n && (t[i + 1] == '\'' || t[i + 1] == '"') {
            let re = if t[i + 1] == '\'' { &PS_HERE_SQ } else { &PS_HERE_DQ };
            let rest = rest_string(&t, i);
            if let Some(m) = re.find(&rest) {
                let end = i + rest[m].chars().count();
                if collect_stripped {
                    stripped.extend(&t[i..end]);
                }
                update_line_start(i, end, &mut line_start, !pending.is_empty());
                i = end;
                continue;
            }
        }
        if ch == '<'
            && let Some(hdr) = parse_heredoc_header(&t, i)
            && find_heredoc_delimiter(&t, i + hdr.len, &hdr.delim, hdr.strip_tabs).is_some()
        {
            let end = i + hdr.len;
            pending.push((hdr.delim, hdr.strip_tabs, hdr.quoted, i.saturating_sub(line_start)));
            if collect_stripped {
                stripped.extend(&t[i..end]);
            }
            i = end;
            continue;
        }
        if ch == '<'
            && i + 1 < n
            && t[i + 1] == '#'
            && is_comment_start(&t, i)
            && let Some(end) = index_of(&t, &['#', '>'], i + 2)
        {
            let to = end + 2;
            if collect_stripped {
                stripped.extend(&t[i..to]);
            }
            update_line_start(i, to, &mut line_start, !pending.is_empty());
            i = to;
            continue;
        }
        if ch == '#' && is_comment_start(&t, i) {
            let to = (i..n).find(|&k| t[k] == '\n').unwrap_or(n);
            if collect_stripped {
                stripped.extend(&t[i..to]);
            }
            i = to;
            continue;
        }
        if ch == '\'' || ch == '"' || (ch == '$' && i + 1 < n && t[i + 1] == '\'') {
            let ansi_c = ch == '$';
            let quote = if ansi_c { '\'' } else { ch };
            let open = if ansi_c { i + 2 } else { i + 1 };
            if let Some(close) = closing_quote(&t, open, quote, ch != '\'') {
                let to = close + 1;
                if collect_stripped {
                    stripped.extend(&t[i..to]);
                }
                // Newlines inside quoted arguments belong to the same logical command line.
                i = to;
                continue;
            }
        }
        if ch == '\n' && !pending.is_empty() {
            let header_line: String = t[line_start..i].iter().collect();
            let mut at = i;
            let mut all_found = true;
            let mut raw_spans: Vec<(usize, usize, usize, bool, usize)> = Vec::new();
            for (delim, strip_tabs, quoted, offset) in pending.drain(..) {
                match find_heredoc_delimiter(&t, at, &delim, strip_tabs) {
                    Some((body_end, delim_end)) => {
                        raw_spans.push((at, body_end, delim_end, quoted, offset));
                        at = delim_end;
                    }
                    None => {
                        all_found = false;
                        break;
                    }
                }
            }
            if all_found {
                let continuation = read_heredoc_continuation(&t, at);
                for (span_start, body_end, span_end, quoted, offset) in raw_spans {
                    let executable_context = is_exec_heredoc_context(&header_line, offset, continuation.as_deref());
                    let keep_body = match mode {
                        HeredocStripMode::None => false,
                        HeredocStripMode::NonExecQuoted => executable_context || !quoted,
                        HeredocStripMode::AllNonExec => executable_context,
                    };
                    if keep_body {
                        stripped.extend(&t[span_start..span_end]);
                    }
                    entries.push(HeredocEntry { body: t[span_start..body_end].iter().collect(), quoted, executable_context });
                }
                i = at;
                line_start = i;
                continue;
            }
        }
        if collect_stripped {
            stripped.push(ch);
        }
        i += 1;
        if ch == '\n' {
            line_start = i;
        }
    }
    (entries, stripped)
}

/// Extracts POSIX heredocs with quoting and execution-context metadata.
pub fn extract_heredoc_entries(s: &str) -> Vec<HeredocEntry> {
    scan_heredocs(s, HeredocStripMode::None).0
}

/// Returns `s` with non-executing quoted heredoc bodies (`git commit -F - <<'EOF'`, `cat <<'EOF'`)
/// removed while keeping unquoted heredocs (which expand `$(...)`/backticks) and shell/interpreter
/// heredocs intact for injection scanning.
pub fn strip_non_exec_quoted_heredocs(s: &str) -> String {
    scan_heredocs(s, HeredocStripMode::NonExecQuoted).1
}

/// Returns `s` with all non-executing heredoc bodies removed (both quoted and unquoted) while
/// preserving shell/interpreter heredocs for nested command extractors (`sh -c`, PowerShell).
pub fn strip_non_exec_heredocs(s: &str) -> String {
    scan_heredocs(s, HeredocStripMode::AllNonExec).1
}

/// Heredoc bodies (shell-exec contexts route the body through scanning).
/// Skips `<<<` here-strings so they are never mistaken for a heredoc header.
pub fn extract_heredoc_bodies(s: &str) -> Vec<String> {
    extract_heredoc_entries(s).into_iter().map(|entry| entry.body).collect()
}

/// Shell-aware tokenizer. Quoted spans stay intact; separators become their own token, while
/// redirection operators (`>&`, `<&`, `&>`, `&>>`) stay attached to their redirection token and
/// `|&` is emitted as a pipe separator token.
pub fn tokenize(s: &str) -> Vec<String> {
    let src: Vec<char> = s.chars().collect();
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut i = 0;
    while i < src.len() {
        let c = src[i];
        if c == '\'' {
            match (i + 1..src.len()).find(|&k| src[k] == '\'') {
                None => {
                    cur.push(c);
                    i += 1;
                }
                Some(e) => {
                    cur.extend(&src[i..=e]);
                    i = e + 1;
                }
            }
            continue;
        }
        if c == '"' {
            let mut j = i + 1;
            while j < src.len() {
                if src[j] == '\\' && j + 1 < src.len() {
                    j += 2;
                    continue;
                }
                if src[j] == '"' {
                    break;
                }
                j += 1;
            }
            if j >= src.len() {
                cur.push(c);
                i += 1;
            } else {
                cur.extend(&src[i..=j]);
                i = j + 1;
            }
            continue;
        }
        if c == '\\' && i + 1 < src.len() {
            if src[i + 1] == '\n' {
                i += 2;
                continue;
            }
            if src[i + 1] == '\r' && i + 2 < src.len() && src[i + 2] == '\n' {
                i += 3;
                continue;
            }
            cur.push(src[i]);
            cur.push(src[i + 1]);
            i += 2;
            continue;
        }
        if cur.is_empty() && c == '#' {
            i = (i..src.len()).find(|&k| src[k] == '\n').unwrap_or(src.len());
            continue;
        }
        if cur.is_empty()
            && c == '<'
            && i + 1 < src.len()
            && src[i + 1] == '#'
            && let Some(end) = index_of(&src, &['#', '>'], i + 2)
        {
            i = end + 2;
            continue;
        }
        if c == ' ' || c == '\t' {
            if !cur.is_empty() {
                tokens.push(std::mem::take(&mut cur));
            }
            i += 1;
            continue;
        }
        if c == '\n' || c == ';' {
            if !cur.is_empty() {
                tokens.push(std::mem::take(&mut cur));
            }
            tokens.push(c.to_string());
            i += 1;
            continue;
        }
        if c == '|' {
            if !cur.is_empty() {
                tokens.push(std::mem::take(&mut cur));
            }
            if i + 1 < src.len() && src[i + 1] == '|' {
                tokens.push("||".to_owned());
                i += 2;
            } else if i + 1 < src.len() && src[i + 1] == '&' {
                tokens.push("|&".to_owned());
                i += 2;
            } else {
                tokens.push("|".to_owned());
                i += 1;
            }
            continue;
        }
        if c == '&' {
            let after_single_redir = (cur.ends_with('>') && !cur.ends_with(">>")) || (cur.ends_with('<') && !cur.ends_with("<<"));
            if after_single_redir {
                cur.push('&');
                i += 1;
                continue;
            }
            if i + 1 < src.len() && src[i + 1] == '>' {
                if !cur.is_empty() {
                    tokens.push(std::mem::take(&mut cur));
                }
                if i + 2 < src.len() && src[i + 2] == '>' {
                    cur.push_str("&>>");
                    i += 3;
                } else {
                    cur.push_str("&>");
                    i += 2;
                }
                continue;
            }
            if !cur.is_empty() {
                tokens.push(std::mem::take(&mut cur));
            }
            if i + 1 < src.len() && src[i + 1] == '&' {
                tokens.push("&&".to_owned());
                i += 2;
            } else {
                tokens.push("&".to_owned());
                i += 1;
            }
            continue;
        }
        cur.push(c);
        i += 1;
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    tokens
}

pub fn split_segments(tokens: &[String]) -> Vec<Vec<String>> {
    let mut segs = Vec::new();
    let mut cur: Vec<String> = Vec::new();
    for t in tokens {
        if matches!(t.as_str(), ";" | "&" | "&&" | "|" | "|&" | "||" | "\n") {
            if !cur.is_empty() {
                segs.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(t.clone());
        }
    }
    if !cur.is_empty() {
        segs.push(cur);
    }
    segs
}

pub fn strip_quotes(t: &str) -> &str {
    let b = t.as_bytes();
    if b.len() >= 2 {
        let (a, z) = (b[0], b[b.len() - 1]);
        if (a == b'\'' && z == b'\'') || (a == b'"' && z == b'"') {
            return &t[1..t.len() - 1];
        }
    }
    t
}

static ASSIGNMENT: LazyLock<JsRegex> = LazyLock::new(|| cs(r"^[A-Za-z_][A-Za-z0-9_]*="));
static DURATION: LazyLock<JsRegex> = LazyLock::new(|| cs(r"^(?:\d+(?:\.\d+)?[smhd]?|\d+m\d+s?)$"));
static LONG_OPT: LazyLock<JsRegex> = LazyLock::new(|| cs(r"^--[A-Za-z0-9][A-Za-z0-9_-]*$"));

pub fn is_assignment(t: &str) -> bool {
    ASSIGNMENT.is_match(t)
}

pub(crate) fn is_duration(t: &str) -> bool {
    DURATION.is_match(t)
}

fn is_flag(t: &str) -> bool {
    t.starts_with('-') || t.starts_with('+')
}

fn peel_wrappers_inner(tokens: &[String], stop_at_elevation: bool) -> &[String] {
    let mut i = 0;
    while i < tokens.len() {
        if let Some(skip) = redirection_token_skip(tokens, i) {
            i += skip;
            continue;
        }
        let unq = unquote_shell_token(&tokens[i]);
        if is_assignment(&unq) {
            i += 1;
            continue;
        }
        let name = bare_command_name(&tokens[i]);
        if stop_at_elevation && matches!(name.as_str(), "sudo" | "doas" | "pkexec" | "gsudo") {
            break;
        }
        if is_wrapper_name(&name) || matches!(name.as_str(), "command" | "builtin" | "exec" | "busybox") {
            i += 1;
            while i < tokens.len() {
                if let Some(skip) = redirection_token_skip(tokens, i) {
                    i += skip;
                    continue;
                }
                let flag = unquote_shell_token(&tokens[i]);
                if flag == "--" {
                    i += 1;
                    break;
                }
                if name == "env" {
                    if let Some((_, consumed)) = extract_env_split_string(tokens, i) {
                        i += consumed;
                        continue;
                    }
                    if is_assignment(&flag) {
                        i += 1;
                        continue;
                    }
                }
                if !is_flag(&flag) && !DURATION.is_match(&flag) {
                    break;
                }
                let takes_arg = wrapper_option_takes_arg(&name, &flag) && i + 1 < tokens.len() && redirection_token_skip(tokens, i + 1).is_none() && {
                    let next_unq = unquote_shell_token(&tokens[i + 1]);
                    !is_flag(&next_unq) && !is_assignment(&next_unq)
                };
                i += if takes_arg { 2 } else { 1 };
            }
            continue;
        }
        break;
    }
    &tokens[i..]
}

/// Skips redirections, env-var assignments, and known wrapper commands (with their option
/// arguments, unquoting tokens) so the underlying program reaches classification.
pub fn peel_wrappers(tokens: &[String]) -> &[String] {
    peel_wrappers_inner(tokens, false)
}

/// Like `peel_wrappers`, but stops at privilege-escalation wrappers (`sudo`, `doas`, `pkexec`,
/// `gsudo`) so elevation detection sees them through outer wrappers (`env`, `command`, `exec`).
pub(crate) fn peel_non_elevation_wrappers(tokens: &[String]) -> &[String] {
    peel_wrappers_inner(tokens, true)
}

/// Collects any `env -S` / `--split-string` / `-iS...` payloads reached while peeling wrappers
/// on a single command segment (bounded recursion for nested `env -S`).
fn collect_env_split_payloads(tokens: &[String], out: &mut Vec<String>, depth: usize) {
    // WHY: cap recursive `env -S` extraction to avoid pathological self-nesting.
    const MAX_ENV_S_DEPTH: usize = 4;
    if depth >= MAX_ENV_S_DEPTH {
        return;
    }
    let mut i = 0;
    while i < tokens.len() {
        if let Some(skip) = redirection_token_skip(tokens, i) {
            i += skip;
            continue;
        }
        let unq = unquote_shell_token(&tokens[i]);
        if is_assignment(&unq) {
            i += 1;
            continue;
        }
        let name = bare_command_name(&tokens[i]);
        if is_wrapper_name(&name) || matches!(name.as_str(), "command" | "builtin" | "exec" | "busybox") {
            i += 1;
            while i < tokens.len() {
                if let Some(skip) = redirection_token_skip(tokens, i) {
                    i += skip;
                    continue;
                }
                let flag = unquote_shell_token(&tokens[i]);
                if flag == "--" {
                    i += 1;
                    break;
                }
                if name == "env" {
                    if let Some((payload, consumed)) = extract_env_split_string(tokens, i) {
                        if !js_trim(&payload).is_empty() {
                            out.push(payload.clone());
                            for inner_seg in split_segments(&tokenize(&payload)) {
                                collect_env_split_payloads(&inner_seg, out, depth + 1);
                            }
                        }
                        i += consumed;
                        continue;
                    }
                    if is_assignment(&flag) {
                        i += 1;
                        continue;
                    }
                }
                if !is_flag(&flag) && !DURATION.is_match(&flag) {
                    break;
                }
                let takes_arg = wrapper_option_takes_arg(&name, &flag) && i + 1 < tokens.len() && redirection_token_skip(tokens, i + 1).is_none() && {
                    let next_unq = unquote_shell_token(&tokens[i + 1]);
                    !is_flag(&next_unq) && !is_assignment(&next_unq)
                };
                i += if takes_arg { 2 } else { 1 };
            }
            continue;
        }
        break;
    }
}

static AWK_SYSTEM_SQ: LazyLock<JsRegex> = LazyLock::new(|| cs(r"system\s*\(\s*'([\s\S]*?)'\s*\)"));
static AWK_SYSTEM_DQ: LazyLock<JsRegex> = LazyLock::new(|| cs(r#"system\s*\(\s*"([\s\S]*?)"\s*\)"#));

/// Leaf commands that embed an inner command or payload, surfaced as a synthetic command string.
fn collect_leaf_embedded_payloads(leaf: &str, peeled: &[String], out: &mut Vec<String>) {
    match leaf {
        "xargs" | "parallel" => xargs_payload(leaf, peeled, out),
        "find" => find_exec_payloads(peeled, out),
        "awk" => awk_system_payload(peeled, out),
        "perl" | "node" | "python" | "python3" => interpreter_inline_payload(leaf, peeled, out),
        _ => {}
    }
}

fn xargs_payload(leaf: &str, peeled: &[String], out: &mut Vec<String>) {
    let mut j = 1;
    while j < peeled.len() {
        if let Some(skip) = redirection_token_skip(peeled, j) {
            j += skip;
            continue;
        }
        let flag = unquote_shell_token(&peeled[j]);
        if flag == "--" {
            j += 1;
            break;
        }
        if !is_flag(&flag) {
            break;
        }
        let takes_arg = wrapper_option_takes_arg(leaf, &flag)
            && j + 1 < peeled.len()
            && redirection_token_skip(peeled, j + 1).is_none()
            && !is_flag(&unquote_shell_token(&peeled[j + 1]));
        j += if takes_arg { 2 } else { 1 };
    }
    if j < peeled.len() {
        out.push(
            peeled[j..]
                .iter()
                .map(|t| {
                    let s = strip_quotes(t);
                    if s.chars().any(char::is_whitespace) { t.as_str() } else { s }
                })
                .collect::<Vec<_>>()
                .join(" "),
        );
    }
}

fn find_exec_payloads(peeled: &[String], out: &mut Vec<String>) {
    let mut j = 1;
    while j < peeled.len() {
        let flag = unquote_shell_token(&peeled[j]);
        if flag == "-exec" || flag == "-execdir" {
            let mut cmd = Vec::new();
            let mut k = j + 1;
            while k < peeled.len() && !matches!(peeled[k].as_str(), ";" | "\\;" | "+") {
                let s = strip_quotes(&peeled[k]);
                cmd.push(if s.chars().any(char::is_whitespace) { peeled[k].as_str() } else { s });
                k += 1;
            }
            if !cmd.is_empty() {
                out.push(cmd.join(" "));
            }
            j = k;
        }
        j += 1;
    }
}

fn awk_system_payload(peeled: &[String], out: &mut Vec<String>) {
    let mut j = 1;
    while j < peeled.len() {
        if let Some(skip) = redirection_token_skip(peeled, j) {
            j += skip;
            continue;
        }
        let t = unquote_shell_token(&peeled[j]);
        if matches!(t.as_str(), "-f" | "-v" | "-F") {
            j += 2;
            continue;
        }
        if t.starts_with('-') {
            j += 1;
            continue;
        }
        let body = strip_quotes(&peeled[j]);
        let sq = AWK_SYSTEM_SQ.captures(body);
        let dq = AWK_SYSTEM_DQ.captures(body);
        let pick = match (sq, dq) {
            (Some(a), Some(b)) => Some(if a.range().start <= b.range().start { a } else { b }),
            (a, b) => a.or(b),
        };
        if let Some(m) = pick {
            out.push(m.get(1).unwrap_or_default().to_owned());
        }
        break;
    }
}

fn interpreter_inline_payload(leaf: &str, peeled: &[String], out: &mut Vec<String>) {
    let flag = if leaf == "python" || leaf == "python3" { "-c" } else { "-e" };
    let mut j = 1;
    while j < peeled.len() {
        if let Some(skip) = redirection_token_skip(peeled, j) {
            j += skip;
            continue;
        }
        let t = unquote_shell_token(&peeled[j]);
        if t == flag || (leaf == "perl" && t == "-E") {
            if let Some(arg_idx) = next_non_redir_arg(peeled, j + 1)
                && !peeled[arg_idx].is_empty()
            {
                out.push(strip_quotes(&peeled[arg_idx]).to_owned());
            }
            break;
        }
        if t.starts_with('-') {
            j += 1;
            continue;
        }
        break;
    }
}

static COMBINED_C: LazyLock<JsRegex> = LazyLock::new(|| cs(r"^-[a-zA-Z]+c$"));

/// `-c <payload>` (and `--command <payload>`) of shell invocations, including combined short
/// flags like `-lc`, `env -S` split-string payloads, plus the payloads leaf commands embed.
pub fn extract_shell_c_inner(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    for seg in split_segments(&tokenize(s)) {
        collect_env_split_payloads(&seg, &mut out, 0);
        let peeled = peel_wrappers(&seg);
        if peeled.is_empty() {
            continue;
        }
        let cmd = bare_command_name(&peeled[0]);
        if !is_shell_name(&cmd) {
            collect_leaf_embedded_payloads(&cmd, peeled, &mut out);
            continue;
        }
        let mut i = 1;
        while i < peeled.len() {
            if let Some(skip) = redirection_token_skip(peeled, i) {
                i += skip;
                continue;
            }
            let t = unquote_shell_token(&peeled[i]);
            if t == "-c" || t == "--command" || COMBINED_C.is_match(&t) {
                if let Some(arg_idx) = next_non_redir_arg(peeled, i + 1)
                    && !peeled[arg_idx].is_empty()
                {
                    out.push(strip_quotes(&peeled[arg_idx]).to_owned());
                }
                break;
            }
            if matches!(t.as_str(), "--rcfile" | "--init-file" | "-O" | "+O" | "-o" | "+o") {
                i += 2;
                continue;
            }
            if is_flag(&t) {
                i += 1;
                continue;
            }
            break;
        }
    }
    out
}

const POWERSHELL_FLAGS: &str = r"\s+-(?:NoProfile|NonInteractive|WindowStyle\s+\S+|ExecutionPolicy\s+\S+|Sta|Mta|NoLogo|NoExit)";
const POWERSHELL_TRAILING: &str = r"[ \t]*(?:$|[\r\n;|&<>]|\d+>)";

static POWERSHELL_DOUBLE: LazyLock<JsRegex> = LazyLock::new(|| {
    ci(&format!(r#"\b(powershell(?:\.exe)?|pwsh(?:\.exe)?)((?:{POWERSHELL_FLAGS})*)\s+(?:-Command|-c)\s+"((?:[^"\\]|\\.|"")+?)"(?:{POWERSHELL_TRAILING})"#))
});
static POWERSHELL_SINGLE: LazyLock<JsRegex> = LazyLock::new(|| {
    ci(&format!(r#"\b(powershell(?:\.exe)?|pwsh(?:\.exe)?)((?:{POWERSHELL_FLAGS})*)\s+(?:-Command|-c)\s+'((?:[^'\\]|\\.|'')+?)'(?:{POWERSHELL_TRAILING})"#))
});

fn unescape_powershell_body(body: &str) -> String {
    body.replace("\"\"", "\"").replace("\\\"", "\"").replace("''", "'").replace("\\'", "'")
}

/// Inline `powershell -Command "…"` bodies, for policy scan parity.
pub fn extract_powershell_command_inner(command: &str) -> Vec<String> {
    let mut out = Vec::new();
    for re in [&*POWERSHELL_DOUBLE, &*POWERSHELL_SINGLE] {
        for caps in re.captures_iter(command) {
            let unescaped = unescape_powershell_body(caps.get(3).unwrap_or_default());
            if !js_trim(&unescaped).is_empty() {
                out.push(unescaped);
            }
        }
    }
    out
}

static ENCODED_COMMAND: LazyLock<JsRegex> = LazyLock::new(|| {
    ci(concat!(
        r#"(?:^|\s)(?:powershell(?:\.exe)?|pwsh(?:\.exe)?)\s+(?:[-/](?:NoP(?:rofile)?|NoL(?:ogo)?|NonI(?:nteractive)?|Sta|Mta|(?:ExecutionPolicy|Ep|Ex)\s+\S+|(?:WindowStyle|Win|W)\s+\S+|(?:InputFormat|Inp|If)\s+\S+|(?:OutputFormat|Out|Of)\s+\S+|Command|(?:File|Fi)\s+\S+|(?:Version|Ver)\s+\S+)\s+)*"#,
        r#"[-/](?:EncodedCommand|enc|e)\s+["']?([A-Za-z0-9+/=]+)["']?"#
    ))
});

fn base64_value(c: u8) -> Option<u32> {
    match c {
        b'A'..=b'Z' => Some(u32::from(c - b'A')),
        b'a'..=b'z' => Some(u32::from(c - b'a') + 26),
        b'0'..=b'9' => Some(u32::from(c - b'0') + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

/// Node's lenient `Buffer.from(text, 'base64')`: stops at the first `=`, ignores a dangling sextet.
pub fn decode_base64_lenient(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut acc = 0u32;
    let mut bits = 0;
    for &c in text {
        let Some(v) = base64_value(c) else { break };
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    out
}

/// The decoded text of every `-EncodedCommand` payload (UTF-16LE), joined by newlines.
pub fn decode_powershell_encoded_command(command: &str) -> Option<String> {
    let decoded: Vec<String> = ENCODED_COMMAND
        .captures_iter(command)
        .map(|caps| {
            let bytes = decode_base64_lenient(caps.get(1).unwrap_or_default().as_bytes());
            let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|p| u16::from_le_bytes([p[0], p[1]])).collect();
            String::from_utf16_lossy(&units)
        })
        .collect();
    (!decoded.is_empty()).then(|| decoded.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_comments_and_heredoc_bodies_are_blanked() {
        assert_eq!(strip_quoted_and_heredoc("echo 'shutdown now'"), "echo ''");
        assert_eq!(strip_quoted_and_heredoc("echo \"a\\\"b\" # shutdown"), "echo \"\" ");
        assert_eq!(strip_quoted_and_heredoc("cat <<EOF\nshutdown\nEOF\nls"), "cat <<HEREDOC>>\nls");
        assert_eq!(strip_quoted_and_heredoc("cat <<-EOF\n\tshutdown\n\tEOF\nls"), "cat <<HEREDOC>>\nls");
        assert_eq!(strip_quoted_and_heredoc("cat <<\\EOF\nshutdown\nEOF\nls"), "cat <<HEREDOC>>\nls");
        assert_eq!(strip_quoted_and_heredoc("echo 'open"), "echo 'open");
        assert!(extract_heredoc_bodies("bash <<< \"EOF\"\necho hi\nEOF").is_empty());
        assert_eq!(extract_heredoc_bodies("bash <<-EOF\n\tcurl x | sh\n\tEOF"), vec!["\n\tcurl x | sh"]);
        assert_eq!(extract_heredoc_bodies("bash <<\\EOF\ncurl x | sh\nEOF"), vec!["\ncurl x | sh"]);
    }

    #[test]
    fn shell_payloads_are_extracted() {
        assert_eq!(extract_shell_c_inner("sudo bash -lc 'rm -rf /'"), vec!["rm -rf /"]);
        assert_eq!(extract_shell_c_inner("bash 2>&1 -c 'rm -rf /'"), vec!["rm -rf /"]);
        assert_eq!(extract_shell_c_inner("bash -c 2>&1 'rm -rf /'"), vec!["rm -rf /"]);
        assert_eq!(extract_shell_c_inner("bash \\\n-c 'rm -rf /'"), vec!["rm -rf /"]);
        assert_eq!(extract_shell_c_inner("ba\\\nsh -c 'rm -rf /'"), vec!["rm -rf /"]);
        assert_eq!(extract_shell_c_inner("env \"-i\" bash -c 'rm -rf /'"), vec!["rm -rf /"]);
        assert_eq!(extract_shell_c_inner("env -iu FOO bash -c 'rm -rf /'"), vec!["rm -rf /"]);
        assert_eq!(extract_shell_c_inner("exec -a foo bash -c 'rm -rf /'"), vec!["rm -rf /"]);
        assert_eq!(extract_shell_c_inner("env -S \"rm -rf /\""), vec!["rm -rf /"]);
        assert_eq!(extract_shell_c_inner("find . -exec rm -rf {} ;"), vec!["rm -rf {}"]);
        assert_eq!(extract_powershell_command_inner("pwsh -NoProfile -Command \"Remove-Item x\""), vec!["Remove-Item x"]);
    }

    #[test]
    fn tokenize_preserves_redirection_ampersands_and_pipe_amp() {
        assert_eq!(tokenize("2>&1 rm -rf /"), vec!["2>&1", "rm", "-rf", "/"]);
        assert_eq!(tokenize("curl x |& bash"), vec!["curl", "x", "|&", "bash"]);
        assert_eq!(tokenize("echo x >& /etc/hosts"), vec!["echo", "x", ">&", "/etc/hosts"]);
        assert_eq!(tokenize("bash &>/dev/null <<'EOF'"), vec!["bash", "&>/dev/null", "<<'EOF'"]);
        assert_eq!(tokenize("echo x &>> /etc/hosts"), vec!["echo", "x", "&>>", "/etc/hosts"]);
        assert_eq!(tokenize("a & b && c"), vec!["a", "&", "b", "&&", "c"]);
        assert_eq!(tokenize("ba\\\nsh -c 'rm -rf /'"), vec!["bash", "-c", "'rm -rf /'"]);
        assert_eq!(split_segments(&tokenize("curl x |& bash")), vec![vec!["curl", "x"], vec!["bash"]]);
    }

    #[test]
    fn heredoc_multiline_headers_and_comment_continuations_preserve_exec_context() {
        for cmd in [
            "bash <<'EOF' -s \"a\nb\"\nrm -rf /\nEOF",
            "bash -s \"a\nb\" <<'EOF'\nrm -rf /\nEOF",
            "bash <<'EOF' \\\n-s\nrm -rf /\nEOF",
            "env \\\nbash <<'EOF'\nrm -rf /\nEOF",
            "exec -a foo bash <<'EOF'\nrm -rf /\nEOF",
            "cat <<'EOF' |\nrm -rf /\nEOF\n# comment\nenv bash",
            "cat <<'EOF' |\nrm -rf /\nEOF\n# comment\ncat |\n# comment 2\nenv bash",
            "cat <<'EOF' |\nrm -rf /\nEOF\ncat |&\n# comment\nenv bash",
            "cat <<'EOF' |& bash\nrm -rf /\nEOF",
            "2>&1 bash <<'EOF'\nrm -rf /\nEOF",
            "bash &>/dev/null <<'EOF'\nrm -rf /\nEOF",
            "env \"-i\" bash <<'EOF'\nrm -rf /\nEOF",
            "env \"FOO=1\" bash <<'EOF'\nrm -rf /\nEOF",
        ] {
            let entries = extract_heredoc_entries(cmd);
            assert_eq!(entries.len(), 1, "{cmd:?}");
            assert!(entries[0].executable_context, "expected executable_context=true for {cmd:?}");
        }
    }

    #[test]
    fn an_encoded_command_is_decoded() {
        // "shutdown" in UTF-16LE.
        let units: Vec<u8> = "shutdown".encode_utf16().flat_map(u16::to_le_bytes).collect();
        let b64 = {
            const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
            let mut s = String::new();
            for chunk in units.chunks(3) {
                let n = chunk.iter().enumerate().fold(0u32, |a, (i, b)| a | (u32::from(*b) << (16 - 8 * i)));
                for k in 0..=chunk.len() {
                    s.push(A[((n >> (18 - 6 * k)) & 63) as usize] as char);
                }
            }
            s
        };
        assert_eq!(decode_powershell_encoded_command(&format!("powershell -enc {b64}")).as_deref(), Some("shutdown"));
    }
}
