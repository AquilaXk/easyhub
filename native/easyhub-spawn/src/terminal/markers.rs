//! Command activity of one tab, read from the private OSC markers EasyHub's shell integration
//! prints and passive terminal attention sequences from CLI/TUI agents:
//!   ESC ] 697 ; P BEL        a prompt is showing
//!   ESC ] 697 ; C BEL        the line just entered starts running
//!   ESC ] 697 ; D ; <n> BEL  the command finished with exit code n
//!   ESC ] 697 ; A [; reason] BEL  a CLI/TUI agent needs user input / attention
//!   ESC ] 697 ; R BEL        a CLI/TUI agent resumed running
//! (ST = ESC \ is accepted in place of BEL.) The scanner removes every complete 697 marker from
//! the stream before it is buffered or shown, so a replay trimmed mid-sequence can never expose
//! marker text. Standard OSC 9 / 99 / 777 notification sequences are observed passively without
//! altering terminal output.

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::time::Duration;

use easyhub_rt::TimerHandle;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Marker {
    Prompt,
    Start,
    Done {
        exit_code: Option<i64>,
    },
    /// A CLI/TUI agent inside the terminal requested user input or approval.
    Attention,
    /// A CLI/TUI agent explicitly cleared its attention request and resumed running.
    Resume,
}

// WHY: UTF-16 form of OSC 697 prefix (`ESC ] 6 9 7 ;`) without per-call heap allocation.
const PREFIX_U16: [u16; 6] = [0x1b, b']' as u16, b'6' as u16, b'9' as u16, b'7' as u16, b';' as u16];
// WHY: longest OSC 697 body worth holding across chunks ("D;-2147483648" or "A;<short-reason>").
const MAX_BODY: usize = 24;
// WHY: caps incomplete OSC 9/99/777 carry buffer across chunks so unterminated escape sequences cannot grow without bound.
pub const MAX_ATTENTION_PENDING_BYTES: usize = 256;

/// Finds the first index of `needle` in `bytes` using 8-byte SWAR scanning.
#[inline]
fn find_byte(bytes: &[u8], needle: u8) -> Option<usize> {
    const LO: u64 = 0x0101_0101_0101_0101;
    const HI: u64 = 0x8080_8080_8080_8080;
    let splat = u64::from(needle) * LO;
    let (chunks, remainder) = bytes.as_chunks::<8>();
    let mut offset = 0usize;
    for chunk in chunks {
        let word = u64::from_le_bytes(*chunk);
        let x = word ^ splat;
        let mask = x.wrapping_sub(LO) & !x & HI;
        if mask != 0 {
            return Some(offset + (mask.trailing_zeros() as usize >> 3));
        }
        offset += 8;
    }
    remainder.iter().position(|&b| b == needle).map(|i| offset + i)
}

fn parse(body: &[u8]) -> Option<Marker> {
    match body {
        b"P" => Some(Marker::Prompt),
        b"C" => Some(Marker::Start),
        b"D" => Some(Marker::Done { exit_code: None }),
        b"A" => Some(Marker::Attention),
        b"R" => Some(Marker::Resume),
        _ => {
            if let Some(reason) = body.strip_prefix(b"A;") {
                if !reason.is_empty() && reason.iter().all(|b| (0x20..=0x7e).contains(b)) {
                    return Some(Marker::Attention);
                }
                return None;
            }
            let digits = body.strip_prefix(b"D;")?;
            let negative = digits.first() == Some(&b'-');
            let digits = if negative { &digits[1..] } else { digits };
            if digits.is_empty() || digits.len() > 10 || !digits.iter().all(u8::is_ascii_digit) {
                return None;
            }
            let value: i64 = std::str::from_utf8(digits).ok()?.parse().ok()?;
            Some(Marker::Done { exit_code: Some(if negative { -value } else { value }) })
        }
    }
}

fn find<T: PartialEq>(haystack: &[T], needle: &[T], from: usize) -> Option<usize> {
    haystack.get(from..)?.windows(needle.len()).position(|w| w == needle).map(|at| at + from)
}

