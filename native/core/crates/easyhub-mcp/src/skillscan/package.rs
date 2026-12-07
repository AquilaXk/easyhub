//! Package-boundary inspection for SkillScan: executable binary magic sniffing,
//! archive/directory path checks (traversal, absolute, NTFS ADS `:`, symlinks, nested `SKILL.md`),
//! hidden sensitive files, nested archives (with ZIP executable peek), and undecodable scripts.

use std::io::Cursor;
use std::io::Read;

use crate::skillscan::FindingSeverity;
use crate::skillscan::SecurityFinding;
use crate::skillscan::make_finding;
use crate::skillscan::make_finding_with_severity;

// WHY: Matches DeerFlow `package_files.py` filler-skip window (63 filler bytes + 4-byte magic).
pub const EXEC_SNIFF_LIMIT: usize = 64;
// WHY: 63 leading filler bytes + 4-byte longest executable magic = 67 bytes.
pub const EXEC_SNIFF_BYTES: usize = (EXEC_SNIFF_LIMIT - 1) + 4;
// WHY: Bounded probe window for NUL bytes to separate binary files from UTF-8 text.
pub const TEXT_PROBE_BYTES: usize = 4096;
// WHY: Bounds nested ZIP member inspection against zip-bomb member floods.
pub const NESTED_ZIP_PEEK_MEMBER_LIMIT: usize = 256;

const UTF8_BOM: &[u8] = b"\xef\xbb\xbf";

const EXECUTABLE_MAGIC_PREFIXES: &[&[u8]] = &[
    b"\x7fELF",
    b"MZ",
    b"\xfe\xed\xfa\xce",
    b"\xfe\xed\xfa\xcf",
    b"\xce\xfa\xed\xfe",
    b"\xcf\xfa\xed\xfe",
    b"\xca\xfe\xba\xbe",
    b"\xbe\xba\xfe\xca",
    b"\xca\xfe\xba\xbf",
    b"\xbf\xba\xfe\xca",
];

const CODE_SUFFIXES: &[&str] = &[
    ".bash", ".bat", ".cjs", ".cmd", ".hta", ".js", ".jse", ".mjs", ".php", ".pl", ".ps1", ".psm1", ".py", ".rb", ".sct", ".sh", ".ts", ".vbe", ".vbs", ".wsf",
    ".zsh",
];

const ARCHIVE_SUFFIXES: &[&str] = &[".zip", ".tar", ".tar.gz", ".tgz", ".tar.bz2", ".tbz2", ".tar.xz", ".txz", ".7z", ".rar", ".whl"];

const HIDDEN_SENSITIVE_FILES: &[&str] = &[".env", ".npmrc", ".pypirc", ".netrc", "credentials", "config"];

fn is_filler_byte(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c | 0x00)
}

fn leading_filler_length(head: &[u8]) -> usize {
    let mut offset = 0;
    while offset < head.len() {
        if is_filler_byte(head[offset]) {
            offset += 1;
        } else if head[offset..].starts_with(UTF8_BOM) {
            offset += UTF8_BOM.len();
        } else {
            break;
        }
    }
    offset
}

/// Detects ELF, PE (`MZ`), and Mach-O (32/64/fat/fat64) executable magics after up to 63 filler bytes.
pub fn executable_binary_magic(prefix: &[u8]) -> Option<&'static [u8]> {
    let probe = &prefix[..prefix.len().min(EXEC_SNIFF_LIMIT)];
    let offset = leading_filler_length(probe);
    if offset >= EXEC_SNIFF_LIMIT || offset >= prefix.len() {
        return None;
    }
    let tail = &prefix[offset..];
    EXECUTABLE_MAGIC_PREFIXES.iter().copied().find(|magic| tail.starts_with(magic))
}

pub fn is_executable_binary_prefix(prefix: &[u8]) -> bool {
    executable_binary_magic(prefix).is_some()
}

pub fn binary_magic_evidence(prefix: &[u8]) -> &'static str {
    match executable_binary_magic(prefix) {
        Some(magic) if magic.starts_with(b"\x7fELF") => "ELF",
        Some(magic) if magic.starts_with(b"MZ") => "PE",
        _ => "Mach-O",
    }
}

