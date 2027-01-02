// Compact lossless binary framing, front-coded path compression, adaptive
// sparse trigram bit-plane encoding, and SHA-256 verified snapshot I/O with
// safe automatic rebuild on damaged or foreign cache files.
use sha2::{Digest, Sha256};

use super::*;

// WHY: 128-bit truncated SHA-256 trailer catches bit flips, truncation, and
// foreign artifacts with negligible overhead (16 bytes per snapshot file).
pub(super) const SNAPSHOT_DIGEST_BYTES: usize = 16;

// WHY: 1-byte mode tag selects the smallest lossless representation of each
// 256-word (2048-byte) trigram bit-plane.
const PLANE_EMPTY: u8 = 0;
const PLANE_BIT_DELTA: u8 = 1;
const PLANE_SPARSE_WORDS: u8 = 2;
const PLANE_DENSE_RAW: u8 = 3;

// WHY: 1-byte flag indicates whether an inventory path was stored relative to
// the entry's operand root or as a standalone path.
const PATH_FLAG_RELATIVE: u8 = 1;
const PATH_FLAG_ABSOLUTE: u8 = 0;

pub(super) fn write_varint_u64<W: Write>(writer: &mut W, mut value: u64) -> io::Result<()> {
    let mut buf = [0u8; 10];
    let mut len = 0usize;
    loop {
        let mut byte = (value & 0x7F) as u8;
        value >>= 7;
        if value != 0 {
            byte |= 0x80;
        }
        buf[len] = byte;
        len += 1;
        if value == 0 {
            break;
        }
    }
    writer.write_all(&buf[..len])
}

pub(super) fn read_varint_u64<R: Read>(reader: &mut R) -> io::Result<u64> {
    let mut result = 0u64;
    let mut shift = 0u32;
    let mut byte = [0u8; 1];
    for _ in 0..10 {
        reader.read_exact(&mut byte)?;
        let low = u64::from(byte[0] & 0x7F);
        if shift == 63 && low > 1 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "varint u64 overflow"));
        }
        result |= low << shift;
        if byte[0] & 0x80 == 0 {
            return Ok(result);
        }
        shift += 7;
    }
    Err(io::Error::new(io::ErrorKind::InvalidData, "varint u64 too long"))
}

pub(super) fn write_varint_u128<W: Write>(writer: &mut W, mut value: u128) -> io::Result<()> {
    let mut buf = [0u8; 19];
    let mut len = 0usize;
    loop {
        let mut byte = (value & 0x7F) as u8;
        value >>= 7;
        if value != 0 {
            byte |= 0x80;
        }
        buf[len] = byte;
        len += 1;
        if value == 0 {
            break;
        }
    }
    writer.write_all(&buf[..len])
}

pub(super) fn read_varint_u128<R: Read>(reader: &mut R) -> io::Result<u128> {
    let mut result = 0u128;
    let mut shift = 0u32;
    let mut byte = [0u8; 1];
    for _ in 0..19 {
        reader.read_exact(&mut byte)?;
        let low = u128::from(byte[0] & 0x7F);
        if shift == 126 && low > 3 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "varint u128 overflow"));
        }
        result |= low << shift;
        if byte[0] & 0x80 == 0 {
            return Ok(result);
        }
        shift += 7;
    }
    Err(io::Error::new(io::ErrorKind::InvalidData, "varint u128 too long"))
}

pub(super) fn write_varint_usize<W: Write>(writer: &mut W, value: usize) -> io::Result<()> {
    write_varint_u64(writer, value as u64)
}

pub(super) fn read_varint_usize<R: Read>(reader: &mut R, max: usize, label: &str) -> io::Result<usize> {
    let raw = read_varint_u64(reader)?;
    let value = usize::try_from(raw).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, label))?;
    if value > max {
        return Err(io::Error::new(io::ErrorKind::InvalidData, label));
    }
    Ok(value)
}

pub(super) fn write_compact_str<W: Write>(writer: &mut W, value: &str, max_bytes: usize) -> io::Result<()> {
    let bytes = value.as_bytes();
    if bytes.is_empty() || bytes.len() > max_bytes {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "compact string length"));
    }
    write_varint_usize(writer, bytes.len())?;
    writer.write_all(bytes)
}