/// Streaming marker reader and stripper over decoded text. Positions and the 24-character
/// marker bound count UTF-16 units, as the Node twin counts string indices. A chunk ending where
/// a marker may begin holds that tail back until the next chunk (or [`flush`](Self::flush))
/// decides it; every complete marker is removed from the returned text. The tail is released on
/// the next chunk, at the end of the stream, or by the tab's 50 ms flush ([`crate::terminal::HELD_FLUSH`]).
#[derive(Default)]
pub struct MarkerScanner {
    carry: Vec<u16>,
}

impl MarkerScanner {
    /// Release held-back text as output.
    pub fn flush(&mut self) -> String {
        String::from_utf16_lossy(&std::mem::take(&mut self.carry))
    }

    /// Text is held back, waiting for the chunk that decides whether it starts a marker.
    pub fn is_holding(&self) -> bool {
        !self.carry.is_empty()
    }

    pub fn scan(&mut self, data: &str) -> (String, Vec<Marker>) {
        if self.carry.is_empty() && find_byte(data.as_bytes(), 0x1b).is_none() {
            return (data.to_owned(), Vec::new());
        }
        let mut input = std::mem::take(&mut self.carry);
        input.extend(data.encode_utf16());
        let mut markers = Vec::new();
        let mut out: Vec<u16> = Vec::with_capacity(input.len());
        let mut from = 0usize;
        let mut search = 0usize;
        while let Some(start) = find(&input, &PREFIX_U16, search) {
            let body = start + PREFIX_U16.len();
            let window = &input[body..(body + MAX_BODY + 2).min(input.len())];
            let bel = window.iter().position(|u| *u == 0x07);
            let st = find(window, &[0x1b, u16::from(b'\\')], 0);
            let end = match (bel, st) {
                (Some(b), Some(s)) => Some(b.min(s)),
                (b, s) => b.or(s),
            };
            match end {
                None if input.len() - body <= MAX_BODY => {
                    // Unterminated so far: hold it for the rest.
                    out.extend_from_slice(&input[from..start]);
                    self.carry = input[start..].to_vec();
                    return (String::from_utf16_lossy(&out), markers);
                }
                None => search = body,
                Some(end) if end > MAX_BODY => search = body,
                Some(end) => {
                    let ascii: Option<Vec<u8>> = window[..end].iter().map(|u| u8::try_from(*u).ok().filter(u8::is_ascii)).collect();
                    if let Some(marker) = ascii.and_then(|b| parse(&b)) {
                        markers.push(marker);
                    }
                    out.extend_from_slice(&input[from..start]);
                    let terminator = if Some(end) == bel { 1 } else { 2 };
                    from = body + end + terminator;
                    search = from;
                }
            }
        }
        // A chunk ending inside the prefix itself ("…\x1b]69").
        let held = (1..=(PREFIX_U16.len() - 1).min(input.len() - from)).rev().find(|length| input.ends_with(&PREFIX_U16[..*length])).unwrap_or(0);
        out.extend_from_slice(&input[from..input.len() - held]);
        self.carry = input[input.len() - held..].to_vec();
        (String::from_utf16_lossy(&out), markers)
    }
}

#[derive(Default)]
pub struct Utf8Decoder {
    pending: Vec<u8>,
}

impl Utf8Decoder {
    pub fn push(&mut self, bytes: &[u8]) -> String {
        if bytes.is_empty() {
            return String::new();
        }
        if self.pending.is_empty()
            && let Ok(valid) = std::str::from_utf8(bytes)
        {
            return valid.to_owned();
        }
        let owned;
        let mut rest = if self.pending.is_empty() {
            bytes
        } else {
            let mut input = std::mem::take(&mut self.pending);
            input.extend_from_slice(bytes);
            owned = input;
            owned.as_slice()
        };
        let mut text = String::with_capacity(rest.len());
        loop {
            match std::str::from_utf8(rest) {
                Ok(valid) => {
                    text.push_str(valid);
                    return text;
                }
                Err(error) => {
                    let (valid, after) = rest.split_at(error.valid_up_to());
                    if let Ok(valid_str) = std::str::from_utf8(valid) {
                        text.push_str(valid_str);
                    }
                    match error.error_len() {
                        None => {
                            self.pending.extend_from_slice(after);
                            return text;
                        }
                        Some(length) => {
                            text.push('\u{FFFD}');
                            rest = &after[length..];
                        }
                    }
                }
            }
        }
    }

