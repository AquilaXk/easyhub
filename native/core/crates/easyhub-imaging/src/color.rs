//! Colour management: libvips converts an image that carries an ICC profile to sRGB before it does anything else
//! (perceptual intent, 8 bit), and an image with CMYK inks to RGB through its profile. moxcms does the same here.
//!
//! A profile that cannot be read, or that does not describe the colour space of the pixels, leaves the pixels as they
//! are: libvips catches the failed transform and goes on with the untouched image.

use std::sync::Arc;

use moxcms::ColorProfile;
use moxcms::DataColorSpace;
use moxcms::Layout;
use moxcms::Transform8BitExecutor;
use moxcms::TransformOptions;

/// Pixels converted per call, so the working copy of a very large image stays small (a multiple of 3 and of 4).
const CHUNK_PIXELS: usize = 1 << 16;

/// Converts 8-bit RGB (3 bytes a pixel) or RGBA (4 bytes, alpha kept) pixels from the colour space of `icc` to sRGB,
/// in place. Anything but an RGB-space profile is left alone.
pub fn rgb_to_srgb(data: &mut [u8], has_alpha: bool, icc: &[u8]) {
    let Some(transform) = to_srgb(has_alpha, icc) else { return };
    let stride = if has_alpha { 4 } else { 3 };
    let chunk_bytes = CHUNK_PIXELS * stride;
    let mut source = Vec::with_capacity(data.len().min(chunk_bytes));
    for chunk in data.chunks_mut(chunk_bytes) {
        source.clear();
        source.extend_from_slice(chunk);
        if moxcms::TransformExecutor::transform(transform.as_ref(), &source, chunk).is_err() {
            // A failed transform is skipped like libvips skips it: the chunk keeps its colours (a transform that
            // wrote a part leaves the part, which is no worse than the profile's own range).
            chunk.copy_from_slice(&source);
        }
    }
}

/// The transform from an RGB-space `icc` to sRGB; `None` when the profile cannot be read, is not RGB, or yields no transform.
fn to_srgb(has_alpha: bool, icc: &[u8]) -> Option<Arc<Transform8BitExecutor>> {
    let profile = ColorProfile::new_from_slice(icc).ok()?;
    if profile.color_space != DataColorSpace::Rgb {
        return None;
    }
    let layout = if has_alpha { Layout::Rgba } else { Layout::Rgb };
    profile.create_transform_8bit(layout, &ColorProfile::new_srgb(), layout, TransformOptions::default()).ok()
}

/// [`rgb_to_srgb`] for a decoder that has no libvips behaviour to match (the OS HEIC codec): a profile that cannot be read, that
/// is not RGB, or whose transform fails on any pixel is an error, and the pixels are then not to be used.
#[cfg(any(windows, test))]
pub fn rgb_to_srgb_exactly(data: &mut [u8], has_alpha: bool, icc: &[u8]) -> Result<(), ProfileUnusable> {
    let transform = to_srgb(has_alpha, icc).ok_or(ProfileUnusable)?;
    let stride = if has_alpha { 4 } else { 3 };
    let chunk_bytes = CHUNK_PIXELS * stride;
    let mut source = Vec::with_capacity(data.len().min(chunk_bytes));
    for chunk in data.chunks_mut(chunk_bytes) {
        source.clear();
        source.extend_from_slice(chunk);
        moxcms::TransformExecutor::transform(transform.as_ref(), &source, chunk).map_err(|_| ProfileUnusable)?;
    }
    Ok(())
}

/// An embedded colour profile that cannot take the pixels to sRGB.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg(any(windows, test))]
pub struct ProfileUnusable;

/// The CMYK-to-sRGB transform of a CMYK profile.
pub(crate) struct CmykConverter {
    transform: Arc<Transform8BitExecutor>,
    /// What black point compensation does to one sRGB channel value (see [`black_point_curve`]).
    compensation: [u8; 256],
}

impl CmykConverter {
    /// `None` when `icc` is not a readable CMYK profile.
    pub(crate) fn new(icc: &[u8]) -> Option<Self> {
        let profile = ColorProfile::new_from_slice(icc).ok()?;
        if profile.color_space != DataColorSpace::Cmyk {
            return None;
        }
        // Eight-bit CMYK shares the layout of eight-bit RGBA.
        let transform = profile.create_transform_8bit(Layout::Rgba, &ColorProfile::new_srgb(), Layout::Rgb, TransformOptions::default()).ok()?;
        let compensation = black_point_curve(black_luminance(&profile).unwrap_or(0.0));
        Some(Self { transform, compensation })
    }