pub fn normalize_posix_path(raw: &str) -> String {
    let replaced = raw.replace('\\', "/");
    let mut parts: Vec<&str> = Vec::new();
    let absolute = replaced.starts_with('/');
    for seg in replaced.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if let Some(&last) = parts.last() {
                    if last != ".." {
                        parts.pop();
                    } else if !absolute {
                        parts.push("..");
                    }
                } else if !absolute {
                    parts.push("..");
                }
            }
            other => parts.push(other),
        }
    }
    if absolute {
        format!("/{}", parts.join("/"))
    } else if parts.is_empty() {
        ".".to_owned()
    } else {
        parts.join("/")
    }
}

pub fn posix_parts(path: &str) -> Vec<&str> {
    path.split('/').filter(|part| !part.is_empty() && *part != ".").collect()
}

pub fn posix_file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

pub fn posix_suffix_lower(path: &str) -> String {
    let name = posix_file_name(path);
    match name.rfind('.') {
        Some(idx) if idx > 0 => name[idx..].to_ascii_lowercase(),
        _ => String::new(),
    }
}

pub fn is_code_path(rel_path: &str) -> bool {
    let parts = posix_parts(rel_path);
    if parts.first().copied() == Some("scripts") {
        return true;
    }
    let suffix = posix_suffix_lower(rel_path);
    CODE_SUFFIXES.contains(&suffix.as_str())
}

pub fn is_code_file(rel_path: &str, head: &[u8]) -> bool {
    is_code_path(rel_path) || (posix_suffix_lower(rel_path).is_empty() && head.starts_with(b"#!"))
}

