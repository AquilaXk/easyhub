//! One face of a ttf, otf or ttc file: the names, the style a font manager files it under, the metrics, the variation
//! axes with their named instances, and glyph coverage.
//!
//! The style follows what Skia's FreeType scanner records for a typeface (the weight, width and slant `GlobalFonts`
//! lists): weight 400 (700 when the `head` table says bold) and the upright or italic slant of `head.macStyle`, then,
//! for a face with an OS/2 table, `usWeightClass`, `usWidthClass` and the oblique bit of `fsSelection`. The family is
//! the name FreeType reports: the WWS family, else the typographic family, else the legacy family.

use std::fmt;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::OnceLock;

use easyhub_fsio::ReadProof;
use skrifa::GlyphId;
use skrifa::Tag;
use skrifa::font::Blob;
use skrifa::font::Font;
use skrifa::font::Source;
use skrifa::raw::FontRef;
use skrifa::raw::TableProvider;
use skrifa::raw::model::glyph::outline::DrawMemory;
use skrifa::raw::model::glyph::outline::DrawOptions;
use skrifa::raw::model::glyph::outline::PathSink;
use skrifa::raw::tables::cmap::CmapSubtable;
use skrifa::raw::tables::cmap::PlatformId;
use skrifa::raw::tables::glyf::outline::PathContourStart;

/// A font could not be read, parsed or measured.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FontError {
    /// The file could not be read.
    Unreadable(String),
    /// The bytes are not a ttf, otf or ttc font (or the face index is outside the file).
    NotAFont(String),
    /// A `ctx.font` string the canvas refuses.
    InvalidFont(String),
    /// Text the canvas cannot take (an embedded NUL).
    InvalidText,
}

impl fmt::Display for FontError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable(why) | Self::NotAFont(why) => out.write_str(why),
            Self::InvalidFont(text) => write!(out, "[`{text}`] is not valid font style"),
            Self::InvalidText => out.write_str("Convert String to CString failed"),
        }
    }
}

/// The slant of a face or of a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slant {
    Upright,
    Italic,
    Oblique,
}

/// What a font manager matches on: the weight (1..=1000), the width (1..=9, 5 normal) and the slant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FontStyle {
    pub weight: u16,
    pub width: u8,
    pub slant: Slant,
}

impl FontStyle {
    pub const NORMAL: Self = Self { weight: 400, width: 5, slant: Slant::Upright };
}

/// A variation axis of the `fvar` table.
#[derive(Debug, Clone, PartialEq)]
pub struct Axis {
    /// The four-letter tag (`wght`).
    pub tag: String,
    pub min: f32,
    pub default: f32,
    pub max: f32,
    pub name: Option<String>,
    pub hidden: bool,
}

/// A named instance of the `fvar` table: a name and a position on every axis.
#[derive(Debug, Clone, PartialEq)]
pub struct NamedInstance {
    pub name: Option<String>,
    pub postscript_name: Option<String>,
    /// `(axis tag, coordinate)` in axis order.
    pub coordinates: Vec<(String, f32)>,
}

/// The vertical metrics FreeType reports, in font units (`descender` is negative).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VerticalMetrics {
    pub ascender: i16,
    pub descender: i16,
    pub line_gap: i16,
}

/// A parsed face: what was read from it, and its bytes (shared by the faces of a collection). A face found by a scan
/// keeps its path and no bytes; they are read the first time the face is used ([`Face::ensure_loaded`]), so a scan of
/// every font of the machine does not hold them all in memory.
pub struct Face {
    data: OnceLock<Arc<[u8]>>,
    font: OnceLock<Font>,
    path: Option<PathBuf>,
    index: u32,
    pub family: String,
    /// Name id 1, the family the face's own style names refer to.
    pub legacy_family: String,
    pub subfamily: String,
    pub full_name: String,
    pub postscript_name: String,
    pub style: FontStyle,
    pub units_per_em: u16,
    pub metrics: VerticalMetrics,
    pub glyph_count: u16,
    pub axes: Vec<Axis>,
    pub instances: Vec<NamedInstance>,
}

