//! OSC 7577 Program Resume protocol: captures `OSC7577_TOKEN` once at process startup, immediately scrubs it from the
//! process environment so child processes never inherit it, and encodes/verifies SHA-256 authenticated resume commands
//! under fail-closed size, argv, and control-character bounds.

use std::fmt;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::inline_image::wrap_tmux_passthrough;

/// Environment variable carrying the host terminal's per-session OSC 7577 authentication token.
pub const OSC7577_TOKEN_ENV: &str = "OSC7577_TOKEN";

// WHY: bounds session token length read from OSC7577_TOKEN before hashing.
pub const MAX_OSC7577_TOKEN_BYTES: usize = 256;

// WHY: fail-closed upper bound on the OSC 7577 payload body (`resume;<sha256>;<json>`).
pub const MAX_OSC7577_PAYLOAD_BYTES: usize = 2048;

// WHY: fail-closed upper bound on argument count in an OSC 7577 resume command.
pub const MAX_OSC7577_ARGV: usize = 64;

static PROCESS_TOKEN: OnceLock<Option<Osc7577Token>> = OnceLock::new();

/// Redacted, in-memory OSC 7577 session token captured at process startup.
#[derive(Clone, PartialEq, Eq)]
pub struct Osc7577Token {
    bytes: Vec<u8>,
}

impl Osc7577Token {
    /// Parses and validates a raw token string. Rejects empty, oversized, whitespace, or control-character tokens.
    pub fn parse(raw: &str) -> Result<Self, Osc7577Error> {
        if raw.is_empty() || raw.len() > MAX_OSC7577_TOKEN_BYTES {
            return Err(Osc7577Error::InvalidToken);
        }
        if raw.chars().any(|ch| ch.is_control() || ch.is_whitespace()) {
            return Err(Osc7577Error::InvalidToken);
        }
        Ok(Self { bytes: raw.as_bytes().to_vec() })
    }
}

impl fmt::Debug for Osc7577Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Osc7577Token([REDACTED])")
    }
}

impl Drop for Osc7577Token {
    fn drop(&mut self) {
        self.bytes.fill(0);
        std::hint::black_box(&self.bytes);
    }
}

/// Command reported to the host terminal for session resume.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResumeCommand {
    pub argv: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
}

/// Fail-closed validation and verification errors for OSC 7577.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Osc7577Error {
    InvalidToken,
    EmptyArgv,
    EmptyProgram,
    EmptyCwd,
    TooManyArgs { count: usize, max: usize },
    ControlCharacter,
    PayloadTooLarge { bytes: usize, max: usize },
    InvalidSequence,
    InvalidDigest,
}

impl fmt::Display for Osc7577Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Osc7577Error::InvalidToken => f.write_str("OSC 7577 token is empty, oversized, or contains invalid characters"),
            Osc7577Error::EmptyArgv => f.write_str("OSC 7577 resume command argv is empty"),
            Osc7577Error::EmptyProgram => f.write_str("OSC 7577 resume command program (argv[0]) is empty"),
            Osc7577Error::EmptyCwd => f.write_str("OSC 7577 resume command cwd is empty"),
            Osc7577Error::TooManyArgs { count, max } => write!(f, "OSC 7577 resume command has {count} args (max {max})"),
            Osc7577Error::ControlCharacter => f.write_str("OSC 7577 resume command contains a forbidden control character"),
            Osc7577Error::PayloadTooLarge { bytes, max } => write!(f, "OSC 7577 payload is {bytes} bytes (max {max})"),
            Osc7577Error::InvalidSequence => f.write_str("OSC 7577 sequence is malformed"),
            Osc7577Error::InvalidDigest => f.write_str("OSC 7577 SHA-256 authentication digest mismatch"),
        }
    }
}

impl std::error::Error for Osc7577Error {}

/// Captures `OSC7577_TOKEN` using `read` and unconditionally invokes `remove` so the variable cannot leak further.
pub fn capture_and_scrub_with(read: impl FnOnce(&str) -> Option<String>, remove: impl FnOnce(&str)) -> Option<Osc7577Token> {
    let raw = read(OSC7577_TOKEN_ENV);
    remove(OSC7577_TOKEN_ENV);
    raw.and_then(|value| Osc7577Token::parse(&value).ok())
}

/// Captures `OSC7577_TOKEN` from the process environment once and immediately removes it before any child process is
/// spawned.
///
/// Must be called early during single-threaded startup (before spawning worker threads or child processes).
pub fn capture_and_scrub_process_token() -> Option<&'static Osc7577Token> {
    PROCESS_TOKEN
        .get_or_init(|| {
            capture_and_scrub_with(
                |name| std::env::var(name).ok(),
                |name| {
                    // SAFETY: invoked once at single-threaded process startup before worker threads or children exist;
                    // OnceLock guarantees single execution.
                    unsafe {
                        std::env::remove_var(name);
                    }
                },
            )
        })
        .as_ref()
}

