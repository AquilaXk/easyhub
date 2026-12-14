//! Inline terminal image protocol detection and encoding (Kitty Graphics `_G` APC and iTerm2 `OSC 1337;File=`).
//!
//! All untrusted payloads, dimensions, cell counts, chunk counts, and filenames are validated against explicit
//! fail-closed bounds before any escape sequence is emitted.

use std::fmt;

use base64::Engine as _;

use crate::os::{Env, env_set, env_value, process_env};

// WHY: Kitty Graphics Protocol specifies 4096-byte base64 chunks (a multiple of 4 except the final chunk).
pub const KITTY_CHUNK_SIZE: usize = 4096;

// WHY: bounds encoded terminal writes to avoid multi-megabyte TTY stalls and memory spikes.
pub const MAX_INLINE_IMAGE_BYTES: usize = 4 * 1024 * 1024;

// WHY: fail-closed cap on Kitty APC chunks per image (exact ceiling for 4 MiB base64 in 4096B chunks).
pub const MAX_INLINE_IMAGE_CHUNKS: usize = 1366;

// WHY: bounds image pixel width and height against malformed headers or extreme scaling.
pub const MAX_INLINE_IMAGE_DIMENSION: u32 = 16_384;

// WHY: bounds terminal cell placement geometry to sane viewport dimensions.
pub const MAX_INLINE_IMAGE_CELLS: u16 = 512;

// WHY: bounds iTerm2 filename metadata and prevents oversized OSC headers.
pub const MAX_INLINE_IMAGE_NAME_BYTES: usize = 255;

const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

/// Terminal inline image protocol supported by the host terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InlineImageProtocol {
    /// Kitty Graphics Protocol (`ESC _ G ... ESC \`).
    Kitty,
    /// iTerm2 Inline Images Protocol (`ESC ] 1337 ; File=... BEL`).
    ITerm2,
}

/// Sniffed image container format from leading magic bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InlineImageFormat {
    Png,
    Jpeg,
    Gif,
    Webp,
}

/// Fail-closed validation errors for inline terminal image encoding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InlineImageError {
    EmptyData,
    PayloadTooLarge { bytes: usize, max: usize },
    TooManyChunks { chunks: usize, max: usize },
    InvalidCells { cols: Option<u16>, rows: Option<u16>, max: u16 },
    DimensionOutOfBounds { width: u32, height: u32, max: u32 },
    MalformedHeader,
    UnsupportedFormat,
    InvalidName,
}

impl fmt::Display for InlineImageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            InlineImageError::EmptyData => f.write_str("inline image payload is empty"),
            InlineImageError::PayloadTooLarge { bytes, max } => write!(f, "inline image payload is {bytes} bytes (max {max})"),
            InlineImageError::TooManyChunks { chunks, max } => write!(f, "inline image requires {chunks} chunks (max {max})"),
            InlineImageError::InvalidCells { cols, rows, max } => write!(f, "inline image cell placement {cols:?}x{rows:?} out of bounds (1..={max})"),
            InlineImageError::DimensionOutOfBounds { width, height, max } => {
                write!(f, "inline image dimensions {width}x{height} out of bounds (1..={max})")
            }
            InlineImageError::MalformedHeader => f.write_str("inline image header is truncated or malformed"),
            InlineImageError::UnsupportedFormat => f.write_str("inline image format is unsupported by this protocol"),
            InlineImageError::InvalidName => f.write_str("inline image filename is invalid"),
        }
    }
}

impl std::error::Error for InlineImageError {}

