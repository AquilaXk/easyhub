//! Strict fail-closed bounds, coded errors, and bounded decompression for untrusted
//! Hangul (`.hwpx` and `.hwp`) documents.

use std::io::Read;

use flate2::read::DeflateDecoder;

// WHY: caps total raw input file size for `.hwpx` and `.hwp` archives before parsing.
pub const MAX_ARCHIVE_BYTES: u64 = 64 * 1024 * 1024;
// WHY: caps ZIP entry count inside `.hwpx` against central-directory floods.
pub const MAX_ENTRY_COUNT: usize = 2_048;
// WHY: caps a single decompressed entry or OLE stream against deflate bombs.
pub const MAX_ENTRY_BYTES: u64 = 32 * 1024 * 1024;
// WHY: caps cumulative uncompressed bytes read across all entries in one document.
pub const MAX_TOTAL_UNCOMPRESSED_BYTES: u64 = 128 * 1024 * 1024;
// WHY: rejects zip bombs and zlib bombs whose expansion ratio exceeds 100x (above a small floor).
pub const MAX_DECOMPRESSION_RATIO: u64 = 100;
// WHY: small uncompressed floor below which high compression ratios are benign (e.g. tiny XML headers).
const RATIO_CHECK_MIN_UNCOMPRESSED_BYTES: u64 = 64 * 1024;
// WHY: caps total TLV records parsed from one `.hwp` document against hostile record floods.
pub const MAX_HWP_RECORD_COUNT: usize = 200_000;

/// Coded error returned by clean-room Hangul readers and editors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HangulError {
    /// Password-protected, DRM, or certificate-encrypted Hangul document (fail-closed).
    Encrypted(String),
    /// Archive size, entry count, decompression ratio, or XML depth limit exceeded (fail-closed).
    ArchiveLimitExceeded(String),
    /// Corrupt, truncated, or structurally invalid `.hwpx` / `.hwp` container.
    Malformed(String),
    /// Attempted to edit a read-only HWP distribution document.
    ReadOnlyDistribution(String),
    /// Underlying I/O failure.
    Io(String),
}

impl HangulError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Encrypted(_) => "HWP_ENCRYPTED",
            Self::ArchiveLimitExceeded(_) => "ARCHIVE_LIMIT_EXCEEDED",
            Self::Malformed(_) => "HWP_MALFORMED",
            Self::ReadOnlyDistribution(_) => "HWP_READ_ONLY_DISTRIBUTION",
            Self::Io(_) => "HWP_IO_ERROR",
        }
    }
}

impl std::fmt::Display for HangulError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Encrypted(m) | Self::ArchiveLimitExceeded(m) | Self::Malformed(m) | Self::ReadOnlyDistribution(m) | Self::Io(m) => {
                write!(f, "{}: {m}", self.code())
            }
        }
    }
}

impl std::error::Error for HangulError {}

/// Checks decompression ratio against [`MAX_DECOMPRESSION_RATIO`] once output passes the small floor.
pub fn check_decompression_ratio(compressed_len: u64, uncompressed_len: u64, label: &str) -> Result<(), HangulError> {
    if uncompressed_len <= RATIO_CHECK_MIN_UNCOMPRESSED_BYTES {
        return Ok(());
    }
    let effective_compressed = compressed_len.max(1);
    if uncompressed_len / effective_compressed > MAX_DECOMPRESSION_RATIO {
        return Err(HangulError::ArchiveLimitExceeded(format!("{label} exceeds maximum decompression ratio ({MAX_DECOMPRESSION_RATIO}x)")));
    }
    Ok(())
}

/// Inflates a raw RFC 1951 deflate stream (used by HWP 5.x compressed streams) with strict byte
/// and decompression ratio caps.
pub fn inflate_bounded_raw_deflate(compressed: &[u8], max_out_bytes: u64, label: &str) -> Result<Vec<u8>, HangulError> {
    let mut decoder = DeflateDecoder::new(compressed);
    let mut out = Vec::new();
    let mut chunk = [0u8; 8192];
    let limit = max_out_bytes.min(MAX_ENTRY_BYTES);
    loop {
        let n = decoder.read(&mut chunk).map_err(|err| HangulError::Malformed(format!("deflate error in {label}: {err}")))?;
        if n == 0 {
            break;
        }
        let next_len = (out.len() as u64).saturating_add(n as u64);
        if next_len > limit {
            return Err(HangulError::ArchiveLimitExceeded(format!("{label} decompressed output exceeds {limit} byte limit")));
        }
        check_decompression_ratio(compressed.len() as u64, next_len, label)?;
        out.extend_from_slice(&chunk[..n]);
    }
    Ok(out)
}
