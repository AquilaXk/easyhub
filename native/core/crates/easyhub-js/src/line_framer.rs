//! Reusable cursor- and buffer-based byte line framers with word-wide (`u64` SWAR) newline scanning.
//!
//! Replaces O(N^2) per-line `Vec::drain(..=pos)` shifts and per-line `Vec<u8>` allocations across
//! SSE and line-oriented wire decoders while preserving exact chunk-boundary and CRLF semantics.

use std::ops::ControlFlow;

// WHY: caps long-lived framing buffer capacity so one huge event does not pin megabytes forever.
pub const BUFFER_RETAIN_BYTES: usize = 64 * 1024;
// WHY: amortizes compaction memmoves in `LineCursor` to O(1) per byte across large multi-line reads.
const COMPACT_THRESHOLD_BYTES: usize = 16 * 1024;

/// Finds the first index of `needle` in `bytes` using 8-byte SWAR scanning.
#[inline]
pub fn find_byte(bytes: &[u8], needle: u8) -> Option<usize> {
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

/// Finds the first index of `b'\n'` or `b'\r'` in `bytes` using 8-byte SWAR scanning.
#[inline]
pub fn find_eol(bytes: &[u8]) -> Option<usize> {
    const LO: u64 = 0x0101_0101_0101_0101;
    const HI: u64 = 0x8080_8080_8080_8080;
    const LF: u64 = (b'\n' as u64) * LO;
    const CR: u64 = (b'\r' as u64) * LO;
    let (chunks, remainder) = bytes.as_chunks::<8>();
    let mut offset = 0usize;
    for chunk in chunks {
        let word = u64::from_le_bytes(*chunk);
        let x_lf = word ^ LF;
        let x_cr = word ^ CR;
        let mask = ((x_lf.wrapping_sub(LO) & !x_lf) | (x_cr.wrapping_sub(LO) & !x_cr)) & HI;
        if mask != 0 {
            return Some(offset + (mask.trailing_zeros() as usize >> 3));
        }
        offset += 8;
    }
    remainder.iter().position(|&b| b == b'\n' || b == b'\r').map(|i| offset + i)
}

/// Drops a single trailing `b'\r'` from `line`, if present.
#[inline]
pub fn strip_cr(line: &[u8]) -> &[u8] {
    line.strip_suffix(b"\r").unwrap_or(line)
}

/// Streaming byte line framer that only buffers incomplete trailing lines across chunks.
///
/// Complete lines inside an incoming chunk are borrowed directly from the caller's slice with zero
/// copying and zero heap allocation; only the fragment spanning a chunk boundary touches `buf`.
#[derive(Default, Debug, Clone)]
pub struct LineFramer {
    buf: Vec<u8>,
    pending_cr: bool,
}

impl LineFramer {
    /// Whether an incomplete line is currently buffered.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }

    /// Current retained heap capacity of the incomplete-line buffer.
    #[inline]
    pub fn capacity(&self) -> usize {
        self.buf.capacity()
    }

    /// Clears buffered bytes and drops oversized capacity above [`BUFFER_RETAIN_BYTES`].
    pub fn clear(&mut self) {
        self.buf.clear();
        self.pending_cr = false;
        self.shrink_if_oversized();
    }

    /// Takes any incomplete trailing bytes remaining at EOF and resets the framer.
    pub fn take_trailing(&mut self) -> Vec<u8> {
        self.pending_cr = false;
        std::mem::take(&mut self.buf)
    }

    fn shrink_if_oversized(&mut self) {
        if self.buf.capacity() > BUFFER_RETAIN_BYTES {
            if self.buf.is_empty() {
                self.buf = Vec::new();
            } else if self.buf.len() <= BUFFER_RETAIN_BYTES {
                self.buf.shrink_to(BUFFER_RETAIN_BYTES);
            }
        }
    }

    /// Feeds `chunk`, invoking `on_line` for each `\n`-terminated line (without the `\n`; a trailing
    /// `\r` is left intact so callers can strip one `\r` with [`strip_cr`] or trim all trailing `\r`).
    ///
    /// Stops immediately and returns `Some(B)` if `on_line` returns `ControlFlow::Break(B)`.
    pub fn feed_lf<B>(&mut self, chunk: &[u8], mut on_line: impl FnMut(&[u8]) -> ControlFlow<B>) -> Option<B> {
        if chunk.is_empty() {
            return None;
        }
        let mut rest = chunk;
        if !self.buf.is_empty() {
            let Some(nl) = find_byte(rest, b'\n') else {
                self.buf.extend_from_slice(rest);
                return None;
            };
            self.buf.extend_from_slice(&rest[..nl]);
            let stop = on_line(&self.buf);
            self.buf.clear();
            self.shrink_if_oversized();
            if let ControlFlow::Break(value) = stop {
                return Some(value);
            }
            rest = &rest[nl + 1..];
        }
        while let Some(nl) = find_byte(rest, b'\n') {
            let line = &rest[..nl];
            rest = &rest[nl + 1..];
            if let ControlFlow::Break(value) = on_line(line) {
                return Some(value);
            }
        }
        if !rest.is_empty() {
            self.buf.extend_from_slice(rest);
        }
        None
    }

    /// Feeds `chunk`, invoking `on_line` for each line terminated by `\n`, `\r\n`, or bare `\r`
    /// (WHATWG SSE line endings), including `\r\n` split across chunk boundaries.
    pub fn feed_any_eol(&mut self, chunk: &[u8], mut on_line: impl FnMut(&[u8])) {
        if chunk.is_empty() {
            return;
        }
        let mut rest = chunk;
        if self.pending_cr {
            self.pending_cr = false;
            if let Some(after_lf) = rest.strip_prefix(b"\n") {
                rest = after_lf;
                if rest.is_empty() {
                    return;
                }
            }
        }
        if !self.buf.is_empty() {
            let Some(eol) = find_eol(rest) else {
                self.buf.extend_from_slice(rest);
                return;
            };
            self.buf.extend_from_slice(&rest[..eol]);
            on_line(&self.buf);
            self.buf.clear();
            self.shrink_if_oversized();
            rest = self.advance_past_eol(rest, eol);
        }
        while let Some(eol) = find_eol(rest) {
            let line = &rest[..eol];
            rest = self.advance_past_eol(rest, eol);
            on_line(line);
        }
        if !rest.is_empty() {
            self.buf.extend_from_slice(rest);
        }
    }

    #[inline]
    fn advance_past_eol<'a>(&mut self, rest: &'a [u8], eol: usize) -> &'a [u8] {
        if rest[eol] == b'\r' {
            if eol + 1 < rest.len() {
                if rest[eol + 1] == b'\n' { &rest[eol + 2..] } else { &rest[eol + 1..] }
            } else {
                self.pending_cr = true;
                &[]
            }
        } else {
            &rest[eol + 1..]
        }
    }
}

