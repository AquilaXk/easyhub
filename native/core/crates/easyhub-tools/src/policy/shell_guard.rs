//! Single-pass shell-aware command lexer and fail-closed classifier for:
//! 1. `git push` force-push refusal (`--force`, `-f`, `--force-with-lease`, `--force-if-includes`,
//!    and `+refspec` in every quoting, escaping, bundling, and compound-command variant).
//! 2. `gh` CLI write/delete approval classification (failing closed on mutating, dynamic, or
//!    unrecognized `gh` invocations while exempting verified read-only `gh` commands piped into
//!    plain read-only filters).

use easyhub_core_api::domain::approval::ActionKind;

// WHY: bound total scanned bytes so adversarial multi-megabyte shell strings fail closed in O(n).
const MAX_COMMAND_BYTES: usize = 256 * 1024;
// WHY: cap compound segments inspected per command; exceeding this fails closed.
const MAX_SEGMENTS: usize = 256;
// WHY: cap tokens per segment; exceeding this fails closed.
const MAX_TOKENS_PER_SEGMENT: usize = 512;
// WHY: cap recursive inspection of nested `sh -c`, `pwsh -Command`, `$(...)`, and `-EncodedCommand`.
const MAX_NESTING_DEPTH: usize = 6;
// WHY: cap decoded PowerShell `-EncodedCommand` payload bytes.
const MAX_ENCODED_COMMAND_BYTES: usize = 64 * 1024;

pub const GH_DELETE_APPROVAL_REASON: &str =
    "This GitHub CLI command permanently deletes remote GitHub data and cannot be undone; it requires your explicit approval.";
pub const GH_MERGE_APPROVAL_REASON: &str = "This GitHub CLI command merges changes into a remote repository; it requires your approval.";
pub const GH_SETTING_APPROVAL_REASON: &str =
    "This GitHub CLI command modifies GitHub settings, secrets, permissions, or authentication; it requires your approval.";
pub const GH_PUBLISH_APPROVAL_REASON: &str =
    "This GitHub CLI command publishes or updates content on GitHub (or triggers a workflow/release); it requires your approval.";
pub const GH_UNKNOWN_WRITE_APPROVAL_REASON: &str =
    "This GitHub CLI command could not be verified as read-only (unknown or dynamic subcommand/flags) and fails closed; it requires your approval.";

/// Risk tier for a `gh` shell invocation, ordered by escalation priority.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GhRisk {
    /// Permanent deletion (highest risk — never rememberable).
    Delete,
    /// Pull request merge.
    Merge,
    /// Settings, secrets, variables, rulesets, permissions, or auth changes.
    Setting,
    /// Publishing content, comments, reviews, releases, or triggering workflows.
    Publish,
    /// Unknown, dynamic, or unresolvable `gh` invocation (fail closed).
    UnknownWrite,
}

impl GhRisk {
    /// Escalation rank: permanent deletion always dominates compound commands.
    pub const fn severity(self) -> u8 {
        match self {
            Self::Delete => 5,
            Self::Merge => 4,
            Self::Setting => 3,
            Self::Publish => 2,
            Self::UnknownWrite => 1,
        }
    }

    pub const fn default_reason(self) -> &'static str {
        match self {
            Self::Delete => GH_DELETE_APPROVAL_REASON,
            Self::Merge => GH_MERGE_APPROVAL_REASON,
            Self::Setting => GH_SETTING_APPROVAL_REASON,
            Self::Publish => GH_PUBLISH_APPROVAL_REASON,
            Self::UnknownWrite => GH_UNKNOWN_WRITE_APPROVAL_REASON,
        }
    }

    pub const fn grant_suffix(self) -> &'static str {
        match self {
            Self::Delete => "delete",
            Self::Merge => "merge",
            Self::Setting => "setting",
            Self::Publish => "publish",
            Self::UnknownWrite => "unknown",
        }
    }
}

/// Classification details for a `gh` command that requires human approval.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct GhApprovalFinding {
    pub risk: GhRisk,
    pub action_kind: ActionKind,
    pub reason: String,
    pub summary: String,
}

/// Result of inspecting a shell command for `gh` CLI operations.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum GhShellDecision {
    /// The command does not invoke `gh`.
    NotGh,
    /// Every `gh` invocation (and any read-only downstream pipeline) is verified read-only.
    ReadOnly,
    /// At least one `gh` invocation mutates state, deletes data, or fails closed.
    RequiresApproval(GhApprovalFinding),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Separator {
    Pipe,
    And,
    Or,
    Seq,
    Bg,
    Newline,
    Subshell,
}

#[derive(Clone, Debug)]
struct LexToken {
    value: String,
    dynamic: bool,
    quoted: bool,
    is_redirection_op: bool,
}

#[derive(Clone, Debug)]
struct Segment {
    tokens: Vec<LexToken>,
    separator_after: Option<Separator>,
    overflowed: bool,
}

#[derive(Clone, Debug)]
struct LexOutput {
    segments: Vec<Segment>,
    embedded: Vec<String>,
    overflowed: bool,
}

fn is_unicode_single_quote(c: char) -> bool {
    matches!(c, '\u{2018}' | '\u{2019}' | '\u{FF07}')
}

fn is_unicode_double_quote(c: char) -> bool {
    matches!(c, '\u{201C}' | '\u{201D}' | '\u{FF02}')
}

fn is_shell_space(c: char) -> bool {
    c == ' ' || c == '\t' || c == '\x0B' || c == '\x0C' || c == '\r' || crate::exec::scan::is_js_space(c) && c != '\n'
}

fn decode_hex_escape(chars: &[char], start: usize, max_digits: usize) -> Option<(char, usize)> {
    let mut digits = String::new();
    let mut j = start;
    while j < chars.len() && digits.len() < max_digits && chars[j].is_ascii_hexdigit() {
        digits.push(chars[j]);
        j += 1;
    }
    if digits.is_empty() {
        return None;
    }
    let cp = u32::from_str_radix(&digits, 16).ok()?;
    let ch = char::from_u32(cp).unwrap_or('\u{FFFD}');
    Some((ch, j - start))
}

fn decode_braced_hex_escape(chars: &[char], start: usize) -> Option<(char, usize)> {
    if chars.get(start) != Some(&'{') {
        return None;
    }
    let mut digits = String::new();
    let mut j = start + 1;
    while j < chars.len() && chars[j] != '}' && digits.len() < 8 {
        if !chars[j].is_ascii_hexdigit() {
            return None;
        }
        digits.push(chars[j]);
        j += 1;
    }
    if digits.is_empty() || chars.get(j) != Some(&'}') {
        return None;
    }
    let cp = u32::from_str_radix(&digits, 16).ok()?;
    let ch = char::from_u32(cp).unwrap_or('\u{FFFD}');
    Some((ch, (j + 1) - start))
}

fn decode_ansi_c_escape(chars: &[char], i: usize) -> (char, usize) {
    let Some(&next) = chars.get(i + 1) else {
        return ('\\', 1);
    };
    match next {
        'n' => ('\n', 2),
        'r' => ('\r', 2),
        't' => ('\t', 2),
        'a' => ('\x07', 2),
        'b' => ('\x08', 2),
        'e' | 'E' => ('\x1B', 2),
        'f' => ('\x0C', 2),
        'v' => ('\x0B', 2),
        '\\' => ('\\', 2),
        '\'' => ('\'', 2),
        '"' => ('"', 2),
        'x' => match decode_hex_escape(chars, i + 2, 2) {
            Some((ch, used)) => (ch, 2 + used),
            None => ('x', 2),
        },
        'u' => match decode_braced_hex_escape(chars, i + 2).or_else(|| decode_hex_escape(chars, i + 2, 4)) {
            Some((ch, used)) => (ch, 2 + used),
            None => ('u', 2),
        },
        'U' => match decode_hex_escape(chars, i + 2, 8) {
            Some((ch, used)) => (ch, 2 + used),
            None => ('U', 2),
        },
        '0'..='7' => {
            let mut digits = String::new();
            let mut j = i + 1;
            let limit = if next == '0' { 4 } else { 3 };
            while j < chars.len() && digits.len() < limit && matches!(chars[j], '0'..='7') {
                digits.push(chars[j]);
                j += 1;
            }
            let cp = u32::from_str_radix(&digits, 8).unwrap_or(0);
            (char::from_u32(cp).unwrap_or('\u{FFFD}'), j - i)
        }
        other => (other, 2),
    }
}

fn decode_powershell_backtick(chars: &[char], i: usize, in_double_quote: bool) -> Option<(Option<char>, usize)> {
    let &next = chars.get(i + 1)?;
    match next {
        '\n' => Some((None, 2)),
        '\r' if chars.get(i + 2) == Some(&'\n') => Some((None, 3)),
        'u' => match decode_braced_hex_escape(chars, i + 2) {
            Some((ch, used)) => Some((Some(ch), 2 + used)),
            None => Some((Some('u'), 2)),
        },
        'n' if in_double_quote => Some((Some('\n'), 2)),
        'r' if in_double_quote => Some((Some('\r'), 2)),
        't' if in_double_quote => Some((Some('\t'), 2)),
        '0' if in_double_quote => Some((Some('\0'), 2)),
        'a' if in_double_quote => Some((Some('\x07'), 2)),
        'b' if in_double_quote => Some((Some('\x08'), 2)),
        'f' if in_double_quote => Some((Some('\x0C'), 2)),
        'v' if in_double_quote => Some((Some('\x0B'), 2)),
        other => Some((Some(other), 2)),
    }
}

fn extract_balanced_parens(chars: &[char], open_paren: usize) -> Option<(String, usize)> {
    let n = chars.len();
    let mut depth = 1usize;
    let mut j = open_paren + 1;
    let mut in_single = false;
    let mut in_double = false;
    while j < n {
        let c = chars[j];
        if !in_single && c == '\\' && j + 1 < n {
            j += 2;
            continue;
        }
        if !in_double && (c == '\'' || is_unicode_single_quote(c)) {
            in_single = !in_single;
            j += 1;
            continue;
        }
        if !in_single && (c == '"' || is_unicode_double_quote(c)) {
            in_double = !in_double;
            j += 1;
            continue;
        }
        if !in_single && !in_double {
            if c == '(' {
                depth = depth.saturating_add(1);
            } else if c == ')' {
                depth -= 1;
                if depth == 0 {
                    let body: String = chars[open_paren + 1..j].iter().collect();
                    return Some((body, j + 1));
                }
            }
        }
        j += 1;
    }
    None
}

fn is_posix_backtick_subst(chars: &[char], open_bt: usize) -> Option<(String, usize)> {
    let n = chars.len();
    let mut j = open_bt + 1;
    if j >= n || chars[j] == '\n' || chars[j] == '\r' {
        return None;
    }
    let mut body = String::new();
    while j < n {
        let c = chars[j];
        if c == '\\' && j + 1 < n && matches!(chars[j + 1], '$' | '`' | '\\' | '\n') {
            if chars[j + 1] != '\n' {
                body.push(chars[j + 1]);
            }
            j += 2;
            continue;
        }
        if c == '`' {
            let trimmed = body.trim();
            // A backtick pair containing a command (multiple chars or whitespace) is treated as
            // POSIX command substitution; single-char escapes like `` `g`h `` fall through to
            // PowerShell backtick decoding.
            if trimmed.len() >= 2 {
                return Some((body, j + 1));
            }
            return None;
        }
        body.push(c);
        j += 1;
    }
    None
}