impl fmt::Debug for Face {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("Face")
            .field("family", &self.family)
            .field("style", &self.style)
            .field("index", &self.index)
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

fn be_u16(table: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*table.get(at)?, *table.get(at + 1)?]))
}

fn be_u32(table: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes([*table.get(at)?, *table.get(at + 1)?, *table.get(at + 2)?, *table.get(at + 3)?]))
}

fn be_i16(table: &[u8], at: usize) -> Option<i16> {
    be_u16(table, at).map(|value| value as i16)
}

fn raw_table<'a>(face: &FontRef<'a>, tag: &[u8; 4]) -> Option<&'a [u8]> {
    face.table_data(Tag::new(tag)).map(|data| data.as_bytes())
}

fn fonts_in_collection(data: &[u8]) -> Option<u32> {
    if data.get(0..4)? != b"ttcf" {
        return None;
    }
    be_u32(data, 8)
}

const TRUETYPE_MAGIC: u32 = 0x0001_0000;
const TRUE_MAGIC: u32 = 0x7472_7565;
const OPENTYPE_MAGIC: u32 = 0x4F54_544F;
const COLLECTION_MAGIC: u32 = 0x7474_6366;

fn read_magic(data: &[u8], at: usize) -> Result<u32, &'static str> {
    let bytes = data.get(at..at.checked_add(4).ok_or("unknown magic")?).ok_or("unknown magic")?;
    let magic = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    match magic {
        TRUETYPE_MAGIC | TRUE_MAGIC | OPENTYPE_MAGIC | COLLECTION_MAGIC => Ok(magic),
        _ => Err("unknown magic"),
    }
}

/// Checks the face directory and its mandatory tables with the same checks and messages the earlier parser used.
fn validate_sfnt(data: &[u8], index: u32) -> Result<(), &'static str> {
    let magic = read_magic(data, 0)?;
    let base;
    if magic == COLLECTION_MAGIC {
        let count = be_u32(data, 8).ok_or("malformed font")?;
        let offsets_start = 12usize;
        let offsets_len = usize::try_from(count).ok().and_then(|count| count.checked_mul(4)).ok_or("malformed font")?;
        let offsets_end = offsets_start.checked_add(offsets_len).ok_or("malformed font")?;
        if offsets_end > data.len() {
            return Err("malformed font");
        }
        let face_index = usize::try_from(index).map_err(|_| "face index is out of bounds")?;
        if face_index >= count as usize {
            return Err("face index is out of bounds");
        }
        let face_offset = be_u32(data, offsets_start + face_index * 4).ok_or("malformed font")?;
        let face_offset = usize::try_from(face_offset).map_err(|_| "malformed font")?;
        if face_offset < offsets_end {
            return Err("malformed font");
        }
        base = face_offset;
        let face_magic = read_magic(data, base)?;
        if face_magic == COLLECTION_MAGIC {
            return Err("unknown magic");
        }
    } else {
        if index != 0 {
            return Err("face index is out of bounds");
        }
        base = 0;
    }
    let num_tables = be_u16(data, base + 4).ok_or("malformed font")?;
    let records_start = base.checked_add(12).ok_or("malformed font")?;
    let records_len = usize::from(num_tables).checked_mul(16).ok_or("malformed font")?;
    let records_end = records_start.checked_add(records_len).ok_or("malformed font")?;
    if records_end > data.len() {
        return Err("malformed font");
    }
    let table = |tag: &[u8; 4]| -> Option<&[u8]> {
        for record in 0..usize::from(num_tables) {
            let at = records_start + record * 16;
            if data.get(at..at + 4) == Some(tag.as_slice()) {
                let offset = usize::try_from(be_u32(data, at + 8)?).ok()?;
                let length = usize::try_from(be_u32(data, at + 12)?).ok()?;
                let end = offset.checked_add(length)?;
                return data.get(offset..end);
            }
        }
        None
    };
    const NO_HEAD: &str = "the head table is missing or malformed";
    let head = table(b"head").ok_or(NO_HEAD)?;
    if head.len() < 54 {
        return Err(NO_HEAD);
    }
    if !(16..=16384).contains(&be_u16(head, 18).ok_or(NO_HEAD)?) {
        return Err(NO_HEAD);
    }
    if be_u16(head, 50).ok_or(NO_HEAD)? > 1 {
        return Err(NO_HEAD);
    }
    const NO_HHEA: &str = "the hhea table is missing or malformed";
    if table(b"hhea").ok_or(NO_HHEA)?.len() < 36 {
        return Err(NO_HHEA);
    }
    const NO_MAXP: &str = "the maxp table is missing or malformed";
    let maxp = table(b"maxp").ok_or(NO_MAXP)?;
    let version = be_u32(maxp, 0).ok_or(NO_MAXP)?;
    if version != 0x0000_5000 && version != 0x0001_0000 {
        return Err(NO_MAXP);
    }
    if be_u16(maxp, 4).ok_or(NO_MAXP)? == 0 {
        return Err(NO_MAXP);
    }
    Ok(())
}