/// Placement and framing options for an inline terminal image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InlineImageOptions<'a> {
    /// Target width in terminal columns (`1..=MAX_INLINE_IMAGE_CELLS`).
    pub cols: Option<u16>,
    /// Target height in terminal rows (`1..=MAX_INLINE_IMAGE_CELLS`).
    pub rows: Option<u16>,
    /// Explicit pixel width (`1..=MAX_INLINE_IMAGE_DIMENSION`), verified alongside any sniffed header dimensions.
    pub width_px: Option<u32>,
    /// Explicit pixel height (`1..=MAX_INLINE_IMAGE_DIMENSION`), verified alongside any sniffed header dimensions.
    pub height_px: Option<u32>,
    /// Optional filename metadata (used by iTerm2 `name=`; rejected if it contains control chars or exceeds 255 bytes).
    pub name: Option<&'a str>,
    /// Whether to preserve aspect ratio (iTerm2 `preserveAspectRatio`).
    pub preserve_aspect_ratio: bool,
    /// Wrap escape sequences in tmux DCS passthrough (`ESC P tmux ; ... ESC \`).
    pub tmux_passthrough: bool,
}

impl Default for InlineImageOptions<'_> {
    fn default() -> Self {
        Self { cols: None, rows: None, width_px: None, height_px: None, name: None, preserve_aspect_ratio: true, tmux_passthrough: false }
    }
}

/// Wraps a terminal escape sequence in tmux DCS passthrough, doubling every ESC byte.
pub(crate) fn wrap_tmux_passthrough(sequence: &str) -> String {
    let mut out = String::with_capacity(sequence.len() + 16);
    out.push_str("\x1bPtmux;");
    for ch in sequence.chars() {
        if ch == '\x1b' {
            out.push('\x1b');
        }
        out.push(ch);
    }
    out.push_str("\x1b\\");
    out
}

/// Detects inline image protocol support from environment variables.
///
/// `EASYHUB_TUI_INLINE_IMAGES` overrides detection (`0`/`false`/`no`/`off` disables; `kitty` or `iterm2` selects the
/// protocol). VS Code and Apple Terminal are excluded because neither supports Kitty Graphics or iTerm2 inline images.
pub fn detect_inline_image_protocol_with(env: Env<'_>) -> Option<InlineImageProtocol> {
    if let Some(raw) = env_value(env, "EASYHUB_TUI_INLINE_IMAGES") {
        let normalized = raw.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}').to_ascii_lowercase();
        match normalized.as_str() {
            "0" | "false" | "no" | "off" => return None,
            "kitty" => return Some(InlineImageProtocol::Kitty),
            "iterm2" | "iterm" => return Some(InlineImageProtocol::ITerm2),
            _ => {}
        }
    }

    let term_program = env_value(env, "TERM_PROGRAM");
    if matches!(term_program.as_deref(), Some("vscode" | "Apple_Terminal")) {
        return None;
    }

    let term = env_value(env, "TERM");
    if env_set(env, "KITTY_WINDOW_ID")
        || env_set(env, "GHOSTTY_RESOURCES_DIR")
        || env_set(env, "WEZTERM_PANE")
        || env_set(env, "WEZTERM_EXECUTABLE")
        || term.as_deref().is_some_and(|t| t.contains("kitty") || t == "xterm-ghostty")
        || matches!(term_program.as_deref(), Some("kitty" | "ghostty" | "WezTerm"))
    {
        return Some(InlineImageProtocol::Kitty);
    }

    let lc_terminal = env_value(env, "LC_TERMINAL");
    if term_program.as_deref() == Some("iTerm.app")
        || env_set(env, "ITERM_SESSION_ID")
        || lc_terminal.as_deref().is_some_and(|v| v.eq_ignore_ascii_case("iTerm2"))
    {
        return Some(InlineImageProtocol::ITerm2);
    }

    None
}

/// [`detect_inline_image_protocol_with`] over the current process environment.
pub fn detect_inline_image_protocol() -> Option<InlineImageProtocol> {
    detect_inline_image_protocol_with(&process_env)
}

/// Identifies the image container format from its magic bytes.
pub fn sniff_image_format(data: &[u8]) -> Option<InlineImageFormat> {
    if data.len() >= 8 && &data[..8] == PNG_MAGIC {
        return Some(InlineImageFormat::Png);
    }
    if data.len() >= 3 && data[0] == 0xFF && data[1] == 0xD8 && data[2] == 0xFF {
        return Some(InlineImageFormat::Jpeg);
    }
    if data.len() >= 6 && (&data[..6] == b"GIF87a" || &data[..6] == b"GIF89a") {
        return Some(InlineImageFormat::Gif);
    }
    if data.len() >= 12 && &data[..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        return Some(InlineImageFormat::Webp);
    }
    None
}

