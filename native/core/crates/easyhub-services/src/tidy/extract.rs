//! Archive extraction for managed engine downloads: zip, tar.gz (through a minimal ustar reader)
//! and a gzipped executable, no shelling out to tar/unzip. Absolute paths, drive letters and `..` segments are
//! refused.

use std::io::Read;
use std::path::Path;

const TAR_BLOCK: usize = 512;
// WHY: bounds managed engine archive entry counts against directory-entry bombs.
const MAX_ARCHIVE_ENTRIES: usize = 10_000;
// WHY: bounds decompressed bytes extracted from managed engine archives against zip/gzip/tar bombs.
const MAX_ARCHIVE_BYTES: u64 = 512 * 1024 * 1024;
// WHY: bounds GNU long-name payloads inside ustar tar headers.
const MAX_TAR_LONG_NAME_BYTES: usize = 4_096;

#[derive(Debug, thiserror::Error)]
pub enum ExtractError {
    #[error("refusing unsafe archive entry: {0}")]
    Unsafe(String),
    #[error("refusing unsafe binPath: {0}")]
    UnsafeBinPath(String),
    #[error("unsupported archive kind \"{0}\"")]
    Unsupported(String),
    #[error("{0}")]
    Other(String),
}

impl From<std::io::Error> for ExtractError {
    fn from(e: std::io::Error) -> Self {
        Self::Other(e.to_string())
    }
}

/// Rejects absolute paths, drive letters, and any `..` traversal segment.
pub fn is_safe_entry_path(name: &str) -> bool {
    let value = name.replace('\\', "/");
    let drive = value.as_bytes().first().is_some_and(u8::is_ascii_alphabetic) && value.as_bytes().get(1) == Some(&b':');
    !(value.is_empty() || value.starts_with('/') || drive || value.split('/').any(|s| s == ".."))
}

#[derive(Debug, PartialEq)]
pub struct TarEntry {
    pub name: String,
    pub dir: bool,
    pub mode: u32,
    pub data: Vec<u8>,
}

fn field(block: &[u8], start: usize, len: usize) -> String {
    let raw = &block[start..start + len];
    let end = raw.iter().position(|b| *b == 0).unwrap_or(raw.len());
    String::from_utf8_lossy(&raw[..end]).into_owned()
}

fn octal_checked(block: &[u8], start: usize, len: usize) -> Result<usize, ExtractError> {
    let raw = field(block, start, len);
    let trimmed = easyhub_js::js_trim(&raw);
    if trimmed.is_empty() {
        return Ok(0);
    }
    if !trimmed.bytes().all(|b| matches!(b, b'0'..=b'7')) {
        return Err(ExtractError::Other(format!("invalid octal field in tar header: {trimmed:?}")));
    }
    usize::from_str_radix(trimmed, 8).map_err(|_| ExtractError::Other(format!("invalid octal field in tar header: {trimmed:?}")))
}

/// Minimal ustar/GNU reader: regular files and directories, `prefix`, GNU long names, pax skipped.
pub fn parse_ustar(buffer: &[u8]) -> Vec<TarEntry> {
    parse_ustar_checked(buffer, MAX_ARCHIVE_ENTRIES, MAX_ARCHIVE_BYTES).unwrap_or_default()
}

