//! The replay window of a terminal tab (`TerminalReplayBuffer`). Positions are UTF-16 code
//! units, as in the Node twin: cursors a client holds must keep their meaning across the move.

use std::collections::VecDeque;

/// Characters a tab retains for reattach (`REPLAY_BUFFER_LIMIT`).
pub const REPLAY_BUFFER_LIMIT: usize = 200_000;

/// 1000 cursor units per wall-clock millisecond: a terminal would have to print over 1000
/// characters per millisecond of its lifetime to reach the epoch of one created after it.
pub fn cursor_epoch(now_ms: u64) -> u64 {
    now_ms.saturating_mul(1000)
}

pub struct ReplayBuffer {
    units: VecDeque<u16>,
    limit: usize,
    appended: u64,
    start_offset: u64,
}

/// Output after a cursor.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Replay {
    pub text: String,
    pub cursor: u64,
    /// The requested position had been trimmed away: the text starts at the oldest retained
    /// character instead.
    pub reset: bool,
}

fn decode_utf16_slices(a: &[u16], b: &[u16]) -> String {
    if b.is_empty() {
        return String::from_utf16_lossy(a);
    }
    if a.is_empty() {
        return String::from_utf16_lossy(b);
    }
    let mut out = String::with_capacity(a.len() + b.len());
    for ch in char::decode_utf16(a.iter().chain(b.iter()).copied()) {
        out.push(ch.unwrap_or(char::REPLACEMENT_CHARACTER));
    }
    out
}

impl ReplayBuffer {
    /// `start_offset` lets a recreated terminal begin above every cursor its predecessor
    /// issued, so those stale cursors fall below the oldest retained position.
    pub fn new(limit: usize, start_offset: u64) -> Self {
        Self { units: VecDeque::new(), limit: limit.max(1), appended: start_offset, start_offset }
    }

    pub fn append(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let count = if text.is_ascii() { text.len() } else { text.chars().map(char::len_utf16).sum() };
        self.appended += count as u64;
        if count >= self.limit {
            self.units.clear();
            let skip = count - self.limit;
            self.units.extend(text.encode_utf16().skip(skip));
            return;
        }
        let overflow = self.units.len().saturating_add(count).saturating_sub(self.limit);
        if overflow > 0 {
            self.units.drain(..overflow);
        }
        self.units.extend(text.encode_utf16());
    }

    pub fn read(&self) -> String {
        let (a, b) = self.units.as_slices();
        decode_utf16_slices(a, b)
    }

    /// The window as Node's string: a cut inside a non-BMP character leaves its low surrogate first, which Node keeps (it slices the JS
    /// string) and a Rust string cannot hold. That unit is returned on its own, the rest is the text after it. Appended text is always
    /// well formed, so a unit like that can only stand first.
    pub fn read_window(&self) -> (Option<u16>, String) {
        let (a, b) = self.units.as_slices();
        match self.units.front().copied() {
            Some(lead) if (0xdc00..0xe000).contains(&lead) => {
                let (a_rest, b_rest) = if !a.is_empty() { (&a[1..], b) } else { (a, &b[1..]) };
                (Some(lead), decode_utf16_slices(a_rest, b_rest))
            }
            _ => (None, decode_utf16_slices(a, b)),
        }
    }

    /// Total characters ever appended, including the start offset (never decreases).
    pub fn cursor(&self) -> u64 {
        self.appended
    }

    /// This terminal's own output exceeded the retained window.
    pub fn trimmed(&self) -> bool {
        self.appended - self.start_offset > self.units.len() as u64
    }

    /// Output appended after `cursor`, without consuming anything.
    pub fn read_since(&self, cursor: u64) -> Replay {
        let oldest = self.appended - self.units.len() as u64;
        if cursor < oldest || cursor > self.appended {
            return Replay { text: self.read(), cursor: self.appended, reset: true };
        }
        let skip = (cursor - oldest) as usize;
        let (a, b) = self.units.as_slices();
        let (a_slice, b_slice) = if skip <= a.len() { (&a[skip..], b) } else { (&[][..], &b[skip - a.len()..]) };
        Replay { text: decode_utf16_slices(a_slice, b_slice), cursor: self.appended, reset: false }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrapped_ring_buffer_reads_and_splits_surrogate_pairs_identically() {
        let mut buf = ReplayBuffer::new(6, 100);
        // Push 4 ASCII units then wrap by pushing 4 more units so VecDeque splits across (a, b).
        buf.append("abcd");
        buf.append("ef😀"); // 'e','f' + 2 surrogate units -> 8 total, keeps "cdef😀" (6 units)
        assert!(buf.trimmed());
        assert_eq!(buf.cursor(), 108);
        assert_eq!(buf.read(), "cdef😀");
        assert_eq!(buf.read_window(), (None, "cdef😀".to_owned()));
        assert_eq!(buf.read_since(104), Replay { text: "ef😀".to_owned(), cursor: 108, reset: false });
        assert_eq!(buf.read_since(106), Replay { text: "😀".to_owned(), cursor: 108, reset: false });

        // Force a cut right inside the surrogate pair so the oldest retained unit is the low surrogate.
        buf.append("12345"); // 5 units -> keeps low surrogate of 😀 + "12345" (6 units)
        let (lead, rest) = buf.read_window();
        assert!(lead.is_some_and(|u| (0xdc00..0xe000).contains(&u)));
        assert_eq!(rest, "12345");

        // Append >= limit directly replaces the buffer with the trailing `limit` UTF-16 units.
        buf.append("0123456789");
        assert_eq!(buf.read(), "456789");
        assert!(buf.read_since(100).reset);
    }
}
