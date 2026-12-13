//! Raw terminal byte classification for the prompt editor (`components/prompt-input/key-signals.mjs`): the arrow and
//! modifier signals the key dispatch branches on, and the byte sequences that are terminal reports rather than text.
//!
//! The fork's input pipeline does not decode the `;2` (shift) or `;6` (ctrl+shift) modifier of an arrow, so those chords
//! arrive as raw input and are matched here. The report classifiers are the decoder's own (`easyhub_term::input`).

use easyhub_term::KeyFlags;
pub use easyhub_term::input::{is_csi_private_reply, is_discarded_control_input, is_mouse_report_sequence, printable_from_input};

/// The arrow, shift and ctrl+shift signals of one `(input, key)` event, packed into a `u16` bitmask.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ArrowSignals(u16);

impl ArrowSignals {
    pub const EMPTY: Self = Self(0);
    pub const CTRL_SHIFT_HELD: Self = Self(1 << 0);
    pub const RAW_CTRL_SHIFT_DOWN: Self = Self(1 << 1);
    pub const RAW_CTRL_SHIFT_LEFT: Self = Self(1 << 2);
    pub const RAW_CTRL_SHIFT_RIGHT: Self = Self(1 << 3);
    pub const RAW_CTRL_SHIFT_UP: Self = Self(1 << 4);
    pub const RAW_DOWN_ARROW: Self = Self(1 << 5);
    /// Any raw Shift or Ctrl+Shift arrow chord (the grid-selection hand-off signal).
    pub const RAW_SHIFT_ARROW_FOR_GRID: Self = Self(1 << 6);
    pub const RAW_SHIFT_DOWN: Self = Self(1 << 7);
    pub const RAW_SHIFT_LEFT: Self = Self(1 << 8);
    pub const RAW_SHIFT_RIGHT: Self = Self(1 << 9);
    pub const RAW_SHIFT_UP: Self = Self(1 << 10);
    pub const RAW_UP_ARROW: Self = Self(1 << 11);
    pub const SHIFT_HELD: Self = Self(1 << 12);

    pub const ANY_RAW_UP: Self = Self(Self::RAW_UP_ARROW.0 | Self::RAW_SHIFT_UP.0 | Self::RAW_CTRL_SHIFT_UP.0);
    pub const ANY_RAW_DOWN: Self = Self(Self::RAW_DOWN_ARROW.0 | Self::RAW_SHIFT_DOWN.0 | Self::RAW_CTRL_SHIFT_DOWN.0);

    #[inline]
    pub const fn intersects(self, mask: Self) -> bool {
        (self.0 & mask.0) != 0
    }

    #[inline]
    pub const fn ctrl_shift_held(self) -> bool {
        self.intersects(Self::CTRL_SHIFT_HELD)
    }
    #[inline]
    pub const fn raw_ctrl_shift_down(self) -> bool {
        self.intersects(Self::RAW_CTRL_SHIFT_DOWN)
    }
    #[inline]
    pub const fn raw_ctrl_shift_left(self) -> bool {
        self.intersects(Self::RAW_CTRL_SHIFT_LEFT)
    }
    #[inline]
    pub const fn raw_ctrl_shift_right(self) -> bool {
        self.intersects(Self::RAW_CTRL_SHIFT_RIGHT)
    }
    #[inline]
    pub const fn raw_ctrl_shift_up(self) -> bool {
        self.intersects(Self::RAW_CTRL_SHIFT_UP)
    }
    #[inline]
    pub const fn raw_down_arrow(self) -> bool {
        self.intersects(Self::RAW_DOWN_ARROW)
    }
    #[inline]
    pub const fn raw_shift_arrow_for_grid(self) -> bool {
        self.intersects(Self::RAW_SHIFT_ARROW_FOR_GRID)
    }
    #[inline]
    pub const fn raw_shift_down(self) -> bool {
        self.intersects(Self::RAW_SHIFT_DOWN)
    }
    #[inline]
    pub const fn raw_shift_left(self) -> bool {
        self.intersects(Self::RAW_SHIFT_LEFT)
    }
    #[inline]
    pub const fn raw_shift_right(self) -> bool {
        self.intersects(Self::RAW_SHIFT_RIGHT)
    }
    #[inline]
    pub const fn raw_shift_up(self) -> bool {
        self.intersects(Self::RAW_SHIFT_UP)
    }
    #[inline]
    pub const fn raw_up_arrow(self) -> bool {
        self.intersects(Self::RAW_UP_ARROW)
    }
    #[inline]
    pub const fn shift_held(self) -> bool {
        self.intersects(Self::SHIFT_HELD)
    }
}

