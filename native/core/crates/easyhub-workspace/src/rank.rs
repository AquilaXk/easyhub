//! One ranking rule for project paths (port of `shared/file-match.ts`).
//! Folders are paths ending in `/`.

use std::cmp::Ordering;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileMatch {
    pub tier: u8,
    pub start: usize,
    pub end: usize,
}

pub fn normalize_query(query: &str) -> String {
    query.trim().replace('\\', "/").to_lowercase()
}

/// A pre-normalized query reusable across every path in a search pass.
#[derive(Clone, Debug)]
pub struct CompiledQuery {
    normalized: String,
    is_ascii: bool,
    chars: Vec<char>,
}

impl CompiledQuery {
    pub fn new(query: &str) -> Self {
        let normalized = normalize_query(query);
        let is_ascii = normalized.is_ascii();
        let chars = normalized.chars().collect();
        Self { normalized, is_ascii, chars }
    }

    pub fn as_str(&self) -> &str {
        &self.normalized
    }

    pub fn is_empty(&self) -> bool {
        self.normalized.is_empty()
    }

    /// Best tier first: 0 name equals query (sans extension), 1 name prefix, 2 word start in
    /// name, 3 name contains, 4 path segment prefix, 5 path contains. Offsets are in chars.
    pub fn match_file(&self, path: &str) -> Option<FileMatch> {
        if self.normalized.is_empty() {
            return Some(FileMatch { tier: 0, start: 0, end: 0 });
        }
        let entry_str = path.strip_suffix('/').unwrap_or(path);
        if self.is_ascii && entry_str.is_ascii() {
            return match_ascii(entry_str.as_bytes(), self.normalized.as_bytes());
        }
        match_unicode(entry_str, &self.chars)
    }
}

#[inline(always)]
fn starts_word_ascii(name: &[u8], index: usize) -> bool {
    let before = name[index - 1];
    if matches!(before, b'-' | b'_' | b'.' | b' ') {
        return true;
    }
    name[index].is_ascii_uppercase() && !before.is_ascii_uppercase()
}

#[inline]
fn find_ascii_ci(hay: &[u8], needle: &[u8]) -> Option<usize> {
    let nlen = needle.len();
    if hay.len() < nlen {
        return None;
    }
    let first = needle[0];
    let limit = hay.len() - nlen;
    if first.is_ascii_lowercase() {
        for i in 0..=limit {
            if (hay[i] | 0x20) == first && hay[i..i + nlen].eq_ignore_ascii_case(needle) {
                return Some(i);
            }
        }
    } else {
        for i in 0..=limit {
            if hay[i] == first && hay[i..i + nlen].eq_ignore_ascii_case(needle) {
                return Some(i);
            }
        }
    }
    None
}

fn match_ascii(entry: &[u8], needle: &[u8]) -> Option<FileMatch> {
    let nlen = needle.len();
    let base = entry.iter().rposition(|&b| b == b'/').map_or(0, |i| i + 1);
    let name = &entry[base..];
    let hit = |tier, start: usize| Some(FileMatch { tier, start, end: start + nlen });
    let dot = name.iter().rposition(|&b| b == b'.');
    if name.eq_ignore_ascii_case(needle) || dot.is_some_and(|d| d > 0 && name[..d].eq_ignore_ascii_case(needle)) {
        return hit(0, base);
    }
    if name.len() >= nlen && name[..nlen].eq_ignore_ascii_case(needle) {
        return hit(1, base);
    }
    let first = needle[0];
    let first_is_letter = first.is_ascii_lowercase();
    if name.len() > nlen {
        let max_i = name.len() - nlen;
        for i in 1..=max_i {
            let head_matches = if first_is_letter { (name[i] | 0x20) == first } else { name[i] == first };
            if head_matches && starts_word_ascii(name, i) && name[i..i + nlen].eq_ignore_ascii_case(needle) {
                return hit(2, base + i);
            }
        }
    }
    if let Some(i) = find_ascii_ci(name, needle) {
        return hit(3, base + i);
    }
    if entry.len() >= nlen {
        let max_i = entry.len() - nlen;
        let mut seg_start = 0usize;
        while seg_start <= max_i {
            let head_matches = if first_is_letter { (entry[seg_start] | 0x20) == first } else { entry[seg_start] == first };
            if head_matches && entry[seg_start..seg_start + nlen].eq_ignore_ascii_case(needle) {
                return hit(4, seg_start);
            }
            match entry[seg_start..].iter().position(|&b| b == b'/') {
                Some(rel) => seg_start += rel + 1,
                None => break,
            }
        }
    }
    find_ascii_ci(entry, needle).and_then(|i| hit(5, i))
}