pub(super) fn read_compact_str<R: Read>(reader: &mut R, max_bytes: usize) -> io::Result<String> {
    let len = read_varint_usize(reader, max_bytes, "compact string length")?;
    if len == 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "empty compact string"));
    }
    let mut bytes = vec![0u8; len];
    reader.read_exact(&mut bytes)?;
    String::from_utf8(bytes).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "compact string utf8"))
}

/// Shared byte prefix length between `prev` and `current`.
fn shared_prefix_len(prev: &[u8], current: &[u8]) -> usize {
    prev.iter().zip(current.iter()).take_while(|(a, b)| a == b).count()
}

/// Encodes `current` relative to `prev` using front-coding (`shared_prefix_len`, `suffix_len`, `suffix_bytes`).
pub(super) fn write_front_coded<W: Write>(writer: &mut W, prev: &[u8], current: &[u8], max_bytes: usize) -> io::Result<()> {
    if current.is_empty() || current.len() > max_bytes {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "front-coded path length"));
    }
    let prefix = shared_prefix_len(prev, current);
    let suffix = &current[prefix..];
    write_varint_usize(writer, prefix)?;
    write_varint_usize(writer, suffix.len())?;
    writer.write_all(suffix)
}

/// Decodes a front-coded UTF-8 path into `prev` (updating `prev` in place to hold the decoded path).
pub(super) fn read_front_coded<R: Read>(reader: &mut R, prev: &mut Vec<u8>, max_bytes: usize) -> io::Result<String> {
    let prefix = read_varint_usize(reader, prev.len(), "front-coded prefix")?;
    let suffix_len = read_varint_usize(reader, max_bytes, "front-coded suffix")?;
    let total = prefix.saturating_add(suffix_len);
    if total == 0 || total > max_bytes {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "front-coded total length"));
    }
    prev.truncate(prefix);
    prev.resize(total, 0);
    reader.read_exact(&mut prev[prefix..])?;
    String::from_utf8(prev.clone()).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "front-coded utf8"))
}

/// Strips `root_prefix` (normalized with trailing `/`) when `path` lies directly under it,
/// returning `(flag, slice_to_encode)`.
pub(super) fn strip_operand_prefix<'a>(root_prefix: &str, normalized_path: &'a str) -> (u8, &'a str) {
    if !root_prefix.is_empty()
        && let Some(rel) = normalized_path.strip_prefix(root_prefix)
        && !rel.is_empty()
    {
        return (PATH_FLAG_RELATIVE, rel);
    }
    (PATH_FLAG_ABSOLUTE, normalized_path)
}

pub(super) fn restore_operand_prefix(root_prefix: &str, flag: u8, decoded: String) -> io::Result<String> {
    match flag {
        PATH_FLAG_RELATIVE => Ok(format!("{root_prefix}{decoded}")),
        PATH_FLAG_ABSOLUTE => Ok(decoded),
        _ => Err(io::Error::new(io::ErrorKind::InvalidData, "inventory path flag")),
    }
}

pub(super) fn normalized_root_prefix(operand: &Path) -> String {
    let text = wire_path(operand);
    if text.is_empty() || text == "." {
        String::new()
    } else if text.ends_with('/') {
        text
    } else {
        format!("{text}/")
    }
}

fn varint_u64_len(mut value: u64) -> usize {
    let mut len = 1usize;
    while value >= 0x80 {
        value >>= 7;
        len += 1;
    }
    len
}