/// The string of name `id`: Windows English, any Windows, Unicode (the records decodable as UTF-16BE).
fn best_name(face: &FontRef<'_>, id: u16) -> Option<String> {
    let data = raw_table(face, b"name")?;
    let version = be_u16(data, 0)?;
    let count = be_u16(data, 2)?;
    let storage_offset = usize::from(be_u16(data, 4)?);
    let mut at = 6usize;
    if version == 1 {
        let lang_tag_count = usize::from(be_u16(data, at)?);
        at = at.checked_add(2)?.checked_add(lang_tag_count.checked_mul(4)?)?;
    } else if version != 0 {
        return None;
    }
    let records = usize::from(count);
    let records_end = at.checked_add(records.checked_mul(12)?)?;
    if records_end > data.len() {
        return None;
    }
    let storage = data.get(storage_offset.max(records_end)..)?;
    let mut windows_english = None;
    let mut windows = None;
    let mut unicode = None;
    for record in 0..records {
        let at = at + record * 12;
        let platform = be_u16(data, at)?;
        if platform > 4 {
            break;
        }
        let encoding = be_u16(data, at + 2)?;
        let language = be_u16(data, at + 4)?;
        let name_id = be_u16(data, at + 6)?;
        let length = usize::from(be_u16(data, at + 8)?);
        let offset = usize::from(be_u16(data, at + 10)?);
        let Some(name) = storage.get(offset..offset.checked_add(length)?) else { break };
        if name_id != id {
            continue;
        }
        let is_unicode = platform == 0 || (platform == 3 && matches!(encoding, 0 | 1));
        if !is_unicode {
            continue;
        }
        let units: Vec<u16> = name.chunks_exact(2).map(|pair| u16::from_be_bytes([pair[0], pair[1]])).collect();
        let Ok(text) = String::from_utf16(&units) else { continue };
        match platform {
            3 if language == 0x409 => windows_english = windows_english.or(Some(text)),
            3 => windows = windows.or(Some(text)),
            0 => unicode = unicode.or(Some(text)),
            _ => {}
        }
    }
    windows_english.or(windows).or(unicode)
}

fn font_style(raw: &FontRef<'_>) -> FontStyle {
    let mac_style = raw_table(raw, b"head").and_then(|head| be_u16(head, 44)).unwrap_or(0);
    let mut weight = if mac_style & 1 != 0 { 700 } else { 400 };
    let mut width = 5;
    let mut slant = if mac_style & 2 != 0 { Slant::Italic } else { Slant::Upright };
    if let Some(os2) = raw_table(raw, b"OS/2")
        && be_u16(os2, 0) != Some(0xFFFF)
    {
        weight = be_u16(os2, 4).unwrap_or(weight);
        width = be_u16(os2, 6).unwrap_or(5);
        if be_u16(os2, 62).is_some_and(|selection| selection & (1 << 9) != 0) {
            slant = Slant::Oblique;
        }
    }
    FontStyle { weight: weight.min(1000), width: width.clamp(1, 9) as u8, slant }
}