pub fn member_is_absolute(raw: &str) -> bool {
    let slash = raw.replace('\\', "/");
    if slash.starts_with('/') || raw.starts_with('\\') {
        return true;
    }
    let bytes = raw.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

pub fn member_traverses(raw: &str) -> bool {
    raw.replace('\\', "/").split('/').any(|part| part == "..")
}

pub fn member_has_colon(raw: &str) -> bool {
    raw.contains(':')
}

/// Detects colons that address NTFS alternate data streams while ignoring a leading Windows drive letter (`C:\...`).
pub fn member_has_ads_colon(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    let tail = if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' { &raw[2..] } else { raw };
    tail.contains(':')
}

pub fn is_eval_fixture_skill_md(rel_path: &str) -> bool {
    let parts = posix_parts(rel_path);
    parts.contains(&"evals") || parts.contains(&"fixtures")
}

pub fn is_hidden_sensitive_path(rel_path: &str) -> bool {
    let parts = posix_parts(rel_path);
    let Some(&name) = parts.last() else {
        return false;
    };
    if parts.contains(&".aws") && name == "credentials" {
        return true;
    }
    if parts.contains(&".git") && name == "config" {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    HIDDEN_SENSITIVE_FILES.contains(&name)
        && (name.starts_with('.') || lower.contains("credential") || lower.contains("npmrc") || lower.contains("pypirc") || lower.contains("netrc"))
}

pub fn is_nested_archive_name(rel_path: &str) -> bool {
    let lower = rel_path.to_ascii_lowercase();
    ARCHIVE_SUFFIXES.iter().any(|suffix| lower.ends_with(suffix))
}

pub fn looks_like_archive(bytes: &[u8]) -> bool {
    bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"\x1f\x8b") || bytes.starts_with(b"7z\xbc\xaf\x27\x1c")
}

pub fn nested_zip_contains_executable(data: &[u8]) -> bool {
    let Ok(mut archive) = zip::ZipArchive::new(Cursor::new(data)) else {
        return false;
    };
    let count = archive.len().min(NESTED_ZIP_PEEK_MEMBER_LIMIT);
    let mut buf = [0u8; EXEC_SNIFF_BYTES];
    for idx in 0..count {
        let Ok(mut member) = archive.by_index(idx) else {
            continue;
        };
        if member.is_dir() {
            continue;
        }
        let mut read_total = 0;
        while read_total < buf.len() {
            match member.read(&mut buf[read_total..]) {
                Ok(0) => break,
                Ok(n) => read_total += n,
                Err(_) => break,
            }
        }
        if is_executable_binary_prefix(&buf[..read_total]) {
            return true;
        }
    }
    false
}

pub fn nested_archive_finding(rel_path: &str, prefix: &[u8], full_data: Option<&[u8]>) -> SecurityFinding {
    let name = posix_file_name(rel_path);
    if prefix.starts_with(b"PK\x03\x04")
        && let Some(data) = full_data
        && nested_zip_contains_executable(data)
    {
        return make_finding_with_severity(
            "package-nested-archive",
            Some(rel_path),
            None,
            Some(format!("{name}: contains an executable binary member")),
            FindingSeverity::Critical,
        );
    }
    make_finding("package-nested-archive", Some(rel_path), None, Some(name.to_owned()))
}

/// Checks archive-member path metadata (absolute, traversal, NTFS ADS colon, symlink, nested SKILL.md).
pub fn scan_archive_member_metadata(raw_name: &str, normalized: &str, is_symlink: bool) -> Vec<SecurityFinding> {
    let mut findings = Vec::new();
    if member_is_absolute(raw_name) {
        findings.push(make_finding("package-absolute-path", Some(normalized), None, Some(raw_name.to_owned())));
    }
    if member_traverses(raw_name) {
        findings.push(make_finding("package-path-traversal", Some(normalized), None, Some(raw_name.to_owned())));
    }
    if member_has_ads_colon(raw_name) {
        findings.push(make_finding("package-ads-stream-name", Some(normalized), None, Some(raw_name.to_owned())));
    }
    if is_symlink {
        findings.push(make_finding("package-symlink", Some(normalized), None, Some(raw_name.to_owned())));
    }
    let parts = posix_parts(normalized);
    // Archive entries may have a single top-level skill folder (`my-skill/SKILL.md`, len == 2).
    if parts.last().copied() == Some("SKILL.md") && parts.len() > 2 && !is_eval_fixture_skill_md(normalized) {
        findings.push(make_finding("package-nested-skill-md", Some(normalized), None, Some(normalized.to_owned())));
    }
    findings
}

/// Checks package-level properties for a single file inside an unpacked skill directory.
pub fn scan_file_package_properties(rel_path: &str, file_bytes: &[u8], file_size: u64, max_file_bytes: u64) -> Vec<SecurityFinding> {
    let mut findings = Vec::new();
    let parts = posix_parts(rel_path);
    if member_has_colon(rel_path) {
        findings.push(make_finding("package-ads-stream-name", Some(rel_path), None, Some(rel_path.to_owned())));
    }
    if parts.last().copied() == Some("SKILL.md") && parts.len() > 1 && !is_eval_fixture_skill_md(rel_path) {
        findings.push(make_finding("package-nested-skill-md", Some(rel_path), None, Some(rel_path.to_owned())));
    }
    if file_size > max_file_bytes {
        findings.push(make_finding("package-oversized-file", Some(rel_path), None, Some(format!("{file_size} bytes"))));
    }
    if is_hidden_sensitive_path(rel_path) {
        findings.push(make_finding("package-hidden-sensitive-file", Some(rel_path), None, Some(posix_file_name(rel_path).to_owned())));
    }
    if parts.contains(&".git") {
        findings.push(make_finding("package-git-directory", Some(rel_path), None, Some(".git".to_owned())));
    }
    if is_nested_archive_name(rel_path) || looks_like_archive(file_bytes) {
        let prefix = &file_bytes[..file_bytes.len().min(8)];
        findings.push(nested_archive_finding(rel_path, prefix, Some(file_bytes)));
    }
    let sniff_head = &file_bytes[..file_bytes.len().min(EXEC_SNIFF_BYTES)];
    if is_executable_binary_prefix(sniff_head) {
        findings.push(make_finding("package-executable-binary", Some(rel_path), None, Some(binary_magic_evidence(sniff_head).to_owned())));
    }
    findings
}

/// Decodes a NUL-free UTF-8 file, returning `None` if binary/invalid UTF-8.
pub fn decode_text_for_analysis(file_bytes: &[u8]) -> Option<String> {
    let probe = &file_bytes[..file_bytes.len().min(TEXT_PROBE_BYTES)];
    if probe.contains(&0) {
        return None;
    }
    std::str::from_utf8(file_bytes).ok().map(str::to_owned)
}

/// Lossily decodes code files with stray NUL bytes or invalid UTF-8 so obfuscation cannot hide payloads.
pub fn decode_script_lossily(rel_path: &str, file_bytes: &[u8]) -> Option<(String, &'static str)> {
    if !is_code_file(rel_path, file_bytes) {
        return None;
    }
    let probe = &file_bytes[..file_bytes.len().min(TEXT_PROBE_BYTES)];
    let evidence = if probe.contains(&0) { "NUL byte" } else { "invalid UTF-8" };
    Some((String::from_utf8_lossy(file_bytes).into_owned(), evidence))
}