    /// The end of the stream: a character left incomplete is lost.
    pub fn finish(&mut self) -> String {
        if std::mem::take(&mut self.pending).is_empty() { String::new() } else { "\u{FFFD}".to_owned() }
    }
}

/// Passive single-pass detector for standard CLI/TUI agent notification sequences
/// (`OSC 9`, `OSC 99`, `OSC 777;notify`) that signal user attention is needed.
/// Never mutates or strips terminal output; bounds pending state by [`MAX_ATTENTION_PENDING_BYTES`].
#[derive(Default)]
pub struct AttentionScanner {
    pending: Vec<u8>,
}

impl AttentionScanner {
    pub fn reset(&mut self) {
        self.pending.clear();
    }

    /// Scans `text` for completed terminal attention notifications. Returns `true` if at least
    /// one attention notification completed in this chunk.
    pub fn scan(&mut self, text: &str) -> bool {
        let mut detected = false;
        let bytes = text.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            if self.pending.is_empty() {
                let Some(rel) = find_byte(&bytes[i..], 0x1b) else {
                    break;
                };
                self.pending.push(0x1b);
                i += rel + 1;
                continue;
            }
            let b = bytes[i];
            i += 1;
            if self.pending.len() == 1 {
                if b == b']' {
                    self.pending.push(b);
                } else {
                    self.pending.clear();
                    if b == 0x1b {
                        self.pending.push(b);
                    }
                }
                continue;
            }
            // Check ST terminator (`ESC \`) if the previous pending byte was ESC.
            if self.pending.last() == Some(&0x1b) {
                if b == b'\\' {
                    let body_end = self.pending.len() - 1;
                    if is_attention_osc(&self.pending[2..body_end]) {
                        detected = true;
                    }
                    self.pending.clear();
                    continue;
                }
                // A stray ESC starts a fresh candidate instead of being folded into the old sequence.
                self.pending.clear();
                self.pending.push(0x1b);
                if b == b']' {
                    self.pending.push(b);
                } else if b != 0x1b {
                    self.pending.clear();
                }
                continue;
            }
            if b == 0x07 {
                if is_attention_osc(&self.pending[2..]) {
                    detected = true;
                }
                self.pending.clear();
                continue;
            }
            if self.pending.len() >= MAX_ATTENTION_PENDING_BYTES {
                self.pending.clear();
                if b == 0x1b {
                    self.pending.push(b);
                }
                continue;
            }
            self.pending.push(b);
            // Early-abandon prefixes that cannot match `9;`, `99;`, or `777;`.
            if self.pending.len() <= 6 && !could_be_attention_prefix(&self.pending[2..]) {
                let tail_esc = b == 0x1b;
                self.pending.clear();
                if tail_esc {
                    self.pending.push(0x1b);
                }
            }
        }
        detected
    }
}

fn could_be_attention_prefix(prefix: &[u8]) -> bool {
    const TARGETS: [&[u8]; 3] = [b"9;", b"99;", b"777;"];
    TARGETS.iter().any(|target| if prefix.len() <= target.len() { target.starts_with(prefix) } else { prefix.starts_with(target) })
}

fn is_attention_osc(body: &[u8]) -> bool {
    if let Some(payload) = body.strip_prefix(b"9;") {
        // Exclude ConEmu/Windows Terminal progress (`9;4;...`) and CWD (`9;9;...`) reports.
        if payload.is_empty() || payload.starts_with(b"4;") || payload.starts_with(b"9;") {
            return false;
        }
        return !payload.iter().all(u8::is_ascii_whitespace);
    }
    if let Some(rest) = body.strip_prefix(b"99;") {
        let Some(sep) = rest.iter().position(|b| *b == b';') else {
            return false;
        };
        let meta = &rest[..sep];
        let payload = &rest[sep + 1..];
        if payload.is_empty() || payload.iter().all(u8::is_ascii_whitespace) {
            return false;
        }
        // Ignore Kitty notification close / query control frames.
        let is_control = meta.split(|b| *b == b':').any(|part| matches!(part, b"p=close" | b"p=?" | b"p=alive" | b"a=focus"));
        return !is_control;
    }
    if let Some(rest) = body.strip_prefix(b"777;notify;") {
        return !rest.is_empty() && !rest.iter().all(|b| *b == b';' || b.is_ascii_whitespace());
    }
    false
}