    /// `cmyk` is 4 bytes a pixel; an Adobe file stores the inks inverted (255 is no ink), which `inverted` undoes as
    /// libvips does. The answer is 3 bytes a pixel.
    pub(crate) fn convert(&self, cmyk: &[u8], inverted: bool) -> Option<Vec<u8>> {
        let mut rgb = vec![0u8; cmyk.len() / 4 * 3];
        let chunk_in = CHUNK_PIXELS * 4;
        let chunk_out = CHUNK_PIXELS * 3;
        let mut scratch = if inverted { Vec::with_capacity(cmyk.len().min(chunk_in)) } else { Vec::new() };
        for (source, target) in cmyk.chunks(chunk_in).zip(rgb.chunks_mut(chunk_out)) {
            let inks = if inverted {
                scratch.resize(source.len(), 0);
                for (dst, &ink) in scratch.iter_mut().zip(source) {
                    *dst = 255 - ink;
                }
                scratch.as_slice()
            } else {
                source
            };
            moxcms::TransformExecutor::transform(self.transform.as_ref(), inks, target).ok()?;
            for value in target.iter_mut() {
                *value = self.compensation[usize::from(*value)];
            }
        }
        Some(rgb)
    }
}

/// The luminance (Y, white being 1) of the darkest colorant of a CMYK profile: every ink at its full strength, read
/// through the profile and kept neutral and no lighter than L* 50, as lcms2 detects a black point.
fn black_luminance(profile: &ColorProfile) -> Option<f64> {
    // ProPhoto RGB is a D50 space with a plain 1.8 power curve, so its linear luminance is a fixed mix of the three.
    let transform = profile.create_transform_f32(Layout::Rgba, &ColorProfile::new_pro_photo_rgb(), Layout::Rgb, TransformOptions::default()).ok()?;
    let mut black = [0f32; 3];
    moxcms::TransformExecutor::transform(transform.as_ref(), &[1.0, 1.0, 1.0, 1.0], &mut black).ok()?;
    let linear = |value: f32| f64::from(value).max(0.0).powf(1.8);
    let luminance = 0.288_040_2 * linear(black[0]) + 0.711_874_1 * linear(black[1]) + 0.000_085_7 * linear(black[2]);
    // L* 50 is a luminance of 0.1842.
    Some(luminance.clamp(0.0, 0.184_187_5))
}