struct PendingHeredoc {
    delim: String,
    strip_tabs: bool,
    quoted: bool,
}

fn parse_heredoc_op(chars: &[char], start: usize) -> Option<(PendingHeredoc, usize)> {
    let hdr = crate::exec::scan::parse_heredoc_header(chars, start)?;
    Some((PendingHeredoc { delim: hdr.delim, strip_tabs: hdr.strip_tabs, quoted: hdr.quoted }, hdr.len))
}

fn extract_substitutions_from_text(text: &str, out: &mut Vec<String>) {
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    let mut i = 0;
    while i < n {
        if chars[i] == '\\' && i + 1 < n {
            i += 2;
            continue;
        }
        if chars[i] == '$'
            && i + 1 < n
            && chars[i + 1] == '('
            && let Some((body, next)) = extract_balanced_parens(&chars, i + 1)
        {
            if !body.trim().is_empty() {
                out.push(body);
            }
            i = next;
            continue;
        }
        if chars[i] == '`' {
            let mut j = i + 1;
            let mut body = String::new();
            let mut closed = false;
            while j < n {
                if chars[j] == '\\' && j + 1 < n {
                    body.push(chars[j + 1]);
                    j += 2;
                    continue;
                }
                if chars[j] == '`' {
                    closed = true;
                    break;
                }
                body.push(chars[j]);
                j += 1;
            }
            if closed && !body.trim().is_empty() {
                out.push(body);
                i = j + 1;
                continue;
            }
        }
        i += 1;
    }
}

fn is_shell_interpreter_segment(tokens: &[LexToken]) -> bool {
    let peeled = peel_command_prefix(tokens);
    let Some(first) = peeled.first() else { return false };
    matches!(bare_exec_name(&first.value).as_str(), "sh" | "bash" | "zsh" | "dash" | "ksh" | "pwsh" | "powershell" | "cmd")
}