fn os2_table<'a>(raw: &FontRef<'a>) -> Option<&'a [u8]> {
    let table = raw_table(raw, b"OS/2")?;
    let needed = match be_u16(table, 0)? {
        0 => 78,
        1 => 86,
        2..=4 => 96,
        5 => 100,
        _ => return None,
    };
    (table.len() >= needed).then_some(table)
}

fn uses_typographic_metrics(os2: &[u8]) -> bool {
    be_u16(os2, 0).is_some_and(|version| version >= 4) && be_u16(os2, 62).is_some_and(|selection| selection & (1 << 7) != 0)
}

fn hhea_fields(raw: &FontRef<'_>) -> (i16, i16, i16) {
    let table = raw_table(raw, b"hhea").unwrap_or(&[]);
    (be_i16(table, 4).unwrap_or(0), be_i16(table, 6).unwrap_or(0), be_i16(table, 8).unwrap_or(0))
}

fn ascender_of(raw: &FontRef<'_>) -> i16 {
    if let Some(os2) = os2_table(raw)
        && uses_typographic_metrics(os2)
    {
        return be_i16(os2, 68).unwrap_or(0);
    }
    let (ascender, _, _) = hhea_fields(raw);
    if ascender != 0 {
        return ascender;
    }
    let Some(os2) = os2_table(raw) else { return 0 };
    let typographic = be_i16(os2, 68).unwrap_or(0);
    if typographic != 0 {
        return typographic;
    }
    be_i16(os2, 74).unwrap_or(0)
}

fn descender_of(raw: &FontRef<'_>) -> i16 {
    if let Some(os2) = os2_table(raw)
        && uses_typographic_metrics(os2)
    {
        return be_i16(os2, 70).unwrap_or(0);
    }
    let (_, descender, _) = hhea_fields(raw);
    if descender != 0 {
        return descender;
    }
    let Some(os2) = os2_table(raw) else { return 0 };
    let typographic = be_i16(os2, 70).unwrap_or(0);
    if typographic != 0 {
        return typographic;
    }
    be_i16(os2, 76).unwrap_or(0).wrapping_neg()
}

fn line_gap_of(raw: &FontRef<'_>) -> i16 {
    if let Some(os2) = os2_table(raw)
        && uses_typographic_metrics(os2)
    {
        return be_i16(os2, 72).unwrap_or(0);
    }
    let (hhea_ascender, hhea_descender, mut value) = hhea_fields(raw);
    if (hhea_ascender == 0 || hhea_descender == 0)
        && let Some(os2) = os2_table(raw)
    {
        let typographic_ascender = be_i16(os2, 68).unwrap_or(0);
        let typographic_descender = be_i16(os2, 70).unwrap_or(0);
        value = if typographic_ascender != 0 || typographic_descender != 0 { be_i16(os2, 72).unwrap_or(0) } else { 0 };
    }
    value
}

/// FreeType's `ascender` and `descender`: the `hhea` pair, else the OS/2 typographic pair, else the Windows pair.
fn vertical_metrics(raw: &FontRef<'_>) -> VerticalMetrics {
    let metrics = VerticalMetrics { ascender: ascender_of(raw), descender: descender_of(raw), line_gap: line_gap_of(raw) };
    if metrics.ascender != 0 || metrics.descender != 0 {
        return metrics;
    }
    let Some(os2) = raw_table(raw, b"OS/2") else { return metrics };
    let typographic =
        VerticalMetrics { ascender: be_i16(os2, 68).unwrap_or(0), descender: be_i16(os2, 70).unwrap_or(0), line_gap: be_i16(os2, 72).unwrap_or(0) };
    if typographic.ascender != 0 || typographic.descender != 0 {
        return typographic;
    }
    let win_descent = be_u16(os2, 76).unwrap_or(0) as i16;
    VerticalMetrics { ascender: be_u16(os2, 74).unwrap_or(0) as i16, descender: win_descent.wrapping_neg(), line_gap: metrics.line_gap }
}

fn fixed_be(value: u32) -> f32 {
    (value as i32) as f32 / 65536.0
}

