//! Fit-inside resizing, as sharp does it with its default kernel: Lanczos3, a separable filter whose support grows
//! with the shrink factor (so a large reduction averages the area it covers), applied to premultiplied colour when
//! there is an alpha channel. The output size is libvips's rule: one scale for both axes (the larger of the two
//! ratios, so the picture fits inside the box), each side the rounded quotient, and never an enlargement when the
//! caller says so and the picture already fits.
//!
//! An axis that grows is not resampled with Lanczos3: libvips enlarges through the interpolator it infers from the
//! kernel, bicubic (Catmull-Rom) for Lanczos3, whose four taps ring far less at a hard edge than Lanczos3's six (which
//! is what keeps a flat-coloured picture small once it is written as a JPEG).

use std::borrow::Cow;

use crate::decode::Raster;

/// The size `resize(box_width, box_height, { fit: 'inside', withoutEnlargement })` gives a `width` x `height` image.
pub fn output_size(width: u32, height: u32, box_width: u32, box_height: u32, without_enlargement: bool) -> (u32, u32) {
    let (w, h) = (f64::from(width), f64::from(height));
    let mut shrink = (w / f64::from(box_width)).max(h / f64::from(box_height));
    if without_enlargement && width <= box_width && height <= box_height {
        shrink = 1.0;
    }
    let side = |length: f64| ((length / shrink).round() as u32).max(1);
    (side(w), side(h))
}

/// The Lanczos kernel of three lobes.
fn lanczos3(x: f64) -> f64 {
    let x = x.abs();
    if x < 1e-9 {
        return 1.0;
    }
    if x >= 3.0 {
        return 0.0;
    }
    let pix = std::f64::consts::PI * x;
    3.0 * pix.sin() * (pix / 3.0).sin() / (pix * pix)
}

/// The cubic of Catmull and Rom (the bicubic of libvips: Keys with a of minus one half).
fn catmull_rom(x: f64) -> f64 {
    let x = x.abs();
    if x < 1.0 {
        1.0 + x * x * (1.5 * x - 2.5)
    } else if x < 2.0 {
        2.0 + x * (-4.0 + x * (2.5 - 0.5 * x))
    } else {
        0.0
    }
}

/// For each output sample, the input samples it reads and their normalised weights; an index past an edge is the edge
/// sample.
struct Taps {
    offsets: Vec<usize>,
    entries: Vec<(u32, f32)>,
}

impl Taps {
    fn new(in_len: u32, out_len: u32) -> Self {
        let scale = f64::from(in_len) / f64::from(out_len);
        let last = i64::from(in_len) - 1;
        let mut offsets = Vec::with_capacity(out_len as usize + 1);
        offsets.push(0);
        if scale < 1.0 {
            let mut entries = Vec::with_capacity(out_len as usize * 4);
            for out in 0..out_len {
                let center = (f64::from(out) + 0.5) * scale - 0.5;
                let base = center.floor();
                for k in (base as i64 - 1)..=(base as i64 + 2) {
                    entries.push((k.clamp(0, last) as u32, catmull_rom(k as f64 - center) as f32));
                }
                offsets.push(entries.len());
            }
            return Self { offsets, entries };
        }
        let filter_scale = scale.max(1.0);
        let support = 3.0 * filter_scale;
        let taps_per_out = (2.0 * support).ceil() as usize + 1;
        let mut entries = Vec::with_capacity(out_len as usize * taps_per_out);
        for out in 0..out_len {
            let center = (f64::from(out) + 0.5) * scale - 0.5;
            let first = (center - support).ceil() as i64;
            let end = (center + support).floor() as i64;
            let start = entries.len();
            let mut sum = 0.0;
            for k in first..=end {
                let weight = lanczos3((k as f64 - center) / filter_scale);
                entries.push((k.clamp(0, last) as u32, weight as f32));
                sum += weight;
            }
            let sum = sum as f32;
            for entry in &mut entries[start..] {
                entry.1 /= sum;
            }
            offsets.push(entries.len());
        }
        Self { offsets, entries }
    }

