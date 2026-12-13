//! `string-width` 8.3.0: how many terminal cells a string occupies.
//!
//! The text is cut into grapheme clusters (Unicode extended clusters, as `Intl.Segmenter` cuts them) and each
//! cluster is measured by the first rule that applies:
//!
//! 1. a cluster without a visible code point (Default_Ignorable, Control, Format, Nonspacing_Mark, Enclosing_Mark,
//!    Surrogate only) is 0, tabs included;
//! 2. an RGI emoji, a keycap `[0-9#*] U+20E3`, or a ZWJ cluster of two or more Extended_Pictographic (at most 50
//!    UTF-16 units long) is 2;
//! 3. a cluster that starts (after its invisible prefix) with Hangul jamo adds 2 for each modern L+V(+T) syllable
//!    piece and the East Asian Width of every other jamo; once a non-jamo follows, every remaining code point adds
//!    its East Asian Width;
//! 4. otherwise the East Asian Width of the first visible code point, plus the East Asian Width of every later
//!    Spacing_Mark and of every later U+FF00 to U+FFEF code point of the cluster.
//!
//! ANSI escape sequences are removed first, and only when the text contains ESC or U+009B. Printable ASCII is its
//! length and is never segmented.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::LazyLock;

use unicode_segmentation::UnicodeSegmentation;

use crate::strip::strip_ansi;
use crate::width_tables::{AMBIGUOUS, EXTENDED_PICTOGRAPHIC, NOT_VISIBLE, RGI_SEQUENCES, RGI_SINGLE, SPACING_MARK, WIDE};

/// The options of `stringWidth(input, options)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StringWidthOptions {
    /// East Asian Ambiguous code points count 1 cell (the default) or 2.
    pub ambiguous_is_narrow: bool,
    /// Count the characters of escape sequences as text instead of removing them first.
    pub count_ansi_escape_codes: bool,
}

impl Default for StringWidthOptions {
    fn default() -> Self {
        Self { ambiguous_is_narrow: true, count_ansi_escape_codes: false }
    }
}

const ZWJ: char = '\u{200d}';
const KEYCAP: char = '\u{20e3}';
/// Real emoji clusters are shorter than 30 UTF-16 units: longer ones are not measured as emoji sequences.
const EMOJI_CLUSTER_UNITS: usize = 50;

const PAGE_SHIFT: u32 = 8;
const PAGE_SIZE: usize = 1 << PAGE_SHIFT;
const PAGE_MASK: usize = PAGE_SIZE - 1;
// WHY: Unicode scalar values span `0x0000..=0x10FFFF`, which is exactly 4,352 pages of 256 code points.
const NUM_PAGES: usize = 0x11_0000 >> PAGE_SHIFT;

const PROP_WIDE: u8 = 1 << 0;
const PROP_AMBIGUOUS: u8 = 1 << 1;
const PROP_NOT_VISIBLE: u8 = 1 << 2;
const PROP_SPACING_MARK: u8 = 1 << 3;
const PROP_EXTENDED_PICTOGRAPHIC: u8 = 1 << 4;
const PROP_RGI_SINGLE: u8 = 1 << 5;

/// Compact 2-level bit-packed property table over all Unicode code points (`U+0000..=U+10FFFF`).
///
/// L1 maps `cp >> 8` to a deduplicated 256-byte L2 page; L2 stores a 6-bit property bitmask per code point.
struct PropertyTable {
    l1: Box<[u16; NUM_PAGES]>,
    l2: Box<[[u8; PAGE_SIZE]]>,
}