fn tag_string(bytes: [u8; 4]) -> String {
    bytes.into_iter().map(char::from).collect()
}

fn axes_of(raw: &FontRef<'_>) -> Vec<Axis> {
    let Some(fvar) = raw_table(raw, b"fvar") else { return Vec::new() };
    let (Some(version), Some(axes_offset), Some(count)) = (be_u32(fvar, 0), be_u16(fvar, 4), be_u16(fvar, 8)) else {
        return Vec::new();
    };
    if version != 0x0001_0000 || count == 0 {
        return Vec::new();
    }
    let offset = usize::from(axes_offset);
    let Some(end) = offset.checked_add(usize::from(count) * 20) else { return Vec::new() };
    if end > fvar.len() {
        return Vec::new();
    }
    (0..usize::from(count))
        .map(|index| {
            let at = offset + index * 20;
            let tag_bytes = [fvar[at], fvar[at + 1], fvar[at + 2], fvar[at + 3]];
            let default = fixed_be(be_u32(fvar, at + 8).unwrap_or(0));
            let min = fixed_be(be_u32(fvar, at + 4).unwrap_or(0)).min(default);
            let max = fixed_be(be_u32(fvar, at + 12).unwrap_or(0)).max(default);
            let flags = be_u16(fvar, at + 16).unwrap_or(0);
            let name_id = be_u16(fvar, at + 18).unwrap_or(0);
            Axis { tag: tag_string(tag_bytes), min, default, max, name: best_name(raw, name_id), hidden: (flags >> 3) & 1 == 1 }
        })
        .collect()
}

/// The named instances of the `fvar` table, which the face description keeps from its raw records.
fn instances_of(raw: &FontRef<'_>, axes: &[Axis]) -> Vec<NamedInstance> {
    let Some(fvar) = raw_table(raw, b"fvar") else { return Vec::new() };
    let (Some(axes_offset), Some(count), Some(axis_size), Some(instance_count), Some(instance_size)) =
        (be_u16(fvar, 4), be_u16(fvar, 8), be_u16(fvar, 10), be_u16(fvar, 12), be_u16(fvar, 14))
    else {
        return Vec::new();
    };
    let start = usize::from(axes_offset) + usize::from(count) * usize::from(axis_size);
    let has_postscript = usize::from(instance_size) >= 4 + usize::from(count) * 4 + 2;
    let mut out = Vec::new();
    for index in 0..usize::from(instance_count) {
        let at = start + index * usize::from(instance_size);
        let Some(name_id) = be_u16(fvar, at) else { break };
        let mut coordinates = Vec::with_capacity(axes.len());
        for (axis_index, axis) in axes.iter().enumerate() {
            let (Some(high), Some(low)) = (be_i16(fvar, at + 4 + axis_index * 4), be_u16(fvar, at + 6 + axis_index * 4)) else { break };
            coordinates.push((axis.tag.clone(), f32::from(high) + f32::from(low) / 65536.0));
        }
        let postscript = if has_postscript { be_u16(fvar, at + 4 + usize::from(count) * 4) } else { None };
        out.push(NamedInstance {
            name: best_name(raw, name_id),
            postscript_name: postscript.filter(|id| *id != 0xFFFF).and_then(|id| best_name(raw, id)),
            coordinates,
        });
    }
    out
}

/// A parsed face: the font tables and the shaping model of a loaded face.
pub struct Parsed<'a> {
    font: &'a Font,
    raw: FontRef<'a>,
}

