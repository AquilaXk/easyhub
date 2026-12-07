//! Terminal input mode tracker for PTY output streams (Kitty keyboard protocol, Win32 input mode,
//! DECCKM application cursor keys, and bracketed paste) and reconnect preamble synthesis.
//!
//! Derived from Paseo (`getpaseo/paseo` v0.19.3, `packages/protocol/src/terminal-input-mode.ts`),
//! Copyright Mohamed Boudra, licensed under Apache-2.0.
//! Statement of changes: translated to a regex-free single-pass Rust byte state machine with
//! fail-closed bounds (`MAX_KITTY_STACK_DEPTH`, `MAX_PENDING_BYTES`, `MAX_RESPONSES_PER_FEED`,
//! `MAX_FEED_BYTES`), O(1) Kitty stack pops, chunk-boundary lone ESC retention, RIS (`ESC c`)
//! full-reset handling, strict zero-param `CSI ? u` query validation, 5-bit Kitty flag masking,
//! Kitty `CSI = flags;mode u` modes 2/3, and spec-compliant `CSI > u` default `0`.

use std::collections::VecDeque;

// WHY: Bounds Kitty keyboard protocol push stack depth against untrusted PTY output flooding.
pub const MAX_KITTY_STACK_DEPTH: usize = 64;
// WHY: Bounds pending CSI parameter bytes so runaway sequences cannot grow memory or trigger O(N^2) copies.
pub const MAX_PENDING_BYTES: usize = 64;
// WHY: Bounds query responses (`CSI ? u`) emitted from a single feed call to prevent response amplification.
pub const MAX_RESPONSES_PER_FEED: usize = 16;
// WHY: Bounds single-call feed work against pathological multi-megabyte untrusted buffers.
pub const MAX_FEED_BYTES: usize = 1024 * 1024;
// WHY: Kitty keyboard protocol defines 5 bit flags (bits 0..=4: disambiguate, event types, alternates, all keys, text).
const KITTY_FLAGS_MASK: u8 = 0x1f;

const MODE_APPLICATION_CURSOR_KEYS: u32 = 1;
const MODE_BRACKETED_PASTE: u32 = 2004;
const MODE_WIN32_INPUT: u32 = 9001;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TerminalInputModeState {
    pub kitty_keyboard_flags: u8,
    pub win32_input_mode: bool,
    pub application_cursor_keys: bool,
    pub bracketed_paste: bool,
}