/// Black point compensation for an sRGB destination whose own black is 0: libvips asks lcms to map the profile's black
/// onto the destination's, which in linear light takes `y` off every channel and rescales what is left. As each
/// channel moves alone, the whole conversion is one table over the 256 channel values.
fn black_point_curve(y: f64) -> [u8; 256] {
    let mut curve = [0u8; 256];
    for (value, slot) in curve.iter_mut().enumerate() {
        let encoded = value as f64 / 255.0;
        let linear = if encoded <= 0.04045 { encoded / 12.92 } else { ((encoded + 0.055) / 1.055).powf(2.4) };
        let compensated = ((linear - y) / (1.0 - y)).max(0.0);
        let back = if compensated <= 0.003_130_8 { compensated * 12.92 } else { 1.055 * compensated.powf(1.0 / 2.4) - 0.055 };
        *slot = (back * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
    }
    curve
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_profile_that_cannot_be_read_leaves_the_pixels() {
        let mut pixels = vec![10, 20, 30, 40, 50, 60];
        rgb_to_srgb(&mut pixels, false, b"not an icc profile");
        assert_eq!(pixels, [10, 20, 30, 40, 50, 60]);
        assert!(CmykConverter::new(b"not an icc profile").is_none());
    }

    #[test]
    fn the_srgb_profile_maps_an_srgb_pixel_to_itself_within_a_step() {
        let srgb = ColorProfile::new_srgb().encode().expect("sRGB encodes");
        let mut pixels = vec![200, 100, 50, 255, 0, 128, 0, 0, 0, 255, 255, 255];
        let original = pixels.clone();
        rgb_to_srgb(&mut pixels, false, &srgb);
        for (got, want) in pixels.iter().zip(&original) {
            assert!(got.abs_diff(*want) <= 2, "{pixels:?} vs {original:?}");
        }
    }

    #[test]
    fn alpha_survives_a_conversion() {
        let srgb = ColorProfile::new_srgb().encode().expect("sRGB encodes");
        let mut pixels = vec![200, 100, 50, 77, 10, 20, 30, 255];
        rgb_to_srgb(&mut pixels, true, &srgb);
        assert_eq!([pixels[3], pixels[7]], [77, 255]);
    }

    #[test]
    fn an_exact_conversion_refuses_a_profile_it_cannot_apply_and_applies_one_it_can() {
        let mut pixels = vec![10, 20, 30, 255];
        assert_eq!(rgb_to_srgb_exactly(&mut pixels, true, b"not an icc profile"), Err(ProfileUnusable));
        let gray = ColorProfile::new_gray_with_gamma(2.2).encode().expect("gray encodes");
        assert_eq!(rgb_to_srgb_exactly(&mut pixels, true, &gray), Err(ProfileUnusable), "a gray profile does not describe RGB pixels");
        let srgb = ColorProfile::new_srgb().encode().expect("sRGB encodes");
        let mut pixels = vec![200, 100, 50, 77];
        assert_eq!(rgb_to_srgb_exactly(&mut pixels, true, &srgb), Ok(()));
        assert!(pixels[0].abs_diff(200) <= 2 && pixels[3] == 77, "{pixels:?}");
    }

    #[test]
    fn an_rgb_profile_is_not_a_cmyk_profile() {
        let srgb = ColorProfile::new_srgb().encode().expect("sRGB encodes");
        assert!(CmykConverter::new(&srgb).is_none());
    }

    #[test]
    fn black_point_compensation_keeps_white_and_takes_the_black_to_zero() {
        let none = black_point_curve(0.0);
        assert!((0..=255).all(|value| none[value].abs_diff(value as u8) <= 1));
        let curve = black_point_curve(0.0159);
        assert_eq!((curve[0], curve[255]), (0, 255));
        assert_eq!(curve[30], 0, "a value at the black's own luminance is black");
        assert!(curve[128] < 128 && curve[128] > 120);
    }

    #[test]
    fn multi_chunk_rgb_to_srgb_reuses_scratch_identically_across_chunk_boundaries() {
        let srgb = ColorProfile::new_srgb().encode().expect("sRGB encodes");
        let pixels = CHUNK_PIXELS + 37;
        for has_alpha in [false, true] {
            let stride = if has_alpha { 4 } else { 3 };
            let mut input = vec![0u8; pixels * stride];
            for (i, byte) in input.iter_mut().enumerate() {
                *byte = ((i * 37 + 13) & 0xff) as u8;
            }
            let mut got = input.clone();
            rgb_to_srgb(&mut got, has_alpha, &srgb);

            let mut exact = input.clone();
            assert_eq!(rgb_to_srgb_exactly(&mut exact, has_alpha, &srgb), Ok(()));
            assert_eq!(got, exact, "has_alpha={has_alpha}");

            // Single-chunk conversion of the trailing slice must match the multi-chunk tail bit-for-bit.
            let tail_start = CHUNK_PIXELS * stride;
            let mut tail_only = input[tail_start..].to_vec();
            rgb_to_srgb(&mut tail_only, has_alpha, &srgb);
            assert_eq!(&got[tail_start..], tail_only.as_slice(), "tail parity has_alpha={has_alpha}");
        }
    }

    #[test]
    fn empty_buffer_is_a_no_op_for_color_conversion() {
        let srgb = ColorProfile::new_srgb().encode().expect("sRGB encodes");
        let mut empty = Vec::new();
        rgb_to_srgb(&mut empty, true, &srgb);
        assert!(empty.is_empty());
        assert_eq!(rgb_to_srgb_exactly(&mut empty, false, &srgb), Ok(()));
    }

    #[test]
    fn cmyk_converter_multi_chunk_inverted_and_direct_borrow_match_exactly() {
        let transform = ColorProfile::new_srgb()
            .create_transform_8bit(Layout::Rgba, &ColorProfile::new_srgb(), Layout::Rgb, TransformOptions::default())
            .expect("4-to-3 transform");
        let converter = CmykConverter { transform, compensation: black_point_curve(0.0159) };
        assert_eq!(converter.convert(&[], false), Some(Vec::new()));
        assert_eq!(converter.convert(&[], true), Some(Vec::new()));

        let pixels = CHUNK_PIXELS + 37;
        let cmyk: Vec<u8> = (0..pixels * 4).map(|i| ((i * 53 + 7) & 0xff) as u8).collect();
        let inverted_cmyk: Vec<u8> = cmyk.iter().map(|&b| 255 - b).collect();

        let direct = converter.convert(&cmyk, false).expect("direct convert");
        let uninverted = converter.convert(&inverted_cmyk, true).expect("inverted convert");
        assert_eq!(direct.len(), pixels * 3);
        assert_eq!(direct, uninverted, "inverted path must undo 255-x identically across chunks");

        // Trailing partial chunk converted alone must equal the multi-chunk tail bit-for-bit.
        let tail_in = CHUNK_PIXELS * 4;
        let tail_out = CHUNK_PIXELS * 3;
        assert_eq!(&direct[tail_out..], converter.convert(&cmyk[tail_in..], false).unwrap().as_slice());
        assert_eq!(&uninverted[tail_out..], converter.convert(&inverted_cmyk[tail_in..], true).unwrap().as_slice());
    }
}