/// Encodes one 256-word trigram bit-plane using the smallest lossless codec among
/// empty, delta-varint bit indices, 32-byte sparse word bitmap, and raw dense words.
pub(super) fn write_trigram_plane<W: Write>(writer: &mut W, words: &[u64; CONTENT_SIGNATURE_WORDS]) -> io::Result<()> {
    let mut non_zero_words = 0usize;
    let mut bit_count = 0usize;
    for &word in words {
        if word != 0 {
            non_zero_words += 1;
            bit_count += word.count_ones() as usize;
        }
    }
    if non_zero_words == 0 {
        return writer.write_all(&[PLANE_EMPTY]);
    }
    let dense_bytes = CONTENT_SIGNATURE_WORDS * std::mem::size_of::<u64>();
    let sparse_mask_bytes = CONTENT_SIGNATURE_WORDS / 8;
    let sparse_bytes = sparse_mask_bytes + non_zero_words * std::mem::size_of::<u64>();

    // Compute exact delta-varint size only when bit_count could beat sparse/dense.
    let bit_delta_bytes = if bit_count < dense_bytes {
        let mut bytes = varint_u64_len(bit_count as u64);
        let mut prev_bit = 0u64;
        for (word_idx, &word) in words.iter().enumerate() {
            let mut w = word;
            let base = (word_idx * 64) as u64;
            while w != 0 {
                let tz = w.trailing_zeros() as u64;
                let bit = base + tz;
                bytes += varint_u64_len(bit - prev_bit);
                prev_bit = bit + 1;
                w &= w - 1;
            }
        }
        bytes
    } else {
        usize::MAX
    };

    if bit_delta_bytes <= sparse_bytes && bit_delta_bytes < dense_bytes {
        writer.write_all(&[PLANE_BIT_DELTA])?;
        write_varint_usize(writer, bit_count)?;
        let mut prev_bit = 0u64;
        for (word_idx, &word) in words.iter().enumerate() {
            let mut w = word;
            let base = (word_idx * 64) as u64;
            while w != 0 {
                let tz = w.trailing_zeros() as u64;
                let bit = base + tz;
                write_varint_u64(writer, bit - prev_bit)?;
                prev_bit = bit + 1;
                w &= w - 1;
            }
        }
        return Ok(());
    }
    if sparse_bytes < dense_bytes {
        writer.write_all(&[PLANE_SPARSE_WORDS])?;
        let mut mask = [0u8; CONTENT_SIGNATURE_WORDS / 8];
        for (word_idx, &word) in words.iter().enumerate() {
            if word != 0 {
                mask[word_idx >> 3] |= 1u8 << (word_idx & 7);
            }
        }
        writer.write_all(&mask)?;
        for &word in words {
            if word != 0 {
                writer.write_all(&word.to_le_bytes())?;
            }
        }
        return Ok(());
    }
    writer.write_all(&[PLANE_DENSE_RAW])?;
    for &word in words {
        writer.write_all(&word.to_le_bytes())?;
    }
    Ok(())
}

pub(super) fn read_trigram_plane<R: Read>(reader: &mut R) -> io::Result<[u64; CONTENT_SIGNATURE_WORDS]> {
    let mut mode = [0u8; 1];
    reader.read_exact(&mut mode)?;
    let mut words = [0u64; CONTENT_SIGNATURE_WORDS];
    match mode[0] {
        PLANE_EMPTY => Ok(words),
        PLANE_BIT_DELTA => {
            let count = read_varint_usize(reader, CONTENT_SIGNATURE_BITS, "trigram bit count")?;
            let mut next_min = 0u64;
            for _ in 0..count {
                let delta = read_varint_u64(reader)?;
                let bit = next_min.checked_add(delta).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "trigram bit overflow"))?;
                if bit >= CONTENT_SIGNATURE_BITS as u64 {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, "trigram bit out of range"));
                }
                let idx = bit as usize;
                words[idx >> 6] |= 1u64 << (idx & 63);
                next_min = bit + 1;
            }
            Ok(words)
        }
        PLANE_SPARSE_WORDS => {
            let mut mask = [0u8; CONTENT_SIGNATURE_WORDS / 8];
            reader.read_exact(&mut mask)?;
            for (word_idx, slot) in words.iter_mut().enumerate() {
                if (mask[word_idx >> 3] & (1u8 << (word_idx & 7))) != 0 {
                    *slot = read_snapshot_u64(reader)?;
                }
            }
            Ok(words)
        }
        PLANE_DENSE_RAW => {
            for slot in &mut words {
                *slot = read_snapshot_u64(reader)?;
            }
            Ok(words)
        }
        _ => Err(io::Error::new(io::ErrorKind::InvalidData, "unknown trigram plane mode")),
    }
}

/// Losslessly writes `(bits, bits ^ folded_bits)` so shared lowercase/symbol trigrams cost 0 bits in
/// the second plane.
pub(super) fn write_trigram_pair<W: Write>(
    writer: &mut W,
    bits: &[u64; CONTENT_SIGNATURE_WORDS],
    folded_bits: &[u64; CONTENT_SIGNATURE_WORDS],
) -> io::Result<()> {
    write_trigram_plane(writer, bits)?;
    let mut diff = [0u64; CONTENT_SIGNATURE_WORDS];
    for i in 0..CONTENT_SIGNATURE_WORDS {
        diff[i] = bits[i] ^ folded_bits[i];
    }
    write_trigram_plane(writer, &diff)
}