/// `finished`: a command completed while no view had the tab focused; the next focus clears it
/// back to `idle`.
/// `needs_input`: a CLI/TUI agent running inside the terminal needs user input or approval;
/// cleared by user input, explicit resume/clear hook, or the command finishing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ActivityState {
    Idle,
    Running,
    Finished,
    NeedsInput,
}

impl ActivityState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Running => "running",
            Self::Finished => "finished",
            Self::NeedsInput => "needs_input",
        }
    }
}

/// How long a view's focus holds without being renewed (`TERMINAL_FOCUS_LEASE_MS`): the renderer renews it every 10 s while it
/// shows the tab, so a window that vanished without closing its connection cannot keep the tab focused.
pub const FOCUS_LEASE: Duration = Duration::from_secs(30);

/// The lease of one view's focus: which arming is current, and its timer.
struct FocusLease {
    epoch: u64,
    timer: Option<TimerHandle>,
}

impl FocusLease {
    fn cancel(self) {
        if let Some(timer) = self.timer {
            let _ = timer.cancel();
        }
    }
}

/// One tab's activity state. Starts unknown (`None`); shell markers and CLI/TUI attention hooks
/// move it, so a plain shell without integration stays unknown until an agent signals attention.
/// A view's focus lasts until it unfocuses, its connection closes, or its lease ([`FOCUS_LEASE`])
/// lapses unrenewed.
pub struct ActivityTracker {
    current: Option<ActivityState>,
    /// The state held right before entering [`ActivityState::NeedsInput`], restored once the user
    /// answers or the agent clears attention.
    pre_attention: Option<ActivityState>,
    focus: BTreeSet<String>,
    leases: BTreeMap<String, FocusLease>,
    last_epoch: u64,
    infer_start_from_submit: bool,
    /// The shell exited ([`Self::exit`]): the state stays ended, whatever its last output or a view still reports.
    ended: bool,
}

/// Returns `true` when `data` consists solely of terminal focus-in (`CSI I`) / focus-out (`CSI O`)
/// report sequences emitted automatically by terminal emulators under mode `?1004h`.
fn is_only_focus_report(mut data: &str) -> bool {
    if data.is_empty() {
        return false;
    }
    while !data.is_empty() {
        if let Some(rest) = data.strip_prefix("\x1b[I").or_else(|| data.strip_prefix("\x1b[O")) {
            data = rest;
        } else {
            return false;
        }
    }
    true
}

impl ActivityTracker {
    /// `infer_start_from_submit`: the integration reports prompts only (cmd), so a line
    /// submitted at a prompt is what starts a command.
    pub fn new(infer_start_from_submit: bool) -> Self {
        Self { current: None, pre_attention: None, focus: BTreeSet::new(), leases: BTreeMap::new(), last_epoch: 0, infer_start_from_submit, ended: false }
    }

    pub fn state(&self) -> Option<ActivityState> {
        self.current
    }

    pub fn needs_input(&self) -> bool {
        self.current == Some(ActivityState::NeedsInput)
    }

    fn set(&mut self, state: Option<ActivityState>) -> Option<Option<ActivityState>> {
        if self.ended || self.current == state {
            return None;
        }
        self.current = state;
        Some(state)
    }

    /// Each method returns the new state when it changed.
    pub fn marker(&mut self, marker: Marker) -> Option<Option<ActivityState>> {
        match marker {
            Marker::Start => {
                self.pre_attention = None;
                self.set(Some(ActivityState::Running))
            }
            Marker::Attention => self.set_needs_input(true),
            Marker::Resume => {
                if self.current == Some(ActivityState::NeedsInput) {
                    let next = self.pre_attention.take().unwrap_or(ActivityState::Running);
                    self.set(Some(next))
                } else {
                    None
                }
            }
            Marker::Prompt | Marker::Done { .. } => {
                if matches!(self.current, Some(ActivityState::Running | ActivityState::NeedsInput)) {
                    self.pre_attention = None;
                    let next = if self.focus.is_empty() { ActivityState::Finished } else { ActivityState::Idle };
                    return self.set(Some(next));
                }
                if marker == Marker::Prompt && self.current.is_none() {
                    return self.set(Some(ActivityState::Idle));
                }
                None
            }
        }
    }