impl PropertyTable {
    fn build() -> Self {
        let mut raw = vec![[0u8; PAGE_SIZE]; NUM_PAGES];
        for (ranges, bit) in [
            (WIDE, PROP_WIDE),
            (AMBIGUOUS, PROP_AMBIGUOUS),
            (NOT_VISIBLE, PROP_NOT_VISIBLE),
            (SPACING_MARK, PROP_SPACING_MARK),
            (EXTENDED_PICTOGRAPHIC, PROP_EXTENDED_PICTOGRAPHIC),
            (RGI_SINGLE, PROP_RGI_SINGLE),
        ] {
            for &(lo, hi) in ranges {
                let mut cp = lo as usize;
                let end = (hi as usize).min(0x10_FFFF);
                while cp <= end {
                    let page_idx = cp >> PAGE_SHIFT;
                    let start = cp & PAGE_MASK;
                    let page_end = ((page_idx + 1) << PAGE_SHIFT) - 1;
                    let stop = end.min(page_end) & PAGE_MASK;
                    let page = &mut raw[page_idx];
                    for slot in &mut page[start..=stop] {
                        *slot |= bit;
                    }
                    cp = page_end + 1;
                }
            }
        }

        let mut dedup: HashMap<[u8; PAGE_SIZE], u16> = HashMap::new();
        let mut l1 = vec![0u16; NUM_PAGES];
        let mut l2: Vec<[u8; PAGE_SIZE]> = Vec::new();
        for (page_idx, page) in raw.into_iter().enumerate() {
            let id = match dedup.get(&page) {
                Some(&existing) => existing,
                None => {
                    let next = u16::try_from(l2.len()).expect("unique Unicode property pages fit in u16");
                    l2.push(page);
                    dedup.insert(page, next);
                    next
                }
            };
            l1[page_idx] = id;
        }
        let l1: Box<[u16; NUM_PAGES]> = l1.into_boxed_slice().try_into().expect("L1 page table length matches NUM_PAGES");
        Self { l1, l2: l2.into_boxed_slice() }
    }

    #[inline]
    fn get(&self, ch: char) -> u8 {
        let cp = u32::from(ch) as usize;
        let page = usize::from(self.l1[cp >> PAGE_SHIFT]);
        self.l2[page][cp & PAGE_MASK]
    }
}

static PROPERTY_TABLE: LazyLock<PropertyTable> = LazyLock::new(PropertyTable::build);

#[inline]
fn code_point_props(ch: char) -> u8 {
    PROPERTY_TABLE.get(ch)
}

/// `eastAsianWidth(cp, { ambiguousAsWide })` of get-east-asian-width 1.6.0: 2 for Fullwidth and Wide (and Ambiguous
/// when asked), otherwise 1.
#[inline]
fn east_asian_width(ch: char, ambiguous_as_wide: bool) -> usize {
    let mask = if ambiguous_as_wide { PROP_WIDE | PROP_AMBIGUOUS } else { PROP_WIDE };
    if (code_point_props(ch) & mask) != 0 { 2 } else { 1 }
}

#[inline]
fn is_visible(ch: char) -> bool {
    !crate::lone::is_carrier(ch) && (code_point_props(ch) & PROP_NOT_VISIBLE) == 0
}

fn is_hangul_leading(ch: char) -> bool {
    matches!(u32::from(ch), 0x1100..=0x115f | 0xa960..=0xa97c)
}

fn is_hangul_vowel(ch: char) -> bool {
    matches!(u32::from(ch), 0x1160..=0x11a7 | 0xd7b0..=0xd7c6)
}

fn is_hangul_trailing(ch: char) -> bool {
    matches!(u32::from(ch), 0x11a8..=0x11ff | 0xd7cb..=0xd7fb)
}

fn is_hangul_jamo(ch: char) -> bool {
    is_hangul_leading(ch) || is_hangul_vowel(ch) || is_hangul_trailing(ch)
}

/// `^\p{RGI_Emoji}$` over the whole cluster.
fn is_rgi_emoji(segment: &str) -> bool {
    let mut chars = segment.chars();
    match (chars.next(), chars.next()) {
        (Some(only), None) => (code_point_props(only) & PROP_RGI_SINGLE) != 0,
        (Some(_), Some(_)) => RGI_SEQUENCES.binary_search(&segment).is_ok(),
        _ => false,
    }
}

