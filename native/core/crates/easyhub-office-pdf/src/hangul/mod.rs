//! Clean-room pure-Rust Apache-2.0 Hangul (`.hwpx` and `.hwp`) document reader and `.hwpx` editor.
//!
//! - `.hwpx`: KS X 6101 ZIP+XML (`zip` + `quick-xml`), supporting read, edit & save while
//!   preserving outline levels 8–10 and surrounding structure.
//! - `.hwp`: Hancom HWP 5.x OLE2/CFB + raw RFC 1951 deflate (`easyhub_office_crypto::CompoundFile`
//!   + `flate2`), supporting read of text/tables/fields and read-only distribution documents.
//! - Fail-closed on password-protected/DRM files (`HWP_ENCRYPTED`) and archive/ratio/depth bombs
//!   (`ARCHIVE_LIMIT_EXCEEDED`).

pub mod bounds;
pub mod hwp;
pub mod hwpx;

use std::path::Path;

use easyhub_fsio::{ReadProof, WriteProof};
use serde_json::{Value, json};

pub use bounds::{
    HangulError, MAX_ARCHIVE_BYTES, MAX_DECOMPRESSION_RATIO, MAX_ENTRY_BYTES, MAX_ENTRY_COUNT, MAX_HWP_RECORD_COUNT, MAX_TOTAL_UNCOMPRESSED_BYTES,
};
pub use hwp::read_hwp_bytes;
pub use hwpx::{edit_hwpx_bytes, read_hwpx_bytes};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HangulFormat {
    Hwpx,
    Hwp,
}