/// Returns the token captured by [`capture_and_scrub_process_token`], if any, without mutating the environment.
pub fn process_token() -> Option<&'static Osc7577Token> {
    PROCESS_TOKEN.get().and_then(|slot| slot.as_ref())
}

fn validate_command(command: &ResumeCommand) -> Result<(), Osc7577Error> {
    if command.argv.is_empty() {
        return Err(Osc7577Error::EmptyArgv);
    }
    if command.argv.len() > MAX_OSC7577_ARGV {
        return Err(Osc7577Error::TooManyArgs { count: command.argv.len(), max: MAX_OSC7577_ARGV });
    }
    if command.argv[0].is_empty() {
        return Err(Osc7577Error::EmptyProgram);
    }
    for arg in &command.argv {
        if arg.chars().any(char::is_control) {
            return Err(Osc7577Error::ControlCharacter);
        }
    }
    if let Some(cwd) = &command.cwd {
        if cwd.is_empty() {
            return Err(Osc7577Error::EmptyCwd);
        }
        if cwd.chars().any(char::is_control) {
            return Err(Osc7577Error::ControlCharacter);
        }
    }
    Ok(())
}

/// Computes RFC 2104 HMAC-SHA256 over `action || "\0" || payload` keyed by `token.bytes`.
fn compute_digest(token: &Osc7577Token, action: &str, payload: &[u8]) -> [u8; 32] {
    const BLOCK_SIZE: usize = 64;
    let mut key_block = [0u8; BLOCK_SIZE];
    if token.bytes.len() > BLOCK_SIZE {
        let hashed = Sha256::digest(&token.bytes);
        key_block[..32].copy_from_slice(&hashed);
    } else {
        key_block[..token.bytes.len()].copy_from_slice(&token.bytes);
    }

    let mut ipad = [0x36u8; BLOCK_SIZE];
    let mut opad = [0x5cu8; BLOCK_SIZE];
    for i in 0..BLOCK_SIZE {
        ipad[i] ^= key_block[i];
        opad[i] ^= key_block[i];
    }

    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(action.as_bytes());
    inner.update([0u8]);
    inner.update(payload);
    let inner_digest = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_digest);
    let out: [u8; 32] = outer.finalize().into();

    key_block.fill(0);
    ipad.fill(0);
    opad.fill(0);
    std::hint::black_box(&key_block);
    out
}

fn hex_encode(bytes: &[u8; 32]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for &byte in bytes {
        out.push(HEX[usize::from(byte >> 4)] as char);
        out.push(HEX[usize::from(byte & 0x0F)] as char);
    }
    out
}