/// Reusable cursor buffer for pull-style line and fixed-byte wire readers (IMAP/SMTP).
///
/// Advances an integer read cursor on each line/read instead of shifting remaining bytes with
/// `Vec::drain(..=at)`, compacting lazily once the consumed prefix is empty or exceeds the threshold.
#[derive(Default, Debug)]
pub struct LineCursor {
    buf: Vec<u8>,
    pos: usize,
}

impl LineCursor {
    /// Bytes received and not yet consumed.
    #[inline]
    pub fn pending(&self) -> &[u8] {
        &self.buf[self.pos..]
    }

    /// Number of unread bytes currently buffered.
    #[inline]
    pub fn pending_len(&self) -> usize {
        self.buf.len() - self.pos
    }

    /// Compacts consumed prefix bytes before exposing the backing `Vec` for appending (e.g. inflate).
    pub fn prepare_append(&mut self) -> &mut Vec<u8> {
        self.compact_if_needed();
        &mut self.buf
    }

    /// Appends `bytes` to the unread tail, compacting first when appropriate.
    pub fn extend_from_slice(&mut self, bytes: &[u8]) {
        self.compact_if_needed();
        self.buf.extend_from_slice(bytes);
    }

    /// Current retained heap capacity of the backing buffer.
    #[inline]
    pub fn capacity(&self) -> usize {
        self.buf.capacity()
    }