    fn of(&self, out: usize) -> &[(u32, f32)] {
        &self.entries[self.offsets[out]..self.offsets[out + 1]]
    }

    /// Transposes output->input taps into input->output taps. Because each output's taps are
    /// non-decreasing in input index, iterating input indices `0..in_len` visits every output's
    /// contributors in their exact original order (bit-exact floating-point accumulation).
    fn invert(&self, in_len: usize) -> Self {
        let out_len = self.offsets.len() - 1;
        let mut counts = vec![0usize; in_len];
        for &(ix, _) in &self.entries {
            counts[ix as usize] += 1;
        }
        let mut offsets = Vec::with_capacity(in_len + 1);
        offsets.push(0);
        let mut total = 0;
        for &c in &counts {
            total += c;
            offsets.push(total);
        }
        let mut write = offsets[..in_len].to_vec();
        let mut entries = vec![(0u32, 0f32); total];
        for oy in 0..out_len {
            for &(iy, weight) in self.of(oy) {
                let slot = write[iy as usize];
                entries[slot] = (oy as u32, weight);
                write[iy as usize] = slot + 1;
            }
        }
        Self { offsets, entries }
    }
}

/// Precomputed `a as f32 / 255.0` for all 8-bit alpha values (bit-identical to `f32::from(a) / 255.0`).
const ALPHA_SCALE: [f32; 256] = {
    let mut lut = [0.0f32; 256];
    let mut i = 0;
    while i < 256 {
        lut[i] = (i as f32) / 255.0;
        i += 1;
    }
    lut
};

#[inline]
fn load_rgba_row(src_row: &[u8], dst: &mut [[f32; 4]]) {
    for (px, out) in src_row.as_chunks::<4>().0.iter().zip(dst.iter_mut()) {
        let a = f32::from(px[3]);
        let alpha = ALPHA_SCALE[usize::from(px[3])];
        *out = [f32::from(px[0]) * alpha, f32::from(px[1]) * alpha, f32::from(px[2]) * alpha, a];
    }
}

#[inline]
fn load_rgb_row(src_row: &[u8], dst: &mut [[f32; 3]]) {
    for (px, out) in src_row.as_chunks::<3>().0.iter().zip(dst.iter_mut()) {
        *out = [f32::from(px[0]), f32::from(px[1]), f32::from(px[2])];
    }
}

/// Resamples the x axis from byte rows: converts (and premultiplies, for RGBA) each input row once
/// into a single reused row buffer before running the multi-tap inner loop.
fn pass_x_rows<const C: usize>(src: &[u8], w_in: usize, h: usize, out_w: usize, taps: &Taps, load_row: impl Fn(&[u8], &mut [[f32; C]])) -> Vec<f32> {
    let mut out = vec![0f32; out_w * h * C];
    let mut row_buf = vec![[0f32; C]; w_in];
    for y in 0..h {
        load_row(&src[y * w_in * C..(y + 1) * w_in * C], &mut row_buf);
        let row_out = &mut out[y * out_w * C..(y + 1) * out_w * C];
        for (ox, dst) in row_out.as_chunks_mut::<C>().0.iter_mut().enumerate() {
            let mut acc = [0f32; C];
            for &(ix, weight) in taps.of(ox) {
                let px = row_buf[ix as usize];
                for c in 0..C {
                    acc[c] += weight * px[c];
                }
            }
            *dst = acc;
        }
    }
    out
}

/// Resamples the y axis from byte rows: converts (and premultiplies, for RGBA) each input row once
/// into a single reused row buffer and scatters its weighted contributions in ascending input-row order.
fn pass_y_rows<const C: usize>(src: &[u8], w: usize, h_in: usize, out_h: usize, taps: &Taps, load_row: impl Fn(&[u8], &mut [[f32; C]])) -> Vec<f32> {
    let inv = taps.invert(h_in);
    let mut out = vec![0f32; w * out_h * C];
    let mut row_buf = vec![[0f32; C]; w];
    for iy in 0..h_in {
        let targets = inv.of(iy);
        if targets.is_empty() {
            continue;
        }
        load_row(&src[iy * w * C..(iy + 1) * w * C], &mut row_buf);
        for &(oy, weight) in targets {
            let row_out = &mut out[oy as usize * w * C..(oy as usize + 1) * w * C];
            for (dst, px) in row_out.as_chunks_mut::<C>().0.iter_mut().zip(&row_buf) {
                for c in 0..C {
                    dst[c] += weight * px[c];
                }
            }
        }
    }
    out
}