/// Sniffs `(width, height)` pixel dimensions from PNG, GIF, JPEG, or WebP headers without allocating.
pub fn sniff_image_dimensions(data: &[u8]) -> Option<(u32, u32)> {
    match sniff_image_format(data)? {
        InlineImageFormat::Png => sniff_png_dimensions(data),
        InlineImageFormat::Gif => sniff_gif_dimensions(data),
        InlineImageFormat::Jpeg => sniff_jpeg_dimensions(data),
        InlineImageFormat::Webp => sniff_webp_dimensions(data),
    }
}

fn sniff_png_dimensions(data: &[u8]) -> Option<(u32, u32)> {
    // 8B signature + 4B length + 4B "IHDR" + 4B width + 4B height = 24 bytes.
    if data.len() < 24 || &data[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes([data[16], data[17], data[18], data[19]]);
    let height = u32::from_be_bytes([data[20], data[21], data[22], data[23]]);
    Some((width, height))
}

fn sniff_gif_dimensions(data: &[u8]) -> Option<(u32, u32)> {
    if data.len() < 10 {
        return None;
    }
    let width = u32::from(u16::from_le_bytes([data[6], data[7]]));
    let height = u32::from(u16::from_le_bytes([data[8], data[9]]));
    Some((width, height))
}

fn sniff_jpeg_dimensions(data: &[u8]) -> Option<(u32, u32)> {
    // WHY: bounds marker scan so malformed JPEGs cannot cause excessive looping.
    const MAX_JPEG_MARKERS: usize = 256;
    let mut i = 2usize;
    let mut markers = 0usize;
    while i + 1 < data.len() && markers < MAX_JPEG_MARKERS {
        markers += 1;
        if data[i] != 0xFF {
            return None;
        }
        while i < data.len() && data[i] == 0xFF {
            i += 1;
        }
        if i >= data.len() {
            return None;
        }
        let marker = data[i];
        i += 1;
        // Standalone markers with no payload length.
        if matches!(marker, 0xD0..=0xD9 | 0x01) {
            if marker == 0xD9 {
                return None;
            }
            continue;
        }
        if i + 1 >= data.len() {
            return None;
        }
        let seg_len = usize::from(u16::from_be_bytes([data[i], data[i + 1]]));
        if seg_len < 2 || i + seg_len > data.len() {
            return None;
        }
        // SOF0..SOF3, SOF5..SOF7, SOF9..SOF11, SOF13..SOF15 carry precision + height + width.
        let is_sof = matches!(marker, 0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF);
        if is_sof {
            if seg_len < 7 {
                return None;
            }
            let height = u32::from(u16::from_be_bytes([data[i + 3], data[i + 4]]));
            let width = u32::from(u16::from_be_bytes([data[i + 5], data[i + 6]]));
            return Some((width, height));
        }
        i += seg_len;
    }
    None
}

fn sniff_webp_dimensions(data: &[u8]) -> Option<(u32, u32)> {
    if data.len() < 25 {
        return None;
    }
    match &data[12..16] {
        b"VP8X" if data.len() >= 30 => {
            let width = 1 + (u32::from(data[24]) | (u32::from(data[25]) << 8) | (u32::from(data[26]) << 16));
            let height = 1 + (u32::from(data[27]) | (u32::from(data[28]) << 8) | (u32::from(data[29]) << 16));
            Some((width, height))
        }
        b"VP8L" if data[20] == 0x2F => {
            let bits = u32::from_le_bytes([data[21], data[22], data[23], data[24]]);
            let width = (bits & 0x3FFF) + 1;
            let height = ((bits >> 14) & 0x3FFF) + 1;
            Some((width, height))
        }
        b"VP8 " if data.len() >= 30 && (data[20] & 1) == 0 && data[23] == 0x9D && data[24] == 0x01 && data[25] == 0x2A => {
            let width = u32::from(u16::from_le_bytes([data[26], data[27]]) & 0x3FFF);
            let height = u32::from(u16::from_le_bytes([data[28], data[29]]) & 0x3FFF);
            Some((width, height))
        }
        _ => None,
    }
}

fn validate_common(data: &[u8], options: &InlineImageOptions<'_>) -> Result<InlineImageFormat, InlineImageError> {
    if data.is_empty() {
        return Err(InlineImageError::EmptyData);
    }
    if data.len() > MAX_INLINE_IMAGE_BYTES {
        return Err(InlineImageError::PayloadTooLarge { bytes: data.len(), max: MAX_INLINE_IMAGE_BYTES });
    }
    if options.cols.is_some_and(|c| c == 0 || c > MAX_INLINE_IMAGE_CELLS) || options.rows.is_some_and(|r| r == 0 || r > MAX_INLINE_IMAGE_CELLS) {
        return Err(InlineImageError::InvalidCells { cols: options.cols, rows: options.rows, max: MAX_INLINE_IMAGE_CELLS });
    }
    if let Some(name) = options.name {
        validate_name(name)?;
    }
    let format = sniff_image_format(data).ok_or(InlineImageError::UnsupportedFormat)?;

    if let (Some(w), Some(h)) = (options.width_px, options.height_px)
        && (w == 0 || h == 0 || w > MAX_INLINE_IMAGE_DIMENSION || h > MAX_INLINE_IMAGE_DIMENSION)
    {
        return Err(InlineImageError::DimensionOutOfBounds { width: w, height: h, max: MAX_INLINE_IMAGE_DIMENSION });
    }
    if let Some(w) = options.width_px
        && (w == 0 || w > MAX_INLINE_IMAGE_DIMENSION)
    {
        return Err(InlineImageError::DimensionOutOfBounds { width: w, height: options.height_px.unwrap_or(1), max: MAX_INLINE_IMAGE_DIMENSION });
    }
    if let Some(h) = options.height_px
        && (h == 0 || h > MAX_INLINE_IMAGE_DIMENSION)
    {
        return Err(InlineImageError::DimensionOutOfBounds { width: options.width_px.unwrap_or(1), height: h, max: MAX_INLINE_IMAGE_DIMENSION });
    }
    // Fail closed if the container header is truncated or malformed so dimension limits cannot be bypassed.
    let (w, h) = sniff_image_dimensions(data).ok_or(InlineImageError::MalformedHeader)?;
    if w == 0 || h == 0 || w > MAX_INLINE_IMAGE_DIMENSION || h > MAX_INLINE_IMAGE_DIMENSION {
        return Err(InlineImageError::DimensionOutOfBounds { width: w, height: h, max: MAX_INLINE_IMAGE_DIMENSION });
    }
    Ok(format)
}

fn validate_name(name: &str) -> Result<(), InlineImageError> {
    if name.is_empty() || name.len() > MAX_INLINE_IMAGE_NAME_BYTES {
        return Err(InlineImageError::InvalidName);
    }
    if name.chars().any(|c| c.is_control() || c == ';') {
        return Err(InlineImageError::InvalidName);
    }
    Ok(())
}

fn encode_kitty_image_bounded(data: &[u8], options: &InlineImageOptions<'_>, max_chunks: usize) -> Result<String, InlineImageError> {
    let format = validate_common(data, options)?;
    if format != InlineImageFormat::Png {
        return Err(InlineImageError::UnsupportedFormat);
    }

    let b64 = base64::engine::general_purpose::STANDARD.encode(data);
    let total_chunks = b64.len().div_ceil(KITTY_CHUNK_SIZE);
    if total_chunks > max_chunks {
        return Err(InlineImageError::TooManyChunks { chunks: total_chunks, max: max_chunks });
    }

    let mut header = String::from("a=T,f=100,q=2");
    if let Some(cols) = options.cols {
        header.push_str(&format!(",c={cols}"));
    }
    if let Some(rows) = options.rows {
        header.push_str(&format!(",r={rows}"));
    }

    let mut out = String::with_capacity(b64.len() + total_chunks * 32);
    for (idx, chunk) in b64.as_bytes().chunks(KITTY_CHUNK_SIZE).enumerate() {
        let more = u8::from(idx + 1 < total_chunks);
        let chunk_str = std::str::from_utf8(chunk).expect("base64 output is valid ASCII");
        let seq = if idx == 0 { format!("\x1b_G{header},m={more};{chunk_str}\x1b\\") } else { format!("\x1b_Gm={more};{chunk_str}\x1b\\") };
        if options.tmux_passthrough {
            out.push_str(&wrap_tmux_passthrough(&seq));
        } else {
            out.push_str(&seq);
        }
    }
    Ok(out)
}

/// Encodes a PNG payload using the Kitty Graphics Protocol (`ESC _ G ... ESC \`), split into 4096-byte base64 chunks.
///
/// Non-PNG payloads are rejected fail-closed (`f=100` in Kitty Graphics accepts PNG only).
pub fn encode_kitty_image(data: &[u8], options: &InlineImageOptions<'_>) -> Result<String, InlineImageError> {
    encode_kitty_image_bounded(data, options, MAX_INLINE_IMAGE_CHUNKS)
}

/// Encodes an image payload using the iTerm2 Inline Images Protocol (`ESC ] 1337 ; File=... BEL`).
pub fn encode_iterm2_image(data: &[u8], options: &InlineImageOptions<'_>) -> Result<String, InlineImageError> {
    let _format = validate_common(data, options)?;
    let mut params = format!("inline=1;size={}", data.len());
    if let Some(name) = options.name {
        let b64_name = base64::engine::general_purpose::STANDARD.encode(name.as_bytes());
        params.push_str(&format!(";name={b64_name}"));
    }
    if let Some(cols) = options.cols {
        params.push_str(&format!(";width={cols}"));
    } else if let Some(width_px) = options.width_px {
        params.push_str(&format!(";width={width_px}px"));
    }
    if let Some(rows) = options.rows {
        params.push_str(&format!(";height={rows}"));
    } else if let Some(height_px) = options.height_px {
        params.push_str(&format!(";height={height_px}px"));
    }
    if !options.preserve_aspect_ratio {
        params.push_str(";preserveAspectRatio=0");
    }

    let b64 = base64::engine::general_purpose::STANDARD.encode(data);
    let seq = format!("\x1b]1337;File={params}:{b64}\x07");
    Ok(if options.tmux_passthrough { wrap_tmux_passthrough(&seq) } else { seq })
}

/// Encodes an inline image for the selected [`InlineImageProtocol`].
pub fn encode_inline_image(protocol: InlineImageProtocol, data: &[u8], options: &InlineImageOptions<'_>) -> Result<String, InlineImageError> {
    match protocol {
        InlineImageProtocol::Kitty => encode_kitty_image(data, options),
        InlineImageProtocol::ITerm2 => encode_iterm2_image(data, options),
    }
}

/// Kitty Graphics command that deletes all visible images without sending a terminal reply (`q=2`).
pub fn kitty_delete_all_sequence(tmux_passthrough: bool) -> String {
    let seq = "\x1b_Ga=d,d=A,q=2\x1b\\";
    if tmux_passthrough { wrap_tmux_passthrough(seq) } else { seq.to_owned() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env_of(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |name| pairs.iter().find(|(k, _)| *k == name).map(|(_, v)| (*v).to_owned())
    }

    fn fake_png(width: u32, height: u32, extra_bytes: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(24 + extra_bytes);
        out.extend_from_slice(PNG_MAGIC);
        out.extend_from_slice(&13u32.to_be_bytes());
        out.extend_from_slice(b"IHDR");
        out.extend_from_slice(&width.to_be_bytes());
        out.extend_from_slice(&height.to_be_bytes());
        out.resize(24 + extra_bytes, 0xAB);
        out
    }

    fn fake_gif(width: u16, height: u16) -> Vec<u8> {
        let mut out = Vec::from(*b"GIF89a");
        out.extend_from_slice(&width.to_le_bytes());
        out.extend_from_slice(&height.to_le_bytes());
        out
    }

    #[test]
    fn protocol_detection_covers_known_terminals_exclusions_and_overrides() {
        assert_eq!(detect_inline_image_protocol_with(&env_of(&[])), None);
        assert_eq!(detect_inline_image_protocol_with(&env_of(&[("TERM", "xterm-256color")])), None);
        assert_eq!(detect_inline_image_protocol_with(&env_of(&[("KITTY_WINDOW_ID", "1")])), Some(InlineImageProtocol::Kitty));
        assert_eq!(detect_inline_image_protocol_with(&env_of(&[("TERM", "xterm-kitty")])), Some(InlineImageProtocol::Kitty));
        assert_eq!(detect_inline_image_protocol_with(&env_of(&[("TERM", "xterm-ghostty")])), Some(InlineImageProtocol::Kitty));
        assert_eq!(detect_inline_image_protocol_with(&env_of(&[("TERM_PROGRAM", "ghostty")])), Some(InlineImageProtocol::Kitty));
        assert_eq!(detect_inline_image_protocol_with(&env_of(&[("TERM_PROGRAM", "WezTerm")])), Some(InlineImageProtocol::Kitty));
        assert_eq!(
            detect_inline_image_protocol_with(&env_of(&[("TERM", "tmux-256color"), ("TERM_PROGRAM", "tmux"), ("GHOSTTY_RESOURCES_DIR", "/app")])),
            Some(InlineImageProtocol::Kitty)
        );
        assert_eq!(
            detect_inline_image_protocol_with(&env_of(&[("TERM", "tmux-256color"), ("TERM_PROGRAM", "tmux"), ("WEZTERM_PANE", "1")])),
            Some(InlineImageProtocol::Kitty)
        );
        assert_eq!(detect_inline_image_protocol_with(&env_of(&[("TERM_PROGRAM", "iTerm.app")])), Some(InlineImageProtocol::ITerm2));
        assert_eq!(detect_inline_image_protocol_with(&env_of(&[("ITERM_SESSION_ID", "w0t0p0")])), Some(InlineImageProtocol::ITerm2));
        assert_eq!(detect_inline_image_protocol_with(&env_of(&[("LC_TERMINAL", "iTerm2")])), Some(InlineImageProtocol::ITerm2));
        assert_eq!(detect_inline_image_protocol_with(&env_of(&[("TERM_PROGRAM", "vscode"), ("KITTY_WINDOW_ID", "1")])), None);
        assert_eq!(detect_inline_image_protocol_with(&env_of(&[("TERM_PROGRAM", "Apple_Terminal"), ("ITERM_SESSION_ID", "x")])), None);
        assert_eq!(detect_inline_image_protocol_with(&env_of(&[("EASYHUB_TUI_INLINE_IMAGES", "off"), ("KITTY_WINDOW_ID", "1")])), None);
        assert_eq!(
            detect_inline_image_protocol_with(&env_of(&[("EASYHUB_TUI_INLINE_IMAGES", "iterm2"), ("KITTY_WINDOW_ID", "1")])),
            Some(InlineImageProtocol::ITerm2)
        );
        assert_eq!(
            detect_inline_image_protocol_with(&env_of(&[("EASYHUB_TUI_INLINE_IMAGES", "kitty"), ("TERM_PROGRAM", "vscode")])),
            Some(InlineImageProtocol::Kitty)
        );
    }

    #[test]
    fn kitty_encoder_splits_payload_into_4096_byte_chunks() {
        // 3072 raw bytes == 4096 base64 bytes -> 1 chunk.
        let one_chunk_png = fake_png(32, 32, 3072 - 24);
        let single = encode_kitty_image(&one_chunk_png, &InlineImageOptions { cols: Some(20), rows: Some(10), ..Default::default() }).unwrap();
        assert_eq!(single.matches("\x1b_G").count(), 1);
        assert!(single.starts_with("\x1b_Ga=T,f=100,q=2,c=20,r=10,m=0;"));
        assert!(single.ends_with("\x1b\\"));

        // 7000 raw bytes -> 9336 base64 bytes -> 3 chunks (4096 + 4096 + 1144).
        let multi_png = fake_png(64, 64, 7000 - 24);
        let multi = encode_kitty_image(&multi_png, &InlineImageOptions::default()).unwrap();
        let chunks: Vec<&str> = multi.split("\x1b\\").filter(|part| !part.is_empty()).collect();
        assert_eq!(chunks.len(), 3);
        assert!(chunks[0].starts_with("\x1b_Ga=T,f=100,q=2,m=1;"));
        assert_eq!(chunks[0].split_once(';').unwrap().1.len(), KITTY_CHUNK_SIZE);
        assert!(chunks[1].starts_with("\x1b_Gm=1;"));
        assert_eq!(chunks[1].split_once(';').unwrap().1.len(), KITTY_CHUNK_SIZE);
        assert!(chunks[2].starts_with("\x1b_Gm=0;"));
        assert!(chunks[2].split_once(';').unwrap().1.len() < KITTY_CHUNK_SIZE);
    }

    #[test]
    fn kitty_encoder_wraps_each_chunk_for_tmux_passthrough() {
        let multi_png = fake_png(16, 16, 4000);
        let encoded = encode_kitty_image(&multi_png, &InlineImageOptions { tmux_passthrough: true, ..Default::default() }).unwrap();
        assert_eq!(encoded.matches("\x1bPtmux;\x1b\x1b_G").count(), 2);
        assert_eq!(encoded.matches("\x1b\x1b\\\x1b\\").count(), 2);
        assert_eq!(kitty_delete_all_sequence(false), "\x1b_Ga=d,d=A,q=2\x1b\\");
        assert_eq!(kitty_delete_all_sequence(true), "\x1bPtmux;\x1b\x1b_Ga=d,d=A,q=2\x1b\x1b\\\x1b\\");
    }

    #[test]
    fn iterm2_encoder_emits_osc_1337_with_metadata_and_tmux_passthrough() {
        let gif = fake_gif(120, 80);
        let opts = InlineImageOptions {
            cols: Some(40),
            rows: Some(12),
            name: Some("chart.gif"),
            preserve_aspect_ratio: false,
            tmux_passthrough: false,
            ..Default::default()
        };
        let seq = encode_iterm2_image(&gif, &opts).unwrap();
        assert!(seq.starts_with("\x1b]1337;File=inline=1;size=10;name=Y2hhcnQuZ2lm;width=40;height=12;preserveAspectRatio=0:"));
        assert!(seq.ends_with('\x07'));

        let tmux_seq = encode_iterm2_image(&gif, &InlineImageOptions { tmux_passthrough: true, ..opts }).unwrap();
        assert!(tmux_seq.starts_with("\x1bPtmux;\x1b\x1b]1337;File="));
        assert!(tmux_seq.ends_with("\x07\x1b\\"));

        // Explicit pixel dimensions are emitted as `Npx` when cell dimensions are omitted.
        let px_seq = encode_iterm2_image(&gif, &InlineImageOptions { width_px: Some(120), height_px: Some(80), ..Default::default() }).unwrap();
        assert!(px_seq.contains(";width=120px;height=80px:"), "{px_seq}");
    }

    #[test]
    fn encoders_fail_closed_on_malicious_and_out_of_bounds_inputs() {
        let valid_png = fake_png(10, 10, 0);
        assert_eq!(encode_kitty_image(&[], &InlineImageOptions::default()), Err(InlineImageError::EmptyData));
        assert_eq!(encode_iterm2_image(&[], &InlineImageOptions::default()), Err(InlineImageError::EmptyData));

        // Truncated PNG/GIF/WebP headers fail closed instead of bypassing dimension bounds.
        assert_eq!(encode_kitty_image(b"\x89PNG\r\n\x1a\n\x00\x00\x00\x00", &InlineImageOptions::default()), Err(InlineImageError::MalformedHeader));
        assert_eq!(encode_iterm2_image(b"GIF89a", &InlineImageOptions::default()), Err(InlineImageError::MalformedHeader));

        // Valid 25-byte VP8L WebP header is sniffed and accepted.
        let mut vp8l = Vec::from(*b"RIFF\x11\x00\x00\x00WEBPVP8L\x05\x00\x00\x00\x2f");
        // width=16 (15), height=8 (7) -> bits = 15 | (7 << 14).
        let bits: u32 = 15 | (7 << 14);
        vp8l.extend_from_slice(&bits.to_le_bytes());
        assert_eq!(vp8l.len(), 25);
        assert_eq!(sniff_image_dimensions(&vp8l), Some((16, 8)));
        assert!(encode_iterm2_image(&vp8l, &InlineImageOptions::default()).is_ok());

        // Chunk limit fails closed.
        let multi_png = fake_png(16, 16, 4000);
        assert_eq!(encode_kitty_image_bounded(&multi_png, &InlineImageOptions::default(), 1), Err(InlineImageError::TooManyChunks { chunks: 2, max: 1 }));

        let oversized = fake_png(10, 10, MAX_INLINE_IMAGE_BYTES - 24 + 1);
        assert_eq!(
            encode_kitty_image(&oversized, &InlineImageOptions::default()),
            Err(InlineImageError::PayloadTooLarge { bytes: MAX_INLINE_IMAGE_BYTES + 1, max: MAX_INLINE_IMAGE_BYTES })
        );

        // Non-PNG fails closed for Kitty; unknown bytes fail closed for both.
        let gif = fake_gif(10, 10);
        assert_eq!(encode_kitty_image(&gif, &InlineImageOptions::default()), Err(InlineImageError::UnsupportedFormat));
        assert_eq!(encode_iterm2_image(b"not an image", &InlineImageOptions::default()), Err(InlineImageError::UnsupportedFormat));

        // Zero or oversized cells fail closed.
        assert!(matches!(
            encode_kitty_image(&valid_png, &InlineImageOptions { cols: Some(0), ..Default::default() }),
            Err(InlineImageError::InvalidCells { .. })
        ));
        assert!(matches!(
            encode_kitty_image(&valid_png, &InlineImageOptions { rows: Some(MAX_INLINE_IMAGE_CELLS + 1), ..Default::default() }),
            Err(InlineImageError::InvalidCells { .. })
        ));

        // Zero or oversized header dimensions fail closed even without explicit width_px/height_px.
        let zero_dim_png = fake_png(0, 10, 0);
        assert!(matches!(encode_kitty_image(&zero_dim_png, &InlineImageOptions::default()), Err(InlineImageError::DimensionOutOfBounds { .. })));
        let huge_dim_png = fake_png(MAX_INLINE_IMAGE_DIMENSION + 1, 10, 0);
        assert!(matches!(encode_iterm2_image(&huge_dim_png, &InlineImageOptions::default()), Err(InlineImageError::DimensionOutOfBounds { .. })));

        // Control chars, semicolons, empty or overlong iTerm2 filenames fail closed.
        for bad_name in ["", "a\x1b]0;evil", "a;inline=0", "a\nb"] {
            assert_eq!(
                encode_iterm2_image(&valid_png, &InlineImageOptions { name: Some(bad_name), ..Default::default() }),
                Err(InlineImageError::InvalidName),
                "bad name: {bad_name:?}"
            );
        }
        let long_name = "a".repeat(MAX_INLINE_IMAGE_NAME_BYTES + 1);
        assert_eq!(encode_iterm2_image(&valid_png, &InlineImageOptions { name: Some(&long_name), ..Default::default() }), Err(InlineImageError::InvalidName));
    }
}