/// Single-pass shell-aware lexer handling POSIX quotes, ANSI-C `$'...'`, Unicode smart quotes,
/// backslash and `\u`/`\U` escapes, PowerShell backtick escapes & splatting, heredocs,
/// PowerShell here-strings, line continuations, braces, redirections, and compound separators.
fn lex_command(command: &str) -> LexOutput {
    if command.len() > MAX_COMMAND_BYTES {
        return LexOutput { segments: Vec::new(), embedded: Vec::new(), overflowed: true };
    }
    let chars: Vec<char> = command.chars().collect();
    let n = chars.len();
    let mut segments: Vec<Segment> = Vec::new();
    let mut embedded: Vec<String> = Vec::new();
    let mut cur_tokens: Vec<LexToken> = Vec::new();
    let mut cur_val = String::new();
    let mut cur_has_token = false;
    let mut cur_dynamic = false;
    let mut cur_quoted = false;
    let mut cur_overflow = false;
    let mut global_overflow = false;
    let mut pending_heredocs: Vec<PendingHeredoc> = Vec::new();

    let flush_token = |tokens: &mut Vec<LexToken>, val: &mut String, has: &mut bool, dyn_flag: &mut bool, quoted: &mut bool, overflow: &mut bool| {
        if !*has {
            return;
        }
        if tokens.len() >= MAX_TOKENS_PER_SEGMENT {
            *overflow = true;
        } else {
            tokens.push(LexToken { value: std::mem::take(val), dynamic: *dyn_flag, quoted: *quoted, is_redirection_op: false });
        }
        val.clear();
        *has = false;
        *dyn_flag = false;
        *quoted = false;
    };

    let flush_segment = |segments: &mut Vec<Segment>, tokens: &mut Vec<LexToken>, overflow: &mut bool, sep: Option<Separator>, global_overflow: &mut bool| {
        if tokens.is_empty() && !*overflow {
            return;
        }
        if segments.len() >= MAX_SEGMENTS {
            *global_overflow = true;
            tokens.clear();
            *overflow = false;
            return;
        }
        segments.push(Segment { tokens: std::mem::take(tokens), separator_after: sep, overflowed: *overflow });
        *overflow = false;
    };

    let mut i = 0;
    while i < n {
        let c = chars[i];

        // PowerShell block comment `<# ... #>`
        if !cur_has_token && c == '<' && i + 1 < n && chars[i + 1] == '#' {
            let mut j = i + 2;
            while j + 1 < n && !(chars[j] == '#' && chars[j + 1] == '>') {
                j += 1;
            }
            if j + 1 < n {
                i = j + 2;
                continue;
            }
        }

        // Line comment `# ...` at token start
        if !cur_has_token && c == '#' {
            while i < n && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }

        // PowerShell here-strings `@'...'@` and `@"..."@`
        if !cur_has_token && c == '@' && i + 1 < n && (chars[i + 1] == '\'' || chars[i + 1] == '"') {
            let q = chars[i + 1];
            let mut k = i + 2;
            while k < n && (chars[k] == ' ' || chars[k] == '\t') {
                k += 1;
            }
            if k < n && (chars[k] == '\n' || (chars[k] == '\r' && k + 1 < n && chars[k + 1] == '\n')) {
                let body_start = if chars[k] == '\r' { k + 2 } else { k + 1 };
                let mut j = body_start;
                let mut found = None;
                while j < n {
                    let at_line_start = j == body_start || chars[j - 1] == '\n';
                    if at_line_start && j + 1 < n && chars[j] == q && chars[j + 1] == '@' {
                        found = Some((j, j + 2));
                        break;
                    }
                    j += 1;
                }
                if let Some((body_end, after_end)) = found {
                    let body: String = chars[body_start..body_end].iter().collect();
                    if q == '"' {
                        extract_substitutions_from_text(&body, &mut embedded);
                    }
                    cur_has_token = true;
                    cur_quoted = true;
                    cur_val.push_str(&body);
                    flush_token(&mut cur_tokens, &mut cur_val, &mut cur_has_token, &mut cur_dynamic, &mut cur_quoted, &mut cur_overflow);
                    i = after_end;
                    continue;
                }
            }
        }

        // Whitespace (except newline)
        if is_shell_space(c) {
            flush_token(&mut cur_tokens, &mut cur_val, &mut cur_has_token, &mut cur_dynamic, &mut cur_quoted, &mut cur_overflow);
            i += 1;
            continue;
        }

        // Newline: consume any pending heredoc bodies before starting the next command
        if c == '\n' {
            flush_token(&mut cur_tokens, &mut cur_val, &mut cur_has_token, &mut cur_dynamic, &mut cur_quoted, &mut cur_overflow);
            if !pending_heredocs.is_empty() {
                let exec_heredoc = is_shell_interpreter_segment(&cur_tokens);
                let mut at = i;
                for hd in pending_heredocs.drain(..) {
                    if let Some((body_end, next_at)) = crate::exec::scan::find_heredoc_delimiter(&chars, at, &hd.delim, hd.strip_tabs) {
                        let body_start = if at < n && chars[at] == '\n' { at + 1 } else { at };
                        let body: String = chars[body_start.min(body_end)..body_end].iter().collect();
                        if exec_heredoc {
                            if !body.trim().is_empty() {
                                embedded.push(body);
                            }
                        } else if !hd.quoted {
                            extract_substitutions_from_text(&body, &mut embedded);
                        }
                        at = next_at;
                    } else {
                        // Unclosed heredoc: fail closed on dynamic content
                        cur_overflow = true;
                        at = n;
                        break;
                    }
                }
                flush_segment(&mut segments, &mut cur_tokens, &mut cur_overflow, Some(Separator::Newline), &mut global_overflow);
                i = at;
                continue;
            }
            flush_segment(&mut segments, &mut cur_tokens, &mut cur_overflow, Some(Separator::Newline), &mut global_overflow);
            i += 1;
            continue;
        }

        // Compound separators & subshell boundaries
        if c == ';' {
            flush_token(&mut cur_tokens, &mut cur_val, &mut cur_has_token, &mut cur_dynamic, &mut cur_quoted, &mut cur_overflow);
            flush_segment(&mut segments, &mut cur_tokens, &mut cur_overflow, Some(Separator::Seq), &mut global_overflow);
            i += 1;
            continue;
        }
        if c == '|' {
            flush_token(&mut cur_tokens, &mut cur_val, &mut cur_has_token, &mut cur_dynamic, &mut cur_quoted, &mut cur_overflow);
            if i + 1 < n && chars[i + 1] == '|' {
                flush_segment(&mut segments, &mut cur_tokens, &mut cur_overflow, Some(Separator::Or), &mut global_overflow);
                i += 2;
            } else if i + 1 < n && chars[i + 1] == '&' {
                flush_segment(&mut segments, &mut cur_tokens, &mut cur_overflow, Some(Separator::Pipe), &mut global_overflow);
                i += 2;
            } else {
                flush_segment(&mut segments, &mut cur_tokens, &mut cur_overflow, Some(Separator::Pipe), &mut global_overflow);
                i += 1;
            }
            continue;
        }
        if c == '&' {
            if i + 1 < n && chars[i + 1] == '&' {
                flush_token(&mut cur_tokens, &mut cur_val, &mut cur_has_token, &mut cur_dynamic, &mut cur_quoted, &mut cur_overflow);
                flush_segment(&mut segments, &mut cur_tokens, &mut cur_overflow, Some(Separator::And), &mut global_overflow);
                i += 2;
                continue;
            }
            if i + 1 < n && chars[i + 1] == '>' {
                flush_token(&mut cur_tokens, &mut cur_val, &mut cur_has_token, &mut cur_dynamic, &mut cur_quoted, &mut cur_overflow);
                let len = if i + 2 < n && chars[i + 2] == '>' { 3 } else { 2 };
                let op: String = chars[i..i + len].iter().collect();
                if cur_tokens.len() < MAX_TOKENS_PER_SEGMENT {
                    cur_tokens.push(LexToken { value: op, dynamic: false, quoted: false, is_redirection_op: true });
                } else {
                    cur_overflow = true;
                }
                i += len;
                continue;
            }
            // PowerShell call operator `& cmd` at start of segment vs background `&`
            let at_cmd_start = !cur_has_token && cur_tokens.is_empty();
            if at_cmd_start {
                i += 1;
                continue;
            }
            flush_token(&mut cur_tokens, &mut cur_val, &mut cur_has_token, &mut cur_dynamic, &mut cur_quoted, &mut cur_overflow);
            flush_segment(&mut segments, &mut cur_tokens, &mut cur_overflow, Some(Separator::Bg), &mut global_overflow);
            i += 1;
            continue;
        }
        if c == '(' || c == ')' {
            flush_token(&mut cur_tokens, &mut cur_val, &mut cur_has_token, &mut cur_dynamic, &mut cur_quoted, &mut cur_overflow);
            flush_segment(&mut segments, &mut cur_tokens, &mut cur_overflow, Some(Separator::Subshell), &mut global_overflow);
            i += 1;
            continue;
        }
        // Standalone group braces `{` and `}` at token boundary
        if !cur_has_token && (c == '{' || c == '}') && chars.get(i + 1).is_none_or(|&nx| is_shell_space(nx) || matches!(nx, '\n' | ';' | '|' | '&' | ')')) {
            i += 1;
            continue;
        }

        // Process substitutions `<(...)` and `>(...)`
        if (c == '<' || c == '>') && i + 1 < n && chars[i + 1] == '(' {
            if let Some((body, next)) = extract_balanced_parens(&chars, i + 1) {
                if !body.trim().is_empty() {
                    embedded.push(body);
                }
                cur_has_token = true;
                cur_dynamic = true;
                i = next;
                continue;
            }
            cur_has_token = true;
            cur_dynamic = true;
            i += 2;
            continue;
        }

        // Redirections and heredocs (`<<`, `<<<`, `>`, `>>`, `<`, `<>`, `2>&1`, `>&2`, `>|`)
        if c == '<' || c == '>' {
            // Check if current accumulated token is purely an fd number like `2` in `2>&1` or `2>/dev/null`
            let fd_prefix = cur_has_token && !cur_quoted && !cur_val.is_empty() && cur_val.bytes().all(|b| b.is_ascii_digit());
            if fd_prefix {
                cur_val.clear();
                cur_has_token = false;
                cur_dynamic = false;
            } else {
                flush_token(&mut cur_tokens, &mut cur_val, &mut cur_has_token, &mut cur_dynamic, &mut cur_quoted, &mut cur_overflow);
            }
            if c == '<' && i + 1 < n && chars[i + 1] == '<' {
                if i + 2 < n && chars[i + 2] == '<' {
                    // Here-string `<<<`
                    if cur_tokens.len() < MAX_TOKENS_PER_SEGMENT {
                        cur_tokens.push(LexToken { value: "<<<".to_owned(), dynamic: false, quoted: false, is_redirection_op: true });
                    } else {
                        cur_overflow = true;
                    }
                    i += 3;
                    continue;
                }
                if let Some((hd, len)) = parse_heredoc_op(&chars, i) {
                    pending_heredocs.push(hd);
                    i += len;
                    continue;
                }
            }
            let start = i;
            i += 1;
            if i < n && matches!(chars[i], '>' | '<' | '&' | '|') {
                i += 1;
            }
            // Consume fd target attached to `>&1` / `<&0` / `>&-`
            let mut has_attached_fd = false;
            if i > start + 1 && chars[i - 1] == '&' {
                while i < n && (chars[i].is_ascii_digit() || chars[i] == '-') {
                    has_attached_fd = true;
                    i += 1;
                }
            }
            if !has_attached_fd {
                let op: String = chars[start..i].iter().collect();
                if cur_tokens.len() < MAX_TOKENS_PER_SEGMENT {
                    cur_tokens.push(LexToken { value: op, dynamic: false, quoted: false, is_redirection_op: true });
                } else {
                    cur_overflow = true;
                }
            }
            continue;
        }

        // ANSI-C `$'...'` and `$"..."`
        if c == '$'
            && i + 1 < n
            && (chars[i + 1] == '\'' || chars[i + 1] == '"' || is_unicode_single_quote(chars[i + 1]) || is_unicode_double_quote(chars[i + 1]))
        {
            let open_q = chars[i + 1];
            let is_single = open_q == '\'' || is_unicode_single_quote(open_q);
            cur_has_token = true;
            cur_quoted = true;
            i += 2;
            let mut closed = false;
            while i < n {
                let ch = chars[i];
                if (is_single && (ch == '\'' || is_unicode_single_quote(ch))) || (!is_single && (ch == '"' || is_unicode_double_quote(ch))) {
                    closed = true;
                    i += 1;
                    break;
                }
                if ch == '\\' {
                    let (decoded, step) = decode_ansi_c_escape(&chars, i);
                    cur_val.push(decoded);
                    i += step;
                    continue;
                }
                if !is_single && ch == '$' {
                    cur_dynamic = true;
                }
                cur_val.push(ch);
                i += 1;
            }
            if !closed {
                cur_dynamic = true;
            }
            continue;
        }

        // Command substitution `$(...)`
        if c == '$' && i + 1 < n && chars[i + 1] == '(' {
            cur_has_token = true;
            cur_dynamic = true;
            if let Some((body, next)) = extract_balanced_parens(&chars, i + 1) {
                if !body.trim().is_empty() {
                    embedded.push(body);
                }
                cur_val.push_str("$(");
                cur_val.push(')');
                i = next;
            } else {
                cur_val.push_str("$(");
                i += 2;
            }
            continue;
        }

        // Variable expansion `$VAR`, `${VAR}`, `$env:VAR`
        if c == '$' {
            cur_has_token = true;
            cur_dynamic = true;
            if i + 1 < n && chars[i + 1] == '{' {
                let mut j = i + 2;
                let mut depth = 1usize;
                while j < n && depth > 0 {
                    if chars[j] == '{' {
                        depth += 1;
                    } else if chars[j] == '}' {
                        depth -= 1;
                    }
                    j += 1;
                }
                let raw: String = chars[i..j].iter().collect();
                cur_val.push_str(&raw);
                i = j;
            } else {
                cur_val.push('$');
                i += 1;
            }
            continue;
        }

        // PowerShell splatting `@args` at token start
        if !cur_has_token && c == '@' && i + 1 < n && (chars[i + 1].is_ascii_alphabetic() || chars[i + 1] == '_') {
            cur_has_token = true;
            cur_dynamic = true;
            cur_val.push('@');
            i += 1;
            continue;
        }

        // Windows cmd `%VAR%` expansion
        if c == '%' && i + 1 < n && (chars[i + 1].is_ascii_alphabetic() || chars[i + 1] == '_') {
            let mut j = i + 2;
            while j < n && (chars[j].is_ascii_alphanumeric() || chars[j] == '_') {
                j += 1;
            }
            if j < n && chars[j] == '%' {
                cur_has_token = true;
                cur_dynamic = true;
                let raw: String = chars[i..=j].iter().collect();
                cur_val.push_str(&raw);
                i = j + 1;
                continue;
            }
        }

        // Backslash escape or line continuation outside quotes
        if c == '\\' {
            if i + 1 < n && chars[i + 1] == '\n' {
                i += 2;
                continue;
            }
            if i + 1 < n && chars[i + 1] == '\r' && i + 2 < n && chars[i + 2] == '\n' {
                i += 3;
                continue;
            }
            // Preserve Windows drive/path backslashes like `C:\Program Files\gh.exe` or `.\gh.exe`
            let in_unquoted_win_path = cur_tokens
                .iter()
                .rev()
                .take(6)
                .try_fold(false, |_, tok| {
                    if tok.quoted || tok.value.starts_with('-') || has_windows_exec_ext(&tok.value) {
                        Err(false)
                    } else if is_unquoted_windows_drive_prefix(&tok.value) {
                        Err(true)
                    } else {
                        Ok(false)
                    }
                })
                .unwrap_or_else(|found| found);
            let is_win_path_sep = (cur_val.len() == 2 && cur_val.as_bytes()[0].is_ascii_alphabetic() && cur_val.as_bytes()[1] == b':')
                || cur_val == "."
                || cur_val == ".."
                || cur_val.contains(":\\")
                || in_unquoted_win_path;
            if is_win_path_sep {
                cur_has_token = true;
                cur_val.push('\\');
                i += 1;
                continue;
            }
            if i + 1 < n {
                cur_has_token = true;
                cur_val.push(chars[i + 1]);
                i += 2;
                continue;
            }
            cur_has_token = true;
            cur_val.push('\\');
            i += 1;
            continue;
        }

        // Backtick: either POSIX command substitution `` `...` `` or PowerShell backtick escape / line continuation
        if c == '`' {
            if let Some((body, next)) = is_posix_backtick_subst(&chars, i) {
                let at_subst_boundary = !cur_has_token
                    || cur_val.ends_with(['=', ':', ','])
                    || chars.get(next).is_none_or(|&nx| is_shell_space(nx) || matches!(nx, '\n' | '\r' | ';' | '|' | '&' | ')' | '"' | '\''));
                if !body.trim().is_empty() {
                    embedded.push(body);
                }
                if at_subst_boundary {
                    cur_has_token = true;
                    cur_dynamic = true;
                    i = next;
                    continue;
                }
                // Mid-token pair where the closing backtick is followed by identifier chars (e.g.
                // PowerShell `` g`h r`epo d`elete `` or `` git p`ush -`f ``): we already extracted
                // the inner text into `embedded` above so mid-token POSIX substitutions like
                // `` echo x`gh ...`y `` are still inspected, while letting PowerShell backtick
                // decoding produce clean non-dynamic tokens below.
            }
            if let Some((decoded, step)) = decode_powershell_backtick(&chars, i, false) {
                match decoded {
                    Some(ch) => {
                        cur_has_token = true;
                        cur_val.push(ch);
                    }
                    None => {
                        // PowerShell line continuation `` `\n `` acts as separator if we had a token
                        flush_token(&mut cur_tokens, &mut cur_val, &mut cur_has_token, &mut cur_dynamic, &mut cur_quoted, &mut cur_overflow);
                    }
                }
                i += step;
                continue;
            }
            cur_has_token = true;
            cur_val.push('`');
            i += 1;
            continue;
        }

        // Single quotes (POSIX `'...'` or Unicode curly/fullwidth single quotes)
        if c == '\'' || is_unicode_single_quote(c) {
            cur_has_token = true;
            cur_quoted = true;
            i += 1;
            let mut closed = false;
            while i < n {
                let ch = chars[i];
                if ch == '\'' || is_unicode_single_quote(ch) {
                    // PowerShell doubled single quote `''` inside single quotes
                    if ch == '\''
                        && chars.get(i + 1) == Some(&'\'')
                        && !chars.get(i + 2).is_none_or(|&nx| is_shell_space(nx) || matches!(nx, ';' | '|' | '&' | '\n'))
                    {
                        cur_val.push('\'');
                        i += 2;
                        continue;
                    }
                    closed = true;
                    i += 1;
                    break;
                }
                cur_val.push(ch);
                i += 1;
            }
            if !closed {
                cur_dynamic = true;
            }
            continue;
        }

        // Double quotes (POSIX `"..."` or Unicode curly/fullwidth double quotes)
        if c == '"' || is_unicode_double_quote(c) {
            cur_has_token = true;
            cur_quoted = true;
            i += 1;
            let mut closed = false;
            while i < n {
                let ch = chars[i];
                if ch == '"' || is_unicode_double_quote(ch) {
                    closed = true;
                    i += 1;
                    break;
                }
                if ch == '\\' && i + 1 < n {
                    let nx = chars[i + 1];
                    if nx == '\n' {
                        i += 2;
                        continue;
                    }
                    if nx == '\r' && i + 2 < n && chars[i + 2] == '\n' {
                        i += 3;
                        continue;
                    }
                    if matches!(nx, '"' | '\\' | '$' | '`') {
                        cur_val.push(nx);
                        i += 2;
                        continue;
                    }
                    if matches!(nx, 'u' | 'U') {
                        let (decoded, step) = decode_ansi_c_escape(&chars, i);
                        cur_val.push(decoded);
                        i += step;
                        continue;
                    }
                    cur_val.push('\\');
                    cur_val.push(nx);
                    i += 2;
                    continue;
                }
                if ch == '`' {
                    if let Some((body, next)) = is_posix_backtick_subst(&chars, i) {
                        cur_dynamic = true;
                        if !body.trim().is_empty() {
                            embedded.push(body);
                        }
                        i = next;
                        continue;
                    }
                    if let Some((decoded, step)) = decode_powershell_backtick(&chars, i, true) {
                        if let Some(dch) = decoded {
                            cur_val.push(dch);
                        }
                        i += step;
                        continue;
                    }
                }
                if ch == '$' {
                    cur_dynamic = true;
                    if i + 1 < n
                        && chars[i + 1] == '('
                        && let Some((body, next)) = extract_balanced_parens(&chars, i + 1)
                    {
                        if !body.trim().is_empty() {
                            embedded.push(body);
                        }
                        cur_val.push_str("$()");
                        i = next;
                        continue;
                    }
                }
                cur_val.push(ch);
                i += 1;
            }
            if !closed {
                cur_dynamic = true;
            }
            continue;
        }

        cur_has_token = true;
        cur_val.push(c);
        i += 1;
    }

    flush_token(&mut cur_tokens, &mut cur_val, &mut cur_has_token, &mut cur_dynamic, &mut cur_quoted, &mut cur_overflow);
    flush_segment(&mut segments, &mut cur_tokens, &mut cur_overflow, None, &mut global_overflow);

    LexOutput { segments, embedded, overflowed: global_overflow }
}