    /// Passive terminal notification (`OSC 9` / `OSC 99` / `OSC 777;notify`) observed in output.
    /// Marks `needs_input` while a command is running or when running without shell integration;
    /// ignored while sitting idle at a prompt.
    pub fn terminal_notification(&mut self) -> Option<Option<ActivityState>> {
        if self.ended || !matches!(self.current, Some(ActivityState::Running) | None) {
            return None;
        }
        self.set_needs_input(true)
    }

    /// Explicit CLI/TUI agent hook reporting whether the running agent currently needs user input.
    pub fn set_needs_input(&mut self, needs_input: bool) -> Option<Option<ActivityState>> {
        if self.ended {
            return None;
        }
        if needs_input {
            if self.current == Some(ActivityState::NeedsInput) {
                return None;
            }
            self.pre_attention = self.current;
            return self.set(Some(ActivityState::NeedsInput));
        }
        if self.current == Some(ActivityState::NeedsInput) {
            let next = self.pre_attention.take();
            return self.set(next);
        }
        None
    }

    /// Input written to the PTY (keystrokes, pastes, agent commands).
    /// Automatic terminal focus reports (`CSI I` / `CSI O`) do not clear `needs_input`.
    pub fn input(&mut self, data: &str) -> Option<Option<ActivityState>> {
        if self.ended || data.is_empty() {
            return None;
        }
        if self.current == Some(ActivityState::NeedsInput) {
            if is_only_focus_report(data) {
                return None;
            }
            let next = self.pre_attention.take();
            return self.set(next);
        }
        let settled = matches!(self.current, Some(ActivityState::Idle | ActivityState::Finished));
        if !self.infer_start_from_submit || !settled || !data.contains('\r') {
            return None;
        }
        self.set(Some(ActivityState::Running))
    }

    /// `client` names one view (a connection). Focusing clears `finished`, but leaves `needs_input`
    /// active until the user actually replies or the agent clears it.
    pub fn set_focus(&mut self, client: &str, focused: bool) -> Option<Option<ActivityState>> {
        if !focused {
            self.focus.remove(client);
            if let Some(lease) = self.leases.remove(client) {
                lease.cancel();
            }
            return None;
        }
        self.focus.insert(client.to_owned());
        if self.current == Some(ActivityState::Finished) {
            return self.set(Some(ActivityState::Idle));
        }
        None
    }

    /// Starts (or renews) the lease of `client`'s focus: `arm` is given the arming's number and returns the timer that, at the end of the
    /// lease, calls [`Self::lapse_focus`] with it. A renewal replaces the earlier timer.
    pub fn lease_focus(&mut self, client: &str, arm: impl FnOnce(u64) -> Option<TimerHandle>) {
        self.last_epoch += 1;
        let epoch = self.last_epoch;
        let timer = arm(epoch);
        if let Some(old) = self.leases.insert(client.to_owned(), FocusLease { epoch, timer }) {
            old.cancel();
        }
    }

    /// The lease numbered `epoch` of `client`'s focus ran out: the focus ends. A lease renewed since (another number) or ended is left.
    pub fn lapse_focus(&mut self, client: &str, epoch: u64) {
        if self.leases.get(client).is_some_and(|lease| lease.epoch == epoch) {
            self.leases.remove(client);
            self.focus.remove(client);
        }
    }

    /// Whether `client`'s focus stands.
    pub fn focused_by(&self, client: &str) -> bool {
        self.focus.contains(client)
    }

    /// The shell exited: nothing reports any more.
    pub fn exit(&mut self) -> Option<Option<ActivityState>> {
        self.pre_attention = None;
        self.focus.clear();
        for (_, lease) in std::mem::take(&mut self.leases) {
            lease.cancel();
        }
        let change = self.set(None);
        self.ended = true;
        change
    }
}