pub fn decode_arrow_signals(raw: &str, key: &KeyFlags) -> ArrowSignals {
    const SHIFT_GRID: u16 = ArrowSignals::RAW_SHIFT_ARROW_FOR_GRID.0 | ArrowSignals::SHIFT_HELD.0;
    const CTRL_SHIFT_GRID: u16 = SHIFT_GRID | ArrowSignals::CTRL_SHIFT_HELD.0;

    let mut bits = match raw {
        "\x1b[A" | "\x1bOA" | "[A" | "OA" => ArrowSignals::RAW_UP_ARROW.0,
        "\x1b[B" | "\x1bOB" | "[B" | "OB" => ArrowSignals::RAW_DOWN_ARROW.0,
        // Shift+Arrow: xterm `ESC [ 1 ; 2 <dir>` and rxvt `ESC [ <dir>` in lower case.
        "\x1b[1;2A" | "\x1b[a" | "[1;2A" => ArrowSignals::RAW_SHIFT_UP.0 | SHIFT_GRID,
        "\x1b[1;2B" | "\x1b[b" | "[1;2B" => ArrowSignals::RAW_SHIFT_DOWN.0 | SHIFT_GRID,
        "\x1b[1;2C" | "\x1b[c" | "[1;2C" => ArrowSignals::RAW_SHIFT_RIGHT.0 | SHIFT_GRID,
        "\x1b[1;2D" | "\x1b[d" | "[1;2D" => ArrowSignals::RAW_SHIFT_LEFT.0 | SHIFT_GRID,
        // Ctrl+Shift+Arrow: modifier 6 (1 + shift 1 + ctrl 4), in the xterm form and in kitty's default arrow form.
        "\x1b[1;6A" | "[1;6A" => ArrowSignals::RAW_CTRL_SHIFT_UP.0 | CTRL_SHIFT_GRID,
        "\x1b[1;6B" | "[1;6B" => ArrowSignals::RAW_CTRL_SHIFT_DOWN.0 | CTRL_SHIFT_GRID,
        "\x1b[1;6C" | "[1;6C" => ArrowSignals::RAW_CTRL_SHIFT_RIGHT.0 | CTRL_SHIFT_GRID,
        "\x1b[1;6D" | "[1;6D" => ArrowSignals::RAW_CTRL_SHIFT_LEFT.0 | CTRL_SHIFT_GRID,
        _ => 0,
    };
    if key.shift() {
        bits |= ArrowSignals::SHIFT_HELD.0;
        if key.ctrl() && key.intersects(KeyFlags::ANY_ARROW) {
            bits |= ArrowSignals::CTRL_SHIFT_HELD.0;
        }
    }
    ArrowSignals(bits)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_shift_and_ctrl_shift_arrows_fold_into_the_held_signals() {
        assert_eq!(std::mem::size_of::<ArrowSignals>(), std::mem::size_of::<u16>());
        let none = KeyFlags::default();
        let shift_up = decode_arrow_signals("\x1b[1;2A", &none);
        assert!(shift_up.raw_shift_up() && shift_up.shift_held() && shift_up.raw_shift_arrow_for_grid());
        assert!(!shift_up.ctrl_shift_held());
        let ctrl_shift_left = decode_arrow_signals("[1;6D", &none);
        assert!(ctrl_shift_left.raw_ctrl_shift_left() && ctrl_shift_left.ctrl_shift_held() && ctrl_shift_left.shift_held());
        let plain = decode_arrow_signals("\x1bOA", &none);
        assert!(plain.raw_up_arrow() && !plain.shift_held());
        let decoded = KeyFlags::SHIFT | KeyFlags::CTRL | KeyFlags::LEFT_ARROW;
        assert!(decode_arrow_signals("", &decoded).ctrl_shift_held());
        assert!(!decode_arrow_signals("x", &none).shift_held());
    }

    #[test]
    fn terminal_reports_are_not_text() {
        assert!(is_mouse_report_sequence("\x1b[<64;55;22M"));
        assert!(is_mouse_report_sequence("[<0;1;1m"));
        assert!(!is_mouse_report_sequence("[<hello"));
        assert!(is_csi_private_reply("\x1b[?7u"));
        assert!(is_csi_private_reply("[?1;0c"));
        assert!(!is_csi_private_reply("\x1b[13;2u"));
        assert!(is_discarded_control_input("\0"));
        assert!(is_discarded_control_input("\x1b[32;5u"));
        assert_eq!(printable_from_input("a\x1b[<0;1;1Mb\r\n"), "ab");
    }
}