/// Normalizes an executable token to its lowercase bare name without path/drive prefix or Windows
/// executable extensions.
fn bare_exec_name(token: &str) -> String {
    let trimmed = token.trim();
    let tail = trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed);
    let lower = tail.to_ascii_lowercase();
    for ext in [".exe", ".cmd", ".bat", ".com", ".ps1"] {
        if let Some(stem) = lower.strip_suffix(ext) {
            return stem.to_owned();
        }
    }
    lower
}

fn is_env_assignment(token: &LexToken) -> bool {
    if token.quoted {
        return false;
    }
    let Some((lhs, _)) = token.value.split_once('=') else {
        return false;
    };
    !lhs.is_empty() && lhs.bytes().enumerate().all(|(idx, b)| b == b'_' || b.is_ascii_alphabetic() || (idx > 0 && b.is_ascii_digit()))
}

fn is_shell_wrapper(name: &str) -> bool {
    matches!(
        name,
        "env"
            | "sudo"
            | "doas"
            | "pkexec"
            | "gsudo"
            | "command"
            | "builtin"
            | "exec"
            | "nohup"
            | "nice"
            | "ionice"
            | "timeout"
            | "stdbuf"
            | "time"
            | "caffeinate"
            | "xargs"
            | "parallel"
            | "busybox"
            | "setsid"
            | "chrt"
            | "taskset"
            | "watch"
    )
}

fn wrapper_flag_takes_value(wrapper: &str, flag: &str) -> bool {
    match wrapper {
        "env" => matches!(flag, "-u" | "--unset" | "-C" | "--chdir" | "-S" | "--split-string" | "--block-signal" | "--default-signal" | "--ignore-signal"),
        "sudo" | "doas" | "gsudo" => matches!(flag, "-u" | "-g" | "-C" | "-D" | "-h" | "-p" | "-r" | "-t" | "-T" | "-U"),
        "timeout" => matches!(flag, "-k" | "--kill-after" | "-s" | "--signal"),
        "nice" => matches!(flag, "-n" | "--adjustment"),
        "xargs" => matches!(flag, "-I" | "-J" | "-L" | "-n" | "-P" | "-s" | "-d" | "-E" | "-a" | "--replace" | "--max-args" | "--max-procs" | "--delimiter"),
        "stdbuf" => matches!(flag, "-i" | "-o" | "-e"),
        "watch" => matches!(flag, "-n" | "--interval"),
        _ => false,
    }
}

/// Removes redirection operators and their targets from a segment's tokens.
fn strip_redirections(tokens: &[LexToken]) -> Vec<&LexToken> {
    let mut out = Vec::with_capacity(tokens.len());
    let mut i = 0;
    while i < tokens.len() {
        if tokens[i].is_redirection_op {
            i += if i + 1 < tokens.len() { 2 } else { 1 };
            continue;
        }
        out.push(&tokens[i]);
        i += 1;
    }
    out
}

/// Peels leading shell keywords (`if`, `then`, `else`, `elif`, `do`, `!`), redirections, env
/// assignments, and command wrappers (`env`, `sudo`, `command`, `xargs`, etc.) from `tokens`.
fn peel_command_prefix(tokens: &[LexToken]) -> Vec<&LexToken> {
    let mut clean = strip_redirections(tokens);
    let mut idx = 0;
    while idx < clean.len() {
        let tok = clean[idx];
        let low = tok.value.to_ascii_lowercase();
        if !tok.quoted && matches!(low.as_str(), "if" | "then" | "else" | "elif" | "do" | "!" | "{" | "time" | ".") {
            idx += 1;
            continue;
        }
        if is_env_assignment(tok) {
            idx += 1;
            continue;
        }
        let name = bare_exec_name(&tok.value);
        if is_shell_wrapper(&name) {
            idx += 1;
            while idx < clean.len() {
                let arg = clean[idx];
                if arg.value == "--" {
                    idx += 1;
                    break;
                }
                if name == "env" && is_env_assignment(arg) {
                    idx += 1;
                    continue;
                }
                if name == "timeout" && !arg.value.starts_with('-') && crate::exec::scan::is_duration(&arg.value) {
                    idx += 1;
                    continue;
                }
                if !arg.value.starts_with(['-', '+']) {
                    break;
                }
                if wrapper_flag_takes_value(&name, &arg.value) && idx + 1 < clean.len() {
                    idx += 2;
                } else {
                    idx += 1;
                }
            }
            continue;
        }
        // Re-align unquoted Windows drive paths containing spaces (e.g. `C:\Program Files\GitHub CLI\gh.exe`)
        if !tok.quoted && is_unquoted_windows_drive_prefix(&tok.value) && !has_windows_exec_ext(&tok.value) {
            let max_look = (idx + 6).min(clean.len());
            if let Some(exec_idx) = (idx + 1..max_look).find(|&k| {
                let cand = clean[k];
                !cand.quoted && !cand.value.starts_with('-') && has_windows_exec_ext(&cand.value)
            }) {
                idx = exec_idx;
                continue;
            }
        }
        break;
    }
    clean.drain(0..idx);
    clean
}

fn is_unquoted_windows_drive_prefix(val: &str) -> bool {
    let b = val.as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/')
}

fn has_windows_exec_ext(val: &str) -> bool {
    let low = val.to_ascii_lowercase();
    [".exe", ".cmd", ".bat", ".com", ".ps1"].iter().any(|ext| low.ends_with(ext))
}

/// Extracts nested shell payloads from `eval <script>`, `sh -c <script>`, `bash -lc <script>`,
/// `pwsh -Command <script>`, `powershell -EncodedCommand <b64>`, `cmd /c <script>`, and `env -S <cmd>`.
fn extract_nested_shell_scripts(tokens: &[LexToken]) -> Vec<String> {
    let mut out = Vec::new();
    let clean = strip_redirections(tokens);
    // Check `env -S` / `--split-string` anywhere in wrapper prefix (skipping env assignments and
    // value-taking flags such as `-u <var>` or `-C <dir>`).
    for i in 0..clean.len() {
        let val = clean[i].value.as_str();
        if bare_exec_name(val) == "env" {
            let mut j = i + 1;
            while j < clean.len() {
                let arg = clean[j].value.as_str();
                if arg == "--" {
                    break;
                }
                if is_env_assignment(clean[j]) {
                    j += 1;
                    continue;
                }
                if arg == "-S" || arg == "--split-string" {
                    if let Some(next) = clean.get(j + 1) {
                        out.push(next.value.clone());
                    }
                    break;
                }
                if let Some(rest) = arg.strip_prefix("--split-string=").or_else(|| arg.strip_prefix("-S"))
                    && !rest.is_empty()
                {
                    out.push(rest.to_owned());
                    break;
                }
                if wrapper_flag_takes_value("env", arg) {
                    j += 2;
                    continue;
                }
                if !arg.starts_with('-') {
                    break;
                }
                j += 1;
            }
        }
    }

    let peeled = peel_command_prefix(tokens);
    let Some(first) = peeled.first() else { return out };
    let exec = bare_exec_name(&first.value);
    if exec == "eval" {
        let start = if peeled.get(1).is_some_and(|t| t.value == "--") { 2 } else { 1 };
        let joined = peeled[start..].iter().map(|t| t.value.as_str()).collect::<Vec<_>>().join(" ");
        if !joined.trim().is_empty() {
            out.push(joined);
        }
        return out;
    }
    if matches!(exec.as_str(), "sh" | "bash" | "zsh" | "dash" | "ksh") {
        let mut i = 1;
        while i < peeled.len() {
            let flag = peeled[i].value.as_str();
            if flag == "--" || flag == "-" {
                break;
            }
            if matches!(flag, "-o" | "+o" | "--init-file" | "--rcfile") {
                i += 2;
                continue;
            }
            let short_cluster = flag.starts_with('-') && !flag.starts_with("--") && flag.len() > 1 && flag[1..].bytes().all(|b| b.is_ascii_alphabetic());
            let is_c = flag == "-c" || flag == "--command" || (short_cluster && flag[1..].contains('c'));
            if is_c {
                let mut next = i + 1;
                if short_cluster && flag[1..].contains('o') {
                    next += 1;
                }
                if peeled.get(next).is_some_and(|t| t.value == "--") {
                    next += 1;
                }
                if let Some(script) = peeled.get(next) {
                    out.push(script.value.clone());
                }
                break;
            }
            if !flag.starts_with(['-', '+']) {
                break;
            }
            i += 1;
        }
    } else if matches!(exec.as_str(), "pwsh" | "powershell") {
        let mut i = 1;
        while i < peeled.len() {
            let low = peeled[i].value.to_ascii_lowercase();
            if matches!(low.as_str(), "-c" | "-cmd" | "-command") {
                let joined = peeled[i + 1..].iter().map(|t| t.value.as_str()).collect::<Vec<_>>().join(" ");
                if !joined.is_empty() {
                    out.push(joined);
                }
                break;
            }
            if matches!(low.as_str(), "-e" | "-ec" | "-enc" | "-encodedcommand" | "-encodedarguments") {
                if let Some(b64) = peeled.get(i + 1)
                    && let Some(decoded) = decode_utf16le_base64(&b64.value)
                {
                    out.push(decoded);
                }
                break;
            }
            i += 1;
        }
    } else if exec == "cmd" {
        let mut i = 1;
        while i < peeled.len() {
            let low = peeled[i].value.to_ascii_lowercase();
            if matches!(low.as_str(), "/c" | "/k" | "-c") {
                let joined = peeled[i + 1..].iter().map(|t| t.value.as_str()).collect::<Vec<_>>().join(" ");
                if !joined.is_empty() {
                    out.push(joined);
                }
                break;
            }
            i += 1;
        }
    }
    out
}

