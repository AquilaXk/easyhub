//! `composite([...])`: overlays blended onto a base the way libvips does it, in premultiplied alpha, with the blend
//! modes the office code uses.
//!
//! Every overlay is laid on a base-sized transparent canvas first, so a mode that acts where the overlay is absent
//! does so here too (`dest-in` clears the base outside the overlay). The base gets an alpha band when it has none,
//! and the result keeps it, as sharp's does.

use crate::image::Image;

/// The blend modes of the office code.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Blend {
    #[default]
    Over,
    /// The base is kept where the overlay is opaque: its alpha is multiplied by the overlay's.
    DestIn,
    Multiply,
}

impl Blend {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "over" => Self::Over,
            "dest-in" => Self::DestIn,
            "multiply" => Self::Multiply,
            _ => return None,
        })
    }
}

/// Where an overlay goes: at pixel offsets, or in the middle (sharp's default gravity).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Placement {
    #[default]
    Centre,
    At {
        left: i64,
        top: i64,
    },
}

/// One entry of the `composite` list.
#[derive(Clone, Debug)]
pub struct Overlay {
    pub image: Image,
    pub blend: Blend,
    pub placement: Placement,
}

// WHY: 256-entry exact `u8 / 255.0` LUT eliminates per-pixel float divisions with zero ULP drift.
static U8_TO_F32: [f32; 256] = {
    let mut lut = [0.0f32; 256];
    let mut i = 0;
    while i < 256 {
        lut[i] = i as f32 / 255.0;
        i += 1;
    }
    lut
};

/// Straight RGBA bytes to premultiplied floats in 0 to 1.
#[inline(always)]
fn premultiplied(pixel: &[u8], has_alpha: bool) -> [f32; 4] {
    if has_alpha {
        let a = U8_TO_F32[usize::from(pixel[3])];
        [U8_TO_F32[usize::from(pixel[0])] * a, U8_TO_F32[usize::from(pixel[1])] * a, U8_TO_F32[usize::from(pixel[2])] * a, a]
    } else {
        [U8_TO_F32[usize::from(pixel[0])], U8_TO_F32[usize::from(pixel[1])], U8_TO_F32[usize::from(pixel[2])], 1.0]
    }
}