#[cfg(test)]
mod focus_lease {
    use super::*;

    fn finished_after_a_command(tracker: &mut ActivityTracker) -> Option<ActivityState> {
        tracker.marker(Marker::Start);
        tracker.marker(Marker::Done { exit_code: Some(0) });
        tracker.state()
    }

    /// A prompt the shell printed before it was ended can be read after the end: the ended tab stays ended (it was reported idle again,
    /// after its end, and counted as a live terminal).
    #[test]
    fn a_marker_read_after_the_exit_does_not_revive_the_activity() {
        let mut tracker = ActivityTracker::new(false);
        tracker.marker(Marker::Prompt);
        assert_eq!(tracker.exit(), Some(None));
        assert_eq!(tracker.marker(Marker::Prompt), None);
        assert_eq!(tracker.marker(Marker::Start), None);
        assert_eq!(tracker.marker(Marker::Attention), None);
        assert_eq!(tracker.set_needs_input(true), None);
        assert_eq!(tracker.terminal_notification(), None);
        assert_eq!(tracker.state(), None);
    }

    /// A view whose focus lease lapses no longer counts as focused: a command that completes then leaves the tab `finished`, not `idle`
    /// (a window that vanished without closing its connection cannot keep a tab focused).
    #[test]
    fn a_lapsed_focus_no_longer_keeps_the_tab_idle() {
        let mut tracker = ActivityTracker::new(false);
        tracker.set_focus("view", true);
        tracker.lease_focus("view", |_| None);
        tracker.lapse_focus("view", tracker.last_epoch);
        assert!(!tracker.focused_by("view"));
        assert_eq!(finished_after_a_command(&mut tracker), Some(ActivityState::Finished));
    }

    /// A renewal makes the earlier arming's lapse stale: the focus stands.
    #[test]
    fn a_renewed_focus_survives_the_earlier_lapse() {
        let mut tracker = ActivityTracker::new(false);
        tracker.set_focus("view", true);
        tracker.lease_focus("view", |_| None);
        let first = tracker.last_epoch;
        tracker.set_focus("view", true);
        tracker.lease_focus("view", |_| None);
        tracker.lapse_focus("view", first);
        assert!(tracker.focused_by("view"));
        assert_eq!(finished_after_a_command(&mut tracker), Some(ActivityState::Idle));
    }

    /// An unfocus ends the lease with the focus; a later lapse of its arming finds nothing.
    #[test]
    fn an_unfocus_ends_the_lease() {
        let mut tracker = ActivityTracker::new(false);
        tracker.set_focus("view", true);
        tracker.lease_focus("view", |_| None);
        let epoch = tracker.last_epoch;
        tracker.set_focus("view", false);
        tracker.set_focus("other", true);
        tracker.lapse_focus("view", epoch);
        assert!(tracker.focused_by("other"));
        assert!(!tracker.focused_by("view"));
    }

    /// The lease is the 30 s of `TERMINAL_FOCUS_LEASE_MS`, longer than the renderer's 10 s renewal.
    #[test]
    fn the_lease_is_thirty_seconds() {
        assert_eq!(FOCUS_LEASE, Duration::from_secs(30));
    }