fn decode_utf16le_base64(raw: &str) -> Option<String> {
    use base64::Engine as _;
    let cleaned: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
    if cleaned.len() > (MAX_ENCODED_COMMAND_BYTES * 4).div_ceil(3) {
        return None;
    }
    let bytes = base64::engine::general_purpose::STANDARD.decode(cleaned.as_bytes()).ok()?;
    if bytes.is_empty() || bytes.len() > MAX_ENCODED_COMMAND_BYTES || !bytes.len().is_multiple_of(2) {
        return None;
    }
    let u16s: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|&c| u16::from_le_bytes(c)).collect();
    String::from_utf16(&u16s).ok()
}

// =================================================================================================
// 1. Force-push refusal (`git push --force`, `-f`, `--force-with-lease`, `--force-if-includes`, `+refspec`)
// =================================================================================================

fn git_global_opt_takes_value(flag: &str) -> bool {
    matches!(flag, "-C" | "-c" | "--git-dir" | "--work-tree" | "--namespace" | "--super-prefix" | "--exec-path" | "--config-env" | "--list-cmds")
}

fn git_push_opt_takes_value(flag: &str) -> bool {
    matches!(flag, "-o" | "--push-option" | "--receive-pack" | "--exec" | "--repo")
}

fn short_cluster_contains_force(flag: &str) -> bool {
    if !flag.starts_with('-') || flag.starts_with("--") || flag.len() < 2 {
        return false;
    }
    for byte in flag[1..].bytes() {
        match byte {
            // `-o` consumes the rest of the token as a push option value (e.g. `-ofoo`), not flags.
            b'o' => return false,
            b'f' => return true,
            _ => {}
        }
    }
    false
}

fn arg_is_force_refspec(val: &str) -> bool {
    // Handle both single refspecs (`+main`, `+HEAD:main`, `+:main`) and PowerShell comma-separated
    // array arguments (`origin +main,dev` or `main,+dev`).
    val.split(',').any(|item| {
        let trimmed = item.trim();
        trimmed.starts_with('+') && trimmed.len() > 1
    })
}

fn segment_is_git_force_push(tokens: &[LexToken]) -> bool {
    let peeled = peel_command_prefix(tokens);
    let Some(first) = peeled.first() else {
        return false;
    };
    if bare_exec_name(&first.value) != "git" {
        return false;
    }
    // Skip git global options before the subcommand.
    let mut i = 1;
    while i < peeled.len() {
        let arg = peeled[i].value.as_str();
        if arg == "--" {
            return false;
        }
        if git_global_opt_takes_value(arg) {
            i += 2;
            continue;
        }
        if arg.starts_with('-') {
            i += 1;
            continue;
        }
        break;
    }
    let Some(subcmd) = peeled.get(i) else {
        return false;
    };
    if !subcmd.value.eq_ignore_ascii_case("push") {
        return false;
    }
    let mut j = i + 1;
    let mut end_of_opts = false;
    while j < peeled.len() {
        let val = peeled[j].value.as_str();
        if !end_of_opts {
            if val == "--" {
                end_of_opts = true;
                j += 1;
                continue;
            }
            let low = val.to_ascii_lowercase();
            // Long force options: `--force`, `--force=*`, `--force-with-lease`, `--force-with-lease=*`,
            // `--force-if-includes`, `--force-if-includes=*` (and git long-flag prefixes like `--force-with-l`).
            if low == "--force"
                || low.starts_with("--force=")
                || low.starts_with("--force-with-lease")
                || low.starts_with("--force-if-includes")
                || low.starts_with("--force-")
            {
                return true;
            }
            if short_cluster_contains_force(val) {
                return true;
            }
            if git_push_opt_takes_value(&low) {
                j += 2;
                continue;
            }
            if val.starts_with('-') {
                j += 1;
                continue;
            }
        }
        if arg_is_force_refspec(val) {
            return true;
        }
        j += 1;
    }
    false
}

/// Returns `true` if `command` (or any compound sub-command, command substitution, heredoc, or
/// nested `sh -c`/`pwsh -Command`/`-EncodedCommand`) invokes `git push` with any force flag
/// (`--force`, `-f`, bundled `-uf`, `--force-with-lease`, `--force-if-includes`) or `+refspec`.
pub fn is_git_force_push(command: &str) -> bool {
    is_git_force_push_depth(command, 0)
}

fn is_git_force_push_depth(command: &str, depth: usize) -> bool {
    if command.trim().is_empty() {
        return false;
    }
    if depth >= MAX_NESTING_DEPTH {
        let low = command.to_ascii_lowercase();
        return low.contains("git") && low.contains("push");
    }
    let lexed = lex_command(command);
    if lexed.overflowed {
        let low = command.to_ascii_lowercase();
        return low.contains("git") && low.contains("push");
    }
    for seg in &lexed.segments {
        if seg.overflowed {
            let has_git = seg.tokens.iter().any(|t| bare_exec_name(&t.value) == "git");
            let has_push = seg.tokens.iter().any(|t| t.value.eq_ignore_ascii_case("push"));
            if has_git && has_push {
                return true;
            }
        }
        if segment_is_git_force_push(&seg.tokens) {
            return true;
        }
        for nested in extract_nested_shell_scripts(&seg.tokens) {
            if is_git_force_push_depth(&nested, depth + 1) {
                return true;
            }
        }
    }
    for sub in &lexed.embedded {
        if is_git_force_push_depth(sub, depth + 1) {
            return true;
        }
    }
    false
}

// =================================================================================================
// 2. Fail-Closed `gh` CLI Write/Delete Approval Classifier
// =================================================================================================

fn escalate(current: Option<GhApprovalFinding>, candidate: GhApprovalFinding) -> Option<GhApprovalFinding> {
    match current {
        None => Some(candidate),
        Some(existing) if candidate.risk.severity() > existing.risk.severity() => Some(candidate),
        Some(existing) => Some(existing),
    }
}

fn finding(risk: GhRisk, action_kind: ActionKind, summary: impl Into<String>) -> GhApprovalFinding {
    GhApprovalFinding { risk, action_kind, reason: risk.default_reason().to_owned(), summary: summary.into() }
}

fn classify_gh_api(args: &[&LexToken]) -> GhShellDecision {
    let mut method: Option<String> = None;
    let mut endpoint: Option<String> = None;
    let mut mutation_flag: Option<String> = None;
    let mut unknown_write: Option<String> = None;
    let mut end_of_opts = false;
    let mut i = 0;

    while i < args.len() {
        let tok = args[i];
        let val = tok.value.as_str();

        if !end_of_opts && val == "--" {
            end_of_opts = true;
            i += 1;
            continue;
        }

        // Dynamic/unresolvable unquoted token or splatted PowerShell args -> record fail-closed
        // finding without short-circuiting so a higher-risk `-X DELETE` / merge flag still wins.
        if tok.dynamic && (!tok.quoted || val.starts_with('-') || val.starts_with('@')) {
            unknown_write.get_or_insert_with(|| "gh api (dynamic arguments)".to_owned());
            i += 1;
            continue;
        }

        if !end_of_opts && val.starts_with('-') && val.len() > 1 {
            // Long flags
            if val.starts_with("--") {
                let (name, inline_val) = match val.split_once('=') {
                    Some((k, v)) => (k, Some(v)),
                    None => (val, None),
                };
                match name {
                    "--method" => {
                        if let Some(v) = inline_val {
                            if tok.dynamic {
                                unknown_write.get_or_insert_with(|| "gh api --method=<dynamic>".to_owned());
                            } else {
                                method = Some(v.to_owned());
                            }
                        } else if let Some(next) = args.get(i + 1) {
                            if next.dynamic {
                                unknown_write.get_or_insert_with(|| "gh api --method <dynamic>".to_owned());
                            } else {
                                method = Some(next.value.clone());
                            }
                            i += 2;
                            continue;
                        } else {
                            unknown_write.get_or_insert_with(|| "gh api --method (missing value)".to_owned());
                        }
                        i += 1;
                        continue;
                    }
                    "--field" | "--raw-field" | "--input" | "--raw-input" => {
                        mutation_flag.get_or_insert_with(|| format!("gh api {name}"));
                        i += if inline_val.is_none() { 2 } else { 1 };
                        continue;
                    }
                    "--header" | "--jq" | "--template" | "--cache" | "--hostname" | "--preview" => {
                        if inline_val.is_none() {
                            i += 2;
                        } else {
                            i += 1;
                        }
                        continue;
                    }
                    "--paginate" | "--slurp" | "--include" | "--silent" | "--verbose" | "--help" => {
                        i += 1;
                        continue;
                    }
                    _ => {
                        unknown_write.get_or_insert_with(|| format!("gh api {name}"));
                        i += 1;
                        continue;
                    }
                }
            }

            // Short flags (including bundled clusters such as `-XfPOST`, `-iXDELETE`, `-sfk=v`, `-iH...`)
            let bytes = val.as_bytes();
            let mut pos = 1;
            let mut consumed_next = false;
            while pos < bytes.len() {
                match bytes[pos] {
                    b'X' => {
                        let rest = &val[pos + 1..];
                        let attached = rest.strip_prefix('=').unwrap_or(rest);
                        if !attached.is_empty() {
                            if tok.dynamic {
                                unknown_write.get_or_insert_with(|| "gh api -X<dynamic>".to_owned());
                            } else {
                                method = Some(attached.to_owned());
                            }
                        } else if let Some(next) = args.get(i + 1) {
                            if next.dynamic {
                                unknown_write.get_or_insert_with(|| "gh api -X <dynamic>".to_owned());
                            } else {
                                method = Some(next.value.clone());
                            }
                            consumed_next = true;
                        } else {
                            unknown_write.get_or_insert_with(|| "gh api -X (missing value)".to_owned());
                        }
                        break;
                    }
                    b'f' | b'F' => {
                        mutation_flag.get_or_insert_with(|| format!("gh api -{}", bytes[pos] as char));
                        if pos + 1 == bytes.len() {
                            consumed_next = true;
                        }
                        break;
                    }
                    b'H' | b'q' | b't' | b'p' => {
                        if pos + 1 == bytes.len() {
                            consumed_next = true;
                        }
                        break;
                    }
                    b'i' | b'h' => {
                        pos += 1;
                    }
                    other => {
                        unknown_write.get_or_insert_with(|| format!("gh api -{}", other as char));
                        pos += 1;
                    }
                }
            }
            i += if consumed_next { 2 } else { 1 };
            continue;
        }

        // Positional argument (endpoint)
        if endpoint.is_none() {
            endpoint = Some(val.to_owned());
        }
        i += 1;
    }

    let ep_lower = endpoint.as_deref().unwrap_or_default().to_ascii_lowercase();
    let classify_endpoint_mutation = |summary: String| -> GhApprovalFinding {
        if ep_lower.ends_with("/merge") || ep_lower.contains("/merges") {
            finding(GhRisk::Merge, ActionKind::Publish, summary)
        } else if ep_lower.contains("/secrets")
            || ep_lower.contains("/variables")
            || ep_lower.contains("/rulesets")
            || ep_lower.contains("/protection")
            || ep_lower.contains("/permissions")
        {
            finding(GhRisk::Setting, ActionKind::Publish, summary)
        } else {
            finding(GhRisk::Publish, ActionKind::Publish, summary)
        }
    };

    // Resolve final risk with highest risk winning: DELETE > Merge > Setting > Publish > UnknownWrite.
    if let Some(m) = method {
        let upper = m.trim().to_ascii_uppercase();
        if upper != "GET" {
            if upper == "DELETE" || upper.split(',').any(|p| p.trim() == "DELETE") {
                return GhShellDecision::RequiresApproval(finding(GhRisk::Delete, ActionKind::Delete, format!("gh api -X {upper}")));
            }
            return GhShellDecision::RequiresApproval(classify_endpoint_mutation(format!("gh api -X {upper} {ep_lower}").trim().to_owned()));
        }
    }

    if let Some(flag_summary) = mutation_flag {
        return GhShellDecision::RequiresApproval(classify_endpoint_mutation(flag_summary));
    }

    if let Some(unknown_summary) = unknown_write {
        return GhShellDecision::RequiresApproval(finding(GhRisk::UnknownWrite, ActionKind::Publish, unknown_summary));
    }

    // `gh api graphql` without explicit query/flags is unusual and may read stdin; fail closed.
    if endpoint.as_deref().is_some_and(|e| e.trim_matches('/').eq_ignore_ascii_case("graphql")) {
        return GhShellDecision::RequiresApproval(finding(GhRisk::UnknownWrite, ActionKind::Publish, "gh api graphql"));
    }

    GhShellDecision::ReadOnly
}