/// The base with every overlay blended on in order.
pub fn composite(base: &Image, overlays: &[Overlay]) -> Image {
    let (width, height) = (base.width() as usize, base.height() as usize);
    let mut canvas: Vec<f32> = Vec::with_capacity(width * height * 4);
    for pixel in base.rgba().as_chunks::<4>().0 {
        canvas.extend_from_slice(&premultiplied(pixel, base.has_alpha()));
    }
    for overlay in overlays {
        let image = &overlay.image;
        let (ow, oh) = (i64::from(image.width()), i64::from(image.height()));
        let (left, top) = match overlay.placement {
            Placement::At { left, top } => (left, top),
            Placement::Centre => ((width as i64 - ow) / 2, (height as i64 - oh) / 2),
        };
        let x_start = left.max(0).min(width as i64) as usize;
        let y_start = top.max(0).min(height as i64) as usize;
        let x_end = left.saturating_add(ow).max(0).min(width as i64) as usize;
        let y_end = top.saturating_add(oh).max(0).min(height as i64) as usize;
        let has_overlap = x_start < x_end && y_start < y_end;
        let overlay_rgba = image.rgba();
        let overlay_has_alpha = image.has_alpha();
        let ow_usize = ow as usize;

        match overlay.blend {
            Blend::Over => {
                if !has_overlap {
                    continue;
                }
                for y in y_start..y_end {
                    let oy = (y as i64 - top) as usize;
                    let src_row = oy * ow_usize;
                    let dst_row = y * width;
                    for x in x_start..x_end {
                        let ox = (x as i64 - left) as usize;
                        let src_at = (src_row + ox) * 4;
                        let above = premultiplied(&overlay_rgba[src_at..src_at + 4], overlay_has_alpha);
                        let inv_a = 1.0 - above[3];
                        let dst_at = (dst_row + x) * 4;
                        let dst = &mut canvas[dst_at..dst_at + 4];
                        dst[0] = above[0] + dst[0] * inv_a;
                        dst[1] = above[1] + dst[1] * inv_a;
                        dst[2] = above[2] + dst[2] * inv_a;
                        dst[3] = above[3] + dst[3] * inv_a;
                    }
                }
            }
            Blend::Multiply => {
                if !has_overlap {
                    continue;
                }
                for y in y_start..y_end {
                    let oy = (y as i64 - top) as usize;
                    let src_row = oy * ow_usize;
                    let dst_row = y * width;
                    for x in x_start..x_end {
                        let ox = (x as i64 - left) as usize;
                        let src_at = (src_row + ox) * 4;
                        let above = premultiplied(&overlay_rgba[src_at..src_at + 4], overlay_has_alpha);
                        let inv_oa = 1.0 - above[3];
                        let dst_at = (dst_row + x) * 4;
                        let dst = &mut canvas[dst_at..dst_at + 4];
                        let inv_ba = 1.0 - dst[3];
                        dst[0] = above[0] * inv_ba + dst[0] * inv_oa + above[0] * dst[0];
                        dst[1] = above[1] * inv_ba + dst[1] * inv_oa + above[1] * dst[1];
                        dst[2] = above[2] * inv_ba + dst[2] * inv_oa + above[2] * dst[2];
                        dst[3] = above[3] * inv_ba + dst[3] * inv_oa + above[3] * dst[3];
                    }
                }
            }
            Blend::DestIn => {
                if !has_overlap {
                    canvas.fill(0.0);
                    continue;
                }
                if y_start > 0 {
                    canvas[..y_start * width * 4].fill(0.0);
                }
                for y in y_start..y_end {
                    let dst_row_start = y * width * 4;
                    if x_start > 0 {
                        canvas[dst_row_start..dst_row_start + x_start * 4].fill(0.0);
                    }
                    if overlay_has_alpha {
                        let oy = (y as i64 - top) as usize;
                        let src_row = oy * ow_usize;
                        for x in x_start..x_end {
                            let ox = (x as i64 - left) as usize;
                            let a = U8_TO_F32[usize::from(overlay_rgba[(src_row + ox) * 4 + 3])];
                            let dst_at = dst_row_start + x * 4;
                            let dst = &mut canvas[dst_at..dst_at + 4];
                            dst[0] *= a;
                            dst[1] *= a;
                            dst[2] *= a;
                            dst[3] *= a;
                        }
                    }
                    if x_end < width {
                        canvas[dst_row_start + x_end * 4..dst_row_start + width * 4].fill(0.0);
                    }
                }
                if y_end < height {
                    canvas[y_end * width * 4..].fill(0.0);
                }
            }
        }
    }
    let mut data = Vec::with_capacity(canvas.len());
    for pixel in canvas.as_chunks::<4>().0 {
        let a = pixel[3];
        if a > 0.0 {
            let inv_a = 255.0 / f64::from(a);
            let byte = |v: f32| (f64::from(v) * inv_a + 0.5).clamp(0.0, 255.0) as u8;
            data.extend_from_slice(&[byte(pixel[0]), byte(pixel[1]), byte(pixel[2]), (a * 255.0 + 0.5).clamp(0.0, 255.0) as u8]);
        } else {
            data.extend_from_slice(&[0, 0, 0, 0]);
        }
    }
    Image::from_rgba(base.width(), base.height(), if base.has_alpha() { base.channels() } else { base.channels() + 1 }, data)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(width: u32, height: u32, rgba: [u8; 4]) -> Image {
        Image::create(width, height, 4, rgba).unwrap()
    }

    fn overlay(image: Image, blend: Blend, placement: Placement) -> Overlay {
        Overlay { image, blend, placement }
    }

    #[test]
    fn over_puts_an_opaque_overlay_where_it_sits() {
        let base = solid(4, 2, [0, 0, 255, 255]);
        let out = composite(&base, &[overlay(solid(2, 1, [255, 0, 0, 255]), Blend::Over, Placement::At { left: 1, top: 1 })]);
        assert_eq!(&out.rgba()[(4 + 1) * 4..][..8], &[255, 0, 0, 255, 255, 0, 0, 255]);
        assert_eq!(&out.rgba()[..4], &[0, 0, 255, 255]);
        assert_eq!(&out.rgba()[(4 + 3) * 4..][..4], &[0, 0, 255, 255]);
    }

    #[test]
    fn a_half_transparent_overlay_mixes() {
        let base = solid(1, 1, [0, 0, 0, 255]);
        let out = composite(&base, &[overlay(solid(1, 1, [255, 255, 255, 128]), Blend::Over, Placement::Centre)]);
        assert!(out.rgba()[0].abs_diff(128) <= 1, "{:?}", out.rgba());
        assert_eq!(out.rgba()[3], 255);
    }

    #[test]
    fn dest_in_keeps_the_base_where_the_mask_is_opaque() {
        let base = solid(2, 1, [10, 20, 30, 255]);
        let mask = Image::from_raw(2, 1, 4, &[0, 0, 0, 255, 0, 0, 0, 0]).unwrap();
        let out = composite(&base, &[overlay(mask, Blend::DestIn, Placement::At { left: 0, top: 0 })]);
        assert_eq!(out.rgba(), &[10, 20, 30, 255, 0, 0, 0, 0]);
    }

    #[test]
    fn dest_in_clears_the_base_outside_a_smaller_mask() {
        let base = solid(2, 1, [10, 20, 30, 255]);
        let out = composite(&base, &[overlay(solid(1, 1, [0, 0, 0, 255]), Blend::DestIn, Placement::At { left: 0, top: 0 })]);
        assert_eq!(out.rgba(), &[10, 20, 30, 255, 0, 0, 0, 0]);
    }

    #[test]
    fn multiply_darkens() {
        let base = solid(1, 1, [200, 100, 50, 255]);
        let out = composite(&base, &[overlay(solid(1, 1, [128, 128, 128, 255]), Blend::Multiply, Placement::Centre)]);
        assert!(out.rgba()[0].abs_diff(100) <= 1 && out.rgba()[1].abs_diff(50) <= 1, "{:?}", out.rgba());
    }

    #[test]
    fn a_base_without_alpha_gains_it() {
        let base = Image::create(1, 1, 3, [1, 2, 3, 255]).unwrap();
        let out = composite(&base, &[]);
        assert_eq!(out.channels(), 4);
        assert_eq!(out.rgba(), &[1, 2, 3, 255]);
    }

    #[test]
    fn clipped_and_disjoint_overlays_handle_negative_and_out_of_bounds_offsets() {
        let base = solid(4, 3, [40, 80, 120, 255]);
        // Negative offset partially overlapping top-left corner.
        let ov = solid(3, 3, [200, 100, 50, 128]);
        let over = composite(&base, &[overlay(ov.clone(), Blend::Over, Placement::At { left: -1, top: -1 })]);
        // (0,0) overlaps, (3,2) is untouched.
        assert_ne!(&over.rgba()[..4], &[40, 80, 120, 255]);
        assert_eq!(&over.rgba()[(2 * 4 + 3) * 4..][..4], &[40, 80, 120, 255]);

        // Completely disjoint Over and Multiply leave base untouched; DestIn clears entire base.
        let disjoint = Placement::At { left: 10, top: 10 };
        assert_eq!(composite(&base, &[overlay(ov.clone(), Blend::Over, disjoint)]).rgba(), base.rgba());
        assert_eq!(composite(&base, &[overlay(ov.clone(), Blend::Multiply, disjoint)]).rgba(), base.rgba());
        let cleared = composite(&base, &[overlay(ov, Blend::DestIn, disjoint)]);
        assert!(cleared.rgba().iter().all(|&b| b == 0));

        // DestIn with opaque non-alpha mask keeps only the clipped intersection.
        let mask_rgb = Image::create(2, 2, 3, [255, 255, 255, 255]).unwrap();
        let masked = composite(&base, &[overlay(mask_rgb, Blend::DestIn, Placement::At { left: 1, top: 1 })]);
        assert_eq!(&masked.rgba()[..4], &[0, 0, 0, 0]);
        assert_eq!(&masked.rgba()[(4 + 1) * 4..][..4], &[40, 80, 120, 255]);
        assert_eq!(&masked.rgba()[(2 * 4 + 3) * 4..][..4], &[0, 0, 0, 0]);
    }

    #[test]
    fn tiny_positive_alpha_does_not_overflow_unpremultiply() {
        let base = solid(1, 1, [128, 64, 0, 255]);
        // 16 DestIn passes with alpha=1/255 reduce canvas alpha to ~3.06e-39, where `255.0f32 / a` overflows to +inf.
        let mask = solid(1, 1, [255, 255, 255, 1]);
        let overlays: Vec<Overlay> = (0..16).map(|_| overlay(mask.clone(), Blend::DestIn, Placement::At { left: 0, top: 0 })).collect();
        let out = composite(&base, &overlays);
        assert_eq!(out.rgba(), &[128, 64, 0, 0]);
    }
}
