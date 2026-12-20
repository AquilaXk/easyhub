//! Frame → I420 conversion for the encoder (BT.601 limited range, the matrix a VP8 receiver
//! assumes). Buffers are reused across frames so the steady state allocates nothing.

use easyhub_core_api::domain::media::MediaError;
use easyhub_core_api::domain::media::PixelFormat;
use easyhub_core_api::domain::media::VideoFrame;

/// The live view's pixel bound.
pub const MAX_DIMENSION: u32 = 8_192;

#[derive(Default)]
pub struct I420Buf {
    pub width: usize,
    pub height: usize,
    pub y: Vec<u8>,
    pub u: Vec<u8>,
    pub v: Vec<u8>,
}

// WHY: Exact BT.601 limited-range luma LUT for grayscale (`66 + 129 + 25 = 220`); avoids per-pixel multiply/shift.
static GRAY_TO_Y: [u8; 256] = {
    let mut lut = [0u8; 256];
    let mut i = 0;
    while i < 256 {
        lut[i] = (((220 * i + 128) >> 8) + 16) as u8;
        i += 1;
    }
    lut
};

#[inline(always)]
fn bt601_y(r: i32, g: i32, b: i32) -> u8 {
    (((66 * r + 129 * g + 25 * b + 128) >> 8) + 16) as u8
}