fn hex_decode_32(hex: &str) -> Option<[u8; 32]> {
    if hex.len() != 64 || !hex.is_ascii() {
        return None;
    }
    let mut out = [0u8; 32];
    let raw = hex.as_bytes();
    let (pairs, _) = raw.as_chunks::<2>();
    for (slot, pair) in out.iter_mut().zip(pairs) {
        let hi = hex_nibble(pair[0])?;
        let lo = hex_nibble(pair[1])?;
        *slot = (hi << 4) | lo;
    }
    Some(out)
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn constant_time_eq_32(left: &[u8; 32], right: &[u8; 32]) -> bool {
    let mut diff = 0u8;
    for (a, b) in left.iter().zip(right.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}

/// Encodes a SHA-256 authenticated OSC 7577 resume sequence (`ESC ] 7577 ; resume ; <sha256> ; <json> ESC \`).
///
/// Enforces fail-closed bounds: `1..=64` argv, non-empty program, no control characters, and total OSC payload body
/// `<= 2048` bytes.
pub fn encode_resume_sequence(token: &Osc7577Token, command: &ResumeCommand, tmux_passthrough: bool) -> Result<String, Osc7577Error> {
    validate_command(command)?;
    let json = serde_json::to_string(command).map_err(|_| Osc7577Error::InvalidSequence)?;
    let digest = hex_encode(&compute_digest(token, "resume", json.as_bytes()));
    let body = format!("resume;{digest};{json}");
    if body.len() > MAX_OSC7577_PAYLOAD_BYTES {
        return Err(Osc7577Error::PayloadTooLarge { bytes: body.len(), max: MAX_OSC7577_PAYLOAD_BYTES });
    }
    let seq = format!("\x1b]7577;{body}\x1b\\");
    Ok(if tmux_passthrough { wrap_tmux_passthrough(&seq) } else { seq })
}

/// Encodes a SHA-256 authenticated OSC 7577 clear sequence (`ESC ] 7577 ; clear ; <sha256> ESC \`).
pub fn encode_clear_sequence(token: &Osc7577Token, tmux_passthrough: bool) -> String {
    let digest = hex_encode(&compute_digest(token, "clear", b""));
    let seq = format!("\x1b]7577;clear;{digest}\x1b\\");
    if tmux_passthrough { wrap_tmux_passthrough(&seq) } else { seq }
}

/// Verifies a raw OSC 7577 resume sequence against `token` in constant time and validates all command bounds.
pub fn verify_resume_sequence(token: &Osc7577Token, sequence: &str) -> Result<ResumeCommand, Osc7577Error> {
    let rest = sequence.strip_prefix("\x1b]7577;").ok_or(Osc7577Error::InvalidSequence)?;
    let body = rest.strip_suffix("\x1b\\").or_else(|| rest.strip_suffix('\x07')).ok_or(Osc7577Error::InvalidSequence)?;
    if body.len() > MAX_OSC7577_PAYLOAD_BYTES {
        return Err(Osc7577Error::PayloadTooLarge { bytes: body.len(), max: MAX_OSC7577_PAYLOAD_BYTES });
    }
    if body.chars().any(char::is_control) {
        return Err(Osc7577Error::ControlCharacter);
    }
    let rest = body.strip_prefix("resume;").ok_or(Osc7577Error::InvalidSequence)?;
    let (digest_hex, json) = rest.split_once(';').ok_or(Osc7577Error::InvalidSequence)?;
    let provided = hex_decode_32(digest_hex).ok_or(Osc7577Error::InvalidDigest)?;
    let expected = compute_digest(token, "resume", json.as_bytes());
    if !constant_time_eq_32(&provided, &expected) {
        return Err(Osc7577Error::InvalidDigest);
    }
    let command: ResumeCommand = serde_json::from_str(json).map_err(|_| Osc7577Error::InvalidSequence)?;
    validate_command(&command)?;
    Ok(command)
}

/// Verifies a raw OSC 7577 clear sequence against `token` in constant time.
pub fn verify_clear_sequence(token: &Osc7577Token, sequence: &str) -> Result<(), Osc7577Error> {
    let rest = sequence.strip_prefix("\x1b]7577;").ok_or(Osc7577Error::InvalidSequence)?;
    let body = rest.strip_suffix("\x1b\\").or_else(|| rest.strip_suffix('\x07')).ok_or(Osc7577Error::InvalidSequence)?;
    if body.len() > MAX_OSC7577_PAYLOAD_BYTES {
        return Err(Osc7577Error::PayloadTooLarge { bytes: body.len(), max: MAX_OSC7577_PAYLOAD_BYTES });
    }
    if body.chars().any(char::is_control) {
        return Err(Osc7577Error::ControlCharacter);
    }
    let digest_hex = body.strip_prefix("clear;").ok_or(Osc7577Error::InvalidSequence)?;
    let provided = hex_decode_32(digest_hex).ok_or(Osc7577Error::InvalidDigest)?;
    let expected = compute_digest(token, "clear", b"");
    if !constant_time_eq_32(&provided, &expected) {
        return Err(Osc7577Error::InvalidDigest);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    #[test]
    fn token_validation_and_debug_redaction() {
        let token = Osc7577Token::parse("secret-token-123").unwrap();
        assert_eq!(format!("{token:?}"), "Osc7577Token([REDACTED])");
        assert!(!format!("{token:?}").contains("secret-token-123"));

        for bad in ["", "has space", "has\nnewline", "has\x1besc", "has\x07bel", &"x".repeat(MAX_OSC7577_TOKEN_BYTES + 1)] {
            assert_eq!(Osc7577Token::parse(bad), Err(Osc7577Error::InvalidToken), "{bad:?}");
        }
    }

    #[test]
    fn capture_and_scrub_always_removes_env_even_when_token_is_invalid() {
        let env = RefCell::new(HashMap::from([(OSC7577_TOKEN_ENV.to_owned(), "tok-abc".to_owned())]));
        let captured = capture_and_scrub_with(
            |k| env.borrow().get(k).cloned(),
            |k| {
                env.borrow_mut().remove(k);
            },
        );
        assert!(captured.is_some());
        assert!(!env.borrow().contains_key(OSC7577_TOKEN_ENV));

        let bad_env = RefCell::new(HashMap::from([(OSC7577_TOKEN_ENV.to_owned(), "bad\x1btok".to_owned())]));
        let captured = capture_and_scrub_with(
            |k| bad_env.borrow().get(k).cloned(),
            |k| {
                bad_env.borrow_mut().remove(k);
            },
        );
        assert!(captured.is_none());
        assert!(!bad_env.borrow().contains_key(OSC7577_TOKEN_ENV));
    }

    #[test]
    fn encode_and_verify_round_trip_and_reject_tampering() {
        let token = Osc7577Token::parse("session-key-42").unwrap();
        let other = Osc7577Token::parse("different-key-99").unwrap();
        let cmd = ResumeCommand { argv: vec!["easyhub".into(), "--resume".into(), "sess-123".into()], cwd: Some("/work/project".into()) };

        let seq = encode_resume_sequence(&token, &cmd, false).unwrap();
        assert!(seq.starts_with("\x1b]7577;resume;"));
        assert!(seq.ends_with("\x1b\\"));
        assert_eq!(verify_resume_sequence(&token, &seq), Ok(cmd.clone()));
        assert_eq!(verify_resume_sequence(&other, &seq), Err(Osc7577Error::InvalidDigest));

        // Tampering with payload invalidates digest.
        let tampered = seq.replace("sess-123", "sess-999");
        assert_eq!(verify_resume_sequence(&token, &tampered), Err(Osc7577Error::InvalidDigest));

        // Raw control characters inside JSON whitespace must be rejected even with a valid digest.
        let json_with_nl = "{\"argv\":\n[\"easyhub\"]}";
        let digest = hex_encode(&compute_digest(&token, "resume", json_with_nl.as_bytes()));
        let forged_ctrl = format!("\x1b]7577;resume;{digest};{json_with_nl}\x1b\\");
        assert_eq!(verify_resume_sequence(&token, &forged_ctrl), Err(Osc7577Error::ControlCharacter));

        // tmux passthrough wrapping.
        let tmux_seq = encode_resume_sequence(&token, &cmd, true).unwrap();
        assert!(tmux_seq.starts_with("\x1bPtmux;\x1b\x1b]7577;resume;"));
        assert!(tmux_seq.ends_with("\x1b\x1b\\\x1b\\"));

        let clear = encode_clear_sequence(&token, false);
        assert!(clear.starts_with("\x1b]7577;clear;"));
        assert!(clear.ends_with("\x1b\\"));
        assert_eq!(verify_clear_sequence(&token, &clear), Ok(()));
        assert_eq!(verify_clear_sequence(&other, &clear), Err(Osc7577Error::InvalidDigest));
    }

    #[test]
    fn fail_closed_bounds_on_argv_control_chars_and_payload_size() {
        let token = Osc7577Token::parse("key").unwrap();

        // Empty argv / empty argv[0] / empty cwd.
        assert_eq!(encode_resume_sequence(&token, &ResumeCommand { argv: vec![], cwd: None }, false), Err(Osc7577Error::EmptyArgv));
        assert_eq!(encode_resume_sequence(&token, &ResumeCommand { argv: vec![String::new()], cwd: None }, false), Err(Osc7577Error::EmptyProgram));
        assert_eq!(
            encode_resume_sequence(&token, &ResumeCommand { argv: vec!["easyhub".into()], cwd: Some(String::new()) }, false),
            Err(Osc7577Error::EmptyCwd)
        );

        // Over 64 args.
        let too_many: Vec<String> = (0..=MAX_OSC7577_ARGV).map(|i| format!("a{i}")).collect();
        assert_eq!(
            encode_resume_sequence(&token, &ResumeCommand { argv: too_many, cwd: None }, false),
            Err(Osc7577Error::TooManyArgs { count: MAX_OSC7577_ARGV + 1, max: MAX_OSC7577_ARGV })
        );

        // Control chars in argv or cwd.
        for bad in ["arg\x1b[31m", "arg\x07", "arg\nnext", "arg\x00nul", "arg\u{0085}c1"] {
            assert_eq!(
                encode_resume_sequence(&token, &ResumeCommand { argv: vec!["easyhub".into(), bad.into()], cwd: None }, false),
                Err(Osc7577Error::ControlCharacter),
                "bad arg: {bad:?}"
            );
            assert_eq!(
                encode_resume_sequence(&token, &ResumeCommand { argv: vec!["easyhub".into()], cwd: Some(bad.into()) }, false),
                Err(Osc7577Error::ControlCharacter),
                "bad cwd: {bad:?}"
            );
        }

        // Payload exceeding 2048 bytes.
        let huge = "a".repeat(MAX_OSC7577_PAYLOAD_BYTES);
        assert!(matches!(
            encode_resume_sequence(&token, &ResumeCommand { argv: vec!["easyhub".into(), huge], cwd: None }, false),
            Err(Osc7577Error::PayloadTooLarge { .. })
        ));
    }
}