/// Fail-closed ustar/GNU reader enforcing strict octal sizes, checked arithmetic, truncation checks,
/// entry count cap, and total payload byte cap.
pub fn parse_ustar_checked(buffer: &[u8], max_entries: usize, max_bytes: u64) -> Result<Vec<TarEntry>, ExtractError> {
    let mut entries = Vec::new();
    let mut headers_seen: usize = 0;
    let max_headers = max_entries.saturating_mul(3);
    let mut total_bytes: u64 = 0;
    let mut offset: usize = 0;
    let mut long_name = String::new();
    while offset + TAR_BLOCK <= buffer.len() {
        let header = &buffer[offset..offset + TAR_BLOCK];
        if header.iter().all(|b| *b == 0) {
            break;
        }
        headers_seen += 1;
        if headers_seen > max_headers {
            return Err(ExtractError::Other(format!("archive exceeds tar header limit ({max_headers})")));
        }
        let name = field(header, 0, 100);
        let mode = octal_checked(header, 100, 8)? as u32;
        let size = octal_checked(header, 124, 12)?;
        let typeflag = header[156];
        let prefix = field(header, 345, 155);
        let data_start = offset.checked_add(TAR_BLOCK).ok_or_else(|| ExtractError::Other("tar header offset overflow".to_owned()))?;
        let data_end = data_start.checked_add(size).ok_or_else(|| ExtractError::Other("tar entry size overflow".to_owned()))?;
        if data_end > buffer.len() {
            return Err(ExtractError::Other("truncated tar entry payload".to_owned()));
        }
        let padded = size.div_ceil(TAR_BLOCK).checked_mul(TAR_BLOCK).ok_or_else(|| ExtractError::Other("tar entry padding overflow".to_owned()))?;
        offset = data_start.checked_add(padded).ok_or_else(|| ExtractError::Other("tar next offset overflow".to_owned()))?;
        let data = &buffer[data_start..data_end];
        if typeflag == b'L' {
            if data.len() > MAX_TAR_LONG_NAME_BYTES {
                return Err(ExtractError::Other("tar GNU long name exceeds limit".to_owned()));
            }
            long_name = String::from_utf8_lossy(data).trim_end_matches('\0').to_owned();
            continue;
        }
        if typeflag == b'x' || typeflag == b'g' {
            continue;
        }
        let full = if !long_name.is_empty() {
            std::mem::take(&mut long_name)
        } else if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        if full.is_empty() {
            continue;
        }
        match typeflag {
            b'5' => {
                if entries.len() >= max_entries {
                    return Err(ExtractError::Other(format!("archive exceeds entry count limit ({max_entries})")));
                }
                entries.push(TarEntry { name: full.trim_end_matches('/').to_owned(), dir: true, mode, data: Vec::new() });
            }
            0 | b'0' => {
                if entries.len() >= max_entries {
                    return Err(ExtractError::Other(format!("archive exceeds entry count limit ({max_entries})")));
                }
                total_bytes = total_bytes.saturating_add(data.len() as u64);
                if total_bytes > max_bytes {
                    return Err(ExtractError::Other(format!("archive exceeds unpacked size limit ({max_bytes} bytes)")));
                }
                entries.push(TarEntry { name: full, dir: false, mode, data: data.to_vec() });
            }
            _ => {}
        }
    }
    Ok(entries)
}

fn write_entry<P: easyhub_fsio::WriteProof>(lane: &P, dest: &Path, name: &str, data: &[u8], mode: u32) -> Result<String, ExtractError> {
    let target = dest.join(name);
    if let Some(parent) = target.parent() {
        easyhub_fsio::create_dir_all(lane, parent)?;
    }
    easyhub_fsio::write(lane, &target, data)?;
    #[cfg(unix)]
    if mode != 0 {
        use std::os::unix::fs::PermissionsExt;
        let _ = easyhub_fsio::set_permissions(lane, &target, std::fs::Permissions::from_mode(mode & 0o777));
    }
    let _ = mode;
    Ok(name.to_owned())
}

pub fn extract_tar_gz<P: easyhub_fsio::WriteProof>(lane: &P, src: &Path, dest: &Path) -> Result<Vec<String>, ExtractError> {
    let raw = gunzip_bounded(lane, src, MAX_ARCHIVE_BYTES)?;
    let mut written = Vec::new();
    for entry in parse_ustar_checked(&raw, MAX_ARCHIVE_ENTRIES, MAX_ARCHIVE_BYTES)? {
        if !is_safe_entry_path(&entry.name) {
            return Err(ExtractError::Unsafe(entry.name));
        }
        if entry.dir {
            easyhub_fsio::create_dir_all(lane, dest.join(&entry.name))?;
            continue;
        }
        written.push(write_entry(lane, dest, &entry.name, &entry.data, entry.mode)?);
    }
    Ok(written)
}

/// NuGet packaging files that must not land in a managed PSScriptAnalyzer dir.
pub fn is_nupkg_metadata(name: &str) -> bool {
    let value = name.replace('\\', "/");
    let value = value.trim_end_matches('/');
    if value.is_empty() {
        return false;
    }
    let base = value.rsplit('/').next().unwrap_or("");
    base == "[Content_Types].xml"
        || base == ".signature.p7s"
        || value == "_rels"
        || value.starts_with("_rels/")
        || value == "package"
        || value.starts_with("package/")
        || base.to_lowercase().ends_with(".nuspec")
}

/// An entry name decoded by its language-encoding flag (bit 11, which a valid Unicode Path field sets): UTF-8 with it,
/// CP437 without, as zip 2 read it. zip 9 reads any valid UTF-8 as UTF-8, so two distinct CP437 names could become one.
fn entry_name(raw: &[u8], flags: u16) -> String {
    if flags & (1 << 11) != 0 {
        String::from_utf8_lossy(raw).into_owned()
    } else {
        oem_cp::decode_string_complete_table(raw, &oem_cp::code_table::DECODING_TABLE_CP437)
    }
}