#[inline(always)]
fn bt601_uv(r: i32, g: i32, b: i32) -> (u8, u8) {
    let u = (((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128) as u8;
    let v = (((112 * r - 94 * g - 18 * b + 128) >> 8) + 128) as u8;
    (u, v)
}

fn invalid(reason: impl Into<String>) -> MediaError {
    MediaError::InvalidFrame { reason: reason.into() }
}

impl I420Buf {
    pub fn new() -> Self {
        Self::default()
    }

    /// Fills the buffer from `frame`, sized to the frame.
    pub fn fill(&mut self, frame: &VideoFrame) -> Result<(), MediaError> {
        if frame.width == 0 || frame.height == 0 || frame.width > MAX_DIMENSION || frame.height > MAX_DIMENSION {
            return Err(invalid("frame size out of bounds"));
        }
        let (width, height) = (frame.width as usize, frame.height as usize);
        match frame.format {
            PixelFormat::Bgra | PixelFormat::Bgrx => {
                let stride = frame.stride as usize;
                if stride < width * 4 {
                    return Err(invalid("stride shorter than a row"));
                }
                self.check_len(frame)?;
                self.convert_packed_into::<4, 2, 1, 0>(&frame.data, stride, width, height);
            }
            PixelFormat::I420 => {
                self.check_len(frame)?;
                self.resize(width, height);
                let (y_len, c_len) = (width * height, width.div_ceil(2) * height.div_ceil(2));
                self.y.copy_from_slice(&frame.data[..y_len]);
                self.u.copy_from_slice(&frame.data[y_len..y_len + c_len]);
                self.v.copy_from_slice(&frame.data[y_len + c_len..y_len + 2 * c_len]);
            }
            PixelFormat::Jpeg => self.decode_jpeg_into(&frame.data)?,
        }
        Ok(())
    }

    fn check_len(&self, frame: &VideoFrame) -> Result<(), MediaError> {
        match frame.required_len() {
            Some(len) if frame.data.len() >= len => Ok(()),
            Some(_) => Err(invalid("frame data shorter than its geometry")),
            None => Ok(()),
        }
    }

    fn resize(&mut self, width: usize, height: usize) {
        self.width = width;
        self.height = height;
        let chroma = width.div_ceil(2) * height.div_ceil(2);
        self.y.resize(width * height, 0);
        self.u.resize(chroma, 0);
        self.v.resize(chroma, 0);
    }

    fn decode_jpeg_into(&mut self, data: &[u8]) -> Result<(), MediaError> {
        let mut decoder = jpeg_decoder::Decoder::new(data);
        let pixels = decoder.decode().map_err(|e| invalid(format!("jpeg: {e}")))?;
        let info = decoder.info().ok_or_else(|| invalid("jpeg: no header"))?;
        let (width, height) = (usize::from(info.width), usize::from(info.height));
        if width == 0 || height == 0 {
            return Err(invalid("jpeg: empty picture"));
        }
        match info.pixel_format {
            jpeg_decoder::PixelFormat::RGB24 => self.convert_packed_into::<3, 0, 1, 2>(&pixels, width * 3, width, height),
            jpeg_decoder::PixelFormat::L8 => self.convert_gray_into(&pixels, width, width, height),
            other => return Err(invalid(format!("jpeg pixel format {other:?}"))),
        }
        Ok(())
    }

    fn convert_gray_into(&mut self, src: &[u8], stride: usize, width: usize, height: usize) {
        self.resize(width, height);
        for row in 0..height {
            let src_row = &src[row * stride..row * stride + width];
            let y_row = &mut self.y[row * width..(row + 1) * width];
            for (dst, &v) in y_row.iter_mut().zip(src_row) {
                *dst = GRAY_TO_Y[usize::from(v)];
            }
        }
        // For grayscale (`r == g == b`), `-38 - 74 + 112 == 0` and `112 - 94 - 18 == 0`, so U and V are always 128.
        self.u.fill(128);
        self.v.fill(128);
    }

    /// Single-pass 2-row fused conversion: reads each source pixel once, eliminates interior
    /// bounds checks and runtime divisions (`>> 2` == `/ 4` on non-negative sums `0..=1020`).
    fn convert_packed_into<const BPP: usize, const R: usize, const G: usize, const B: usize>(
        &mut self,
        src: &[u8],
        stride: usize,
        width: usize,
        height: usize,
    ) {
        self.resize(width, height);
        let chroma_width = width.div_ceil(2);
        let pairs_x = width / 2;
        let pairs_y = height / 2;
        let odd_x = (width & 1) != 0;
        let row_bytes = width * BPP;
        let pair_bytes = 2 * BPP;

        for cy in 0..pairs_y {
            let y0 = 2 * cy;
            let src0 = &src[y0 * stride..y0 * stride + row_bytes];
            let src1 = &src[(y0 + 1) * stride..(y0 + 1) * stride + row_bytes];
            let (y_row0, y_row1) = self.y[y0 * width..(y0 + 2) * width].split_at_mut(width);
            let u_row = &mut self.u[cy * chroma_width..(cy + 1) * chroma_width];
            let v_row = &mut self.v[cy * chroma_width..(cy + 1) * chroma_width];

            let p0_chunks = src0.chunks_exact(pair_bytes);
            let p1_chunks = src1.chunks_exact(pair_bytes);
            let y0_chunks = y_row0.as_chunks_mut::<2>().0;
            let y1_chunks = y_row1.as_chunks_mut::<2>().0;

            for (((p0, p1), (y0_out, y1_out)), (u_out, v_out)) in
                p0_chunks.zip(p1_chunks).zip(y0_chunks.iter_mut().zip(y1_chunks.iter_mut())).zip(u_row.iter_mut().zip(v_row.iter_mut()))
            {
                let (r00, g00, b00) = (i32::from(p0[R]), i32::from(p0[G]), i32::from(p0[B]));
                let (r01, g01, b01) = (i32::from(p0[BPP + R]), i32::from(p0[BPP + G]), i32::from(p0[BPP + B]));
                let (r10, g10, b10) = (i32::from(p1[R]), i32::from(p1[G]), i32::from(p1[B]));
                let (r11, g11, b11) = (i32::from(p1[BPP + R]), i32::from(p1[BPP + G]), i32::from(p1[BPP + B]));

                y0_out[0] = bt601_y(r00, g00, b00);
                y0_out[1] = bt601_y(r01, g01, b01);
                y1_out[0] = bt601_y(r10, g10, b10);
                y1_out[1] = bt601_y(r11, g11, b11);

                let (u, v) = bt601_uv((r00 + r01 + r10 + r11) >> 2, (g00 + g01 + g10 + g11) >> 2, (b00 + b01 + b10 + b11) >> 2);
                *u_out = u;
                *v_out = v;
            }

            if odd_x {
                let x = pairs_x * 2;
                let off = x * BPP;
                let (r0, g0, b0) = (i32::from(src0[off + R]), i32::from(src0[off + G]), i32::from(src0[off + B]));
                let (r1, g1, b1) = (i32::from(src1[off + R]), i32::from(src1[off + G]), i32::from(src1[off + B]));
                y_row0[x] = bt601_y(r0, g0, b0);
                y_row1[x] = bt601_y(r1, g1, b1);
                let (u, v) = bt601_uv((r0 + r1) >> 1, (g0 + g1) >> 1, (b0 + b1) >> 1);
                u_row[pairs_x] = u;
                v_row[pairs_x] = v;
            }
        }

        if (height & 1) != 0 {
            let y0 = pairs_y * 2;
            let src0 = &src[y0 * stride..y0 * stride + row_bytes];
            let y_row = &mut self.y[y0 * width..(y0 + 1) * width];
            let u_row = &mut self.u[pairs_y * chroma_width..(pairs_y + 1) * chroma_width];
            let v_row = &mut self.v[pairs_y * chroma_width..(pairs_y + 1) * chroma_width];

            for ((p0, y_out), (u_out, v_out)) in
                src0.chunks_exact(pair_bytes).zip(y_row.as_chunks_mut::<2>().0.iter_mut()).zip(u_row.iter_mut().zip(v_row.iter_mut()))
            {
                let (r0, g0, b0) = (i32::from(p0[R]), i32::from(p0[G]), i32::from(p0[B]));
                let (r1, g1, b1) = (i32::from(p0[BPP + R]), i32::from(p0[BPP + G]), i32::from(p0[BPP + B]));
                y_out[0] = bt601_y(r0, g0, b0);
                y_out[1] = bt601_y(r1, g1, b1);
                let (u, v) = bt601_uv((r0 + r1) >> 1, (g0 + g1) >> 1, (b0 + b1) >> 1);
                *u_out = u;
                *v_out = v;
            }

            if odd_x {
                let x = pairs_x * 2;
                let off = x * BPP;
                let (r, g, b) = (i32::from(src0[off + R]), i32::from(src0[off + G]), i32::from(src0[off + B]));
                y_row[x] = bt601_y(r, g, b);
                let (u, v) = bt601_uv(r, g, b);
                u_row[pairs_x] = u;
                v_row[pairs_x] = v;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use bytes::Bytes;

    use super::*;

    fn frame(format: PixelFormat, width: u32, height: u32, stride: u32, data: Vec<u8>) -> VideoFrame {
        VideoFrame { width, height, stride, format, data: Bytes::from(data), seq: 0, captured_at: Duration::ZERO }
    }

    #[test]
    fn bgrx_primaries_follow_bt601() {
        // Two pixels per row: pure white then pure black, BGRX with a padded stride.
        let row = [255, 255, 255, 0, 0, 0, 0, 0, 9, 9, 9, 9];
        let mut data = Vec::new();
        data.extend_from_slice(&row);
        data.extend_from_slice(&row);
        let mut buf = I420Buf::new();
        buf.fill(&frame(PixelFormat::Bgrx, 2, 2, 12, data)).unwrap();
        assert_eq!(buf.y, vec![235, 16, 235, 16]);
        // One chroma sample: the average of white and black is mid grey, neutral chroma.
        assert_eq!((buf.u[0], buf.v[0]), (128, 128));
    }

    #[test]
    fn odd_sizes_round_chroma_up() {
        let data = vec![255u8; 3 * 3 * 4];
        let mut buf = I420Buf::new();
        buf.fill(&frame(PixelFormat::Bgra, 3, 3, 12, data)).unwrap();
        assert_eq!((buf.y.len(), buf.u.len(), buf.v.len()), (9, 4, 4));
    }

    #[test]
    fn i420_passes_through() {
        let data: Vec<u8> = (0..(4 * 4 + 2 * 4)).map(|n| n as u8).collect();
        let mut buf = I420Buf::new();
        buf.fill(&frame(PixelFormat::I420, 4, 4, 4, data.clone())).unwrap();
        assert_eq!(buf.y, &data[..16]);
        assert_eq!(buf.u, &data[16..20]);
        assert_eq!(buf.v, &data[20..24]);
    }

    #[test]
    fn short_or_oversized_frames_are_refused() {
        let mut buf = I420Buf::new();
        assert!(buf.fill(&frame(PixelFormat::Bgra, 4, 4, 16, vec![0; 10])).is_err());
        assert!(buf.fill(&frame(PixelFormat::Bgra, 4, 4, 8, vec![0; 64])).is_err());
        assert!(buf.fill(&frame(PixelFormat::Bgra, 0, 4, 0, vec![])).is_err());
        assert!(buf.fill(&frame(PixelFormat::Jpeg, 0, 0, 0, vec![1, 2, 3])).is_err());
    }

    #[test]
    fn single_pass_conversion_matches_scalar_reference_bit_for_bit() {
        fn ref_convert(src: &[u8], stride: usize, width: usize, height: usize, layout: [usize; 4]) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
            let [bpp, r_off, g_off, b_off] = layout;
            let chroma_width = width.div_ceil(2);
            let chroma_height = height.div_ceil(2);
            let mut y = vec![0u8; width * height];
            let mut u = vec![0u8; chroma_width * chroma_height];
            let mut v = vec![0u8; chroma_width * chroma_height];
            let pixel = |x: usize, row: usize| -> (i32, i32, i32) {
                let at = row * stride + x * bpp;
                (i32::from(src[at + r_off]), i32::from(src[at + g_off]), i32::from(src[at + b_off]))
            };
            for row in 0..height {
                for col in 0..width {
                    let (r, g, b) = pixel(col, row);
                    y[row * width + col] = (((66 * r + 129 * g + 25 * b + 128) >> 8) + 16) as u8;
                }
            }
            for crow in 0..chroma_height {
                for ccol in 0..chroma_width {
                    let (mut r, mut g, mut b, mut n) = (0, 0, 0, 0);
                    for dy in 0..2 {
                        for dx in 0..2 {
                            let (px, py) = (ccol * 2 + dx, crow * 2 + dy);
                            if px < width && py < height {
                                let (pr, pg, pb) = pixel(px, py);
                                r += pr;
                                g += pg;
                                b += pb;
                                n += 1;
                            }
                        }
                    }
                    let (r, g, b) = (r / n, g / n, b / n);
                    let at = crow * chroma_width + ccol;
                    u[at] = (((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128) as u8;
                    v[at] = (((112 * r - 94 * g - 18 * b + 128) >> 8) + 128) as u8;
                }
            }
            (y, u, v)
        }

        let mut seed = 0x517C_C1B7u32;
        let mut next_byte = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 24) as u8
        };

        let cases = [(1, 1, 0), (1, 2, 4), (2, 1, 0), (2, 2, 0), (3, 3, 8), (7, 6, 4), (6, 7, 0), (17, 13, 12)];
        let mut buf = I420Buf::new();
        for (w, h, pad) in cases {
            // BGRA / BGRX (4 bytes per pixel, padded stride)
            let stride4 = w * 4 + pad;
            let data4: Vec<u8> = (0..stride4 * h).map(|_| next_byte()).collect();
            buf.fill(&frame(PixelFormat::Bgra, w as u32, h as u32, stride4 as u32, data4.clone())).unwrap();
            let (ry, ru, rv) = ref_convert(&data4, stride4, w, h, [4, 2, 1, 0]);
            assert_eq!((&buf.y, &buf.u, &buf.v), (&ry, &ru, &rv), "bgra {w}x{h} pad={pad}");

            // RGB24 (3 bytes per pixel)
            let stride3 = w * 3 + pad;
            let data3: Vec<u8> = (0..stride3 * h).map(|_| next_byte()).collect();
            buf.convert_packed_into::<3, 0, 1, 2>(&data3, stride3, w, h);
            let (ry, ru, rv) = ref_convert(&data3, stride3, w, h, [3, 0, 1, 2]);
            assert_eq!((&buf.y, &buf.u, &buf.v), (&ry, &ru, &rv), "rgb {w}x{h} pad={pad}");

            // Grayscale L8 (1 byte per pixel)
            let stride1 = w + pad;
            let data1: Vec<u8> = (0..stride1 * h).map(|_| next_byte()).collect();
            buf.convert_gray_into(&data1, stride1, w, h);
            let (ry, ru, rv) = ref_convert(&data1, stride1, w, h, [1, 0, 0, 0]);
            assert_eq!((&buf.y, &buf.u, &buf.v), (&ry, &ru, &rv), "gray {w}x{h} pad={pad}");
        }

        // Exhaustive check of all 256 grayscale values.
        let all_gray: Vec<u8> = (0..=255u8).collect();
        buf.convert_gray_into(&all_gray, 16, 16, 16);
        let (ry, ru, rv) = ref_convert(&all_gray, 16, 16, 16, [1, 0, 0, 0]);
        assert_eq!((&buf.y, &buf.u, &buf.v), (&ry, &ru, &rv), "all 256 gray levels");
    }

    #[test]
    fn jpeg_end_to_end_rgb24_l8_and_vp8_encode() {
        /// Builds a valid baseline JPEG (4:4:4 RGB24 when `components == 3`, L8 when `components == 1`)
        /// with distinct per-MCU DC values so both multi-MCU decoding and odd-dimension tails are exercised.
        fn build_baseline_jpeg(width: u16, height: u16, components: u8, mcu_dc_codes: &[u8]) -> Vec<u8> {
            let mut out = Vec::new();
            // SOI
            out.extend_from_slice(&[0xFF, 0xD8]);
            // DQT: table 0, 8-bit, all-1 quantization
            out.extend_from_slice(&[0xFF, 0xDB, 0x00, 0x43, 0x00]);
            out.extend_from_slice(&[1u8; 64]);
            // SOF0: 8-bit baseline, 1x1 sampling per component
            let sof_len = 8 + 3 * u16::from(components);
            out.extend_from_slice(&[0xFF, 0xC0]);
            out.extend_from_slice(&sof_len.to_be_bytes());
            out.push(8);
            out.extend_from_slice(&height.to_be_bytes());
            out.extend_from_slice(&width.to_be_bytes());
            out.push(components);
            for id in 1..=components {
                out.extend_from_slice(&[id, 0x11, 0x00]);
            }
            // DHT DC table 0: code `0` -> cat 0, code `10` -> cat 6 (6-bit signed diff)
            out.extend_from_slice(&[0xFF, 0xC4, 0x00, 0x15, 0x00]);
            let mut dc_counts = [0u8; 16];
            dc_counts[0] = 1;
            dc_counts[1] = 1;
            out.extend_from_slice(&dc_counts);
            out.extend_from_slice(&[0x00, 0x06]);
            // DHT AC table 0: code `0` -> 0x00 (EOB)
            out.extend_from_slice(&[0xFF, 0xC4, 0x00, 0x14, 0x10]);
            let mut ac_counts = [0u8; 16];
            ac_counts[0] = 1;
            out.extend_from_slice(&ac_counts);
            out.push(0x00);
            // SOS
            let sos_len = 6 + 2 * u16::from(components);
            out.extend_from_slice(&[0xFF, 0xDA]);
            out.extend_from_slice(&sos_len.to_be_bytes());
            out.push(components);
            for id in 1..=components {
                out.extend_from_slice(&[id, 0x00]);
            }
            out.extend_from_slice(&[0x00, 0x3F, 0x00]);
            // Entropy-coded scan data (MSB-first with 0xFF byte stuffing)
            let mut bit_buf = 0u32;
            let mut bit_len = 0u32;
            let mut push_bits = |val: u32, len: u32| {
                bit_buf = (bit_buf << len) | (val & ((1u32 << len) - 1));
                bit_len += len;
                while bit_len >= 8 {
                    bit_len -= 8;
                    let byte = ((bit_buf >> bit_len) & 0xFF) as u8;
                    out.push(byte);
                    if byte == 0xFF {
                        out.push(0x00);
                    }
                }
            };
            let mcus = usize::from(width.div_ceil(8)) * usize::from(height.div_ceil(8));
            for i in 0..(mcus * usize::from(components)) {
                let code = mcu_dc_codes[i % mcu_dc_codes.len()];
                push_bits(0b10, 2); // DC cat 6
                push_bits(u32::from(code & 0x3F), 6); // 6-bit signed diff
                push_bits(0b0, 1); // AC EOB
            }
            drop(push_bits);
            if bit_len > 0 {
                let pad = 8 - bit_len;
                let byte = (((bit_buf << pad) | ((1u32 << pad) - 1)) & 0xFF) as u8;
                out.push(byte);
                if byte == 0xFF {
                    out.push(0x00);
                }
            }
            // EOI
            out.extend_from_slice(&[0xFF, 0xD9]);
            out
        }

        // Odd 13x9 and even 16x16 RGB24 + L8 JPEG fixtures through I420Buf::fill(PixelFormat::Jpeg).
        let mut buf = I420Buf::new();
        for (w, h) in [(13u16, 9u16), (16u16, 16u16)] {
            let rgb_jpeg = build_baseline_jpeg(w, h, 3, &[0b110101, 0b001010, 0b101100, 0b010011, 0b111000, 0b000111]);
            let mut dec = jpeg_decoder::Decoder::new(&rgb_jpeg[..]);
            let rgb_pixels = dec.decode().unwrap();
            assert_eq!(dec.info().unwrap().pixel_format, jpeg_decoder::PixelFormat::RGB24);

            buf.fill(&frame(PixelFormat::Jpeg, u32::from(w), u32::from(h), 0, rgb_jpeg)).unwrap();
            assert_eq!((buf.width, buf.height), (usize::from(w), usize::from(h)));
            assert!(buf.u.iter().any(|&v| v != 128) || buf.v.iter().any(|&v| v != 128));
            let mut expected = I420Buf::new();
            expected.convert_packed_into::<3, 0, 1, 2>(&rgb_pixels, usize::from(w) * 3, usize::from(w), usize::from(h));
            assert_eq!((&buf.y, &buf.u, &buf.v), (&expected.y, &expected.u, &expected.v));

            if w % 2 == 0 && h % 2 == 0 {
                let mut encoder = super::super::encoder::Vp8Encoder::new(usize::from(w), usize::from(h), super::super::encoder::DEFAULT_BITRATE_BPS).unwrap();
                let encoded = encoder.encode(&buf, true).unwrap().expect("vp8 keyframe");
                assert!(encoded.keyframe && !encoded.data.is_empty());
            }

            let gray_jpeg = build_baseline_jpeg(w, h, 1, &[0b110010, 0b001100, 0b100110, 0b011001]);
            let mut dec_l8 = jpeg_decoder::Decoder::new(&gray_jpeg[..]);
            let gray_pixels = dec_l8.decode().unwrap();
            assert_eq!(dec_l8.info().unwrap().pixel_format, jpeg_decoder::PixelFormat::L8);

            buf.fill(&frame(PixelFormat::Jpeg, u32::from(w), u32::from(h), 0, gray_jpeg)).unwrap();
            assert!(buf.u.iter().all(|&u| u == 128) && buf.v.iter().all(|&v| v == 128));
            for (got_y, &px) in buf.y.iter().zip(&gray_pixels) {
                let p = i32::from(px);
                let want_y = (((66 * p + 129 * p + 25 * p + 128) >> 8) + 16) as u8;
                assert_eq!(*got_y, want_y);
            }
        }
    }
}