impl Parsed<'_> {
    pub fn units_per_em(&self) -> u16 {
        self.font.units_per_em()
    }

    /// The glyph of `character`: the first Unicode cmap subtable that maps it, with glyph 0 treated as missing where the
    /// earlier parser did.
    pub fn glyph_index(&self, character: char) -> Option<u16> {
        let cmap = self.raw.cmap().ok()?;
        let data = cmap.offset_data();
        let codepoint = u32::from(character);
        for record in cmap.encoding_records() {
            let Ok(subtable) = record.subtable(data) else { continue };
            let is_unicode = match record.platform_id() {
                PlatformId::Unicode => true,
                PlatformId::Windows if record.encoding_id() == 1 => true,
                PlatformId::Windows if record.encoding_id() == 10 => {
                    matches!(subtable, CmapSubtable::Format12(_) | CmapSubtable::Format13(_))
                }
                _ => false,
            };
            if !is_unicode {
                continue;
            }
            let Some(gid) = subtable.map_codepoint(codepoint) else { continue };
            let gid = gid.to_u32();
            if matches!(subtable, CmapSubtable::Format0(_)) && gid == 0 {
                continue;
            }
            let Ok(gid) = u16::try_from(gid) else { continue };
            return Some(gid);
        }
        None
    }

    pub fn glyph_hor_advance(&self, glyph: u16) -> Option<u16> {
        self.raw.hmtx().ok()?.advance(GlyphId::new(u32::from(glyph)))
    }

    /// Draws the glyph at its default variation location into `sink`, in font units.
    pub fn outline(&self, glyph: u16, sink: &mut dyn PathSink) -> Option<()> {
        let outlines = self.font.outline_glyphs();
        let outline = outlines.get(GlyphId::new(u32::from(glyph)))?;
        let options = DrawOptions::new().with_contour_start(PathContourStart::ScanForward);
        outline.draw(&options, DrawMemory::Scratch, sink).ok()?;
        Some(())
    }
}

impl Face {
    /// What a face is described by, read from font bytes without keeping them.
    fn describe(data: &[u8], index: u32) -> Result<Self, FontError> {
        validate_sfnt(data, index).map_err(|error| FontError::NotAFont(format!("not a font: {error}")))?;
        let raw = FontRef::from_index(data, index).map_err(|_| FontError::NotAFont("not a font: malformed font".to_owned()))?;
        let legacy_family = best_name(&raw, 1).unwrap_or_default();
        let family = best_name(&raw, 21).or_else(|| best_name(&raw, 16)).unwrap_or_else(|| legacy_family.clone());
        let axes = axes_of(&raw);
        let instances = instances_of(&raw, &axes);
        let head = raw_table(&raw, b"head").unwrap_or(&[]);
        let maxp = raw_table(&raw, b"maxp").unwrap_or(&[]);
        Ok(Self {
            family,
            legacy_family,
            subfamily: best_name(&raw, 2).unwrap_or_default(),
            full_name: best_name(&raw, 4).unwrap_or_default(),
            postscript_name: best_name(&raw, 6).unwrap_or_default(),
            style: font_style(&raw),
            units_per_em: be_u16(head, 18).unwrap_or(1000),
            metrics: vertical_metrics(&raw),
            glyph_count: be_u16(maxp, 4).unwrap_or(0),
            axes,
            instances,
            index,
            path: None,
            data: OnceLock::new(),
            font: OnceLock::new(),
        })
    }

    /// The face `index` of font file bytes, which it keeps.
    pub fn new(data: Arc<[u8]>, index: u32) -> Result<Self, FontError> {
        let face = Self::describe(&data, index)?;
        let _ = face.data.set(data);
        Ok(face)
    }

    /// The first face at `path`, retaining the supplied snapshot rather than reopening the path.
    pub fn described(path: &Path, data: &[u8]) -> Result<Self, FontError> {
        let mut face = Self::new(Arc::from(data), 0)?;
        face.path = Some(path.to_path_buf());
        Ok(face)
    }

    /// Every face of font file bytes: one for a ttf or otf, one per member for a ttc.
    pub fn load_all(data: Vec<u8>) -> Result<Vec<Self>, FontError> {
        let data: Arc<[u8]> = Arc::from(data);
        let count = fonts_in_collection(&data).unwrap_or(1);
        (0..count).map(|index| Self::new(Arc::clone(&data), index)).collect()
    }

    /// Every face in a supplied file snapshot, sharing its immutable bytes and retaining its source path.
    pub fn load_all_at(path: &Path, data: Vec<u8>) -> Result<Vec<Self>, FontError> {
        let mut faces = Self::load_all(data)?;
        for face in &mut faces {
            face.path = Some(path.to_path_buf());
        }
        Ok(faces)
    }