    /// Clears all buffered bytes, resets the read cursor, and drops oversized capacity above
    /// [`BUFFER_RETAIN_BYTES`].
    pub fn clear(&mut self) {
        self.buf.clear();
        self.pos = 0;
        self.shrink_if_oversized();
    }

    /// Borrows the next complete `\n`-terminated line (without `\n` and optional trailing `\r`),
    /// advancing the read cursor past the terminator.
    pub fn next_line(&mut self) -> Option<&[u8]> {
        let rel = find_byte(&self.buf[self.pos..], b'\n')?;
        let start = self.pos;
        let end = start + rel;
        self.pos = end + 1;
        let line_end = if end > start && self.buf[end - 1] == b'\r' { end - 1 } else { end };
        Some(&self.buf[start..line_end])
    }

    /// Copies out the next complete `\n`-terminated line (without `\n` and optional trailing `\r`),
    /// resetting the buffer immediately if fully drained.
    pub fn take_line(&mut self) -> Option<Vec<u8>> {
        let line = self.next_line()?.to_vec();
        self.reset_if_empty();
        Some(line)
    }

    /// Copies out `count` unread bytes if available, advancing the cursor.
    pub fn take_exact(&mut self, count: usize) -> Option<Vec<u8>> {
        if self.pending_len() < count {
            return None;
        }
        let start = self.pos;
        self.pos += count;
        let out = self.buf[start..start + count].to_vec();
        self.reset_if_empty();
        Some(out)
    }

    /// Resets buffer and cursor to 0 if all buffered bytes have been consumed, dropping oversized
    /// capacity above [`BUFFER_RETAIN_BYTES`].
    #[inline]
    pub fn reset_if_empty(&mut self) {
        if self.pos == self.buf.len() {
            self.buf.clear();
            self.pos = 0;
            self.shrink_if_oversized();
        }
    }

    /// Compacts consumed prefix bytes when the buffer is empty or the consumed prefix exceeds the
    /// compaction threshold, and drops oversized capacity above [`BUFFER_RETAIN_BYTES`].
    pub fn compact_if_needed(&mut self) {
        if self.pos == self.buf.len() {
            self.buf.clear();
            self.pos = 0;
            self.shrink_if_oversized();
        } else if self.pos >= COMPACT_THRESHOLD_BYTES {
            let remaining = self.buf.len() - self.pos;
            self.buf.copy_within(self.pos.., 0);
            self.buf.truncate(remaining);
            self.pos = 0;
            self.shrink_if_oversized();
        }
    }

