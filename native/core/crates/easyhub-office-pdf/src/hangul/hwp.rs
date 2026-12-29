//! Clean-room pure-Rust Hancom HWP 5.x (`.hwp`) OLE2/CFB + raw RFC 1951 deflate reader,
//! implemented per the public Hancom HWP 5.0 file format specification.
//!
//! - Uses `easyhub_office_crypto::CompoundFile` (bounded pure-Rust OLE2/CFB reader) and `flate2`.
//! - Supports `BodyText/Section*` and read-only distribution documents (`ViewText/Section*`).
//! - Fails closed with `HWP_ENCRYPTED` on password-protected, DRM, or certificate-encrypted files.
//! - Enforces strict decompression ratio, stream byte, and record-count bounds.

use easyhub_office_crypto::CompoundFile;

use super::bounds::{HangulError, MAX_ARCHIVE_BYTES, MAX_ENTRY_BYTES, MAX_HWP_RECORD_COUNT, MAX_TOTAL_UNCOMPRESSED_BYTES, inflate_bounded_raw_deflate};
use super::{HangulDocument, HangulField, HangulFormat, HangulParagraph, HangulTable};

const HWP_SIGNATURE: &[u8] = b"HWP Document File";
// WHY: HWP 5.x FileHeader stream is specified as a fixed 256-byte structure.
const FILE_HEADER_MIN_BYTES: usize = 40;
// WHY: FileHeader property flags per Hancom HWP 5.0 public specification.
const FLAG_COMPRESSED: u32 = 1 << 0;
const FLAG_ENCRYPTED: u32 = 1 << 1;
const FLAG_DISTRIBUTION: u32 = 1 << 2;
const FLAG_DRM: u32 = 1 << 4;
const FLAG_CERT_ENCRYPTED: u32 = 1 << 11;
const FLAG_CERT_DRM: u32 = 1 << 13;

// HWP 5.x body record tag IDs (base HWPTAG_BEGIN = 16).
const HWPTAG_PARA_TEXT: u16 = 67;
const HWPTAG_CTRL_HEADER: u16 = 71;
const HWPTAG_LIST_HEADER: u16 = 72;
const HWPTAG_TABLE: u16 = 77;

#[derive(Debug, Clone, Copy)]
struct FileHeaderFlags {
    compressed: bool,
    encrypted: bool,
    distribution: bool,
    drm: bool,
}

fn parse_file_header(stream: &[u8]) -> Result<FileHeaderFlags, HangulError> {
    if stream.len() < FILE_HEADER_MIN_BYTES || !stream.starts_with(HWP_SIGNATURE) {
        return Err(HangulError::Malformed("FileHeader does not carry HWP 5.x signature".to_owned()));
    }
    let flags = u32::from_le_bytes(stream[36..40].try_into().unwrap());
    Ok(FileHeaderFlags {
        compressed: (flags & FLAG_COMPRESSED) != 0,
        encrypted: (flags & (FLAG_ENCRYPTED | FLAG_CERT_ENCRYPTED)) != 0,
        distribution: (flags & FLAG_DISTRIBUTION) != 0,
        drm: (flags & (FLAG_DRM | FLAG_CERT_DRM)) != 0,
    })
}