    /// Every face of a file found by a scan: described from `data`, which is not kept. The path is retained so the bytes are
    /// read the first time a face is used ([`Face::ensure_loaded`]).
    pub fn scanned_at(path: &Path, data: &[u8]) -> Result<Vec<Self>, FontError> {
        let count = fonts_in_collection(data).unwrap_or(1);
        (0..count)
            .map(|index| {
                let mut face = Self::describe(data, index)?;
                face.path = Some(path.to_path_buf());
                Ok(face)
            })
            .collect()
    }

    /// The first face of the file at `path`.
    pub fn from_file<P: ReadProof>(proof: &P, path: &Path) -> Result<Self, FontError> {
        let bytes = easyhub_fsio::read(proof, path).map_err(|error| FontError::Unreadable(format!("{}: {error}", path.display())))?;
        let mut face = Self::new(Arc::from(bytes), 0)?;
        face.path = Some(path.to_path_buf());
        Ok(face)
    }

    /// The file the face was found in, when it came from one.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// The file bytes once loaded (shared with the other faces of a collection).
    pub fn bytes(&self) -> Option<&Arc<[u8]>> {
        self.data.get()
    }

    /// Reads the file when the face holds no bytes yet. A face with neither bytes nor a path cannot be loaded.
    pub fn ensure_loaded<P: ReadProof>(&self, proof: &P) -> Result<&Arc<[u8]>, FontError> {
        if let Some(data) = self.data.get() {
            return Ok(data);
        }
        let path = self.path.as_deref().ok_or_else(|| FontError::Unreadable("the face has no bytes and no file".to_owned()))?;
        let bytes = easyhub_fsio::read(proof, path).map_err(|error| FontError::Unreadable(format!("{}: {error}", path.display())))?;
        Ok(self.data.get_or_init(|| Arc::from(bytes)))
    }

    /// The face index in a collection (0 for a single font).
    pub fn index(&self) -> u32 {
        self.index
    }

    /// The font model of the loaded face, shared by shaping and measurement.
    pub(crate) fn font(&self) -> Option<&Font> {
        if let Some(font) = self.font.get() {
            return Some(font);
        }
        let data = self.data.get()?;
        let shared: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(SharedBytes(data.clone()));
        let font = Font::new(Source::Blob(Blob::Shared(shared)), self.index)?;
        Some(self.font.get_or_init(|| font))
    }

    /// The face for reading tables and glyphs, once its bytes are loaded.
    pub fn parsed(&self) -> Option<Parsed<'_>> {
        let data = self.data.get()?;
        let font = self.font()?;
        let raw = FontRef::from_index(data, self.index).ok()?;
        Some(Parsed { font, raw })
    }

    /// True when the cmap maps `character` to a glyph.
    pub fn has_glyph(&self, character: char) -> bool {
        self.parsed().is_some_and(|face| face.glyph_index(character).is_some())
    }

    /// True for a face with a `fvar` table.
    pub fn is_variable(&self) -> bool {
        !self.axes.is_empty()
    }
}

