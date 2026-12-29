//! Clean-room pure-Rust KS X 6101 (`.hwpx`) ZIP+XML reader, editor, and saver.
//! Preserves outline levels 8–10 and surrounding XML/OCF package structure while enforcing strict
//! fail-closed archive size, entry count, decompression ratio, and XML nesting bounds.

use std::collections::HashMap;
use std::io::{Cursor, Read, Write};

use easyhub_office_crypto::hwpx_xml::{
    HwpxXmlError, is_hwpx_encrypted_manifest, parse_header_outline_levels, parse_section_xml, rewrite_section_paragraphs_xml,
};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use super::bounds::{HangulError, MAX_ARCHIVE_BYTES, MAX_ENTRY_BYTES, MAX_ENTRY_COUNT, MAX_TOTAL_UNCOMPRESSED_BYTES, check_decompression_ratio};
use super::{HangulDocument, HangulField, HangulFormat, HangulParagraph, HangulTable};

fn map_xml_err(err: HwpxXmlError) -> HangulError {
    match err {
        HwpxXmlError::LimitExceeded(msg) => HangulError::ArchiveLimitExceeded(msg),
        HwpxXmlError::Malformed(msg) => HangulError::Malformed(msg),
    }
}

fn validate_entry_path(name: &str) -> Result<(), HangulError> {
    if name.is_empty() || name.starts_with('/') || name.starts_with('\\') || name.contains("..") || name.contains('\0') {
        return Err(HangulError::Malformed(format!("invalid zip entry path in .hwpx: {name}")));
    }
    Ok(())
}

fn read_bounded_zip_entry(
    archive: &mut ZipArchive<Cursor<&[u8]>>,
    index: usize,
    total_read: &mut u64,
) -> Result<(String, Vec<u8>, CompressionMethod), HangulError> {
    let mut entry = archive.by_index(index).map_err(|err| HangulError::Malformed(format!("invalid zip entry: {err}")))?;
    let name = entry.name().map_err(|err| HangulError::Malformed(format!("invalid zip entry name: {err}")))?.into_owned();
    validate_entry_path(&name)?;
    let method = entry.compression();
    let compressed_size = entry.compressed_size();
    let declared_size = entry.size();
    if declared_size > MAX_ENTRY_BYTES {
        return Err(HangulError::ArchiveLimitExceeded(format!("entry '{name}' exceeds single-entry byte cap ({MAX_ENTRY_BYTES})")));
    }
    check_decompression_ratio(compressed_size, declared_size, &name)?;

    let mut data = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        let n = entry.read(&mut buf).map_err(|err| HangulError::Malformed(format!("failed to read zip entry '{name}': {err}")))?;
        if n == 0 {
            break;
        }
        let next_entry_len = (data.len() as u64).saturating_add(n as u64);
        if next_entry_len > MAX_ENTRY_BYTES {
            return Err(HangulError::ArchiveLimitExceeded(format!("entry '{name}' exceeds single-entry byte cap ({MAX_ENTRY_BYTES})")));
        }
        *total_read = total_read.saturating_add(n as u64);
        if *total_read > MAX_TOTAL_UNCOMPRESSED_BYTES {
            return Err(HangulError::ArchiveLimitExceeded(format!("archive total uncompressed bytes exceed limit ({MAX_TOTAL_UNCOMPRESSED_BYTES})")));
        }
        check_decompression_ratio(compressed_size, next_entry_len, &name)?;
        data.extend_from_slice(&buf[..n]);
    }
    Ok((name, data, method))
}

fn load_bounded_entries(bytes: &[u8]) -> Result<Vec<(String, Vec<u8>, CompressionMethod)>, HangulError> {
    if bytes.len() as u64 > MAX_ARCHIVE_BYTES {
        return Err(HangulError::ArchiveLimitExceeded(format!(".hwpx archive exceeds {MAX_ARCHIVE_BYTES} byte limit")));
    }
    let mut archive = ZipArchive::new(Cursor::new(bytes)).map_err(|err| HangulError::Malformed(format!("not a valid .hwpx zip archive: {err}")))?;
    if archive.len() > MAX_ENTRY_COUNT {
        return Err(HangulError::ArchiveLimitExceeded(format!(".hwpx archive entry count exceeds {MAX_ENTRY_COUNT}")));
    }
    let mut total_read = 0u64;
    let mut entries = Vec::with_capacity(archive.len());
    for i in 0..archive.len() {
        entries.push(read_bounded_zip_entry(&mut archive, i, &mut total_read)?);
    }
    Ok(entries)
}

fn section_sort_key(name: &str) -> Option<u32> {
    let lower = name.to_ascii_lowercase();
    let tail = lower.strip_prefix("contents/section")?.strip_suffix(".xml")?;
    tail.parse::<u32>().ok()
}