impl HangulFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hwpx => "hwpx",
            Self::Hwp => "hwp",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HangulParagraph {
    pub text: String,
    pub outline_level: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HangulTable {
    pub rows: Vec<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HangulField {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HangulDocument {
    pub format: HangulFormat,
    pub read_only: bool,
    pub paragraphs: Vec<HangulParagraph>,
    pub tables: Vec<HangulTable>,
    pub fields: Vec<HangulField>,
}

impl HangulDocument {
    /// Returns all paragraph texts joined with newlines.
    pub fn plain_text(&self) -> String {
        self.paragraphs.iter().map(|p| p.text.as_str()).collect::<Vec<_>>().join("\n")
    }

    /// Serializes the document summary to JSON.
    pub fn to_json(&self) -> Value {
        json!({
            "format": self.format.as_str(),
            "readOnly": self.read_only,
            "paragraphs": self.paragraphs.iter().map(|p| json!({ "text": p.text, "outlineLevel": p.outline_level })).collect::<Vec<_>>(),
            "tables": self.tables.iter().map(|t| json!({ "rows": t.rows })).collect::<Vec<_>>(),
            "fields": self.fields.iter().map(|f| json!({ "name": f.name, "value": f.value })).collect::<Vec<_>>(),
        })
    }
}

/// Detects format by magic signature (ZIP `PK\x03\x04` -> `.hwpx`, OLE2 `\xD0\xCF\x11\xE0` -> `.hwp`)
/// and parses the document with strict fail-closed bounds.
pub fn read_hangul_bytes(bytes: &[u8]) -> Result<HangulDocument, HangulError> {
    if bytes.starts_with(b"PK\x03\x04") {
        read_hwpx_bytes(bytes)
    } else if bytes.starts_with(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]) {
        read_hwp_bytes(bytes)
    } else {
        Err(HangulError::Malformed("unrecognized Hangul container magic (expected .hwpx ZIP or .hwp OLE2)".to_owned()))
    }
}

/// Reads a `.hwpx` or `.hwp` file from disk through `easyhub-fsio` enforcing [`MAX_ARCHIVE_BYTES`].
pub fn read_hangul_file<P: ReadProof>(proof: &P, path: &Path) -> Result<HangulDocument, HangulError> {
    let meta = easyhub_fsio::symlink_metadata(proof, path).map_err(|e| HangulError::Io(e.to_string()))?;
    if meta.file_type().is_symlink() {
        return Err(HangulError::Malformed("refusing symlinked Hangul file".to_owned()));
    }
    if meta.len() > MAX_ARCHIVE_BYTES {
        return Err(HangulError::ArchiveLimitExceeded(format!("file exceeds {MAX_ARCHIVE_BYTES} byte cap")));
    }
    let bytes = easyhub_fsio::read(proof, path).map_err(|e| HangulError::Io(e.to_string()))?;
    read_hangul_bytes(&bytes)
}

/// Edits a `.hwpx` file on disk and writes the updated package to `output` (refusing `.hwp`
/// read-only distribution files and encrypted documents).
pub fn edit_hwpx_file<P: WriteProof>(proof: &P, source: &Path, output: &Path, paragraph_edits: &[(usize, String)]) -> Result<HangulDocument, HangulError> {
    let meta = easyhub_fsio::symlink_metadata(proof, source).map_err(|e| HangulError::Io(e.to_string()))?;
    if meta.file_type().is_symlink() || meta.len() > MAX_ARCHIVE_BYTES {
        return Err(HangulError::ArchiveLimitExceeded("source file is symlinked or exceeds byte cap".to_owned()));
    }
    let bytes = easyhub_fsio::read(proof, source).map_err(|e| HangulError::Io(e.to_string()))?;
    if bytes.starts_with(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]) {
        let doc = read_hwp_bytes(&bytes)?;
        if doc.read_only {
            return Err(HangulError::ReadOnlyDistribution("distribution .hwp documents are read-only".to_owned()));
        }
        return Err(HangulError::ReadOnlyDistribution("in-place editing is supported for .hwpx; save as .hwpx".to_owned()));
    }
    let updated = edit_hwpx_bytes(&bytes, paragraph_edits)?;
    easyhub_fsio::write(proof, output, &updated).map_err(|e| HangulError::Io(e.to_string()))?;
    read_hwpx_bytes(&updated)
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Write};

    use flate2::Compression;
    use flate2::write::DeflateEncoder;
    use zip::write::SimpleFileOptions;
    use zip::{CompressionMethod, ZipWriter};

    use super::*;

    fn build_hwpx(entries: &[(&str, &[u8], CompressionMethod)]) -> Vec<u8> {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut zip = ZipWriter::new(&mut cursor);
            for (name, data, method) in entries {
                zip.start_file(*name, SimpleFileOptions::default().compression_method(*method)).unwrap();
                zip.write_all(data).unwrap();
            }
            zip.finish().unwrap();
        }
        cursor.into_inner()
    }

    fn build_minimal_cfb(streams: &[(&str, Option<&str>, &[u8])]) -> Vec<u8> {
        // Minimal valid OLE2 v3 (512-byte sectors) container:
        // Sector 0: FAT
        // Sector 1: Directory (4 entries x 128 bytes: Root, FileHeader, BodyText/ViewText storage, Section0)
        // Sector 2..: Stream payloads (each padded to >= 4096 bytes so regular FAT is used, avoiding MiniFAT)
        const SECTOR: usize = 512;
        const FREESECT: u32 = 0xFFFF_FFFF;
        const ENDOFCHAIN: u32 = 0xFFFF_FFFE;
        const FATSECT: u32 = 0xFFFF_FFFD;

        let mut fat = vec![FREESECT; SECTOR / 4];
        fat[0] = FATSECT;
        fat[1] = ENDOFCHAIN; // Directory

        let mut next_sector = 2u32;
        let mut stream_sectors: Vec<(u32, usize)> = Vec::new();
        let mut payload_sectors: Vec<Vec<u8>> = Vec::new();

        for (_, _, raw) in streams {
            let padded_len = raw.len().max(4096);
            let num_sectors = padded_len.div_ceil(SECTOR);
            let start = next_sector;
            for i in 0..num_sectors {
                let cur = next_sector;
                next_sector += 1;
                fat[cur as usize] = if i + 1 == num_sectors { ENDOFCHAIN } else { cur + 1 };
                let mut sec = vec![0u8; SECTOR];
                let slice_start = i * SECTOR;
                if slice_start < raw.len() {
                    let slice_end = (slice_start + SECTOR).min(raw.len());
                    sec[..slice_end - slice_start].copy_from_slice(&raw[slice_start..slice_end]);
                }
                payload_sectors.push(sec);
            }
            stream_sectors.push((start, padded_len));
        }

        // Build directory entries (up to 4 entries in 1 sector = 512 bytes)
        let write_dir_entry = |buf: &mut [u8], name: &str, obj_type: u8, left: u32, right: u32, child: u32, start: u32, size: u32| {
            let mut utf16: Vec<u16> = name.encode_utf16().collect();
            utf16.push(0);
            for (i, unit) in utf16.iter().enumerate() {
                buf[i * 2..i * 2 + 2].copy_from_slice(&unit.to_le_bytes());
            }
            buf[64..66].copy_from_slice(&((utf16.len() * 2) as u16).to_le_bytes());
            buf[66] = obj_type; // 5=Root, 1=Storage, 2=Stream
            buf[67] = 1; // black
            buf[68..72].copy_from_slice(&left.to_le_bytes());
            buf[72..76].copy_from_slice(&right.to_le_bytes());
            buf[76..80].copy_from_slice(&child.to_le_bytes());
            buf[116..120].copy_from_slice(&start.to_le_bytes());
            buf[120..124].copy_from_slice(&size.to_le_bytes());
        };

        let mut dir_sec = vec![0u8; SECTOR];
        let storage_name = streams[1].0;
        let section_name = streams[1].1.unwrap();
        // Entry 0: Root Entry -> child = 1 (FileHeader)
        write_dir_entry(&mut dir_sec[0..128], "Root Entry", 5, FREESECT, FREESECT, 1, ENDOFCHAIN, 0);
        // Entry 1: FileHeader -> right = 2 (storage)
        write_dir_entry(&mut dir_sec[128..256], streams[0].0, 2, FREESECT, 2, FREESECT, stream_sectors[0].0, stream_sectors[0].1 as u32);
        // Entry 2: BodyText or ViewText storage -> child = 3 (Section0)
        write_dir_entry(&mut dir_sec[256..384], storage_name, 1, FREESECT, FREESECT, 3, 0, 0);
        // Entry 3: Section0
        write_dir_entry(&mut dir_sec[384..512], section_name, 2, FREESECT, FREESECT, FREESECT, stream_sectors[1].0, stream_sectors[1].1 as u32);

        let mut header = vec![0u8; SECTOR];
        header[0..8].copy_from_slice(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]);
        header[24..26].copy_from_slice(&0x003Eu16.to_le_bytes()); // minor version
        header[26..28].copy_from_slice(&0x0003u16.to_le_bytes()); // v3
        header[28..30].copy_from_slice(&0xFFFEu16.to_le_bytes()); // little-endian
        header[30..32].copy_from_slice(&9u16.to_le_bytes()); // sector shift = 512
        header[32..34].copy_from_slice(&6u16.to_le_bytes()); // mini sector shift = 64
        header[44..48].copy_from_slice(&1u32.to_le_bytes()); // num FAT sectors
        header[48..52].copy_from_slice(&1u32.to_le_bytes()); // first directory sector
        header[56..60].copy_from_slice(&4096u32.to_le_bytes()); // mini stream cutoff
        header[60..64].copy_from_slice(&ENDOFCHAIN.to_le_bytes()); // first mini FAT sector
        header[68..72].copy_from_slice(&ENDOFCHAIN.to_le_bytes()); // first DIFAT sector
        header[76..80].copy_from_slice(&0u32.to_le_bytes()); // DIFAT[0] = FAT sector 0
        for i in 1..109 {
            header[76 + i * 4..80 + i * 4].copy_from_slice(&FREESECT.to_le_bytes());
        }

        let mut out = header;
        for entry in fat {
            out.extend_from_slice(&entry.to_le_bytes());
        }
        out.extend_from_slice(&dir_sec);
        for sec in payload_sectors {
            out.extend_from_slice(&sec);
        }
        out
    }

    fn hwp_record(tag_id: u16, level: u16, payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let len = payload.len();
        if len < 0xFFF {
            let hdr = u32::from(tag_id) | (u32::from(level) << 10) | ((len as u32) << 20);
            out.extend_from_slice(&hdr.to_le_bytes());
        } else {
            let hdr = u32::from(tag_id) | (u32::from(level) << 10) | (0xFFFu32 << 20);
            out.extend_from_slice(&hdr.to_le_bytes());
            out.extend_from_slice(&(len as u32).to_le_bytes());
        }
        out.extend_from_slice(payload);
        out
    }

    fn hwp_text_payload(text: &str) -> Vec<u8> {
        text.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    fn hwp_file_header(flags: u32) -> Vec<u8> {
        let mut h = vec![0u8; 256];
        h[..17].copy_from_slice(b"HWP Document File");
        h[36..40].copy_from_slice(&flags.to_le_bytes());
        h
    }

    #[test]
    fn hwpx_reads_edits_and_preserves_outline_levels_8_to_10_tables_and_fields() {
        let header_xml = br#"<?xml version="1.0" encoding="UTF-8"?>
<hh:head xmlns:hh="http://www.hancom.co.kr/hwpml/2011/head">
  <hh:paraPr id="10"><hh:heading type="OUTLINE" level="9"/></hh:paraPr>
</hh:head>"#;
        let section_xml = br#"<?xml version="1.0" encoding="UTF-8"?>
<hs:sec xmlns:hs="http://www.hancom.co.kr/hwpml/2011/section" xmlns:hp="http://www.hancom.co.kr/hwpml/2011/paragraph">
  <hp:p outlineLevel="8"><hp:run><hp:t>Level 8 Heading</hp:t></hp:run></hp:p>
  <hp:p paraPrIDRef="10"><hp:run><hp:t>Level 9 Heading</hp:t></hp:run></hp:p>
  <hp:p outlineLevel="10"><hp:run><hp:fieldBegin name="author"/><hp:t>Level 10 Body</hp:t><hp:fieldEnd/></hp:run></hp:p>
  <hp:tbl><hp:tr><hp:tc><hp:p><hp:run><hp:t>Cell A</hp:t></hp:run></hp:p></hp:tc><hp:tc><hp:p><hp:run><hp:t>Cell B</hp:t></hp:run></hp:p></hp:tc></hp:tr></hp:tbl>
</hs:sec>"#;
        let bytes = build_hwpx(&[
            ("mimetype", b"application/hwp+zip", CompressionMethod::Stored),
            ("Contents/header.xml", header_xml, CompressionMethod::Deflated),
            ("Contents/section0.xml", section_xml, CompressionMethod::Deflated),
        ]);

        let doc = read_hangul_bytes(&bytes).unwrap();
        assert_eq!(doc.format, HangulFormat::Hwpx);
        assert!(!doc.read_only);
        assert_eq!(doc.paragraphs.len(), 3);
        assert_eq!(doc.paragraphs[0], HangulParagraph { text: "Level 8 Heading".into(), outline_level: Some(8) });
        assert_eq!(doc.paragraphs[1], HangulParagraph { text: "Level 9 Heading".into(), outline_level: Some(9) });
        assert_eq!(doc.paragraphs[2], HangulParagraph { text: "Level 10 Body".into(), outline_level: Some(10) });
        assert_eq!(doc.tables, vec![HangulTable { rows: vec![vec!["Cell A".into(), "Cell B".into()]] }]);
        assert_eq!(doc.fields, vec![HangulField { name: "author".into(), value: "Level 10 Body".into() }]);

        // Edit paragraph 0 and verify outline levels 8–10, table, and fields survive intact.
        let edited_bytes = edit_hwpx_bytes(&bytes, &[(0, "Updated Level 8".into())]).unwrap();
        let edited = read_hangul_bytes(&edited_bytes).unwrap();
        assert_eq!(edited.paragraphs[0], HangulParagraph { text: "Updated Level 8".into(), outline_level: Some(8) });
        assert_eq!(edited.paragraphs[1].outline_level, Some(9));
        assert_eq!(edited.paragraphs[2].outline_level, Some(10));
        assert_eq!(edited.tables, doc.tables);
    }

    #[test]
    fn hwpx_rejects_zip_bomb_deep_xml_and_encrypted_manifest_fail_closed() {
        // 1. Zip bomb: 10 MiB of zeros compresses to ~10 KiB (> 100x decompression ratio).
        let huge_zeros = vec![b'A'; 10 * 1024 * 1024];
        let bomb = build_hwpx(&[("Contents/section0.xml", &huge_zeros, CompressionMethod::Deflated)]);
        let err = read_hangul_bytes(&bomb).unwrap_err();
        assert_eq!(err.code(), "ARCHIVE_LIMIT_EXCEEDED");

        // 2. Deeply nested XML (> 128 levels).
        let mut deep = String::from(r#"<?xml version="1.0"?><hs:sec>"#);
        for _ in 0..140 {
            deep.push_str("<a>");
        }
        for _ in 0..140 {
            deep.push_str("</a>");
        }
        deep.push_str("</hs:sec>");
        let deep_hwpx = build_hwpx(&[("Contents/section0.xml", deep.as_bytes(), CompressionMethod::Deflated)]);
        assert_eq!(read_hangul_bytes(&deep_hwpx).unwrap_err().code(), "ARCHIVE_LIMIT_EXCEEDED");

        // 3. Encrypted manifest -> HWP_ENCRYPTED.
        let manifest = br#"<?xml version="1.0"?><manifest><file-entry><encryption-data/></file-entry></manifest>"#;
        let enc_hwpx = build_hwpx(&[
            ("META-INF/manifest.xml", manifest, CompressionMethod::Deflated),
            ("Contents/section0.xml", b"<hs:sec/>", CompressionMethod::Deflated),
        ]);
        assert_eq!(read_hangul_bytes(&enc_hwpx).unwrap_err().code(), "HWP_ENCRYPTED");
    }

    #[test]
    fn hwp_reads_compressed_body_tables_fields_distribution_and_rejects_encrypted_or_bomb() {
        let mut section_raw = Vec::new();
        section_raw.extend(hwp_record(67, 0, &hwp_text_payload("안녕하세요 한글")));
        // Field control header (%usr) + field text
        section_raw.extend(hwp_record(71, 0, b"rsu%"));
        section_raw.extend(hwp_record(67, 0, &hwp_text_payload("field-val")));
        // Table control header ("tbl " reversed in LE = " lbt") + HWPTAG_TABLE (1 row, 2 cols) + 2 cells
        section_raw.extend(hwp_record(71, 0, b" lbt"));
        let mut tbl_payload = vec![0u8; 8];
        tbl_payload[4..6].copy_from_slice(&1u16.to_le_bytes());
        tbl_payload[6..8].copy_from_slice(&2u16.to_le_bytes());
        section_raw.extend(hwp_record(77, 1, &tbl_payload));
        section_raw.extend(hwp_record(67, 2, &hwp_text_payload("R1C1")));
        section_raw.extend(hwp_record(67, 2, &hwp_text_payload("R1C2")));

        let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
        enc.write_all(&section_raw).unwrap();
        let compressed_section = enc.finish().unwrap();

        let hwp_bytes = build_minimal_cfb(&[("FileHeader", None, &hwp_file_header(0x01)), ("BodyText", Some("Section0"), &compressed_section)]);
        let doc = read_hangul_bytes(&hwp_bytes).unwrap();
        assert_eq!(doc.format, HangulFormat::Hwp);
        assert!(!doc.read_only);
        assert_eq!(doc.paragraphs[0].text, "안녕하세요 한글");
        assert_eq!(doc.fields, vec![HangulField { name: "%usr".into(), value: "field-val".into() }]);
        assert_eq!(doc.tables, vec![HangulTable { rows: vec![vec!["R1C1".into(), "R1C2".into()]] }]);

        // Read-only distribution document (flag bit 2 -> ViewText/Section0)
        let dist_bytes = build_minimal_cfb(&[("FileHeader", None, &hwp_file_header(0x01 | 0x04)), ("ViewText", Some("Section0"), &compressed_section)]);
        let dist = read_hangul_bytes(&dist_bytes).unwrap();
        assert!(dist.read_only);
        assert_eq!(dist.paragraphs[0].text, "안녕하세요 한글");

        // Password-encrypted (bit 1) and DRM (bit 4) -> HWP_ENCRYPTED fail-closed
        let enc_bytes = build_minimal_cfb(&[("FileHeader", None, &hwp_file_header(0x02)), ("BodyText", Some("Section0"), &compressed_section)]);
        assert_eq!(read_hangul_bytes(&enc_bytes).unwrap_err().code(), "HWP_ENCRYPTED");

        let drm_bytes = build_minimal_cfb(&[("FileHeader", None, &hwp_file_header(0x10)), ("BodyText", Some("Section0"), &compressed_section)]);
        assert_eq!(read_hangul_bytes(&drm_bytes).unwrap_err().code(), "HWP_ENCRYPTED");

        // Zlib decompression ratio bomb -> ARCHIVE_LIMIT_EXCEEDED
        let mut bomb_enc = DeflateEncoder::new(Vec::new(), Compression::best());
        bomb_enc.write_all(&vec![0u8; 8 * 1024 * 1024]).unwrap();
        let bomb_stream = bomb_enc.finish().unwrap();
        let bomb_hwp = build_minimal_cfb(&[("FileHeader", None, &hwp_file_header(0x01)), ("BodyText", Some("Section0"), &bomb_stream)]);
        assert_eq!(read_hangul_bytes(&bomb_hwp).unwrap_err().code(), "ARCHIVE_LIMIT_EXCEEDED");

        // Malformed container -> HWP_MALFORMED
        assert_eq!(read_hangul_bytes(b"not a hangul file").unwrap_err().code(), "HWP_MALFORMED");
    }
}