    fn shrink_if_oversized(&mut self) {
        if self.buf.capacity() > BUFFER_RETAIN_BYTES {
            if self.buf.is_empty() {
                self.buf = Vec::new();
            } else if self.buf.len() <= BUFFER_RETAIN_BYTES {
                self.buf.shrink_to(BUFFER_RETAIN_BYTES);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_byte_matches_linear_scan_across_alignments_and_byte_values() {
        for len in 0..=40 {
            for pos in 0..=len {
                let mut buf = vec![0x7fu8; len];
                if pos < len {
                    buf[pos] = b'\n';
                }
                assert_eq!(find_byte(&buf, b'\n'), (pos < len).then_some(pos), "len={len} pos={pos}");
            }
        }
        // High bytes (>= 0x80) and zero bytes must never false-positive or mask real matches.
        let tricky = [0x00, 0x01, 0x7f, 0x80, 0x8a, 0xfe, 0xff, 0x0a, 0x0a];
        assert_eq!(find_byte(&tricky, 0x00), Some(0));
        assert_eq!(find_byte(&tricky, 0x80), Some(3));
        assert_eq!(find_byte(&tricky, 0xff), Some(6));
        assert_eq!(find_byte(&tricky, b'\n'), Some(7));
        assert_eq!(find_byte(&tricky, 0x55), None);
    }

    #[test]
    fn find_eol_finds_earliest_cr_or_lf_across_alignments() {
        for len in 0..=32 {
            for pos in 0..=len {
                for &eol in b"\n\r" {
                    let mut buf = vec![b'a'; len];
                    if pos < len {
                        buf[pos] = eol;
                    }
                    if pos + 2 < len {
                        buf[pos + 2] = if eol == b'\n' { b'\r' } else { b'\n' };
                    }
                    assert_eq!(find_eol(&buf), (pos < len).then_some(pos), "len={len} pos={pos} eol={eol}");
                }
            }
        }
    }

    #[test]
    fn feed_lf_splits_arbitrary_chunk_boundaries_and_stops_early() {
        let wire = b"line1\r\nline2\n\nline4";
        for cut in 0..=wire.len() {
            let mut framer = LineFramer::default();
            let mut lines = Vec::new();
            framer.feed_lf(&wire[..cut], |l| {
                lines.push(strip_cr(l).to_vec());
                ControlFlow::<()>::Continue(())
            });
            framer.feed_lf(&wire[cut..], |l| {
                lines.push(strip_cr(l).to_vec());
                ControlFlow::<()>::Continue(())
            });
            assert_eq!(lines, vec![b"line1".to_vec(), b"line2".to_vec(), b"".to_vec()], "cut={cut}");
            assert_eq!(framer.take_trailing(), b"line4");
            assert!(framer.is_empty());
        }

        let mut framer = LineFramer::default();
        let mut seen = Vec::new();
        let stopped = framer.feed_lf(b"a\nb\nc\n", |l| {
            seen.push(l.to_vec());
            if l == b"b" { ControlFlow::Break("stop") } else { ControlFlow::Continue(()) }
        });
        assert_eq!(stopped, Some("stop"));
        assert_eq!(seen, vec![b"a".to_vec(), b"b".to_vec()]);
    }

    #[test]
    fn feed_any_eol_handles_split_crlf_bare_cr_empty_chunks_and_capacity_cap() {
        let mut framer = LineFramer::default();
        let mut lines = Vec::new();
        let mut push = |bytes: &[u8]| framer.feed_any_eol(bytes, |l| lines.push(String::from_utf8_lossy(l).into_owned()));
        push(b"a\r");
        push(b"");
        push(b"\nb\r");
        push(b"\r");
        push(b"c\r\nd\n");
        assert_eq!(lines, vec!["a", "b", "", "c", "d"]);
        assert!(framer.is_empty());

        let huge = vec![b'x'; BUFFER_RETAIN_BYTES * 2];
        framer.feed_any_eol(&huge, |_| {});
        framer.feed_any_eol(b"\n", |l| assert_eq!(l.len(), BUFFER_RETAIN_BYTES * 2));
        assert!(framer.capacity() <= BUFFER_RETAIN_BYTES);
    }

    #[test]
    fn line_cursor_advances_and_compacts_without_shifting_per_line() {
        let mut cursor = LineCursor::default();
        cursor.extend_from_slice(b"one\r\ntwo\nthree\r\n");
        assert_eq!(cursor.take_line().as_deref(), Some(&b"one"[..]));
        assert_eq!(cursor.take_line().as_deref(), Some(&b"two"[..]));
        assert_eq!(cursor.pending(), b"three\r\n");
        assert_eq!(cursor.take_exact(5).as_deref(), Some(&b"three"[..]));
        assert_eq!(cursor.take_line().as_deref(), Some(&b""[..]));
        assert_eq!(cursor.pending_len(), 0);

        // Trigger lazy compaction after exceeding COMPACT_THRESHOLD_BYTES.
        let chunk = format!("{}\nrest", "a".repeat(COMPACT_THRESHOLD_BYTES + 10));
        cursor.extend_from_slice(chunk.as_bytes());
        assert_eq!(cursor.take_line().map(|l| l.len()), Some(COMPACT_THRESHOLD_BYTES + 10));
        assert_eq!(cursor.pending(), b"rest");
        cursor.extend_from_slice(b"_more\n");
        assert_eq!(cursor.take_line().as_deref(), Some(&b"rest_more"[..]));
        assert_eq!(cursor.pending_len(), 0);

        // Oversized capacity from one huge line is released once drained.
        let huge = format!("{}\n", "z".repeat(BUFFER_RETAIN_BYTES * 2));
        cursor.extend_from_slice(huge.as_bytes());
        assert_eq!(cursor.take_line().map(|l| l.len()), Some(BUFFER_RETAIN_BYTES * 2));
        assert!(cursor.capacity() <= BUFFER_RETAIN_BYTES);
    }
}