/// Reads a KS X 6101 `.hwpx` package from bytes with strict fail-closed bounds.
pub fn read_hwpx_bytes(bytes: &[u8]) -> Result<HangulDocument, HangulError> {
    let entries = load_bounded_entries(bytes)?;
    if let Some((_, manifest, _)) = entries.iter().find(|(name, _, _)| name.eq_ignore_ascii_case("META-INF/manifest.xml"))
        && is_hwpx_encrypted_manifest(manifest).map_err(map_xml_err)?
    {
        return Err(HangulError::Encrypted("password-protected or DRM-encrypted .hwpx document is refused".to_owned()));
    }

    let header_outlines = match entries.iter().find(|(name, _, _)| name.eq_ignore_ascii_case("Contents/header.xml")) {
        Some((_, header, _)) => parse_header_outline_levels(header).map_err(map_xml_err)?,
        None => HashMap::new(),
    };

    let mut sections: Vec<(u32, &[u8])> = entries.iter().filter_map(|(name, data, _)| section_sort_key(name).map(|idx| (idx, data.as_slice()))).collect();
    if sections.is_empty() {
        return Err(HangulError::Malformed(".hwpx package contains no Contents/section*.xml parts".to_owned()));
    }
    sections.sort_by_key(|(idx, _)| *idx);

    let mut paragraphs = Vec::new();
    let mut tables = Vec::new();
    let mut fields = Vec::new();
    for (_, xml) in sections {
        let parsed = parse_section_xml(xml, &header_outlines).map_err(map_xml_err)?;
        paragraphs.extend(parsed.paragraphs.into_iter().map(|p| HangulParagraph { text: p.text, outline_level: p.outline_level }));
        tables.extend(parsed.tables.into_iter().map(|t| HangulTable { rows: t.rows }));
        fields.extend(parsed.fields.into_iter().map(|f| HangulField { name: f.name, value: f.value }));
    }

    Ok(HangulDocument { format: HangulFormat::Hwpx, read_only: false, paragraphs, tables, fields })
}

/// Edits paragraphs by global paragraph index across `.hwpx` sections and repacks the `.hwpx`
/// archive preserving surrounding XML structure, outline levels 8–10, tables, and OCF `mimetype` ordering.
pub fn edit_hwpx_bytes(bytes: &[u8], paragraph_edits: &[(usize, String)]) -> Result<Vec<u8>, HangulError> {
    let mut entries = load_bounded_entries(bytes)?;
    if let Some((_, manifest, _)) = entries.iter().find(|(name, _, _)| name.eq_ignore_ascii_case("META-INF/manifest.xml"))
        && is_hwpx_encrypted_manifest(manifest).map_err(map_xml_err)?
    {
        return Err(HangulError::Encrypted("cannot edit password-protected or DRM-encrypted .hwpx document".to_owned()));
    }

    let header_outlines = match entries.iter().find(|(name, _, _)| name.eq_ignore_ascii_case("Contents/header.xml")) {
        Some((_, header, _)) => parse_header_outline_levels(header).map_err(map_xml_err)?,
        None => HashMap::new(),
    };

    let mut section_indices: Vec<(u32, usize)> =
        entries.iter().enumerate().filter_map(|(entry_idx, (name, _, _))| section_sort_key(name).map(|sec| (sec, entry_idx))).collect();
    if section_indices.is_empty() {
        return Err(HangulError::Malformed(".hwpx package contains no Contents/section*.xml parts".to_owned()));
    }
    section_indices.sort_by_key(|(sec, _)| *sec);

    let edit_map: HashMap<usize, &str> = paragraph_edits.iter().map(|(i, s)| (*i, s.as_str())).collect();
    let mut global_offset = 0usize;
    for (_, entry_idx) in section_indices {
        let parsed = parse_section_xml(&entries[entry_idx].1, &header_outlines).map_err(map_xml_err)?;
        let count = parsed.paragraphs.len();
        let mut local_edits = HashMap::new();
        for local_i in 0..count {
            if let Some(&new_text) = edit_map.get(&(global_offset + local_i)) {
                local_edits.insert(local_i, new_text.to_owned());
            }
        }
        if !local_edits.is_empty() {
            entries[entry_idx].1 = rewrite_section_paragraphs_xml(&entries[entry_idx].1, &local_edits).map_err(map_xml_err)?;
        }
        global_offset += count;
    }

    let mut out = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut out);
        // OCF / KS X 6101 requires `mimetype` first and stored uncompressed if present.
        if let Some(pos) = entries.iter().position(|(name, _, _)| name == "mimetype") {
            let (name, data, _) = entries.remove(pos);
            writer
                .start_file(name, SimpleFileOptions::default().compression_method(CompressionMethod::Stored))
                .map_err(|err| HangulError::Io(err.to_string()))?;
            writer.write_all(&data).map_err(|err| HangulError::Io(err.to_string()))?;
        }
        for (name, data, method) in entries {
            let write_method = if method == CompressionMethod::Stored { CompressionMethod::Stored } else { CompressionMethod::Deflated };
            writer.start_file(name, SimpleFileOptions::default().compression_method(write_method)).map_err(|err| HangulError::Io(err.to_string()))?;
            writer.write_all(&data).map_err(|err| HangulError::Io(err.to_string()))?;
        }
        writer.finish().map_err(|err| HangulError::Io(err.to_string()))?;
    }
    Ok(out.into_inner())
}