    #[test]
    fn osc_697_attention_and_resume_markers_are_stripped_and_drive_needs_input() {
        let mut scanner = MarkerScanner::default();
        let (clean, markers) = scanner.scan("hello\x1b]697;A;approval\x07world\x1b]697;R\x1b\\!");
        assert_eq!(clean, "helloworld!");
        assert_eq!(markers, vec![Marker::Attention, Marker::Resume]);

        let mut tracker = ActivityTracker::new(false);
        assert_eq!(tracker.marker(Marker::Prompt), Some(Some(ActivityState::Idle)));
        assert_eq!(tracker.marker(Marker::Start), Some(Some(ActivityState::Running)));
        assert_eq!(tracker.marker(Marker::Attention), Some(Some(ActivityState::NeedsInput)));
        assert!(tracker.needs_input());
        assert_eq!(tracker.state().map(ActivityState::as_str), Some("needs_input"));

        // Focusing alone does NOT clear needs_input; user input or explicit resume does.
        assert_eq!(tracker.set_focus("desktop", true), None);
        assert_eq!(tracker.state(), Some(ActivityState::NeedsInput));

        assert_eq!(tracker.marker(Marker::Resume), Some(Some(ActivityState::Running)));
        assert!(!tracker.needs_input());

        // Entering needs_input again and replying via PTY input restores Running.
        assert_eq!(tracker.marker(Marker::Attention), Some(Some(ActivityState::NeedsInput)));
        assert_eq!(tracker.input("y\r"), Some(Some(ActivityState::Running)));

        // Exiting the CLI agent back to shell prompt while needs_input was active finishes the command.
        tracker.set_focus("desktop", false);
        assert_eq!(tracker.marker(Marker::Attention), Some(Some(ActivityState::NeedsInput)));
        assert_eq!(tracker.marker(Marker::Done { exit_code: Some(0) }), Some(Some(ActivityState::Finished)));
    }

    #[test]
    fn attention_scanner_detects_standard_osc_notifications_and_ignores_progress_or_oversize() {
        let mut scanner = AttentionScanner::default();
        // ConEmu progress (9;4) and CWD (9;9) must NOT trigger attention.
        assert!(!scanner.scan("\x1b]9;4;1;50\x07"));
        assert!(!scanner.scan("\x1b]9;9;/tmp/work\x07"));
        // Standard OSC 9 split across byte chunks must trigger.
        let msg = "\x1b]9;Approval required\x07";
        let mut hit = false;
        for ch in msg.chars() {
            let mut buf = [0u8; 4];
            hit |= scanner.scan(ch.encode_utf8(&mut buf));
        }
        assert!(hit);

        // OSC 99 Kitty notification (with ST terminator) triggers; close control frame does not.
        assert!(!scanner.scan("\x1b]99;i=1:p=close;done\x1b\\"));
        assert!(scanner.scan("\x1b]99;i=1;Agent awaits input\x1b\\"));

        // OSC 777 rxvt/VTE notification triggers.
        assert!(scanner.scan("\x1b]777;notify;CLI Agent;Confirm edit\x07"));

        // Unterminated oversize OSC 9 sequence exceeding MAX_ATTENTION_PENDING_BYTES is dropped fail-closed.
        let oversize = format!("\x1b]9;{}\x07", "A".repeat(MAX_ATTENTION_PENDING_BYTES + 32));
        assert!(!scanner.scan(&oversize));
        assert!(scanner.pending.is_empty());
        // Scanner remains healthy for subsequent valid notifications.
        assert!(scanner.scan("\x1b]9;Recovered\x07"));
    }

    #[test]
    fn non_integrated_shell_needs_input_restores_unknown_after_user_reply() {
        let mut tracker = ActivityTracker::new(false);
        assert_eq!(tracker.state(), None);
        assert_eq!(tracker.terminal_notification(), Some(Some(ActivityState::NeedsInput)));
        assert_eq!(tracker.input("y"), Some(None));
        assert_eq!(tracker.state(), None);
    }

    #[test]
    fn passive_notification_is_ignored_when_shell_is_idle_at_prompt() {
        let mut tracker = ActivityTracker::new(false);
        assert_eq!(tracker.marker(Marker::Prompt), Some(Some(ActivityState::Idle)));
        assert_eq!(tracker.terminal_notification(), None);
        assert_eq!(tracker.state(), Some(ActivityState::Idle));
        // Explicit hook still works if called directly.
        assert_eq!(tracker.set_needs_input(true), Some(Some(ActivityState::NeedsInput)));
        // Terminal focus-in/focus-out reports (`?1004h`) must NOT clear needs_input.
        assert_eq!(tracker.input("\x1b[I"), None);
        assert_eq!(tracker.input("\x1b[O"), None);
        assert_eq!(tracker.input("\x1b[I\x1b[O"), None);
        assert_eq!(tracker.state(), Some(ActivityState::NeedsInput));
        assert_eq!(tracker.set_needs_input(false), Some(Some(ActivityState::Idle)));
    }
}