fn starts_word(entry: &[char], index: usize) -> bool {
    let before = entry[index - 1];
    if matches!(before, '-' | '_' | '.' | ' ') {
        return true;
    }
    let c = entry[index];
    c.is_uppercase() && !before.is_uppercase()
}

fn match_unicode(entry_str: &str, needle: &[char]) -> Option<FileMatch> {
    let entry: Vec<char> = entry_str.chars().collect();
    let lower: Vec<char> = entry.iter().map(|c| c.to_lowercase().next().unwrap_or(*c)).collect();
    let base = entry.iter().rposition(|c| *c == '/').map_or(0, |i| i + 1);
    let name = &lower[base..];
    let hit = |tier, start: usize| Some(FileMatch { tier, start, end: start + needle.len() });
    let at = |hay: &[char], i: usize| hay.len() >= i + needle.len() && hay[i..i + needle.len()] == needle[..];
    let dot = name.iter().rposition(|c| *c == '.');
    if name == needle || dot.is_some_and(|d| d > 0 && &name[..d] == needle) {
        return hit(0, base);
    }
    if at(name, 0) {
        return hit(1, base);
    }
    for i in 1..name.len() {
        if at(name, i) && starts_word(&entry, base + i) {
            return hit(2, base + i);
        }
    }
    if let Some(i) = (0..name.len()).find(|&i| at(name, i)) {
        return hit(3, base + i);
    }
    for i in 0..lower.len() {
        if (i == 0 || lower[i - 1] == '/') && at(&lower, i) {
            return hit(4, i);
        }
    }
    (0..lower.len()).find(|&i| at(&lower, i)).and_then(|i| hit(5, i))
}

/// Best tier first: 0 name equals query (sans extension), 1 name prefix, 2 word start in
/// name, 3 name contains, 4 path segment prefix, 5 path contains. Offsets are in chars.
pub fn match_file(path: &str, query: &str) -> Option<FileMatch> {
    let normalized = normalize_query(query);
    if normalized.is_empty() {
        return Some(FileMatch { tier: 0, start: 0, end: 0 });
    }
    let entry_str = path.strip_suffix('/').unwrap_or(path);
    if normalized.is_ascii() && entry_str.is_ascii() {
        return match_ascii(entry_str.as_bytes(), normalized.as_bytes());
    }
    let chars: Vec<char> = normalized.chars().collect();
    match_unicode(entry_str, &chars)
}

fn segment_count(path: &str) -> usize {
    path.as_bytes().iter().filter(|&&b| b == b'/').count() + 1 - usize::from(path.ends_with('/'))
}

fn utf16_len(path: &str) -> usize {
    if path.is_ascii() { path.len() } else { path.encode_utf16().count() }
}