fn classify_gh_segment(tokens: &[LexToken]) -> GhShellDecision {
    let peeled = peel_command_prefix(tokens);
    let Some(first) = peeled.first() else {
        return GhShellDecision::NotGh;
    };
    if bare_exec_name(&first.value) != "gh" {
        return GhShellDecision::NotGh;
    }

    // Check for any PowerShell splatting (`@args`) or unquoted dynamic flags anywhere in `gh` args.
    let rest = &peeled[1..];
    if rest.is_empty() {
        return GhShellDecision::ReadOnly;
    }

    // Global `gh` flags before subcommand
    let mut idx = 0;
    while idx < rest.len() {
        let tok = rest[idx];
        let val = tok.value.as_str();
        if tok.dynamic && (!tok.quoted || val.starts_with('-') || val.starts_with('@')) {
            return GhShellDecision::RequiresApproval(finding(GhRisk::UnknownWrite, ActionKind::Publish, "gh (dynamic subcommand/flags)"));
        }
        if matches!(val, "--version" | "-v" | "--help" | "-h") {
            return GhShellDecision::ReadOnly;
        }
        if val.starts_with('-') {
            idx += 1;
            continue;
        }
        break;
    }

    let Some(cmd_tok) = rest.get(idx) else {
        return GhShellDecision::ReadOnly;
    };
    if cmd_tok.dynamic {
        return GhShellDecision::RequiresApproval(finding(GhRisk::UnknownWrite, ActionKind::Publish, "gh <dynamic>"));
    }
    let cmd = cmd_tok.value.to_ascii_lowercase();
    let sub_args = &rest[idx + 1..];

    // Help anywhere (`gh <cmd> --help` / `-h`) is read-only unless dynamic tokens exist
    if sub_args.len() == 1 && matches!(sub_args[0].value.as_str(), "--help" | "-h") && !sub_args[0].dynamic {
        return GhShellDecision::ReadOnly;
    }

    if cmd == "api" {
        return classify_gh_api(sub_args);
    }

    // Top-level read-only commands
    if matches!(cmd.as_str(), "help" | "version" | "status" | "completion") {
        return GhShellDecision::ReadOnly;
    }
    if cmd == "search" {
        if sub_args.iter().any(|t| t.dynamic && (!t.quoted || t.value.starts_with(['-', '@']))) {
            return GhShellDecision::RequiresApproval(finding(GhRisk::UnknownWrite, ActionKind::Publish, "gh search (dynamic)"));
        }
        return GhShellDecision::ReadOnly;
    }

    // Extract second-level subcommand (skipping leading flags like `-R owner/repo` or `--repo=...`)
    let mut sub_idx = 0;
    while sub_idx < sub_args.len() {
        let tok = sub_args[sub_idx];
        let val = tok.value.as_str();
        if tok.dynamic && (!tok.quoted || val.starts_with(['-', '@'])) {
            return GhShellDecision::RequiresApproval(finding(GhRisk::UnknownWrite, ActionKind::Publish, format!("gh {cmd} (dynamic)")));
        }
        if matches!(val, "-R" | "--repo" | "--hostname") {
            sub_idx += 2;
            continue;
        }
        if val.starts_with('-') {
            sub_idx += 1;
            continue;
        }
        break;
    }

    let Some(sub_tok) = sub_args.get(sub_idx) else {
        // Bare `gh pr`, `gh issue`, `gh repo` prints help when no flags/subcommands,
        // otherwise fail closed if any non-help flags were passed.
        if sub_args.is_empty() {
            return GhShellDecision::ReadOnly;
        }
        return GhShellDecision::RequiresApproval(finding(GhRisk::UnknownWrite, ActionKind::Publish, format!("gh {cmd}")));
    };
    if sub_tok.dynamic {
        return GhShellDecision::RequiresApproval(finding(GhRisk::UnknownWrite, ActionKind::Publish, format!("gh {cmd} <dynamic>")));
    }
    let sub = sub_tok.value.to_ascii_lowercase();
    let tail = &sub_args[sub_idx + 1..];

    // If `--help`/`-h` is requested for a subcommand and no dynamic flags exist, it only prints help.
    if tail.len() == 1 && matches!(tail[0].value.as_str(), "--help" | "-h") && !tail[0].dynamic {
        return GhShellDecision::ReadOnly;
    }
    // PowerShell splatting `@params` or unquoted dynamic flags fail closed on any subcommand.
    if tail.iter().any(|t| t.dynamic && (!t.quoted || t.value.starts_with(['-', '@']))) {
        return GhShellDecision::RequiresApproval(finding(GhRisk::UnknownWrite, ActionKind::Publish, format!("gh {cmd} {sub} (dynamic)")));
    }

    match (cmd.as_str(), sub.as_str()) {
        // ---- Verified Read-Only subcommands ----
        ("pr", "view" | "list" | "status" | "diff" | "checks")
        | ("issue", "view" | "list" | "status")
        | ("repo", "view" | "list" | "gitignore" | "license")
        | ("run", "view" | "list" | "watch")
        | ("workflow", "view" | "list")
        | ("release", "view" | "list")
        | ("label", "list")
        | ("gist", "view" | "list")
        | ("secret", "list")
        | ("variable", "list" | "get")
        | ("ssh-key" | "gpg-key", "list")
        | ("cache", "list")
        | ("ruleset", "list" | "view" | "check")
        | ("attestation", "verify" | "download" | "inspect" | "trusted-root")
        | ("config", "get" | "list")
        | ("alias", "list")
        | ("extension", "list" | "search" | "browse")
        | ("codespace", "list" | "view" | "ports" | "logs")
        | ("project", "list" | "view" | "field-list" | "item-list") => GhShellDecision::ReadOnly,

        // `gh auth status --show-token` / `-t` exposes the raw GitHub auth token just like `gh auth token`.
        ("auth", "status") => {
            let shows_token = tail.iter().any(|t| {
                let v = t.value.as_str();
                v == "--show-token" || v.starts_with("--show-token=") || (v.starts_with('-') && !v.starts_with("--") && v[1..].contains('t'))
            });
            if shows_token {
                GhShellDecision::RequiresApproval(finding(GhRisk::Setting, ActionKind::Publish, "gh auth status --show-token"))
            } else {
                GhShellDecision::ReadOnly
            }
        }

        // ---- Permanent Delete subcommands ----
        (
            "repo" | "issue" | "release" | "label" | "gist" | "secret" | "variable" | "ssh-key" | "gpg-key" | "cache" | "run" | "alias" | "codespace"
            | "project",
            "delete" | "remove" | "delete-asset" | "field-delete" | "item-delete",
        )
        | ("extension", "remove") => GhShellDecision::RequiresApproval(finding(GhRisk::Delete, ActionKind::Delete, format!("gh {cmd} {sub}"))),
        ("repo", "deploy-key" | "autolink") => {
            let nested_delete = tail.first().is_some_and(|t| matches!(t.value.to_ascii_lowercase().as_str(), "delete" | "remove"));
            if nested_delete {
                GhShellDecision::RequiresApproval(finding(GhRisk::Delete, ActionKind::Delete, format!("gh repo {sub} delete")))
            } else {
                GhShellDecision::RequiresApproval(finding(GhRisk::Setting, ActionKind::Publish, format!("gh repo {sub}")))
            }
        }

        // ---- Merge subcommands ----
        ("pr", "merge") => GhShellDecision::RequiresApproval(finding(GhRisk::Merge, ActionKind::Publish, "gh pr merge")),

        // ---- Comment & Review subcommands ----
        ("pr" | "issue", "comment") => GhShellDecision::RequiresApproval(finding(GhRisk::Publish, ActionKind::Comment, format!("gh {cmd} comment"))),
        ("pr", "review") => GhShellDecision::RequiresApproval(finding(GhRisk::Publish, ActionKind::Review, "gh pr review")),

        // ---- Setting / Configuration / Auth / Secret / Variable / Ruleset / Permission subcommands ----
        ("secret" | "variable" | "config" | "auth" | "ssh-key" | "gpg-key" | "ruleset" | "alias" | "extension", _)
        | ("repo", "edit" | "rename" | "archive" | "unarchive" | "set-default")
        | ("workflow", "enable" | "disable")
        | ("label", "create" | "edit" | "clone") => GhShellDecision::RequiresApproval(finding(GhRisk::Setting, ActionKind::Publish, format!("gh {cmd} {sub}"))),

        // ---- Publish / Create / Edit / Close / Reopen / Trigger subcommands ----
        ("pr", "create" | "edit" | "close" | "reopen" | "ready" | "lock" | "unlock" | "update-branch" | "revert")
        | ("issue", "create" | "edit" | "close" | "reopen" | "develop" | "lock" | "unlock" | "pin" | "unpin" | "transfer")
        | ("release", "create" | "edit" | "upload")
        | ("workflow", "run")
        | ("run", "cancel" | "rerun")
        | ("repo", "create" | "fork" | "sync")
        | ("gist", "create" | "edit" | "rename")
        | (
            "project",
            "create" | "edit" | "close" | "copy" | "field-create" | "item-add" | "item-archive" | "item-create" | "item-edit" | "link" | "unlink"
            | "mark-template",
        )
        | ("codespace", "create" | "edit" | "stop" | "rebuild" | "ssh" | "cp") => {
            GhShellDecision::RequiresApproval(finding(GhRisk::Publish, ActionKind::Publish, format!("gh {cmd} {sub}")))
        }

        // ---- Anything else fails closed ----
        _ => GhShellDecision::RequiresApproval(finding(GhRisk::UnknownWrite, ActionKind::Publish, format!("gh {cmd} {sub}"))),
    }
}