impl TerminalInputModeState {
    pub fn supports_modified_enter(self) -> bool {
        self.kitty_keyboard_flags > 0 || self.win32_input_mode
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TerminalInputModeFeedResult {
    pub changed: bool,
    pub responses: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CsiPrefix {
    None,
    Lt,
    Gt,
    Eq,
    Question,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ParseState {
    #[default]
    Ground,
    Escape,
    CsiStart,
    CsiParams {
        prefix: CsiPrefix,
    },
}

/// Single-pass byte state machine tracking active terminal input modes across arbitrary chunk splits.
#[derive(Clone, Debug)]
pub struct TerminalInputModeTracker {
    kitty_keyboard_flags: u8,
    win32_input_mode: bool,
    application_cursor_keys: bool,
    bracketed_paste: bool,
    kitty_keyboard_stack: VecDeque<u8>,
    parse_state: ParseState,
    param_buf: [u8; MAX_PENDING_BYTES],
    param_len: usize,
}

impl Default for TerminalInputModeTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl TerminalInputModeTracker {
    pub fn new() -> Self {
        Self {
            kitty_keyboard_flags: 0,
            win32_input_mode: false,
            application_cursor_keys: false,
            bracketed_paste: false,
            kitty_keyboard_stack: VecDeque::new(),
            parse_state: ParseState::Ground,
            param_buf: [0; MAX_PENDING_BYTES],
            param_len: 0,
        }
    }

    pub fn reset(&mut self) {
        self.kitty_keyboard_flags = 0;
        self.win32_input_mode = false;
        self.application_cursor_keys = false;
        self.bracketed_paste = false;
        self.kitty_keyboard_stack.clear();
        self.parse_state = ParseState::Ground;
        self.param_len = 0;
    }

    pub fn state(&self) -> TerminalInputModeState {
        TerminalInputModeState {
            kitty_keyboard_flags: self.kitty_keyboard_flags,
            win32_input_mode: self.win32_input_mode,
            application_cursor_keys: self.application_cursor_keys,
            bracketed_paste: self.bracketed_paste,
        }
    }

    pub fn kitty_keyboard_flags(&self) -> u8 {
        self.kitty_keyboard_flags
    }

    pub fn supports_modified_enter(&self) -> bool {
        self.state().supports_modified_enter()
    }

    /// Synthesizes the escape-sequence preamble needed to restore active input modes on reattach.
    pub fn preamble(&self) -> String {
        let mut out = String::new();
        if self.kitty_keyboard_flags > 0 {
            use std::fmt::Write;
            let _ = write!(out, "\x1b[={};1u", self.kitty_keyboard_flags);
        }
        if self.win32_input_mode {
            out.push_str("\x1b[?9001h");
        }
        if self.application_cursor_keys {
            out.push_str("\x1b[?1h");
        }
        if self.bracketed_paste {
            out.push_str("\x1b[?2004h");
        }
        out
    }

    /// Feeds decoded UTF-8 terminal output into the tracker.
    pub fn feed(&mut self, data: &str) -> TerminalInputModeFeedResult {
        self.feed_bytes(data.as_bytes())
    }

    /// Feeds raw PTY output bytes into the tracker, bounded to `MAX_FEED_BYTES` per call.
    pub fn feed_bytes(&mut self, data: &[u8]) -> TerminalInputModeFeedResult {
        let truncated = data.len() > MAX_FEED_BYTES;
        let slice = &data[..data.len().min(MAX_FEED_BYTES)];
        let mut changed = false;
        let mut responses = Vec::new();

        for &byte in slice {
            match self.parse_state {
                ParseState::Ground => {
                    if byte == 0x1b {
                        self.parse_state = ParseState::Escape;
                    }
                }
                ParseState::Escape => match byte {
                    b'[' => {
                        self.param_len = 0;
                        self.parse_state = ParseState::CsiStart;
                    }
                    b'c' => {
                        // RIS (Reset to Initial State) clears all tracked input modes and Kitty stack.
                        if self.kitty_keyboard_flags != 0 || self.win32_input_mode || self.application_cursor_keys || self.bracketed_paste {
                            changed = true;
                        }
                        self.reset();
                    }
                    0x1b => {
                        self.parse_state = ParseState::Escape;
                    }
                    _ => {
                        self.parse_state = ParseState::Ground;
                    }
                },
                ParseState::CsiStart => match byte {
                    b'<' => self.parse_state = ParseState::CsiParams { prefix: CsiPrefix::Lt },
                    b'>' => self.parse_state = ParseState::CsiParams { prefix: CsiPrefix::Gt },
                    b'=' => self.parse_state = ParseState::CsiParams { prefix: CsiPrefix::Eq },
                    b'?' => self.parse_state = ParseState::CsiParams { prefix: CsiPrefix::Question },
                    b'0'..=b'9' | b';' => {
                        self.param_buf[0] = byte;
                        self.param_len = 1;
                        self.parse_state = ParseState::CsiParams { prefix: CsiPrefix::None };
                    }
                    b'u' => {
                        self.parse_state = ParseState::Ground;
                    }
                    0x1b => {
                        self.param_len = 0;
                        self.parse_state = ParseState::Escape;
                    }
                    _ => {
                        self.param_len = 0;
                        self.parse_state = ParseState::Ground;
                    }
                },
                ParseState::CsiParams { prefix } => match byte {
                    b'0'..=b'9' | b';' => {
                        if self.param_len >= MAX_PENDING_BYTES {
                            self.param_len = 0;
                            self.parse_state = ParseState::Ground;
                        } else {
                            self.param_buf[self.param_len] = byte;
                            self.param_len += 1;
                        }
                    }
                    b'u' => {
                        let len = self.param_len;
                        let buf = self.param_buf;
                        self.param_len = 0;
                        self.parse_state = ParseState::Ground;
                        if self.apply_kitty_sequence(prefix, &buf[..len], &mut responses) {
                            changed = true;
                        }
                    }
                    b'h' | b'l' if prefix == CsiPrefix::Question => {
                        let len = self.param_len;
                        let buf = self.param_buf;
                        self.param_len = 0;
                        self.parse_state = ParseState::Ground;
                        if self.apply_private_mode(&buf[..len], byte == b'h') {
                            changed = true;
                        }
                    }
                    0x1b => {
                        self.param_len = 0;
                        self.parse_state = ParseState::Escape;
                    }
                    _ => {
                        self.param_len = 0;
                        self.parse_state = ParseState::Ground;
                    }
                },
            }
        }

        if truncated {
            // Do not splice a byte truncated at MAX_FEED_BYTES into the start of the next chunk.
            self.parse_state = ParseState::Ground;
            self.param_len = 0;
        }

        TerminalInputModeFeedResult { changed, responses }
    }

    fn apply_kitty_sequence(&mut self, prefix: CsiPrefix, params: &[u8], responses: &mut Vec<String>) -> bool {
        let previous = self.kitty_keyboard_flags;
        match prefix {
            CsiPrefix::Gt => {
                if self.kitty_keyboard_stack.len() >= MAX_KITTY_STACK_DEPTH {
                    self.kitty_keyboard_stack.pop_front();
                }
                self.kitty_keyboard_stack.push_back(self.kitty_keyboard_flags);
                // Kitty keyboard spec: omitted flags parameter defaults to 0.
                let flags = parse_param_u64(params, 0).unwrap_or(0) as u8 & KITTY_FLAGS_MASK;
                self.kitty_keyboard_flags = flags;
            }
            CsiPrefix::Eq => {
                let flags = parse_param_u64(params, 0).unwrap_or(0) as u8 & KITTY_FLAGS_MASK;
                let mode = parse_param_u64(params, 1).unwrap_or(1);
                match mode {
                    0 => self.kitty_keyboard_flags = 0,
                    1 => self.kitty_keyboard_flags = flags,
                    2 => self.kitty_keyboard_flags |= flags,
                    3 => self.kitty_keyboard_flags &= !flags,
                    _ => {}
                }
            }
            CsiPrefix::Lt => {
                let count = parse_param_u64(params, 0).unwrap_or(1).max(1);
                if count >= self.kitty_keyboard_stack.len() as u64 {
                    self.kitty_keyboard_stack.clear();
                    self.kitty_keyboard_flags = 0;
                } else {
                    for _ in 0..count {
                        self.kitty_keyboard_flags = self.kitty_keyboard_stack.pop_back().unwrap_or(0);
                    }
                }
            }
            CsiPrefix::Question => {
                if params.is_empty() && responses.len() < MAX_RESPONSES_PER_FEED {
                    responses.push(format!("\x1b[?{}u", self.kitty_keyboard_flags));
                }
                return false;
            }
            CsiPrefix::None => return false,
        }
        self.kitty_keyboard_flags != previous
    }

    fn apply_private_mode(&mut self, params: &[u8], enable: bool) -> bool {
        let mut changed = false;
        for part in params.split(|&b| b == b';') {
            let Some(mode) = parse_decimal_u32(part) else { continue };
            let target = match mode {
                MODE_WIN32_INPUT => &mut self.win32_input_mode,
                MODE_APPLICATION_CURSOR_KEYS => &mut self.application_cursor_keys,
                MODE_BRACKETED_PASTE => &mut self.bracketed_paste,
                _ => continue,
            };
            if *target != enable {
                *target = enable;
                changed = true;
            }
        }
        changed
    }
}

fn parse_param_u64(params: &[u8], index: usize) -> Option<u64> {
    let part = params.split(|&b| b == b';').nth(index)?;
    if part.is_empty() {
        return None;
    }
    let mut acc: u64 = 0;
    for &b in part {
        if !b.is_ascii_digit() {
            return None;
        }
        acc = acc.saturating_mul(10).saturating_add(u64::from(b - b'0'));
    }
    Some(acc)
}

fn parse_decimal_u32(part: &[u8]) -> Option<u32> {
    if part.is_empty() {
        return None;
    }
    let mut acc: u32 = 0;
    for &b in part {
        if !b.is_ascii_digit() {
            return None;
        }
        acc = acc.checked_mul(10)?.checked_add(u32::from(b - b'0'))?;
    }
    Some(acc)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_kitty_win32_decckm_bracketed_paste_and_synthesizes_preamble() {
        let mut tracker = TerminalInputModeTracker::new();
        assert_eq!(tracker.preamble(), "");
        assert!(!tracker.supports_modified_enter());

        let r1 = tracker.feed("\x1b[>3u\x1b[?9001;1;2004h");
        assert!(r1.changed);
        assert!(r1.responses.is_empty());
        assert_eq!(
            tracker.state(),
            TerminalInputModeState { kitty_keyboard_flags: 3, win32_input_mode: true, application_cursor_keys: true, bracketed_paste: true }
        );
        assert!(tracker.supports_modified_enter());
        assert_eq!(tracker.preamble(), "\x1b[=3;1u\x1b[?9001h\x1b[?1h\x1b[?2004h");

        // Disable DECCKM and pop Kitty stack.
        let r2 = tracker.feed("\x1b[?1l\x1b[<1u");
        assert!(r2.changed);
        assert_eq!(tracker.kitty_keyboard_flags(), 0);
        assert_eq!(tracker.preamble(), "\x1b[?9001h\x1b[?2004h");
    }

    #[test]
    fn kitty_spec_modes_and_bitmask_and_default_push_zero() {
        let mut tracker = TerminalInputModeTracker::new();
        // Omitted flags on CSI > u defaults to 0 per Kitty keyboard spec.
        let r = tracker.feed("\x1b[>u");
        assert!(!r.changed);
        assert_eq!(tracker.kitty_keyboard_flags(), 0);

        // 5-bit masking: 0xff -> 0x1f (31).
        tracker.feed("\x1b[=255;1u");
        assert_eq!(tracker.kitty_keyboard_flags(), 31);

        // Mode 3 (AND-NOT): clear bits 1 and 2 (3) -> 28.
        tracker.feed("\x1b[=3;3u");
        assert_eq!(tracker.kitty_keyboard_flags(), 28);

        // Mode 2 (OR): set bit 0 -> 29.
        tracker.feed("\x1b[=1;2u");
        assert_eq!(tracker.kitty_keyboard_flags(), 29);

        // Mode 0 resets to 0.
        tracker.feed("\x1b[=5;0u");
        assert_eq!(tracker.kitty_keyboard_flags(), 0);
    }

    #[test]
    fn chunk_boundary_splits_including_lone_trailing_esc_are_preserved() {
        let mut tracker = TerminalInputModeTracker::new();
        // Lone trailing ESC followed by `[?2004h` in next chunk (fixed bug vs upstream lastIndexOf("\x1b[")).
        assert!(!tracker.feed("hello\x1b").changed);
        assert!(tracker.feed("[?2004h").changed);
        assert!(tracker.state().bracketed_paste);

        // Split byte by byte across Kitty push and query.
        let seq = "\x1b[>5u\x1b[?u";
        let mut responses = Vec::new();
        for ch in seq.chars() {
            let mut buf = [0u8; 4];
            let res = tracker.feed(ch.encode_utf8(&mut buf));
            responses.extend(res.responses);
        }
        assert_eq!(tracker.kitty_keyboard_flags(), 5);
        assert_eq!(responses, vec!["\x1b[?5u"]);
    }

    #[test]
    fn adversarial_inputs_stay_bounded_and_do_not_cpu_or_memory_dos() {
        let mut tracker = TerminalInputModeTracker::new();

        // 1. Kitty stack push flood stays bounded at MAX_KITTY_STACK_DEPTH.
        for i in 1..=200u8 {
            tracker.feed(&format!("\x1b[>{}u", i & 0x1f));
        }
        assert_eq!(tracker.kitty_keyboard_stack.len(), MAX_KITTY_STACK_DEPTH);

        // 2. Massive pop count completes in O(1) and clears stack + flags.
        let r = tracker.feed("\x1b[<9007199254740991u");
        assert!(r.changed || tracker.kitty_keyboard_flags() == 0);
        assert_eq!(tracker.kitty_keyboard_flags(), 0);
        assert!(tracker.kitty_keyboard_stack.is_empty());

        // 3. Pending CSI parameter overflow (> MAX_PENDING_BYTES) is discarded cleanly and subsequent valid CSI still parses.
        let runaway = format!("\x1b[?{}h\x1b[?2004h", "9;".repeat(MAX_PENDING_BYTES));
        let r = tracker.feed(&runaway);
        assert!(r.changed);
        assert!(tracker.state().bracketed_paste);

        // 4. Query response storm is capped at MAX_RESPONSES_PER_FEED.
        let storm = "\x1b[?u".repeat(MAX_RESPONSES_PER_FEED * 4);
        let r = tracker.feed(&storm);
        assert_eq!(r.responses.len(), MAX_RESPONSES_PER_FEED);

        // 5. Parameterized CSI ? <n> u is NOT a valid Kitty query and produces no response.
        assert!(tracker.feed("\x1b[?123u\x1b[?1;2u").responses.is_empty());

        // 6. RIS (ESC c) resets all tracked modes and stack.
        tracker.feed("\x1b[>5u\x1b[?9001;1;2004h");
        assert!(tracker.feed("\x1bc").changed);
        assert_eq!(tracker.state(), TerminalInputModeState::default());
        assert_eq!(tracker.preamble(), "");

        // 7. Truncation at MAX_FEED_BYTES resets partial parse state instead of splicing into the next chunk.
        let mut oversized = vec![b'x'; MAX_FEED_BYTES + 10];
        oversized[MAX_FEED_BYTES - 1] = 0x1b;
        let _ = tracker.feed_bytes(&oversized);
        // If partial ESC had leaked across truncation, "[?2004h" would falsely enable bracketed paste.
        assert!(!tracker.feed("[?2004h").changed);
        assert!(!tracker.state().bracketed_paste);
    }
}