pub(super) fn read_trigram_pair<R: Read>(reader: &mut R) -> io::Result<([u64; CONTENT_SIGNATURE_WORDS], [u64; CONTENT_SIGNATURE_WORDS])> {
    let bits = read_trigram_plane(reader)?;
    let diff = read_trigram_plane(reader)?;
    let mut folded_bits = [0u64; CONTENT_SIGNATURE_WORDS];
    for i in 0..CONTENT_SIGNATURE_WORDS {
        folded_bits[i] = bits[i] ^ diff[i];
    }
    Ok((bits, folded_bits))
}

/// Removes a damaged, truncated, or foreign cache file cleanly so the server rebuilds fresh state
/// on the next persist rather than failing or retrying a corrupt file forever.
pub(super) fn remove_damaged_cache_file(path: &Path) {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return;
    };
    if meta.file_type().is_file() || meta.file_type().is_symlink() {
        let _ = fs::remove_file(path);
    }
}

/// Writes an integrity-protected snapshot file atomically:
/// `[magic: 8][version: u32 LE][payload_len: u64 LE][payload][sha256_prefix: 16]`.
pub(super) fn write_verified_snapshot(path: &Path, magic: &[u8; 8], version: u32, payload: &[u8]) -> bool {
    let mut hasher = Sha256::new();
    hasher.update(magic);
    hasher.update(version.to_le_bytes());
    hasher.update((payload.len() as u64).to_le_bytes());
    hasher.update(payload);
    let digest = hasher.finalize();

    // Clear a stale symlink before atomic rename so rebuild never fails on foreign artifacts.
    if fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink()) {
        let _ = fs::remove_file(path);
    }
    replace_snapshot_file(path, |writer| {
        writer.write_all(magic)?;
        writer.write_all(&version.to_le_bytes())?;
        writer.write_all(&(payload.len() as u64).to_le_bytes())?;
        writer.write_all(payload)?;
        writer.write_all(&digest[..SNAPSHOT_DIGEST_BYTES])?;
        writer.flush()
    })
}

/// Reads and verifies an integrity-protected snapshot file. On any damage, truncation, foreign
/// magic/version, trailing bytes, unexpected file type, or checksum mismatch, removes the damaged
/// file safely and returns `None` so callers rebuild cleanly instead of failing.
pub(super) fn read_verified_snapshot(path: &Path, expected_magic: &[u8; 8], expected_version: u32, max_bytes: u64) -> Option<Vec<u8>> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return None,
        Err(_) => return None,
    };
    if !meta.file_type().is_file() || meta.len() > max_bytes {
        remove_damaged_cache_file(path);
        return None;
    }
    let Ok(file) = File::open(path) else {
        return None;
    };
    let mut raw = Vec::new();
    if file.take(max_bytes.saturating_add(1)).read_to_end(&mut raw).is_err() || raw.len() as u64 > max_bytes {
        remove_damaged_cache_file(path);
        return None;
    }
    const HEADER_BYTES: usize = 8 + 4 + 8;
    if raw.len() < HEADER_BYTES + SNAPSHOT_DIGEST_BYTES {
        remove_damaged_cache_file(path);
        return None;
    }
    let magic = &raw[..8];
    let version = u32::from_le_bytes([raw[8], raw[9], raw[10], raw[11]]);
    let payload_len = u64::from_le_bytes([raw[12], raw[13], raw[14], raw[15], raw[16], raw[17], raw[18], raw[19]]);
    if magic != expected_magic || version != expected_version {
        remove_damaged_cache_file(path);
        return None;
    }
    let Ok(payload_len) = usize::try_from(payload_len) else {
        remove_damaged_cache_file(path);
        return None;
    };
    let expected_total = HEADER_BYTES.saturating_add(payload_len).saturating_add(SNAPSHOT_DIGEST_BYTES);
    if raw.len() != expected_total {
        remove_damaged_cache_file(path);
        return None;
    }
    let body = &raw[..HEADER_BYTES + payload_len];
    let trailer = &raw[HEADER_BYTES + payload_len..];
    let digest = Sha256::digest(body);
    if &digest[..SNAPSHOT_DIGEST_BYTES] != trailer {
        remove_damaged_cache_file(path);
        return None;
    }
    Some(raw[HEADER_BYTES..HEADER_BYTES + payload_len].to_vec())
}