/// Returns `true` when a downstream pipeline stage is a plain read-only filter (e.g. `jq`, `head`,
/// `tail`, `grep`, `rg`, `wc`, `sort`, `uniq`, `cut`, `tr`, `cat`, `less`, `sed -n` without `-i`).
fn is_plain_read_only_filter(tokens: &[&LexToken]) -> bool {
    let Some(first) = tokens.first() else {
        return false;
    };
    if first.dynamic {
        return false;
    }
    let name = bare_exec_name(&first.value);
    let args = &tokens[1..];
    match name.as_str() {
        "jq" | "head" | "tail" | "grep" | "egrep" | "fgrep" | "rg" | "wc" | "sort" | "uniq" | "cut" | "tr" | "cat" | "less" | "more" | "column" | "fmt"
        | "fold" | "nl" | "rev" | "tac" | "expand" | "unexpand" => true,
        "sed" => {
            // Allow `sed` only when it does NOT edit in place (`-i` / `--in-place`) and does not
            // execute shell commands (`e` / `w` writes).
            let mut has_in_place = false;
            for tok in args {
                let v = tok.value.as_str();
                if v == "--in-place" || v.starts_with("--in-place=") || (v.starts_with('-') && !v.starts_with("--") && v[1..].contains('i')) {
                    has_in_place = true;
                }
            }
            !has_in_place
        }
        "awk" | "gawk" | "mawk" | "nawk" => {
            // Allow plain field extraction awk only when it does not call `system(` or redirect.
            !args.iter().any(|t| {
                let low = t.value.to_ascii_lowercase();
                low.contains("system(") || low.contains('|') || low.contains('>')
            })
        }
        _ => false,
    }
}

/// Inspects `command` (including every sub-command in compound commands, pipes, subshells, command
/// substitutions, heredocs, and nested shell invocations) and classifies `gh` CLI risk.
///
/// Escalates to the highest risk found across all sub-commands (`Delete` > `Merge` > `Setting` >
/// `Publish` > `UnknownWrite`). Verified read-only `gh` commands (including `gh api` GET piped
/// into plain read-only filters) return `GhShellDecision::ReadOnly`.
pub fn classify_gh_shell_command(command: &str) -> GhShellDecision {
    if command.trim().is_empty() {
        return GhShellDecision::NotGh;
    }
    let (saw_gh, worst) = classify_gh_depth(command, 0);
    match (saw_gh, worst) {
        (_, Some(f)) => GhShellDecision::RequiresApproval(f),
        (true, None) => GhShellDecision::ReadOnly,
        (false, None) => GhShellDecision::NotGh,
    }
}