/// Decodes an HWP 5.x `HWPTAG_PARA_TEXT` UTF-16LE payload, skipping inline and extended 16-byte
/// control characters per Hancom HWP 5.0 specification.
fn decode_hwp_para_text(payload: &[u8]) -> String {
    let mut out = String::new();
    let mut i = 0usize;
    let mut units: Vec<u16> = Vec::new();
    let flush_units = |units: &mut Vec<u16>, out: &mut String| {
        if !units.is_empty() {
            out.push_str(&String::from_utf16_lossy(units));
            units.clear();
        }
    };

    while i + 1 < payload.len() {
        let ch = u16::from_le_bytes([payload[i], payload[i + 1]]);
        i += 2;
        match ch {
            // Extended (16 bytes total = 8 UTF-16 units) and inline (16 bytes total) control characters.
            1..=8 | 11 | 12 | 14..=23 => {
                flush_units(&mut units, &mut out);
                // 7 additional UTF-16 units (14 bytes) follow the opening code unit.
                i = i.saturating_add(14);
            }
            9 => {
                flush_units(&mut units, &mut out);
                out.push('\t');
            }
            10 | 13 => {
                flush_units(&mut units, &mut out);
                out.push('\n');
            }
            0 | 24..=29 => {
                flush_units(&mut units, &mut out);
            }
            30 => {
                flush_units(&mut units, &mut out);
                out.push(' ');
            }
            31 => {
                flush_units(&mut units, &mut out);
                out.push(' ');
            }
            other => units.push(other),
        }
    }
    flush_units(&mut units, &mut out);
    out.trim_end_matches('\n').to_owned()
}

fn parse_hwp_section_records(
    stream: &[u8],
    paragraphs: &mut Vec<HangulParagraph>,
    tables: &mut Vec<HangulTable>,
    fields: &mut Vec<HangulField>,
    record_count: &mut usize,
) -> Result<(), HangulError> {
    let mut offset = 0usize;
    let mut active_table_cols: Option<usize> = None;
    let mut active_table_cells: Vec<String> = Vec::new();
    let mut table_level: u16 = 0;
    let mut pending_field_name: Option<String> = None;

    while offset + 4 <= stream.len() {
        *record_count += 1;
        if *record_count > MAX_HWP_RECORD_COUNT {
            return Err(HangulError::ArchiveLimitExceeded(format!("HWP record count exceeds limit ({MAX_HWP_RECORD_COUNT})")));
        }
        let header = u32::from_le_bytes(stream[offset..offset + 4].try_into().unwrap());
        offset += 4;
        let tag_id = (header & 0x3FF) as u16;
        let level = ((header >> 10) & 0x3FF) as u16;
        let mut size = ((header >> 20) & 0xFFF) as usize;
        if size == 0xFFF {
            if offset + 4 > stream.len() {
                return Err(HangulError::Malformed("truncated extended HWP record length".to_owned()));
            }
            size = u32::from_le_bytes(stream[offset..offset + 4].try_into().unwrap()) as usize;
            offset += 4;
        }
        let Some(end) = offset.checked_add(size) else {
            return Err(HangulError::Malformed("HWP record size overflow".to_owned()));
        };
        if end > stream.len() {
            return Err(HangulError::Malformed("truncated HWP record payload".to_owned()));
        }
        let payload = &stream[offset..end];
        offset = end;

        if active_table_cols.is_some() && level <= table_level && tag_id != HWPTAG_TABLE && tag_id != HWPTAG_LIST_HEADER {
            flush_table(&mut active_table_cols, &mut active_table_cells, tables);
        }

        match tag_id {
            HWPTAG_CTRL_HEADER if payload.len() >= 4 => {
                // Control IDs are stored in big-endian 4-byte ASCII order in little-endian u32.
                let ctrl = [payload[3], payload[2], payload[1], payload[0]];
                if &ctrl == b"tbl " {
                    flush_table(&mut active_table_cols, &mut active_table_cells, tables);
                    table_level = level;
                } else if ctrl[0] == b'%' {
                    let name = String::from_utf8_lossy(&ctrl).trim().to_owned();
                    pending_field_name = Some(name);
                }
            }
            HWPTAG_TABLE if payload.len() >= 8 => {
                let _rows = u16::from_le_bytes([payload[4], payload[5]]) as usize;
                let cols = u16::from_le_bytes([payload[6], payload[7]]) as usize;
                active_table_cols = Some(cols.max(1));
                active_table_cells.clear();
            }
            HWPTAG_PARA_TEXT => {
                let text = decode_hwp_para_text(payload);
                if let Some(field_name) = pending_field_name.take() {
                    fields.push(HangulField { name: field_name, value: text.clone() });
                }
                if active_table_cols.is_some() && level > table_level {
                    active_table_cells.push(text);
                } else if !text.is_empty() {
                    paragraphs.push(HangulParagraph { text, outline_level: None });
                }
            }
            _ => {}
        }
    }

    flush_table(&mut active_table_cols, &mut active_table_cells, tables);
    Ok(())
}