/// Resamples the x axis over floats produced by an earlier y pass.
fn pass_x_floats<const C: usize>(src: &[f32], w_in: usize, h: usize, out_w: usize, taps: &Taps) -> Vec<f32> {
    let mut out = vec![0f32; out_w * h * C];
    for y in 0..h {
        let row_in = src[y * w_in * C..(y + 1) * w_in * C].as_chunks::<C>().0;
        let row_out = &mut out[y * out_w * C..(y + 1) * out_w * C];
        for (ox, dst) in row_out.as_chunks_mut::<C>().0.iter_mut().enumerate() {
            let mut acc = [0f32; C];
            for &(ix, weight) in taps.of(ox) {
                let px = row_in[ix as usize];
                for c in 0..C {
                    acc[c] += weight * px[c];
                }
            }
            *dst = acc;
        }
    }
    out
}

/// Resamples the y axis over floats produced by an earlier x pass.
fn pass_y_floats<const C: usize>(src: &[f32], w: usize, out_h: usize, taps: &Taps) -> Vec<f32> {
    let mut out = vec![0f32; w * out_h * C];
    for oy in 0..out_h {
        let row_out = &mut out[oy * w * C..(oy + 1) * w * C];
        for &(iy, weight) in taps.of(oy) {
            let row_in = src[iy as usize * w * C..(iy as usize + 1) * w * C].as_chunks::<C>().0;
            for (dst, px) in row_out.as_chunks_mut::<C>().0.iter_mut().zip(row_in) {
                for c in 0..C {
                    dst[c] += weight * px[c];
                }
            }
        }
    }
    out
}

fn resample_bytes<const C: usize>(
    src: &[u8],
    in_size: (usize, usize),
    out_size: (usize, usize),
    taps_x: &Taps,
    taps_y: &Taps,
    load_row: impl Fn(&[u8], &mut [[f32; C]]),
) -> Vec<f32> {
    let (w_in, h_in) = in_size;
    let (out_w, out_h) = out_size;
    // Whichever axis shrinks the working buffer more goes first.
    if out_w * h_in <= w_in * out_h {
        let wide = pass_x_rows::<C>(src, w_in, h_in, out_w, taps_x, load_row);
        pass_y_floats::<C>(&wide, out_w, out_h, taps_y)
    } else {
        let tall = pass_y_rows::<C>(src, w_in, h_in, out_h, taps_y, load_row);
        pass_x_floats::<C>(&tall, w_in, out_h, out_w, taps_x)
    }
}

/// Fits `raster` inside `box_width` x `box_height` keeping the aspect ratio. A result of the size the picture already
/// has is the picture itself.
pub fn fit_inside(raster: &Raster, box_width: u32, box_height: u32, without_enlargement: bool) -> Raster {
    fit_inside_view(raster, box_width, box_height, without_enlargement).into_owned()
}

pub(crate) fn fit_inside_view(raster: &Raster, box_width: u32, box_height: u32, without_enlargement: bool) -> Cow<'_, Raster> {
    let (out_w, out_h) = output_size(raster.width, raster.height, box_width, box_height, without_enlargement);
    if (out_w, out_h) == (raster.width, raster.height) {
        return Cow::Borrowed(raster);
    }
    let in_size = (raster.width as usize, raster.height as usize);
    let out_size = (out_w as usize, out_h as usize);
    let taps_x = Taps::new(raster.width, out_w);
    let taps_y = Taps::new(raster.height, out_h);
    let data = if raster.has_alpha {
        let floats = resample_bytes::<4>(&raster.data, in_size, out_size, &taps_x, &taps_y, load_rgba_row);
        quantize(&floats, 4, true)
    } else {
        let floats = resample_bytes::<3>(&raster.data, in_size, out_size, &taps_x, &taps_y, load_rgb_row);
        quantize(&floats, 3, false)
    };
    Cow::Owned(Raster { width: out_w, height: out_h, has_alpha: raster.has_alpha, data })
}

