//! Streaming PTY output observer for terminal input modes.
//!
//! Tracks active Kitty keyboard protocol flags (push/pop/set/query), Windows
//! Terminal Win32 input mode (`?9001`), DEC application cursor keys (`?1`),
//! bracketed paste (`?2004`), and ECMA-48 RIS (`ESC c`), and generates a
//! restoration preamble for terminal reattach.

use std::collections::VecDeque;
use std::fmt::Write as _;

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

const DEC_MODE_DECCKM: u32 = 1;
const DEC_MODE_BRACKETED_PASTE: u32 = 2004;
const DEC_MODE_WIN32_INPUT: u32 = 9001;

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
enum PrivateMarker {
    None,
    Pop,
    Push,
    Set,
    QueryOrDec,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ScannerPhase {
    #[default]
    Ground,
    Esc,
    CsiEntry,
    CsiParam(PrivateMarker),
}

/// Single-pass byte state machine tracking terminal input modes across arbitrary chunk splits.
#[derive(Clone, Debug)]
pub struct TerminalInputModeTracker {
    state: TerminalInputModeState,
    kitty_stack: VecDeque<u8>,
    phase: ScannerPhase,
    params: [u8; MAX_PENDING_BYTES],
    params_len: usize,
}

impl Default for TerminalInputModeTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl TerminalInputModeTracker {
    pub fn new() -> Self {
        Self {
            state: TerminalInputModeState::default(),
            kitty_stack: VecDeque::new(),
            phase: ScannerPhase::Ground,
            params: [0; MAX_PENDING_BYTES],
            params_len: 0,
        }
    }

    pub fn reset(&mut self) {
        self.state = TerminalInputModeState::default();
        self.kitty_stack.clear();
        self.phase = ScannerPhase::Ground;
        self.params_len = 0;
    }

    pub fn state(&self) -> TerminalInputModeState {
        self.state
    }

    pub fn kitty_keyboard_flags(&self) -> u8 {
        self.state.kitty_keyboard_flags
    }

    pub fn supports_modified_enter(&self) -> bool {
        self.state.supports_modified_enter()
    }

    /// Generates the escape-sequence preamble required to restore active input modes on reattach.
    pub fn preamble(&self) -> String {
        let mut out = String::new();
        if self.state.kitty_keyboard_flags > 0 {
            let _ = write!(out, "\x1b[={};1u", self.state.kitty_keyboard_flags);
        }
        if self.state.win32_input_mode {
            out.push_str("\x1b[?9001h");
        }
        if self.state.application_cursor_keys {
            out.push_str("\x1b[?1h");
        }
        if self.state.bracketed_paste {
            out.push_str("\x1b[?2004h");
        }
        out
    }

    /// Feeds UTF-8 terminal output into the tracker.
    pub fn feed(&mut self, data: &str) -> TerminalInputModeFeedResult {
        self.feed_bytes(data.as_bytes())
    }

    /// Feeds raw PTY output bytes into the tracker, bounded to `MAX_FEED_BYTES` per call.
    pub fn feed_bytes(&mut self, data: &[u8]) -> TerminalInputModeFeedResult {
        let was_truncated = data.len() > MAX_FEED_BYTES;
        let bounded = &data[..data.len().min(MAX_FEED_BYTES)];
        let mut changed = false;
        let mut responses = Vec::new();

        for &byte in bounded {
            if self.step_byte(byte, &mut responses) {
                changed = true;
            }
        }

        if was_truncated {
            // Discard partial escape state at the truncation boundary so the next chunk cannot splice onto it.
            self.phase = ScannerPhase::Ground;
            self.params_len = 0;
        }

        TerminalInputModeFeedResult { changed, responses }
    }