pub fn extract_zip<P: easyhub_fsio::WriteProof>(lane: &P, src: &Path, dest: &Path, skip: impl Fn(&str) -> bool) -> Result<Vec<String>, ExtractError> {
    extract_zip_bounded(lane, src, dest, skip, MAX_ARCHIVE_ENTRIES, MAX_ARCHIVE_BYTES)
}

fn extract_zip_bounded<P: easyhub_fsio::WriteProof>(
    lane: &P,
    src: &Path,
    dest: &Path,
    skip: impl Fn(&str) -> bool,
    max_entries: usize,
    max_bytes: u64,
) -> Result<Vec<String>, ExtractError> {
    let mut archive = zip::ZipArchive::new(easyhub_fsio::File::open(lane, src)?).map_err(|e| ExtractError::Other(e.to_string()))?;
    if archive.len() > max_entries {
        return Err(ExtractError::Other(format!("zip archive exceeds entry count limit ({} > {max_entries})", archive.len())));
    }
    let mut written = Vec::new();
    let mut total_bytes: u64 = 0;
    for i in 0..archive.len() {
        let mut file = archive.by_index(i).map_err(|e| ExtractError::Other(e.to_string()))?;
        let name = entry_name(file.name_raw(), file.flags().as_u16());
        if skip(&name) {
            continue;
        }
        if !is_safe_entry_path(&name) {
            return Err(ExtractError::Unsafe(name));
        }
        if file.is_dir() {
            easyhub_fsio::create_dir_all(lane, dest.join(&name))?;
            continue;
        }
        let mode = file.unix_mode().unwrap_or(0);
        let remaining = max_bytes.saturating_sub(total_bytes);
        if file.size() > remaining {
            return Err(ExtractError::Other(format!("zip archive exceeds unpacked size limit ({max_bytes} bytes)")));
        }
        let mut data = Vec::new();
        (&mut file).take(remaining.saturating_add(1)).read_to_end(&mut data)?;
        if data.len() as u64 > remaining {
            return Err(ExtractError::Other(format!("zip archive exceeds unpacked size limit ({max_bytes} bytes)")));
        }
        total_bytes = total_bytes.saturating_add(data.len() as u64);
        written.push(write_entry(lane, dest, &name, &data, mode)?);
    }
    Ok(written)
}

/// Extracts by manifest archive kind; `none` copies the single downloaded file to `bin_path`
/// and `gz` decompresses it there.
/// Blocking: the body of a durability-lane job.
pub fn extract_archive<P: easyhub_fsio::WriteProof>(lane: &P, archive: &str, src: &Path, dest: &Path, bin_path: &str) -> Result<Vec<String>, ExtractError> {
    easyhub_fsio::create_dir_all(lane, dest)?;
    match archive {
        "nupkg" => extract_zip(lane, src, dest, is_nupkg_metadata),
        "zip" => extract_zip(lane, src, dest, |_| false),
        "tar.gz" | "tgz" => extract_tar_gz(lane, src, dest),
        "gz" => write_binary(lane, dest, bin_path, &gunzip(lane, src)?),
        "none" | "" => write_binary(lane, dest, bin_path, &read_bounded(lane, src, MAX_ARCHIVE_BYTES)?),
        other => Err(ExtractError::Unsupported(other.to_owned())),
    }
}

fn gunzip<P: easyhub_fsio::ReadProof>(lane: &P, src: &Path) -> Result<Vec<u8>, ExtractError> {
    gunzip_bounded(lane, src, MAX_ARCHIVE_BYTES)
}

fn gunzip_bounded<P: easyhub_fsio::ReadProof>(lane: &P, src: &Path, max_bytes: u64) -> Result<Vec<u8>, ExtractError> {
    let mut raw = Vec::new();
    flate2::read::GzDecoder::new(easyhub_fsio::File::open(lane, src)?).take(max_bytes.saturating_add(1)).read_to_end(&mut raw)?;
    if raw.len() as u64 > max_bytes {
        return Err(ExtractError::Other(format!("gzip archive exceeds unpacked size limit ({max_bytes} bytes)")));
    }
    Ok(raw)
}