fn to_byte(value: f32) -> u8 {
    (value + 0.5).clamp(0.0, 255.0) as u8
}

/// Floats to bytes, unpremultiplying colour where there is an alpha channel.
fn quantize(floats: &[f32], channels: usize, premultiplied: bool) -> Vec<u8> {
    if !premultiplied {
        return floats.iter().map(|&value| to_byte(value)).collect();
    }
    let mut bytes = Vec::with_capacity(floats.len());
    for pixel in floats.chunks_exact(channels) {
        let alpha = pixel[3];
        if alpha > 0.0 {
            let gain = 255.0 / alpha;
            bytes.extend([to_byte(pixel[0] * gain), to_byte(pixel[1] * gain), to_byte(pixel[2] * gain), to_byte(alpha)]);
        } else {
            bytes.extend([0, 0, 0, 0]);
        }
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(width: u32, height: u32, rgba: Option<[u8; 4]>, rgb: [u8; 3]) -> Raster {
        let mut data = Vec::new();
        for _ in 0..width * height {
            data.extend_from_slice(&rgb);
            if let Some(rgba) = rgba {
                data.push(rgba[3]);
            }
        }
        Raster { width, height, has_alpha: rgba.is_some(), data }
    }

    #[test]
    fn the_output_size_is_one_scale_for_both_axes_rounded() {
        assert_eq!(output_size(1920, 1080, 1456, 831, true), (1456, 819));
        assert_eq!(output_size(100, 500, 200, 300, true), (60, 300));
        assert_eq!(output_size(4000, 100, 1568, 39, true), (1560, 39));
        assert_eq!(output_size(1, 1, 200, 200, false), (200, 200));
        assert_eq!(output_size(1, 1000, 2, 1568, false), (2, 1568));
    }

    #[test]
    fn without_enlargement_a_picture_inside_the_box_keeps_its_size() {
        assert_eq!(output_size(100, 50, 400, 400, true), (100, 50));
        assert_eq!(output_size(100, 50, 400, 400, false), (400, 200));
        // One side over the box shrinks the whole picture.
        assert_eq!(output_size(500, 50, 400, 400, true), (400, 40));
    }

    #[test]
    fn a_size_that_does_not_change_is_the_picture_itself() {
        let raster = flat(7, 5, None, [1, 2, 3]);
        assert_eq!(fit_inside(&raster, 7, 5, true), raster);
        assert_eq!(fit_inside(&raster, 70, 50, true), raster);
    }

    #[test]
    fn a_flat_picture_stays_flat_at_any_size() {
        let raster = flat(37, 23, None, [200, 100, 50]);
        for (w, h) in [(10, 6), (74, 46), (37, 5), (1, 1)] {
            let out = fit_inside(&raster, w, h, false);
            assert!(out.data.chunks_exact(3).all(|p| p == [200, 100, 50]), "{w}x{h}");
        }
    }

    #[test]
    fn halving_a_checkerboard_gives_its_mean() {
        let mut data = Vec::new();
        for y in 0..16u32 {
            for x in 0..16u32 {
                let v = if (x + y) % 2 == 0 { 0 } else { 255 };
                data.extend_from_slice(&[v, v, v]);
            }
        }
        let out = fit_inside(&Raster { width: 16, height: 16, has_alpha: false, data }, 8, 8, true);
        assert_eq!((out.width, out.height), (8, 8));
        // Away from the edges, where the filter reads replicated samples.
        for y in 3..5usize {
            for x in 3..5usize {
                let at = (y * 8 + x) * 3;
                assert!((120..=135).contains(&out.data[at]), "{x},{y}: {:?}", &out.data[at..at + 3]);
            }
        }
    }

    #[test]
    fn a_gradient_keeps_its_ends_and_order() {
        let mut data = Vec::new();
        for _y in 0..4 {
            for x in 0..64u32 {
                let v = (x * 4) as u8;
                data.extend_from_slice(&[v, v, v]);
            }
        }
        let out = fit_inside(&Raster { width: 64, height: 4, has_alpha: false, data }, 16, 1, true);
        assert_eq!((out.width, out.height), (16, 1));
        let reds: Vec<u8> = out.data.chunks_exact(3).map(|p| p[0]).collect();
        assert!(reds.windows(2).all(|pair| pair[1] + 3 >= pair[0]), "{reds:?}");
        assert!(reds[0] < 30 && reds[15] > 225, "{reds:?}");
    }

    #[test]
    fn colour_is_averaged_with_its_alpha_so_a_transparent_pixel_adds_none() {
        // Left half opaque red, right half fully transparent: the single output pixel is half-transparent red.
        let mut data = Vec::new();
        for x in 0..2 {
            data.extend_from_slice(if x == 0 { &[255, 0, 0, 255] } else { &[0, 255, 0, 0] });
        }
        let out = fit_inside(&Raster { width: 2, height: 1, has_alpha: true, data }, 1, 1, true);
        assert_eq!((out.width, out.height, out.has_alpha), (1, 1, true));
        assert!((120..=135).contains(&out.data[3]), "{:?}", out.data);
        assert!(out.data[0] >= 250 && out.data[1] <= 5, "{:?}", out.data);
    }

    #[test]
    fn enlarging_a_flat_pixel_fills_the_box() {
        let out = fit_inside(&flat(1, 1, Some([0, 0, 0, 255]), [10, 20, 30]), 200, 200, false);
        assert_eq!((out.width, out.height), (200, 200));
        assert!(out.data.chunks_exact(4).all(|p| p == [10, 20, 30, 255]));
    }

    fn reference_pass_x<const C: usize>(load: impl Fn(usize) -> [f32; C], w_in: usize, h: usize, out_w: usize, taps: &Taps) -> Vec<f32> {
        let mut out = vec![0f32; out_w * h * C];
        for y in 0..h {
            let row_in = y * w_in;
            let row_out = &mut out[y * out_w * C..(y + 1) * out_w * C];
            for (ox, dst) in row_out.as_chunks_mut::<C>().0.iter_mut().enumerate() {
                let mut acc = [0f32; C];
                for &(ix, weight) in taps.of(ox) {
                    let px = load(row_in + ix as usize);
                    for c in 0..C {
                        acc[c] += weight * px[c];
                    }
                }
                *dst = acc;
            }
        }
        out
    }

    fn reference_pass_y<const C: usize>(load: impl Fn(usize) -> [f32; C], w: usize, out_h: usize, taps: &Taps) -> Vec<f32> {
        let mut out = vec![0f32; w * out_h * C];
        for oy in 0..out_h {
            let row = &mut out[oy * w * C..(oy + 1) * w * C];
            for &(iy, weight) in taps.of(oy) {
                let row_in = iy as usize * w;
                for (x, dst) in row.as_chunks_mut::<C>().0.iter_mut().enumerate() {
                    let px = load(row_in + x);
                    for c in 0..C {
                        dst[c] += weight * px[c];
                    }
                }
            }
        }
        out
    }

    fn reference_fit_inside(raster: &Raster, box_width: u32, box_height: u32, without_enlargement: bool) -> Raster {
        let (out_w, out_h) = output_size(raster.width, raster.height, box_width, box_height, without_enlargement);
        if (out_w, out_h) == (raster.width, raster.height) {
            return raster.clone();
        }
        let (w_in, h_in) = (raster.width as usize, raster.height as usize);
        let (ow, oh) = (out_w as usize, out_h as usize);
        let taps_x = Taps::new(raster.width, out_w);
        let taps_y = Taps::new(raster.height, out_h);
        let src = &raster.data;
        let data = if raster.has_alpha {
            let load = |index: usize| {
                let at = index * 4;
                let a = f32::from(src[at + 3]);
                let alpha = a / 255.0;
                [f32::from(src[at]) * alpha, f32::from(src[at + 1]) * alpha, f32::from(src[at + 2]) * alpha, a]
            };
            let floats = if ow * h_in <= w_in * oh {
                let wide = reference_pass_x::<4>(load, w_in, h_in, ow, &taps_x);
                reference_pass_y::<4>(|i| std::array::from_fn(|c| wide[i * 4 + c]), ow, oh, &taps_y)
            } else {
                let tall = reference_pass_y::<4>(load, w_in, oh, &taps_y);
                reference_pass_x::<4>(|i| std::array::from_fn(|c| tall[i * 4 + c]), w_in, oh, ow, &taps_x)
            };
            quantize(&floats, 4, true)
        } else {
            let load = |index: usize| {
                let at = index * 3;
                [f32::from(src[at]), f32::from(src[at + 1]), f32::from(src[at + 2])]
            };
            let floats = if ow * h_in <= w_in * oh {
                let wide = reference_pass_x::<3>(load, w_in, h_in, ow, &taps_x);
                reference_pass_y::<3>(|i| std::array::from_fn(|c| wide[i * 3 + c]), ow, oh, &taps_y)
            } else {
                let tall = reference_pass_y::<3>(load, w_in, oh, &taps_y);
                reference_pass_x::<3>(|i| std::array::from_fn(|c| tall[i * 3 + c]), w_in, oh, ow, &taps_x)
            };
            quantize(&floats, 3, false)
        };
        Raster { width: out_w, height: out_h, has_alpha: raster.has_alpha, data }
    }

    #[test]
    fn alpha_scale_lut_is_bit_exact() {
        for a in 0..=255u8 {
            assert_eq!(ALPHA_SCALE[usize::from(a)].to_bits(), (f32::from(a) / 255.0).to_bits(), "alpha={a}");
        }
    }

    #[test]
    fn hoisted_resize_is_bit_exact_across_x_first_y_first_downscale_and_upscale() {
        // Exercises both pass orders (out_w * h_in <= w_in * out_h and out_w * h_in > w_in * out_h),
        // both downscale (Lanczos3) and upscale (Catmull-Rom), and both RGB and RGBA with all alpha levels.
        let cases = [
            (73u32, 41u32, 23u32, 23u32, true),
            (41, 73, 23, 23, true),
            (64, 65, 19, 19, true),
            (65, 64, 19, 19, true),
            (17, 13, 53, 41, false),
            (13, 17, 41, 53, false),
            (1, 5, 4, 15, false),
        ];
        let mut saw_x_first = false;
        let mut saw_y_first = false;
        for (w, h, bw, bh, without_enlargement) in cases {
            let (ow, oh) = output_size(w, h, bw, bh, without_enlargement);
            if ow as usize * h as usize <= w as usize * oh as usize {
                saw_x_first = true;
            } else {
                saw_y_first = true;
            }
            for has_alpha in [false, true] {
                let channels = if has_alpha { 4 } else { 3 };
                let mut state: u64 = 0x1234_5678_9abc_def0 ^ u64::from(w) ^ (u64::from(h) << 16);
                let mut data = vec![0u8; w as usize * h as usize * channels];
                for (idx, b) in data.iter_mut().enumerate() {
                    state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
                    *b = if has_alpha && idx % 4 == 3 && idx % 20 == 3 { 0 } else { (state >> 56) as u8 };
                }
                let raster = Raster { width: w, height: h, has_alpha, data };
                let got = fit_inside(&raster, bw, bh, without_enlargement);
                let want = reference_fit_inside(&raster, bw, bh, without_enlargement);
                assert_eq!(got, want, "{w}x{h} -> {ow}x{oh} alpha={has_alpha}");
            }
        }
        assert!(saw_x_first && saw_y_first, "test matrix must exercise both x-first and y-first pass orders");
    }
}