    fn step_byte(&mut self, byte: u8, responses: &mut Vec<String>) -> bool {
        match self.phase {
            ScannerPhase::Ground => {
                if byte == 0x1b {
                    self.phase = ScannerPhase::Esc;
                }
                false
            }
            ScannerPhase::Esc => match byte {
                b'[' => {
                    self.params_len = 0;
                    self.phase = ScannerPhase::CsiEntry;
                    false
                }
                b'c' => {
                    // ECMA-48 RIS resets all active terminal modes and the Kitty flag stack.
                    let had_active = self.state != TerminalInputModeState::default();
                    self.reset();
                    had_active
                }
                0x1b => {
                    self.phase = ScannerPhase::Esc;
                    false
                }
                _ => {
                    self.phase = ScannerPhase::Ground;
                    false
                }
            },
            ScannerPhase::CsiEntry => match byte {
                b'<' => {
                    self.phase = ScannerPhase::CsiParam(PrivateMarker::Pop);
                    false
                }
                b'>' => {
                    self.phase = ScannerPhase::CsiParam(PrivateMarker::Push);
                    false
                }
                b'=' => {
                    self.phase = ScannerPhase::CsiParam(PrivateMarker::Set);
                    false
                }
                b'?' => {
                    self.phase = ScannerPhase::CsiParam(PrivateMarker::QueryOrDec);
                    false
                }
                b'0'..=b'9' | b';' => {
                    self.params[0] = byte;
                    self.params_len = 1;
                    self.phase = ScannerPhase::CsiParam(PrivateMarker::None);
                    false
                }
                0x1b => {
                    self.params_len = 0;
                    self.phase = ScannerPhase::Esc;
                    false
                }
                _ => {
                    self.params_len = 0;
                    self.phase = ScannerPhase::Ground;
                    false
                }
            },
            ScannerPhase::CsiParam(marker) => match byte {
                b'0'..=b'9' | b';' => {
                    if self.params_len >= MAX_PENDING_BYTES {
                        self.params_len = 0;
                        self.phase = ScannerPhase::Ground;
                    } else {
                        self.params[self.params_len] = byte;
                        self.params_len += 1;
                    }
                    false
                }
                b'u' => {
                    let count = self.params_len;
                    let snapshot = self.params;
                    self.params_len = 0;
                    self.phase = ScannerPhase::Ground;
                    self.dispatch_kitty(marker, &snapshot[..count], responses)
                }
                b'h' | b'l' if marker == PrivateMarker::QueryOrDec => {
                    let count = self.params_len;
                    let snapshot = self.params;
                    self.params_len = 0;
                    self.phase = ScannerPhase::Ground;
                    self.dispatch_dec_private(&snapshot[..count], byte == b'h')
                }
                0x1b => {
                    self.params_len = 0;
                    self.phase = ScannerPhase::Esc;
                    false
                }
                _ => {
                    self.params_len = 0;
                    self.phase = ScannerPhase::Ground;
                    false
                }
            },
        }
    }

    fn dispatch_kitty(&mut self, marker: PrivateMarker, params: &[u8], responses: &mut Vec<String>) -> bool {
        let before = self.state.kitty_keyboard_flags;
        match marker {
            PrivateMarker::Push => {
                if self.kitty_stack.len() >= MAX_KITTY_STACK_DEPTH {
                    self.kitty_stack.pop_front();
                }
                self.kitty_stack.push_back(self.state.kitty_keyboard_flags);
                let flags = (param_u64(params, 0).unwrap_or(0) as u8) & KITTY_FLAGS_MASK;
                self.state.kitty_keyboard_flags = flags;
            }
            PrivateMarker::Set => {
                let flags = (param_u64(params, 0).unwrap_or(0) as u8) & KITTY_FLAGS_MASK;
                match param_u64(params, 1).unwrap_or(1) {
                    0 => self.state.kitty_keyboard_flags = 0,
                    1 => self.state.kitty_keyboard_flags = flags,
                    2 => self.state.kitty_keyboard_flags |= flags,
                    3 => self.state.kitty_keyboard_flags &= !flags,
                    _ => {}
                }
            }
            PrivateMarker::Pop => {
                let pops = param_u64(params, 0).unwrap_or(1).max(1);
                if pops >= self.kitty_stack.len() as u64 {
                    self.kitty_stack.clear();
                    self.state.kitty_keyboard_flags = 0;
                } else {
                    for _ in 0..pops {
                        self.state.kitty_keyboard_flags = self.kitty_stack.pop_back().unwrap_or(0);
                    }
                }
            }
            PrivateMarker::QueryOrDec => {
                if params.is_empty() && responses.len() < MAX_RESPONSES_PER_FEED {
                    responses.push(format!("\x1b[?{}u", self.state.kitty_keyboard_flags));
                }
                return false;
            }
            PrivateMarker::None => return false,
        }
        self.state.kitty_keyboard_flags != before
    }