fn flush_table(active_cols: &mut Option<usize>, cells: &mut Vec<String>, tables: &mut Vec<HangulTable>) {
    let Some(cols) = active_cols.take() else {
        return;
    };
    if cells.is_empty() {
        return;
    }
    let cols = cols.max(1);
    let mut rows = Vec::new();
    for chunk in cells.chunks(cols) {
        rows.push(chunk.to_vec());
    }
    cells.clear();
    tables.push(HangulTable { rows });
}

/// Reads a Hancom HWP 5.x (`.hwp`) OLE2/CFB document from bytes with strict fail-closed bounds.
/// Password-protected, DRM, and certificate-encrypted files are rejected fail-closed with `HWP_ENCRYPTED`.
/// Distribution documents are read cleanly in read-only mode (`read_only: true`).
pub fn read_hwp_bytes(bytes: &[u8]) -> Result<HangulDocument, HangulError> {
    if bytes.len() as u64 > MAX_ARCHIVE_BYTES {
        return Err(HangulError::ArchiveLimitExceeded(format!(".hwp file exceeds {MAX_ARCHIVE_BYTES} byte limit")));
    }
    let mut cfb =
        CompoundFile::open(std::io::Cursor::new(bytes)).map_err(|err| HangulError::Malformed(format!("invalid OLE2/CFB container for .hwp: {err}")))?;
    let header_bytes = cfb
        .read_stream_by_path(&["FileHeader"], 4096)
        .map_err(|err| HangulError::Malformed(format!("cannot read HWP FileHeader: {err}")))?
        .ok_or_else(|| HangulError::Malformed("missing HWP FileHeader stream".to_owned()))?;
    let flags = parse_file_header(&header_bytes)?;
    if flags.encrypted || flags.drm {
        return Err(HangulError::Encrypted("password-protected or DRM-encrypted .hwp document is refused".to_owned()));
    }

    let storage_name = if flags.distribution { "ViewText" } else { "BodyText" };
    let mut paragraphs = Vec::new();
    let mut tables = Vec::new();
    let mut fields = Vec::new();
    let mut total_uncompressed = 0u64;
    let mut record_count = 0usize;
    let mut section_found = false;

    for idx in 0..256usize {
        let stream_name = format!("Section{idx}");
        let raw = match cfb.read_stream_by_path(&[storage_name, &stream_name], MAX_ENTRY_BYTES) {
            Ok(Some(data)) => data,
            Ok(None) => break,
            Err(err) => return Err(HangulError::Malformed(format!("cannot read {storage_name}/{stream_name}: {err}"))),
        };
        section_found = true;
        let section_bytes = if flags.compressed { inflate_bounded_raw_deflate(&raw, MAX_ENTRY_BYTES, &format!("{storage_name}/{stream_name}"))? } else { raw };
        total_uncompressed = total_uncompressed.saturating_add(section_bytes.len() as u64);
        if total_uncompressed > MAX_TOTAL_UNCOMPRESSED_BYTES {
            return Err(HangulError::ArchiveLimitExceeded(format!(".hwp total uncompressed bytes exceed limit ({MAX_TOTAL_UNCOMPRESSED_BYTES})")));
        }
        parse_hwp_section_records(&section_bytes, &mut paragraphs, &mut tables, &mut fields, &mut record_count)?;
    }

    if !section_found {
        return Err(HangulError::Malformed(format!("missing {storage_name}/Section0 stream in .hwp document")));
    }

    Ok(HangulDocument { format: HangulFormat::Hwp, read_only: flags.distribution, paragraphs, tables, fields })
}