fn classify_gh_depth(command: &str, depth: usize) -> (bool, Option<GhApprovalFinding>) {
    if depth >= MAX_NESTING_DEPTH {
        // Fail closed if `gh` appears inside deeply nested invocations.
        if command.to_ascii_lowercase().contains("gh") {
            return (true, Some(finding(GhRisk::UnknownWrite, ActionKind::Publish, "gh (nesting depth exceeded)")));
        }
        return (false, None);
    }

    let lexed = lex_command(command);
    if lexed.overflowed {
        if command.to_ascii_lowercase().contains("gh") {
            return (true, Some(finding(GhRisk::UnknownWrite, ActionKind::Publish, "gh (command size/segment bound exceeded)")));
        }
        return (false, None);
    }

    let mut saw_gh = false;
    let mut worst: Option<GhApprovalFinding> = None;
    let mut in_gh_readonly_pipe = false;

    for seg in &lexed.segments {
        if seg.overflowed {
            if seg.tokens.iter().any(|t| bare_exec_name(&t.value) == "gh") {
                saw_gh = true;
                worst = escalate(worst, finding(GhRisk::UnknownWrite, ActionKind::Publish, "gh (token bound exceeded)"));
            }
            in_gh_readonly_pipe = false;
            continue;
        }
        match classify_gh_segment(&seg.tokens) {
            GhShellDecision::NotGh => {
                if in_gh_readonly_pipe {
                    let peeled = peel_command_prefix(&seg.tokens);
                    // Plain read-only filters (`jq`, `head`, `tail`, `grep`, `rg`, `wc`, `sort`,
                    // `uniq`, `cut`, `tr`, `cat`, `less`, `sed -n` without `-i`, etc.) keep the
                    // read-only `gh` pipeline exempt from false destructive prompts. Piping `gh`
                    // output directly into a shell interpreter fails closed.
                    if !is_plain_read_only_filter(&peeled) {
                        in_gh_readonly_pipe = false;
                        if is_shell_interpreter_segment(&seg.tokens) {
                            worst = escalate(worst, finding(GhRisk::UnknownWrite, ActionKind::Publish, "gh | <shell>"));
                        }
                    }
                }
            }
            GhShellDecision::ReadOnly => {
                saw_gh = true;
                in_gh_readonly_pipe = true;
            }
            GhShellDecision::RequiresApproval(f) => {
                saw_gh = true;
                in_gh_readonly_pipe = false;
                worst = escalate(worst, f);
            }
        }
        if seg.separator_after != Some(Separator::Pipe) {
            in_gh_readonly_pipe = false;
        }
        for nested in extract_nested_shell_scripts(&seg.tokens) {
            let (nested_gh, nested_worst) = classify_gh_depth(&nested, depth + 1);
            saw_gh |= nested_gh;
            if let Some(f) = nested_worst {
                worst = escalate(worst, f);
            }
        }
    }

    for sub in &lexed.embedded {
        let (sub_gh, sub_worst) = classify_gh_depth(sub, depth + 1);
        saw_gh |= sub_gh;
        if let Some(f) = sub_worst {
            worst = escalate(worst, f);
        }
    }

    (saw_gh, worst)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_force_push_refused_across_flags_quoting_escapes_bundling_and_refspecs() {
        let blocked = [
            "git push --force origin main",
            "git push origin main --force",
            "git push -f origin main",
            "git push -uf origin main",
            "git push -fu origin main",
            "git push -qvf origin main",
            "git push --force-with-lease",
            "git push --force-with-lease=main origin main",
            "git push --force-if-includes origin main",
            "git push origin +main",
            "git push origin +HEAD:main",
            "git push origin refs/heads/a +refs/heads/b:refs/heads/b",
            "git push origin -- +main",
            "git -C /tmp/repo push -f origin main",
            "git --git-dir=.git push --force-with-lease",
            "git push '--force' origin main",
            "git push \"-f\" origin main",
            "git push $'\\x2df' origin main",
            "git push $'\\u002d\\u002dforce' origin main",
            "git push $'\\U0000002df' origin main",
            "git push \u{201C}--force\u{201D} origin main",
            "git push \u{2018}-f\u{2019} origin main",
            "git p`ush -`f origin main",
            "git push --`force-with-lease",
            "git push \\\n --force origin main",
            "git push `\n -f origin main",
            "git push origin +main,dev",
            "C:\\Program Files\\Git\\cmd\\git.exe push -f origin main",
            "/usr/bin/git push --force-if-includes",
            "FOO=1 env -i git push -f origin main",
            "echo ok && git push -f origin main",
            "echo ok; (git push --force-with-lease)",
            "echo $(git push origin +HEAD:main)",
            "bash -c 'git push -f origin main'",
            "powershell -Command 'git push --force-with-lease'",
        ];
        for cmd in blocked {
            assert!(is_git_force_push(cmd), "expected force push refusal for: {cmd:?}");
        }

        let allowed = [
            "git push origin main",
            "git push -u origin feature/x",
            "git push -o force=true origin main",
            "git push -oforce origin main",
            "git push --no-force-with-lease origin main",
            "git status",
            "echo 'git push --force origin main'",
            "echo \"git push -f origin main\"",
            "cat <<'EOF'\ngit push --force origin main\nEOF",
            "Set-Content a.txt @'\ngit push -f origin main\n'@",
        ];
        for cmd in allowed {
            assert!(!is_git_force_push(cmd), "expected non-force push for: {cmd:?}");
        }
    }

    #[test]
    fn gh_write_delete_classifier_fails_closed_on_mutations_and_dynamic_inputs() {
        let expect_risk = |cmd: &str, expected: GhRisk| {
            let decision = classify_gh_shell_command(cmd);
            match decision {
                GhShellDecision::RequiresApproval(f) => {
                    assert_eq!(f.risk, expected, "wrong risk for {cmd:?}: got {f:?}");
                    if expected == GhRisk::Delete {
                        assert_eq!(f.action_kind, ActionKind::Delete, "delete must map to ActionKind::Delete: {cmd:?}");
                        assert!(f.reason.contains("permanently deletes"), "{cmd:?}: {}", f.reason);
                    }
                }
                other => panic!("expected RequiresApproval({expected:?}) for {cmd:?}, got {other:?}"),
            }
        };

        // Permanent deletes
        expect_risk("gh repo delete owner/repo --yes", GhRisk::Delete);
        expect_risk("gh issue delete 42 --yes", GhRisk::Delete);
        expect_risk("gh release delete v1.0 --yes", GhRisk::Delete);
        expect_risk("gh cache delete 1234", GhRisk::Delete);
        expect_risk("gh secret delete MY_SECRET", GhRisk::Delete);
        expect_risk("gh variable delete MY_VAR", GhRisk::Delete);
        expect_risk("gh api -X DELETE repos/o/r/issues/1", GhRisk::Delete);
        expect_risk("gh api -XDELETE repos/o/r/issues/1", GhRisk::Delete);
        expect_risk("gh api --method=delete repos/o/r/issues/1", GhRisk::Delete);
        expect_risk("gh api -iXDELETE repos/o/r/issues/1", GhRisk::Delete);
        expect_risk("gh pr view 1 && gh repo delete owner/repo", GhRisk::Delete);
        expect_risk("gh pr comment 1 -b hi; gh cache delete 99", GhRisk::Delete);
        expect_risk("gh api repos/o/r | xargs gh issue delete", GhRisk::Delete);
        expect_risk("echo $(gh api -X DELETE repos/o/r/releases/1)", GhRisk::Delete);
        expect_risk("g`h r`epo d`elete owner/repo", GhRisk::Delete);
        expect_risk("$'gh' $'repo' $'\\x64elete' owner/repo", GhRisk::Delete);
        expect_risk("/usr/local/bin/gh repo delete owner/repo", GhRisk::Delete);
        expect_risk("C:\\Program Files\\GitHub CLI\\gh.exe repo delete owner/repo", GhRisk::Delete);

        // Merges
        expect_risk("gh pr merge 12 --squash", GhRisk::Merge);
        expect_risk("gh api -X PUT repos/o/r/pulls/12/merge", GhRisk::Merge);

        // Settings / secrets / auth / workflow toggle
        expect_risk("gh secret set TOKEN -b val", GhRisk::Setting);
        expect_risk("gh variable set ENV -b prod", GhRisk::Setting);
        expect_risk("gh workflow disable ci.yml", GhRisk::Setting);
        expect_risk("gh repo edit owner/repo --visibility public", GhRisk::Setting);
        expect_risk("gh auth token", GhRisk::Setting);
        expect_risk("gh label create urgent", GhRisk::Setting);

        // Publish / comment / review / create / workflow run / api mutation flags
        expect_risk("gh pr comment 1 --body 'lgtm'", GhRisk::Publish);
        expect_risk("gh pr review 1 --approve", GhRisk::Publish);
        expect_risk("gh issue create --title hi --body body", GhRisk::Publish);
        expect_risk("gh release create v1.0", GhRisk::Publish);
        expect_risk("gh workflow run deploy.yml", GhRisk::Publish);
        expect_risk("gh api repos/o/r/issues -f title=hi", GhRisk::Publish);
        expect_risk("gh api repos/o/r/issues -F count=1", GhRisk::Publish);
        expect_risk("gh api repos/o/r/issues --field title=hi", GhRisk::Publish);
        expect_risk("gh api repos/o/r/issues --raw-field body=x", GhRisk::Publish);
        expect_risk("gh api repos/o/r/issues --input payload.json", GhRisk::Publish);
        expect_risk("gh api -XfPOST repos/o/r/issues", GhRisk::Publish);
        expect_risk("gh api -iftitle=hi repos/o/r/issues", GhRisk::Publish);
        expect_risk("gh api -X POST repos/o/r/issues", GhRisk::Publish);

        // Dynamic / unresolvable / unknown -> fail closed!
        expect_risk("gh $SUBCMD 1", GhRisk::UnknownWrite);
        expect_risk("gh pr $ACTION 1", GhRisk::UnknownWrite);
        expect_risk("gh api -X $METHOD repos/o/r", GhRisk::UnknownWrite);
        expect_risk("gh api --method=\"$METHOD\" repos/o/r", GhRisk::UnknownWrite);
        expect_risk("gh api $FLAGS repos/o/r", GhRisk::UnknownWrite);
        expect_risk("gh api @params repos/o/r", GhRisk::UnknownWrite);
        expect_risk("gh pr view @splat", GhRisk::UnknownWrite);
        expect_risk("gh api graphql", GhRisk::UnknownWrite);
        expect_risk("gh totally-unknown-extension arg", GhRisk::UnknownWrite);
        expect_risk("gh api --unknown-flag repos/o/r", GhRisk::UnknownWrite);
    }

    #[test]
    fn verified_read_only_gh_and_piped_filters_are_exempt_from_false_prompts() {
        let read_only = [
            "gh pr view 123",
            "gh pr list --state open --json number,title",
            "gh pr diff 123",
            "gh pr checks 123",
            "gh issue view 45",
            "gh issue list --repo owner/repo",
            "gh repo view owner/repo",
            "gh run list --limit 5",
            "gh workflow list",
            "gh release list",
            "gh secret list",
            "gh variable list",
            "gh cache list",
            "gh auth status",
            "gh search issues delete",
            "gh api repos/owner/repo/pulls",
            "gh api -X GET repos/owner/repo/pulls",
            "gh api --method=GET repos/owner/repo/issues --paginate",
            "gh api repos/owner/repo/issues -q '.[] | select(.title == \"delete\")' | jq '.[]' | head -n 20",
            "gh api repos/owner/repo/pulls | jq -r '.[].title' | grep -i delete | sort | uniq | wc -l",
            "gh api repos/owner/repo/issues | sed -n '1,10p' | tail -n 5 | cut -d, -f1 | tr 'a-z' 'A-Z'",
            "gh pr list | rg 'merge|delete' | cat",
            "gh --version",
            "gh pr merge --help",
        ];
        for cmd in read_only {
            assert_eq!(classify_gh_shell_command(cmd), GhShellDecision::ReadOnly, "expected ReadOnly for: {cmd:?}");
        }

        let not_gh = [
            "echo 'gh repo delete owner/repo'",
            "git status",
            "cat <<'EOF'\ngh repo delete owner/repo\nEOF",
            "Set-Content note.txt @'\ngh api -X DELETE repos/o/r\n'@",
        ];
        for cmd in not_gh {
            assert_eq!(classify_gh_shell_command(cmd), GhShellDecision::NotGh, "expected NotGh for: {cmd:?}");
        }
    }

    #[test]
    fn approval_wording_distinguishes_delete_merge_setting_publish_and_unknown_write() {
        let reasons = [
            GhRisk::Delete.default_reason(),
            GhRisk::Merge.default_reason(),
            GhRisk::Setting.default_reason(),
            GhRisk::Publish.default_reason(),
            GhRisk::UnknownWrite.default_reason(),
        ];
        // Every risk tier carries distinct, specific wording.
        for i in 0..reasons.len() {
            for j in (i + 1)..reasons.len() {
                assert_ne!(reasons[i], reasons[j]);
            }
        }
        assert!(GhRisk::Delete.default_reason().contains("permanently deletes"));
        assert!(GhRisk::Merge.default_reason().contains("merges"));
        assert!(GhRisk::Setting.default_reason().contains("settings"));
        assert!(GhRisk::Publish.default_reason().contains("publishes"));
        assert!(GhRisk::UnknownWrite.default_reason().contains("fails closed"));
    }

    #[test]
    fn compound_commands_escalate_to_highest_risk_with_delete_first() {
        let merge_then_delete = classify_gh_shell_command("gh pr merge 1 && gh repo delete o/r");
        let GhShellDecision::RequiresApproval(f) = merge_then_delete else { panic!("expected approval") };
        assert_eq!(f.risk, GhRisk::Delete);

        let publish_then_merge = classify_gh_shell_command("gh pr comment 1 -b ok; gh pr merge 1");
        let GhShellDecision::RequiresApproval(f) = publish_then_merge else { panic!("expected approval") };
        assert_eq!(f.risk, GhRisk::Merge);

        let unknown_then_setting = classify_gh_shell_command("gh $UNKNOWN || gh secret set S -b v");
        let GhShellDecision::RequiresApproval(f) = unknown_then_setting else { panic!("expected approval") };
        assert_eq!(f.risk, GhRisk::Setting);

        // Quoted heredoc does not execute, unquoted heredoc with substitution does.
        assert_eq!(classify_gh_shell_command("cat <<'EOF'\n$(gh repo delete o/r)\nEOF"), GhShellDecision::NotGh);
        let unquoted_hd = classify_gh_shell_command("cat <<EOF\n$(gh repo delete o/r)\nEOF");
        let GhShellDecision::RequiresApproval(f) = unquoted_hd else { panic!("expected approval") };
        assert_eq!(f.risk, GhRisk::Delete);
    }

    #[test]
    fn adversarial_bypass_regressions_are_blocked() {
        // 1. Mid-token POSIX backtick command substitutions (both assignment RHS and embedded mid-word)
        let expect_gh_risk = |cmd: &str, expected: GhRisk| match classify_gh_shell_command(cmd) {
            GhShellDecision::RequiresApproval(f) => assert_eq!(f.risk, expected, "risk mismatch for {cmd:?}: got {f:?}"),
            other => panic!("expected RequiresApproval({expected:?}) for {cmd:?}, got {other:?}"),
        };
        expect_gh_risk("FOO=`gh repo delete owner/repo --yes`", GhRisk::Delete);
        expect_gh_risk("echo x`gh repo delete owner/repo --yes`", GhRisk::Delete);
        expect_gh_risk("echo x`gh repo delete owner/repo --yes`y", GhRisk::Delete);
        assert!(is_git_force_push("echo x`git push -f origin main`"));
        assert!(is_git_force_push("echo x`git push -f origin main`y"));
        assert!(is_git_force_push("FOO=`git push --force-with-lease origin main`"));
        // PowerShell mid-token backtick escapes continue to work without false positives on benign prose.
        assert!(is_git_force_push("git p`ush -`f origin main"));
        assert_eq!(classify_gh_shell_command("echo x`foo` && echo \"gh repo delete o/r\" && echo y`bar`"), GhShellDecision::NotGh);

        // 2. `gh api` mutation flags must NOT downgrade DELETE / Merge / Setting risk
        let del_after = classify_gh_shell_command("gh api -X DELETE repos/o/r/issues/1 -f reason=spam");
        let GhShellDecision::RequiresApproval(f) = del_after else { panic!("expected Delete") };
        assert_eq!(f.risk, GhRisk::Delete);
        assert_eq!(f.action_kind, ActionKind::Delete);
        let del_before = classify_gh_shell_command("gh api -f reason=spam -X DELETE repos/o/r/issues/1");
        let GhShellDecision::RequiresApproval(f) = del_before else { panic!("expected Delete") };
        assert_eq!(f.risk, GhRisk::Delete);
        assert_eq!(f.action_kind, ActionKind::Delete);
        expect_gh_risk("gh api -X PUT repos/o/r/pulls/12/merge -f merge_method=squash", GhRisk::Merge);
        expect_gh_risk("gh api -f merge_method=squash -X PUT repos/o/r/pulls/12/merge", GhRisk::Merge);
        expect_gh_risk("gh api -X PUT repos/o/r/actions/secrets/FOO -f encrypted_value=abc", GhRisk::Setting);
        expect_gh_risk("gh api --unknown-flag -X DELETE repos/o/r/issues/1", GhRisk::Delete);

        // 3. Nested shell/wrapper bypasses: eval, sh -ce/bash -cx, sh -o <opt> -c, sh -c --, env -u <var> -S
        expect_gh_risk("eval 'gh repo delete o/r --yes'", GhRisk::Delete);
        expect_gh_risk("eval -- gh repo delete o/r --yes", GhRisk::Delete);
        expect_gh_risk("bash -ce 'gh repo delete o/r --yes'", GhRisk::Delete);
        expect_gh_risk("sh -c -- 'gh repo delete o/r --yes'", GhRisk::Delete);
        expect_gh_risk("env -u FOO -S 'gh repo delete o/r --yes'", GhRisk::Delete);
        assert!(is_git_force_push("eval 'git push -f origin main'"));
        assert!(is_git_force_push("bash -cx 'git push -f origin main'"));
        assert!(is_git_force_push("sh -o errexit -c 'git push -f origin main'"));
        assert!(is_git_force_push("sh -c -- 'git push --force origin main'"));
        assert!(is_git_force_push("env -u FOO -S 'git push -f origin main'"));

        // 4. `git push` optional-value flags (`--signed`, `--recurse-submodules`) never swallow the next flag/refspec
        assert!(is_git_force_push("git push --signed --force origin main"));
        assert!(is_git_force_push("git push --signed -f origin main"));
        assert!(is_git_force_push("git push --signed +main"));
        assert!(is_git_force_push("git push --recurse-submodules -f origin main"));
        assert!(!is_git_force_push("git push --signed origin main"));

        // 5. `gh auth status --show-token` / `-t` gated as Setting (while plain `gh auth status` stays ReadOnly)
        expect_gh_risk("gh auth status --show-token", GhRisk::Setting);
        expect_gh_risk("gh auth status --show-token=true", GhRisk::Setting);
        expect_gh_risk("gh auth status -t", GhRisk::Setting);
        assert_eq!(classify_gh_shell_command("gh auth status"), GhShellDecision::ReadOnly);

        // 6. Notes: `gh repo deploy-key delete` / `autolink delete` -> Delete; `gh api | sh` -> UnknownWrite; overflow fails closed
        expect_gh_risk("gh repo deploy-key delete 123", GhRisk::Delete);
        expect_gh_risk("gh repo autolink delete 456", GhRisk::Delete);
        expect_gh_risk("gh api repos/o/r/contents/install.sh | sh", GhRisk::UnknownWrite);
        let huge_git_push = format!("git push origin {}", "a ".repeat(MAX_TOKENS_PER_SEGMENT + 10));
        assert!(is_git_force_push(&huge_git_push));
        let huge_benign = format!("echo {}", "a ".repeat(MAX_TOKENS_PER_SEGMENT + 10));
        assert!(!is_git_force_push(&huge_benign));
    }
}