/// Tier, then fewer segments, then shorter path, then `localeCompare` (ICU) of the paths.
pub fn compare(left: (&str, &FileMatch), right: (&str, &FileMatch)) -> Ordering {
    left.1
        .tier
        .cmp(&right.1.tier)
        .then_with(|| segment_count(left.0).cmp(&segment_count(right.0)))
        .then_with(|| utf16_len(left.0).cmp(&utf16_len(right.0)))
        .then_with(|| easyhub_js::locale_compare(left.0, right.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiers() {
        assert_eq!(match_file("src/Main.rs", "main").unwrap().tier, 0);
        assert_eq!(match_file("src/main_loop.rs", "main").unwrap().tier, 1);
        assert_eq!(match_file("src/app-main.rs", "main").unwrap().tier, 2);
        assert_eq!(match_file("src/xmainx.rs", "main").unwrap().tier, 3);
        assert_eq!(match_file("main/x.rs", "main").unwrap().tier, 4);
        assert_eq!(match_file("amain/x.rs", "main").unwrap().tier, 5);
        assert!(match_file("a/b.rs", "mn").is_none());
    }

    #[test]
    fn order() {
        let a = match_file("a/m.rs", "m").unwrap();
        let b = match_file("m.rs", "m").unwrap();
        assert_eq!(compare(("m.rs", &b), ("a/m.rs", &a)), Ordering::Less);
    }

    /// Equal tier, segments and length fall to `localeCompare` (ICU: lowercase before its capital, accents after their letter), where a byte
    /// compare puts every capital first.
    #[test]
    fn ties_break_as_node_locale_compare_does() {
        let hit = |p: &str| (p.to_owned(), match_file(p, "m").unwrap());
        let (lower, upper) = (hit("m.rs"), hit("M.rs"));
        assert_eq!(compare((&lower.0, &lower.1), (&upper.0, &upper.1)), Ordering::Less);
        assert_eq!(compare((&upper.0, &upper.1), (&lower.0, &lower.1)), Ordering::Greater);
    }

    #[test]
    fn ascii_fast_path_matches_unicode_reference_across_edge_cases() {
        let queries =
            ["", "   ", "main", "MAIN", "src\\main", "a/b", "foo-bar", "foo.rs", ".env", "x", "/", "/b", "café", "k", "i", "\u{212A}", "\u{0130}", "\u{017F}"];
        let paths = [
            "",
            "/",
            "///",
            "a//",
            "a//b",
            ".a.b",
            "main",
            "Main.rs",
            "src/Main.rs",
            "src/main_loop.rs",
            "src/app-main.rs",
            "src/appMain.rs",
            "src/APPMain.rs",
            "src/app.main.rs",
            "src/app main.rs",
            "src/xmainx.rs",
            "main/x.rs",
            "amain/x.rs",
            "a//main/x.rs",
            "src/foo-bar/",
            ".env",
            "src/.env",
            "src/a/b/c.rs",
            "src/Foo.Bar.rs",
            "docs/café_main.md",
            "docs/CAFÉ/index.md",
            "src/kelvin.rs",
            "src/\u{212A}elvin.rs",
            "src/\u{0130}stanbul.rs",
            "src/i\u{0307}stanbul.rs",
            "src/\u{017F}ample.rs",
            "한글/Main.rs",
        ];
        for query in queries {
            let compiled = CompiledQuery::new(query);
            let needle: Vec<char> = normalize_query(query).chars().collect();
            for path in paths {
                let got = compiled.match_file(path);
                let want = if needle.is_empty() {
                    Some(FileMatch { tier: 0, start: 0, end: 0 })
                } else {
                    match_unicode(path.strip_suffix('/').unwrap_or(path), &needle)
                };
                assert_eq!(got, want, "path={path:?} query={query:?}");
                assert_eq!(match_file(path, query), want, "direct path={path:?} query={query:?}");
            }
        }
    }

    #[test]
    fn segment_count_and_utf16_len_match_reference() {
        for path in ["", "/", "a", "a/", "a/b", "a/b/", "a//b", "src/한글/😀.rs"] {
            let ref_segs = path.split('/').count() - usize::from(path.ends_with('/'));
            assert_eq!(segment_count(path), ref_segs, "segment_count({path:?})");
            assert_eq!(utf16_len(path), path.encode_utf16().count(), "utf16_len({path:?})");
        }
    }
}