/// Minimally-qualified or unqualified emoji that terminals still draw double width: a keycap without U+FE0F, or a
/// ZWJ cluster of two or more Extended_Pictographic.
fn is_double_width_non_rgi_sequence(segment: &str) -> bool {
    if easyhub_js::utf16_len(segment) > EMOJI_CLUSTER_UNITS {
        return false;
    }
    let mut chars = segment.chars();
    if let (Some(base), Some(KEYCAP), None) = (chars.next(), chars.next(), chars.next())
        && (base.is_ascii_digit() || base == '#' || base == '*')
    {
        return true;
    }
    segment.contains(ZWJ) && segment.chars().filter(|&c| (code_point_props(c) & PROP_EXTENDED_PICTOGRAPHIC) != 0).take(2).count() >= 2
}

/// The first visible code point and the tail of the cluster starting at it, or `None` when the whole cluster is invisible.
fn base_visible(segment: &str) -> Option<(char, &str)> {
    segment.char_indices().find(|&(_, c)| is_visible(c)).map(|(at, ch)| (ch, &segment[at..]))
}

/// The width of a cluster that starts with Hangul jamo, or `None` when its first visible code point is not a jamo.
fn hangul_cluster_width(visible: &str, first: char, ambiguous_as_wide: bool) -> Option<usize> {
    if !is_hangul_jamo(first) {
        return None;
    }
    let mut iter = visible.chars().filter(|&c| is_visible(c));
    let mut cur = iter.next();
    let mut next1 = iter.next();
    let mut next2 = iter.next();
    let mut width = 0;
    while let Some(current) = cur {
        if !is_hangul_jamo(current) {
            // A mixed cluster (a leading jamo, then a precomposed syllable): the East Asian Width of the rest.
            let mut rest = east_asian_width(current, ambiguous_as_wide);
            if let Some(c) = next1 {
                rest += east_asian_width(c, ambiguous_as_wide);
            }
            if let Some(c) = next2 {
                rest += east_asian_width(c, ambiguous_as_wide);
            }
            rest += iter.map(|c| east_asian_width(c, ambiguous_as_wide)).sum::<usize>();
            return Some(width + rest);
        }
        if is_hangul_leading(current) && next1.is_some_and(is_hangul_vowel) {
            width += 2;
            if next2.is_some_and(is_hangul_trailing) {
                cur = iter.next();
                next1 = iter.next();
                next2 = iter.next();
            } else {
                cur = next2;
                next1 = iter.next();
                next2 = iter.next();
            }
            continue;
        }
        width += east_asian_width(current, ambiguous_as_wide);
        cur = next1;
        next1 = next2;
        next2 = iter.next();
    }
    Some(width)
}

/// The width the trailing Spacing_Marks and Halfwidth/Fullwidth Forms of a cluster add to its first code point's.
fn trailing_width(visible: &str, ambiguous_as_wide: bool) -> usize {
    visible
        .chars()
        .skip(1)
        .filter(|&c| (code_point_props(c) & PROP_SPACING_MARK) != 0 || ('\u{ff00}'..='\u{ffef}').contains(&c))
        .map(|c| east_asian_width(c, ambiguous_as_wide))
        .sum()
}

fn is_printable_ascii(text: &str) -> bool {
    const HIGH: u64 = 0x8080_8080_8080_8080;
    const ADD_ONE: u64 = 0x0101_0101_0101_0101;
    const ADD_LOW_GUARD: u64 = 0x6060_6060_6060_6060;

    let (chunks, remainder) = text.as_bytes().as_chunks::<8>();
    for chunk in chunks {
        let word = u64::from_ne_bytes(*chunk);
        // Term 1 catches bytes >= 0x80; with bit 7 clear on all lanes, neither addition can carry across lanes,
        // so Term 2 catches 0x7F and Term 3 catches bytes < 0x20.
        let bad = (word & HIGH) | (word.wrapping_add(ADD_ONE) & HIGH) | (!(word.wrapping_add(ADD_LOW_GUARD)) & HIGH);
        if bad != 0 {
            return false;
        }
    }
    remainder.iter().all(|&b| (0x20..=0x7e).contains(&b))
}