#[cfg(test)]
impl Face {
    /// A face with no font data and the given family: tests of the registry and of matching only.
    pub(crate) fn stub(family: &str) -> Self {
        Self {
            data: OnceLock::new(),
            font: OnceLock::new(),
            path: None,
            index: 0,
            family: family.to_owned(),
            legacy_family: family.to_owned(),
            subfamily: String::new(),
            full_name: String::new(),
            postscript_name: String::new(),
            style: FontStyle::NORMAL,
            units_per_em: 1000,
            metrics: VerticalMetrics { ascender: 800, descender: -200, line_gap: 0 },
            glyph_count: 1,
            axes: Vec::new(),
            instances: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A minimal sfnt: the tables a face needs (head, hhea, maxp) plus the ones under test.
    fn sfnt(tables: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
        let mut out = vec![0, 1, 0, 0];
        out.extend((tables.len() as u16).to_be_bytes());
        out.extend([0; 6]);
        let mut offset = 12 + 16 * tables.len();
        let mut body = Vec::new();
        for (tag, table) in tables {
            out.extend(tag.iter());
            out.extend([0; 4]);
            out.extend((offset as u32).to_be_bytes());
            out.extend((table.len() as u32).to_be_bytes());
            body.extend(table);
            while body.len() % 4 != 0 {
                body.push(0);
            }
            offset = 12 + 16 * tables.len() + body.len();
        }
        out.extend(body);
        out
    }

    fn head(mac_style: u16) -> Vec<u8> {
        let mut table = vec![0; 54];
        table[18..20].copy_from_slice(&1000u16.to_be_bytes());
        table[44..46].copy_from_slice(&mac_style.to_be_bytes());
        table
    }

    fn hhea(ascender: i16, descender: i16) -> Vec<u8> {
        let mut table = vec![0; 36];
        table[4..6].copy_from_slice(&ascender.to_be_bytes());
        table[6..8].copy_from_slice(&descender.to_be_bytes());
        table[34..36].copy_from_slice(&1u16.to_be_bytes());
        table
    }

    fn maxp() -> Vec<u8> {
        let mut table = vec![0, 0, 0x50, 0];
        table.extend(1u16.to_be_bytes());
        table
    }

    fn os2(weight: u16, width: u16, selection: u16) -> Vec<u8> {
        let mut table = vec![0; 78];
        table[4..6].copy_from_slice(&weight.to_be_bytes());
        table[6..8].copy_from_slice(&width.to_be_bytes());
        table[62..64].copy_from_slice(&selection.to_be_bytes());
        table[68..70].copy_from_slice(&800i16.to_be_bytes());
        table[70..72].copy_from_slice(&(-200i16).to_be_bytes());
        table[74..76].copy_from_slice(&900u16.to_be_bytes());
        table[76..78].copy_from_slice(&250u16.to_be_bytes());
        table
    }

    fn face(tables: Vec<(&[u8; 4], Vec<u8>)>) -> Face {
        Face::new(Arc::from(sfnt(&tables)), 0).expect("a face")
    }

    #[test]
    fn the_style_comes_from_the_os2_table_when_there_is_one() {
        let bold_italic = face(vec![(b"head", head(3)), (b"hhea", hhea(1, -1)), (b"maxp", maxp())]);
        assert_eq!(bold_italic.style, FontStyle { weight: 700, width: 5, slant: Slant::Italic });
        let with_os2 = face(vec![(b"OS/2", os2(300, 3, 1 << 9)), (b"head", head(0)), (b"hhea", hhea(1, -1)), (b"maxp", maxp())]);
        assert_eq!(with_os2.style, FontStyle { weight: 300, width: 3, slant: Slant::Oblique });
    }

    #[test]
    fn the_vertical_metrics_fall_back_from_hhea_to_the_os2_pairs() {
        let hhea_pair = face(vec![(b"OS/2", os2(400, 5, 0)), (b"head", head(0)), (b"hhea", hhea(700, -300)), (b"maxp", maxp())]);
        assert_eq!((hhea_pair.metrics.ascender, hhea_pair.metrics.descender), (700, -300));
        let typographic = face(vec![(b"OS/2", os2(400, 5, 0)), (b"head", head(0)), (b"hhea", hhea(0, 0)), (b"maxp", maxp())]);
        assert_eq!((typographic.metrics.ascender, typographic.metrics.descender), (800, -200));
    }

    #[test]
    fn bytes_that_are_not_a_font_are_refused() {
        assert!(matches!(Face::new(Arc::from(vec![1, 2, 3, 4]), 0), Err(FontError::NotAFont(_))));
    }

    #[test]
    fn the_canvas_error_texts_are_kept() {
        assert_eq!(FontError::InvalidFont("Arial".into()).to_string(), "[`Arial`] is not valid font style");
        assert_eq!(FontError::InvalidText.to_string(), "Convert String to CString failed");
    }
}

impl std::error::Error for FontError {}

struct SharedBytes(Arc<[u8]>);

impl AsRef<[u8]> for SharedBytes {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}