fn read_bounded<P: easyhub_fsio::ReadProof>(lane: &P, src: &Path, max_bytes: u64) -> Result<Vec<u8>, ExtractError> {
    let mut raw = Vec::new();
    easyhub_fsio::File::open(lane, src)?.take(max_bytes.saturating_add(1)).read_to_end(&mut raw)?;
    if raw.len() as u64 > max_bytes {
        return Err(ExtractError::Other(format!("binary exceeds size limit ({max_bytes} bytes)")));
    }
    Ok(raw)
}

/// A download that is the executable itself, bare or gzipped: written as `bin_path`.
fn write_binary<P: easyhub_fsio::WriteProof>(lane: &P, dest: &Path, bin_path: &str, data: &[u8]) -> Result<Vec<String>, ExtractError> {
    let name = bin_path.replace('\\', "/");
    if !is_safe_entry_path(&name) {
        return Err(ExtractError::UnsafeBinPath(bin_path.to_owned()));
    }
    Ok(vec![write_entry(lane, dest, &name, data, 0o755)?])
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    fn tar_header(name: &str, size: usize, typeflag: u8) -> Vec<u8> {
        let mut h = vec![0u8; TAR_BLOCK];
        h[..name.len()].copy_from_slice(name.as_bytes());
        h[100..107].copy_from_slice(b"0000755");
        let s = format!("{size:011o}");
        h[124..135].copy_from_slice(s.as_bytes());
        h[156] = typeflag;
        h
    }

    fn tar(entries: &[(&str, &[u8], u8)]) -> Vec<u8> {
        let mut out = Vec::new();
        for (name, data, flag) in entries {
            out.extend(tar_header(name, data.len(), *flag));
            out.extend(*data);
            out.extend(vec![0u8; (TAR_BLOCK - data.len() % TAR_BLOCK) % TAR_BLOCK]);
        }
        out.extend(vec![0u8; TAR_BLOCK * 2]);
        out
    }

    fn gz(bytes: &[u8]) -> Vec<u8> {
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        e.write_all(bytes).unwrap();
        e.finish().unwrap()
    }

    #[test]
    fn paths_are_checked_before_anything_is_written() {
        for bad in ["../x", "/abs", "C:/x", "a/../b", "", "a\\..\\b"] {
            assert!(!is_safe_entry_path(bad), "{bad}");
        }
        assert!(is_safe_entry_path("dir/file.exe") && is_safe_entry_path("a\\b"));
    }

    #[test]
    fn tar_gz_extracts_files_and_dirs_and_refuses_traversal() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("a.tar.gz");
        std::fs::write(&archive, gz(&tar(&[("d/", b"", b'5'), ("d/bin", b"hello", b'0')]))).unwrap();
        let out = dir.path().join("out");
        assert_eq!(extract_archive(&easyhub_fsio::Unlaned, "tar.gz", &archive, &out, "").unwrap(), ["d/bin"]);
        assert_eq!(std::fs::read(out.join("d/bin")).unwrap(), b"hello");
        std::fs::write(&archive, gz(&tar(&[("../evil", b"x", b'0')]))).unwrap();
        assert!(matches!(extract_archive(&easyhub_fsio::Unlaned, "tar.gz", &archive, &dir.path().join("o2"), ""), Err(ExtractError::Unsafe(_))));
        assert!(!dir.path().join("evil").exists());
    }

    #[test]
    fn zip_skips_nupkg_metadata_and_none_copies_the_binary() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("a.zip");
        {
            let mut w = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
            let o = zip::write::SimpleFileOptions::default();
            for (name, data) in [("Mod/m.psd1", "m"), ("[Content_Types].xml", "x"), ("Mod.nuspec", "n"), ("_rels/.rels", "r")] {
                w.start_file(name, o).unwrap();
                w.write_all(data.as_bytes()).unwrap();
            }
            w.finish().unwrap();
        }
        let out = dir.path().join("o");
        assert_eq!(extract_archive(&easyhub_fsio::Unlaned, "nupkg", &archive, &out, "").unwrap(), ["Mod/m.psd1"]);
        let single = dir.path().join("tool");
        std::fs::write(&single, b"bin").unwrap();
        let out = dir.path().join("o3");
        assert_eq!(extract_archive(&easyhub_fsio::Unlaned, "none", &single, &out, "bin/tool").unwrap(), ["bin/tool"]);
        assert!(matches!(extract_archive(&easyhub_fsio::Unlaned, "none", &single, &out, "../tool"), Err(ExtractError::UnsafeBinPath(_))));
        let zipped = dir.path().join("tool.gz");
        std::fs::write(&zipped, gz(b"bin")).unwrap();
        assert_eq!(extract_archive(&easyhub_fsio::Unlaned, "gz", &zipped, &out, "tool").unwrap(), ["tool"]);
        assert_eq!(std::fs::read(out.join("tool")).unwrap(), b"bin");
        assert!(matches!(extract_archive(&easyhub_fsio::Unlaned, "gz", &zipped, &out, "/tool"), Err(ExtractError::UnsafeBinPath(_))));
        assert!(matches!(extract_archive(&easyhub_fsio::Unlaned, "rar", &single, &out, ""), Err(ExtractError::Unsupported(_))));
    }

    #[test]
    fn zip_names_without_the_utf8_flag_read_as_cp437_and_each_is_written() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("a.zip");
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, data) in [("@@x.txt", "first"), ("#x.txt", "other")] {
            w.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            w.write_all(data.as_bytes()).unwrap();
        }
        let mut bytes = w.finish().unwrap().into_inner();
        for (placeholder, raw) in [(&b"@@x.txt"[..], &b"\xC3\xA9x.txt"[..]), (b"#x.txt", b"\x82x.txt")] {
            while let Some(at) = bytes.windows(placeholder.len()).position(|window| window == placeholder) {
                bytes[at..at + raw.len()].copy_from_slice(raw);
            }
        }
        std::fs::write(&archive, bytes).unwrap();
        let out = dir.path().join("o");
        assert_eq!(extract_archive(&easyhub_fsio::Unlaned, "zip", &archive, &out, "").unwrap(), ["\u{251C}\u{2310}x.txt", "\u{E9}x.txt"]);
        assert_eq!(std::fs::read(out.join("\u{251C}\u{2310}x.txt")).unwrap(), b"first");
        assert_eq!(std::fs::read(out.join("\u{E9}x.txt")).unwrap(), b"other");
    }

    #[test]
    fn adversarial_ustar_gzip_and_zip_bounds_fail_closed() {
        // Invalid or signed octal size fails closed instead of silently becoming 0 or accepting '+'.
        let mut bad_octal = tar_header("a.txt", 4, b'0');
        bad_octal[124..135].copy_from_slice(b"not_octal!!");
        assert!(parse_ustar_checked(&bad_octal, 16, 4096).is_err());

        let mut signed_octal = tar_header("a.txt", 4, b'0');
        signed_octal[124..135].copy_from_slice(b"        +10");
        assert!(parse_ustar_checked(&signed_octal, 16, 4096).is_err());

        // PAX/metadata header flood cannot bypass entry limits.
        let pax_flood =
            tar(&[("p1", b"", b'x'), ("p2", b"", b'x'), ("p3", b"", b'x'), ("p4", b"", b'x'), ("p5", b"", b'x'), ("p6", b"", b'x'), ("p7", b"", b'x')]);
        assert!(parse_ustar_checked(&pax_flood, 2, 4096).is_err());

        // Truncated payload (declared size > buffer) fails closed.
        let truncated = tar_header("a.txt", 2048, b'0');
        assert!(parse_ustar_checked(&truncated, 16, 4096).is_err());

        // Entry count and total byte caps fail closed.
        let multi = tar(&[("a", b"1111", b'0'), ("b", b"2222", b'0'), ("c", b"3333", b'0')]);
        assert!(parse_ustar_checked(&multi, 2, 4096).is_err());
        assert!(parse_ustar_checked(&multi, 16, 8).is_err());
        assert_eq!(parse_ustar_checked(&multi, 16, 12).unwrap().len(), 3);

        // Gzip bomb fails closed instead of unbounded allocation.
        let dir = tempfile::tempdir().unwrap();
        let gz_path = dir.path().join("bomb.gz");
        std::fs::write(&gz_path, gz(&vec![b'0'; 8192])).unwrap();
        assert!(gunzip_bounded(&easyhub_fsio::Unlaned, &gz_path, 1024).is_err());

        // Zip bomb & entry count cap fail closed.
        let zip_path = dir.path().join("bomb.zip");
        {
            let mut w = zip::ZipWriter::new(std::fs::File::create(&zip_path).unwrap());
            let o = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
            for i in 0..3 {
                w.start_file(format!("f{i}.bin"), o).unwrap();
                w.write_all(&vec![b'z'; 2048]).unwrap();
            }
            w.finish().unwrap();
        }
        assert!(extract_zip_bounded(&easyhub_fsio::Unlaned, &zip_path, &dir.path().join("z1"), |_| false, 2, 1024 * 1024).is_err());
        assert!(extract_zip_bounded(&easyhub_fsio::Unlaned, &zip_path, &dir.path().join("z2"), |_| false, 10, 4096).is_err());
    }
}