/// `stringWidth(input, options)`.
pub fn string_width(input: &str, options: StringWidthOptions) -> usize {
    if input.is_empty() {
        return 0;
    }
    let text = if options.count_ansi_escape_codes { Cow::Borrowed(input) } else { strip_ansi(input) };
    if is_printable_ascii(&text) {
        return text.len();
    }
    let ambiguous_as_wide = !options.ambiguous_is_narrow;
    text.graphemes(true).map(|segment| cluster_width(segment, ambiguous_as_wide)).sum()
}

fn cluster_width(segment: &str, ambiguous_as_wide: bool) -> usize {
    let Some((first, visible)) = base_visible(segment) else {
        return 0;
    };
    if is_rgi_emoji(segment) || is_double_width_non_rgi_sequence(segment) {
        return 2;
    }
    if let Some(hangul) = hangul_cluster_width(visible, first, ambiguous_as_wide) {
        return hangul;
    }
    east_asian_width(first, ambiguous_as_wide) + trailing_width(visible, ambiguous_as_wide)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn width(text: &str) -> usize {
        string_width(text, StringWidthOptions::default())
    }

    #[test]
    fn printable_ascii_is_its_length() {
        assert_eq!(width(""), 0);
        assert_eq!(width("hello world ~"), 13);
    }

    #[test]
    fn control_and_default_ignorable_clusters_are_zero() {
        assert_eq!(width("a\tb"), 2);
        assert_eq!(width("a\u{200b}b"), 2);
        assert_eq!(width("\u{feff}"), 0);
        assert_eq!(width("\u{7f}\u{85}"), 0);
        assert_eq!(width("\u{301}"), 0);
    }

    #[test]
    fn east_asian_wide_and_combining_marks() {
        assert_eq!(width("日本語"), 6);
        assert_eq!(width("e\u{301}"), 1);
        assert_eq!(width("ＡＢＣ"), 6);
        assert_eq!(width("ｶﾞ"), 2);
    }

    #[test]
    fn ambiguous_is_narrow_unless_asked() {
        let wide = StringWidthOptions { ambiguous_is_narrow: false, ..StringWidthOptions::default() };
        assert_eq!(width("①"), 1);
        assert_eq!(string_width("①", wide), 2);
        assert_eq!(width("└"), 1);
    }

    #[test]
    fn emoji_clusters_are_double_width() {
        assert_eq!(width("🙂"), 2);
        assert_eq!(width("👨\u{200d}👩\u{200d}👧\u{200d}👦"), 2);
        assert_eq!(width("🇯🇵"), 2);
        assert_eq!(width("1\u{fe0f}\u{20e3}"), 2);
        assert_eq!(width("1\u{20e3}"), 2);
        assert_eq!(width("👍🏽"), 2);
        assert_eq!(width("❤\u{fe0f}"), 2);
    }

    #[test]
    fn a_zwj_cluster_needs_two_pictographics() {
        assert_eq!(width("a\u{200d}b"), 2);
        assert_eq!(width("👨\u{200d}"), 2);
    }

    #[test]
    fn hangul_pieces_collapse_and_leftovers_add() {
        assert_eq!(width("한글"), 4);
        assert_eq!(width("\u{1100}\u{1161}"), 2);
        assert_eq!(width("\u{1100}\u{1161}\u{11a8}"), 2);
        assert_eq!(width("\u{1100}\u{1100}\u{1161}"), 4);
        assert_eq!(width("\u{1161}"), 1);
        assert_eq!(width("\u{1100}\u{1161}\u{11a8}\u{11a8}"), 3);
    }

    #[test]
    fn ansi_escapes_are_not_counted_unless_asked() {
        assert_eq!(width("\x1b[31mred\x1b[0m"), 3);
        assert_eq!(width("\x1b]8;;http://x\x07link\x1b]8;;\x07"), 4);
        assert_eq!(width("\u{9b}31mx"), 1);
        let counted = StringWidthOptions { count_ansi_escape_codes: true, ..StringWidthOptions::default() };
        // ESC and the BEL-free text: `[31m` + `red` + `[0m`; the ESC characters are controls.
        assert_eq!(string_width("\x1b[31mred\x1b[0m", counted), 4 + 3 + 3);
    }

    #[test]
    fn ascii_takes_the_fast_path() {
        assert!(is_printable_ascii("plain text 123"));
        assert!(!is_printable_ascii("tab\t"));
        assert!(!is_printable_ascii("é"));
        assert_eq!(width(&"a".repeat(1 << 20)), 1 << 20);
    }

    #[test]
    fn swar_printable_ascii_matches_byte_check_for_every_lane_and_byte() {
        // Test every valid ASCII byte in every lane (0..16) plus boundary/non-ASCII sequences.
        for len in 0..=17 {
            let valid: String = (0..len).map(|i| char::from(0x20 + ((i as u8) % 0x5f))).collect();
            assert!(is_printable_ascii(&valid), "len={len}");
        }
        for lane in 0..16 {
            for bad_byte in (0x00u8..0x20).chain(std::iter::once(0x7f)) {
                let mut buf = vec![b'~'; 16];
                buf[lane] = bad_byte;
                let s = std::str::from_utf8(&buf).expect("valid ASCII");
                assert!(!is_printable_ascii(s), "lane={lane} bad_byte={bad_byte:#x}");
            }
            let mut s = "abcdefghijklmno".to_owned();
            s.insert(lane, '\u{00e9}');
            assert!(!is_printable_ascii(&s), "non-ASCII at lane={lane}");
        }
    }

    #[test]
    fn property_table_matches_range_tables_exhaustively() {
        fn ref_in_ranges(ranges: &[(u32, u32)], cp: u32) -> bool {
            ranges
                .binary_search_by(|&(lo, hi)| {
                    if hi < cp {
                        std::cmp::Ordering::Less
                    } else if lo > cp {
                        std::cmp::Ordering::Greater
                    } else {
                        std::cmp::Ordering::Equal
                    }
                })
                .is_ok()
        }
        for cp in 0u32..=0x10_FFFF {
            let Some(ch) = char::from_u32(cp) else { continue };
            let got = code_point_props(ch);
            let mut want = 0u8;
            if ref_in_ranges(WIDE, cp) {
                want |= PROP_WIDE;
            }
            if ref_in_ranges(AMBIGUOUS, cp) {
                want |= PROP_AMBIGUOUS;
            }
            if ref_in_ranges(NOT_VISIBLE, cp) {
                want |= PROP_NOT_VISIBLE;
            }
            if ref_in_ranges(SPACING_MARK, cp) {
                want |= PROP_SPACING_MARK;
            }
            if ref_in_ranges(EXTENDED_PICTOGRAPHIC, cp) {
                want |= PROP_EXTENDED_PICTOGRAPHIC;
            }
            if ref_in_ranges(RGI_SINGLE, cp) {
                want |= PROP_RGI_SINGLE;
            }
            assert_eq!(got, want, "mismatch at U+{cp:04X}");
        }
    }

    #[test]
    fn hangul_mixed_cluster_with_trailing_non_jamo() {
        // Directly exercise the mixed-cluster branch and invisible-char skipping inside `hangul_cluster_width`.
        assert_eq!(hangul_cluster_width("\u{1100}가a", '\u{1100}', false), Some(2 + 2 + 1));
        assert_eq!(hangul_cluster_width("\u{1100}\u{1161}\u{301}\u{11a8}", '\u{1100}', false), Some(2));
        // Under UAX #29 segmentation, `\u{301}` separates `L+V+Extend` (width 2) from trailing `T` (width 1).
        assert_eq!(width("\u{1100}\u{1161}\u{301}\u{11a8}"), 3);
    }
}