    fn dispatch_dec_private(&mut self, params: &[u8], enabled: bool) -> bool {
        let mut changed = false;
        for field in params.split(|&b| b == b';') {
            let Some(code) = decimal_u32(field) else { continue };
            let slot = match code {
                DEC_MODE_WIN32_INPUT => &mut self.state.win32_input_mode,
                DEC_MODE_DECCKM => &mut self.state.application_cursor_keys,
                DEC_MODE_BRACKETED_PASTE => &mut self.state.bracketed_paste,
                _ => continue,
            };
            if *slot != enabled {
                *slot = enabled;
                changed = true;
            }
        }
        changed
    }
}

fn param_u64(params: &[u8], index: usize) -> Option<u64> {
    let field = params.split(|&b| b == b';').nth(index)?;
    if field.is_empty() {
        return None;
    }
    let mut acc: u64 = 0;
    for &b in field {
        if !b.is_ascii_digit() {
            return None;
        }
        acc = acc.saturating_mul(10).saturating_add(u64::from(b - b'0'));
    }
    Some(acc)
}

fn decimal_u32(field: &[u8]) -> Option<u32> {
    if field.is_empty() {
        return None;
    }
    let mut acc: u32 = 0;
    for &b in field {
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

        let r2 = tracker.feed("\x1b[?1l\x1b[<1u");
        assert!(r2.changed);
        assert_eq!(tracker.kitty_keyboard_flags(), 0);
        assert_eq!(tracker.preamble(), "\x1b[?9001h\x1b[?2004h");
    }

    #[test]
    fn kitty_spec_modes_and_bitmask_and_default_push_zero() {
        let mut tracker = TerminalInputModeTracker::new();
        let r = tracker.feed("\x1b[>u");
        assert!(!r.changed);
        assert_eq!(tracker.kitty_keyboard_flags(), 0);

        tracker.feed("\x1b[=255;1u");
        assert_eq!(tracker.kitty_keyboard_flags(), 31);

        tracker.feed("\x1b[=3;3u");
        assert_eq!(tracker.kitty_keyboard_flags(), 28);

        tracker.feed("\x1b[=1;2u");
        assert_eq!(tracker.kitty_keyboard_flags(), 29);

        tracker.feed("\x1b[=5;0u");
        assert_eq!(tracker.kitty_keyboard_flags(), 0);
    }

    #[test]
    fn chunk_boundary_splits_including_lone_trailing_esc_are_preserved() {
        let mut tracker = TerminalInputModeTracker::new();
        assert!(!tracker.feed("hello\x1b").changed);
        assert!(tracker.feed("[?2004h").changed);
        assert!(tracker.state().bracketed_paste);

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

        for i in 1..=200u8 {
            tracker.feed(&format!("\x1b[>{}u", i & 0x1f));
        }
        assert_eq!(tracker.kitty_stack.len(), MAX_KITTY_STACK_DEPTH);

        let r = tracker.feed("\x1b[<9007199254740991u");
        assert!(r.changed || tracker.kitty_keyboard_flags() == 0);
        assert_eq!(tracker.kitty_keyboard_flags(), 0);
        assert!(tracker.kitty_stack.is_empty());

        let runaway = format!("\x1b[?{}h\x1b[?2004h", "9;".repeat(MAX_PENDING_BYTES));
        let r = tracker.feed(&runaway);
        assert!(r.changed);
        assert!(tracker.state().bracketed_paste);

        let storm = "\x1b[?u".repeat(MAX_RESPONSES_PER_FEED * 4);
        let r = tracker.feed(&storm);
        assert_eq!(r.responses.len(), MAX_RESPONSES_PER_FEED);

        assert!(tracker.feed("\x1b[?123u\x1b[?1;2u").responses.is_empty());

        tracker.feed("\x1b[>5u\x1b[?9001;1;2004h");
        assert!(tracker.feed("\x1bc").changed);
        assert_eq!(tracker.state(), TerminalInputModeState::default());
        assert_eq!(tracker.preamble(), "");

        let mut oversized = vec![b'x'; MAX_FEED_BYTES + 10];
        oversized[MAX_FEED_BYTES - 1] = 0x1b;
        let _ = tracker.feed_bytes(&oversized);
        assert!(!tracker.feed("[?2004h").changed);
        assert!(!tracker.state().bracketed_paste);
    }
}
