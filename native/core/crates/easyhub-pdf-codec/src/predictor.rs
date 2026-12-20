//! The predictors of Flate and LZW streams, as pdf.js `PredictorStream`: 2 is TIFF predictor 2 (per component
//! differences along a row), 10 to 15 are the PNG filters (each row starts with its own filter byte, whatever the
//! number says). `Colors`, `BitsPerComponent` and `Columns` give the row layout.
//!
//! A last row cut short by the end of the data is completed with zeros where the data is missing, as pdf.js does.

use crate::CodecError;

/// The `DecodeParms` values of the predictor; 0 stands for "not given" (pdf.js reads each with `|| default`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PredictorParams {
    pub predictor: i64,
    pub colors: i64,
    pub bits_per_component: i64,
    pub columns: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PngFilter {
    None,
    Sub,
    Up,
    Average,
    Paeth,
}

impl PngFilter {
    fn from_byte(byte: u8) -> Result<Self, CodecError> {
        match byte {
            0 => Ok(Self::None),
            1 => Ok(Self::Sub),
            2 => Ok(Self::Up),
            3 => Ok(Self::Average),
            4 => Ok(Self::Paeth),
            other => Err(CodecError::Format(format!("Unsupported predictor: {other}"))),
        }
    }
}

fn put(row: &mut [u8], index: usize, value: u8) {
    if let Some(slot) = row.get_mut(index) {
        *slot = value;
    }
}

fn at(row: &[u8], index: usize) -> u8 {
    row.get(index).copied().unwrap_or(0)
}

/// Removes the predictor from `data`. Without a predictor (`predictor <= 1`) the data is returned as it is. The output
/// exceeding `limit` returns `ResourceLimit`.
pub fn decode(data: &[u8], params: &PredictorParams, limit: usize) -> Result<Vec<u8>, CodecError> {
    crate::check_output(decode_prefix(data, params, limit.saturating_add(1))?, limit)
}

fn decode_prefix(data: &[u8], params: &PredictorParams, limit: usize) -> Result<Vec<u8>, CodecError> {
    let predictor = params.predictor;
    if predictor <= 1 {
        return Ok(data[..data.len().min(limit)].to_vec());
    }
    if predictor != 2 && !(10..=15).contains(&predictor) {
        return Err(CodecError::Format(format!("Unsupported predictor: {predictor}")));
    }
    let pick = |value: i64, default: i64| if value > 0 { value } else { default };
    let colors = pick(params.colors, 1);
    let bits = pick(params.bits_per_component, 8);
    let columns = pick(params.columns, 1);
    let pix_bytes = usize::try_from((colors.saturating_mul(bits).saturating_add(7)) >> 3).unwrap_or(usize::MAX);
    let row_bytes = usize::try_from(columns.saturating_mul(colors).saturating_mul(bits).saturating_add(7) >> 3).unwrap_or(usize::MAX);
    if row_bytes == 0 || data.is_empty() || limit == 0 {
        return Ok(Vec::new());
    }
    let estimated_out = if predictor == 2 {
        data.len().div_ceil(row_bytes).saturating_mul(row_bytes)
    } else {
        let stride = row_bytes.saturating_add(1);
        let full_rows = data.len() / stride;
        let rem = data.len() % stride;
        let rows = if rem > 1 { full_rows + 1 } else { full_rows };
        rows.saturating_mul(row_bytes)
    };
    // Cap upfront reservation to `data.len()` so a small malformed input declaring huge `columns`
    // (or carrying an invalid PNG filter byte) cannot force a giant allocation before failing.
    let mut out = Vec::with_capacity(estimated_out.min(data.len()).min(limit));
    let mut pos = 0usize;
    let mut tiff_comp = Vec::new();
    while out.len() < limit {
        let png_filter = if predictor == 2 {
            None
        } else {
            let Some(&b) = data.get(pos) else { break };
            pos += 1;
            Some(b)
        };
        let raw = &data[pos.min(data.len())..pos.saturating_add(row_bytes).min(data.len())];
        pos += raw.len();
        if raw.is_empty() {
            break;
        }
        let parsed_filter = png_filter.map(PngFilter::from_byte).transpose()?;
        // Only the bytes that can reach the output are computed: a row wider than the limit is the last one.
        let want = row_bytes.min(limit - out.len());
        let row_start = out.len();
        out.resize(row_start + want, 0);
        let (before, row) = out.split_at_mut(row_start);
        match parsed_filter {
            None => tiff_row(raw, row, colors, bits, columns, row_bytes, &mut tiff_comp),
            Some(filter) => {
                let prev = if row_start == 0 { &[][..] } else { &before[row_start - row_bytes..] };
                png_row(raw, row, filter, pix_bytes, prev);
            }
        }
    }
    debug_assert!(out.len() <= limit);
    Ok(out)
}

#[inline(always)]
fn paeth_pred(left: u8, up: u8, up_left: u8) -> u8 {
    let a = i32::from(left);
    let b = i32::from(up);
    let c = i32::from(up_left);
    let p = a + b - c;
    let pa = (p - a).abs();
    let pb = (p - b).abs();
    let pc = (p - c).abs();
    if pa <= pb && pa <= pc {
        left
    } else if pb <= pc {
        up
    } else {
        up_left
    }
}

/// Decodes horizontal prefix-sum (`row[i] = row[i - N].wrapping_add(raw[i])`) with `N`-byte
/// pixel stride in registers so LLVM eliminates bounds checks and store-to-load stalls.
fn decode_sub_n<const N: usize>(raw: &[u8], row: &mut [u8]) {
    debug_assert_eq!(raw.len(), row.len());
    let mut acc = [0u8; N];
    let (r_chunks, r_rem) = raw.as_chunks::<N>();
    let (d_chunks, d_rem) = row.as_chunks_mut::<N>();
    for (d, r) in d_chunks.iter_mut().zip(r_chunks) {
        for k in 0..N {
            let v = acc[k].wrapping_add(r[k]);
            d[k] = v;
            acc[k] = v;
        }
    }
    for k in 0..r_rem.len() {
        d_rem[k] = acc[k].wrapping_add(r_rem[k]);
    }
}

fn decode_sub(raw: &[u8], row: &mut [u8], step: usize) {
    match step {
        1 => decode_sub_n::<1>(raw, row),
        2 => decode_sub_n::<2>(raw, row),
        3 => decode_sub_n::<3>(raw, row),
        4 => decode_sub_n::<4>(raw, row),
        _ => {
            let avail = raw.len();
            let head = step.min(avail);
            row[..head].copy_from_slice(&raw[..head]);
            for i in head..avail {
                row[i] = row[i - step].wrapping_add(raw[i]);
            }
        }
    }
}

fn decode_avg_n<const N: usize>(raw: &[u8], prev: &[u8], row: &mut [u8]) {
    debug_assert_eq!(raw.len(), prev.len());
    debug_assert_eq!(raw.len(), row.len());
    let mut left = [0u8; N];
    let (r_chunks, r_rem) = raw.as_chunks::<N>();
    let (p_chunks, p_rem) = prev.as_chunks::<N>();
    let (d_chunks, d_rem) = row.as_chunks_mut::<N>();
    for ((d, r), p) in d_chunks.iter_mut().zip(r_chunks).zip(p_chunks) {
        for k in 0..N {
            let avg = ((u16::from(p[k]) + u16::from(left[k])) >> 1) as u8;
            let v = avg.wrapping_add(r[k]);
            d[k] = v;
            left[k] = v;
        }
    }
    for k in 0..r_rem.len() {
        let avg = ((u16::from(p_rem[k]) + u16::from(left[k])) >> 1) as u8;
        d_rem[k] = avg.wrapping_add(r_rem[k]);
    }
}

fn decode_paeth_n<const N: usize>(raw: &[u8], prev: &[u8], row: &mut [u8]) {
    debug_assert_eq!(raw.len(), prev.len());
    debug_assert_eq!(raw.len(), row.len());
    let mut left = [0u8; N];
    let mut up_left = [0u8; N];
    let (r_chunks, r_rem) = raw.as_chunks::<N>();
    let (p_chunks, p_rem) = prev.as_chunks::<N>();
    let (d_chunks, d_rem) = row.as_chunks_mut::<N>();
    for ((d, r), p) in d_chunks.iter_mut().zip(r_chunks).zip(p_chunks) {
        for k in 0..N {
            let u = p[k];
            let v = paeth_pred(left[k], u, up_left[k]).wrapping_add(r[k]);
            d[k] = v;
            left[k] = v;
            up_left[k] = u;
        }
    }
    for k in 0..r_rem.len() {
        d_rem[k] = paeth_pred(left[k], p_rem[k], up_left[k]).wrapping_add(r_rem[k]);
    }
}

fn tiff_row(raw: &[u8], row: &mut [u8], colors: i64, bits: i64, columns: i64, row_bytes: usize, comp: &mut Vec<u8>) {
    let n = row.len();
    let colors_n = usize::try_from(colors).unwrap_or(usize::MAX);
    if bits == 1 && colors == 1 {
        let avail = raw.len().min(n);
        let mut inbuf: u8 = 0;
        for (slot, &r) in row[..avail].iter_mut().zip(&raw[..avail]) {
            let mut c = r ^ inbuf;
            c ^= c >> 1;
            c ^= c >> 2;
            c ^= c >> 4;
            inbuf = (c & 1) << 7;
            *slot = c;
        }
        if inbuf != 0 {
            row[avail..].fill(0xff);
        }
    } else if bits == 8 {
        let avail = raw.len().min(n);
        // Missing trailing bytes decode as 0 (`row[avail..]` stays zeroed).
        decode_sub(&raw[..avail], &mut row[..avail], colors_n);
    } else if bits == 16 {
        let bytes_per_pixel = colors_n.saturating_mul(2);
        let head = bytes_per_pixel.min(row_bytes);
        let head_copy = head.min(raw.len()).min(n);
        row[..head_copy].copy_from_slice(&raw[..head_copy]);
        let mut i = head;
        let fast_end = raw.len().min(n);
        while i + 1 < fast_end {
            let prev_i = i - bytes_per_pixel;
            let sum = (u32::from(raw[i]) << 8) + u32::from(raw[i + 1]) + (u32::from(row[prev_i]) << 8) + u32::from(row[prev_i + 1]);
            row[i] = (sum >> 8) as u8;
            row[i + 1] = sum as u8;
            i += 2;
        }
        while i < n {
            let prev_i = i - bytes_per_pixel;
            let sum = (u32::from(raw.get(i).copied().unwrap_or(0)) << 8)
                + u32::from(raw.get(i + 1).copied().unwrap_or(0))
                + (u32::from(at(row, prev_i)) << 8)
                + u32::from(at(row, prev_i + 1));
            put(row, i, (sum >> 8) as u8);
            put(row, i + 1, sum as u8);
            i += 2;
        }
    } else {
        let sh = |x: i32, n: i64| x.wrapping_shr(n as u32);
        let shl = |x: i32, n: i64| x.wrapping_shl(n as u32);
        let comp_len = colors_n.saturating_add(1).min(1 << 16);
        comp.clear();
        comp.resize(comp_len, 0);
        let bit_mask = shl(1, bits).wrapping_sub(1);
        let (mut inbuf, mut outbuf) = (0i32, 0i32);
        let (mut inbits, mut outbits) = (0i64, 0i64);
        let mut j = 0usize;
        let mut k = 0usize;
        'columns: for _ in 0..columns {
            for slot in comp.iter_mut().take(colors_n) {
                if inbits < bits {
                    inbuf = shl(inbuf, 8) | i32::from(raw.get(j).copied().unwrap_or(0));
                    j += 1;
                    inbits += 8;
                }
                *slot = (i32::from(*slot).wrapping_add(sh(inbuf, inbits - bits)) & bit_mask) as u8;
                inbits -= bits;
                outbuf = shl(outbuf, bits) | i32::from(*slot);
                outbits += bits;
                if outbits >= 8 {
                    put(row, k, (sh(outbuf, outbits - 8) & 0xff) as u8);
                    k += 1;
                    outbits -= 8;
                }
            }
            if k >= n {
                break 'columns;
            }
        }
        if outbits > 0 {
            let value = shl(outbuf, 8 - outbits).wrapping_add(inbuf & shl(1, 8 - outbits).wrapping_sub(1));
            put(row, k, value as u8);
        }
    }
}

fn png_row(raw: &[u8], row: &mut [u8], filter: PngFilter, pix: usize, prev: &[u8]) {
    // Missing trailing bytes decode as 0 (`row[avail..]` stays zeroed).
    let avail = raw.len().min(row.len());
    let raw = &raw[..avail];
    let row = &mut row[..avail];
    match filter {
        PngFilter::None => {
            row.copy_from_slice(raw);
        }
        PngFilter::Sub => {
            decode_sub(raw, row, pix);
        }
        PngFilter::Up => {
            if prev.is_empty() {
                row.copy_from_slice(raw);
            } else {
                let prev = &prev[..avail];
                for ((dst, &r), &u) in row.iter_mut().zip(raw).zip(prev) {
                    *dst = u.wrapping_add(r);
                }
            }
        }
        PngFilter::Average => {
            if prev.is_empty() {
                let head = pix.min(avail);
                row[..head].copy_from_slice(&raw[..head]);
                for i in head..avail {
                    row[i] = (row[i - pix] >> 1).wrapping_add(raw[i]);
                }
            } else {
                let prev = &prev[..avail];
                match pix {
                    1 => decode_avg_n::<1>(raw, prev, row),
                    2 => decode_avg_n::<2>(raw, prev, row),
                    3 => decode_avg_n::<3>(raw, prev, row),
                    4 => decode_avg_n::<4>(raw, prev, row),
                    _ => {
                        let head = pix.min(avail);
                        for ((dst, &r), &u) in row[..head].iter_mut().zip(&raw[..head]).zip(&prev[..head]) {
                            *dst = (u >> 1).wrapping_add(r);
                        }
                        for i in head..avail {
                            let avg = ((u16::from(prev[i]) + u16::from(row[i - pix])) >> 1) as u8;
                            row[i] = avg.wrapping_add(raw[i]);
                        }
                    }
                }
            }
        }
        PngFilter::Paeth => {
            if prev.is_empty() {
                // With `up == 0` and `up_left == 0`, `pa = 0 <= pb = pc = left`, so Paeth reduces to Sub.
                decode_sub(raw, row, pix);
            } else {
                let prev = &prev[..avail];
                match pix {
                    1 => decode_paeth_n::<1>(raw, prev, row),
                    2 => decode_paeth_n::<2>(raw, prev, row),
                    3 => decode_paeth_n::<3>(raw, prev, row),
                    4 => decode_paeth_n::<4>(raw, prev, row),
                    _ => {
                        let head = pix.min(avail);
                        for ((dst, &r), &u) in row[..head].iter_mut().zip(&raw[..head]).zip(&prev[..head]) {
                            *dst = u.wrapping_add(r);
                        }
                        for i in head..avail {
                            let base = paeth_pred(row[i - pix], prev[i], prev[i - pix]);
                            row[i] = base.wrapping_add(raw[i]);
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Verbatim reference of the pre-optimization `png_row` + `tiff_row` to prove bit-exact parity
    /// on full rows, truncated rows, first rows, odd limits, and every filter/bit-depth.
    fn reference_decode(data: &[u8], params: &PredictorParams, limit: usize) -> Result<Vec<u8>, CodecError> {
        let lim = limit.saturating_add(1);
        let predictor = params.predictor;
        if predictor <= 1 {
            return crate::check_output(data[..data.len().min(lim)].to_vec(), limit);
        }
        if predictor != 2 && !(10..=15).contains(&predictor) {
            return Err(CodecError::Format(format!("Unsupported predictor: {predictor}")));
        }
        let pick = |value: i64, default: i64| if value > 0 { value } else { default };
        let colors = pick(params.colors, 1);
        let bits = pick(params.bits_per_component, 8);
        let columns = pick(params.columns, 1);
        let pix_bytes = usize::try_from((colors.saturating_mul(bits).saturating_add(7)) >> 3).unwrap_or(usize::MAX);
        let row_bytes = usize::try_from(columns.saturating_mul(colors).saturating_mul(bits).saturating_add(7) >> 3).unwrap_or(usize::MAX);
        let mut out = Vec::new();
        let mut pos = 0usize;
        let mut prev_row: Vec<u8> = Vec::new();
        while out.len() < lim {
            let png_filter = if predictor == 2 {
                None
            } else {
                let Some(&b) = data.get(pos) else { break };
                pos += 1;
                Some(b)
            };
            let raw = &data[pos.min(data.len())..pos.saturating_add(row_bytes).min(data.len())];
            pos += raw.len();
            if raw.is_empty() {
                break;
            }
            let n = row_bytes.min(lim - out.len());
            let mut row = vec![0u8; n];
            let raw_at = |i: usize| raw.get(i).copied();
            match png_filter {
                None => {
                    let colors_n = usize::try_from(colors).unwrap_or(usize::MAX);
                    if bits == 1 && colors == 1 {
                        let mut inbuf: u8 = 0;
                        for (i, slot) in row.iter_mut().enumerate() {
                            let mut c = raw_at(i).unwrap_or(0) ^ inbuf;
                            c ^= c >> 1;
                            c ^= c >> 2;
                            c ^= c >> 4;
                            inbuf = (c & 1) << 7;
                            *slot = c;
                        }
                    } else if bits == 8 {
                        let head = colors_n.min(row_bytes);
                        for (i, slot) in row.iter_mut().enumerate().take(head) {
                            *slot = raw_at(i).unwrap_or(0);
                        }
                        for i in head..n {
                            row[i] = raw_at(i).map_or(0, |r| row[i - colors_n].wrapping_add(r));
                        }
                    } else if bits == 16 {
                        let bytes_per_pixel = colors_n.saturating_mul(2);
                        let head = bytes_per_pixel.min(row_bytes);
                        for (i, slot) in row.iter_mut().enumerate().take(head) {
                            *slot = raw_at(i).unwrap_or(0);
                        }
                        let mut i = head;
                        while i < row_bytes && i < n {
                            let sum = (u32::from(raw_at(i).unwrap_or(0)) << 8)
                                + u32::from(raw_at(i + 1).unwrap_or(0))
                                + (u32::from(at(&row, i - bytes_per_pixel)) << 8)
                                + u32::from(at(&row, i + 1 - bytes_per_pixel));
                            put(&mut row, i, (sum >> 8) as u8);
                            put(&mut row, i + 1, sum as u8);
                            i += 2;
                        }
                    } else {
                        let sh = |x: i32, shift: i64| x.wrapping_shr(shift as u32);
                        let shl = |x: i32, shift: i64| x.wrapping_shl(shift as u32);
                        let mut comp = vec![0u8; colors_n.saturating_add(1).min(1 << 16)];
                        let bit_mask = shl(1, bits).wrapping_sub(1);
                        let (mut inbuf, mut outbuf) = (0i32, 0i32);
                        let (mut inbits, mut outbits) = (0i64, 0i64);
                        let mut j = 0usize;
                        let mut k = 0usize;
                        'columns: for _ in 0..columns {
                            for slot in comp.iter_mut().take(colors_n) {
                                if inbits < bits {
                                    inbuf = shl(inbuf, 8) | i32::from(raw_at(j).unwrap_or(0));
                                    j += 1;
                                    inbits += 8;
                                }
                                *slot = (i32::from(*slot).wrapping_add(sh(inbuf, inbits - bits)) & bit_mask) as u8;
                                inbits -= bits;
                                outbuf = shl(outbuf, bits) | i32::from(*slot);
                                outbits += bits;
                                if outbits >= 8 {
                                    put(&mut row, k, (sh(outbuf, outbits - 8) & 0xff) as u8);
                                    k += 1;
                                    outbits -= 8;
                                }
                            }
                            if k >= n {
                                break 'columns;
                            }
                        }
                        if outbits > 0 {
                            let value = shl(outbuf, 8 - outbits).wrapping_add(inbuf & shl(1, 8 - outbits).wrapping_sub(1));
                            put(&mut row, k, value as u8);
                        }
                    }
                }
                Some(filter) => {
                    let up_at = |i: usize| prev_row.get(i).copied().unwrap_or(0);
                    let head = pix_bytes.min(n);
                    match filter {
                        0 => {
                            for (i, slot) in row.iter_mut().enumerate() {
                                *slot = raw_at(i).unwrap_or(0);
                            }
                        }
                        1 => {
                            for (i, slot) in row.iter_mut().enumerate().take(head) {
                                *slot = raw_at(i).unwrap_or(0);
                            }
                            for i in head..n {
                                row[i] = raw_at(i).map_or(0, |r| row[i - pix_bytes].wrapping_add(r));
                            }
                        }
                        2 => {
                            for (i, slot) in row.iter_mut().enumerate() {
                                *slot = raw_at(i).map_or(0, |r| up_at(i).wrapping_add(r));
                            }
                        }
                        3 => {
                            for (i, slot) in row.iter_mut().enumerate().take(head) {
                                *slot = raw_at(i).map_or(0, |r| (up_at(i) >> 1).wrapping_add(r));
                            }
                            for i in head..n {
                                row[i] = raw_at(i).map_or(0, |r| {
                                    let avg = ((u16::from(up_at(i)) + u16::from(row[i - pix_bytes])) >> 1) as u8;
                                    avg.wrapping_add(r)
                                });
                            }
                        }
                        4 => {
                            for (i, slot) in row.iter_mut().enumerate().take(head) {
                                *slot = raw_at(i).map_or(0, |r| up_at(i).wrapping_add(r));
                            }
                            for i in head..n {
                                let up = i32::from(up_at(i));
                                let up_left = i32::from(up_at(i - pix_bytes));
                                let left = i32::from(row[i - pix_bytes]);
                                let p = left + up - up_left;
                                let pa = (p - left).abs();
                                let pb = (p - up).abs();
                                let pc = (p - up_left).abs();
                                let base = if pa <= pb && pa <= pc {
                                    left
                                } else if pb <= pc {
                                    up
                                } else {
                                    up_left
                                };
                                row[i] = raw_at(i).map_or(0, |r| (base as u8).wrapping_add(r));
                            }
                        }
                        other => return Err(CodecError::Format(format!("Unsupported predictor: {other}"))),
                    }
                }
            }
            out.extend_from_slice(&row);
            prev_row = row;
        }
        out.truncate(lim);
        crate::check_output(out, limit)
    }

    #[test]
    fn truncated_png_rows_match_reference_for_every_filter_on_first_and_subsequent_rows() {
        for colors in [1, 2, 3, 4, 5, 6] {
            let params = PredictorParams { predictor: 15, colors, bits_per_component: 8, columns: 4 };
            let row_bytes = (colors * 4) as usize;
            let row0: Vec<u8> = (0..row_bytes).map(|i| ((i * 19 + 7) & 0xff) as u8).collect();
            let row1: Vec<u8> = (0..row_bytes).map(|i| ((i * 37 + 13) & 0xff) as u8).collect();
            for f0 in 0u8..=4 {
                // Single truncated row 0 (no prev_row).
                for cut in 0..=row_bytes {
                    let mut data = Vec::with_capacity(1 + cut);
                    data.push(f0);
                    data.extend_from_slice(&row0[..cut]);
                    assert_eq!(decode(&data, &params, 1024), reference_decode(&data, &params, 1024), "colors={colors} row0 filter={f0} cut={cut}");
                }
                // Full row 0 followed by truncated row 1 with every filter.
                for f1 in 0u8..=4 {
                    for cut in 0..=row_bytes {
                        let mut data = Vec::with_capacity(1 + row_bytes + 1 + cut);
                        data.push(f0);
                        data.extend_from_slice(&row0);
                        data.push(f1);
                        data.extend_from_slice(&row1[..cut]);
                        assert_eq!(decode(&data, &params, 1024), reference_decode(&data, &params, 1024), "colors={colors} f0={f0} f1={f1} cut={cut}");
                    }
                }
            }
        }
    }

    #[test]
    fn truncated_tiff_rows_and_limits_match_reference_across_bit_depths() {
        let cases = [
            PredictorParams { predictor: 2, colors: 1, bits_per_component: 1, columns: 40 },
            PredictorParams { predictor: 2, colors: 3, bits_per_component: 1, columns: 11 },
            PredictorParams { predictor: 2, colors: 3, bits_per_component: 2, columns: 9 },
            PredictorParams { predictor: 2, colors: 3, bits_per_component: 4, columns: 7 },
            PredictorParams { predictor: 2, colors: 1, bits_per_component: 8, columns: 9 },
            PredictorParams { predictor: 2, colors: 3, bits_per_component: 8, columns: 5 },
            PredictorParams { predictor: 2, colors: 4, bits_per_component: 8, columns: 4 },
            PredictorParams { predictor: 2, colors: 6, bits_per_component: 8, columns: 3 },
            PredictorParams { predictor: 2, colors: 3, bits_per_component: 12, columns: 4 },
            PredictorParams { predictor: 2, colors: 3, bits_per_component: 16, columns: 4 },
        ];
        // Include odd bytes with LSB 1 so 1-bit TIFF tests `inbuf = 0x80` carry into truncated tail.
        let payload: Vec<u8> = (0..64u8).map(|i| i.wrapping_mul(29).wrapping_add(1)).collect();
        for p in cases {
            for len in 0..=payload.len() {
                for limit in [0, 1, 5, 7, 12, 23, 24, 128] {
                    assert_eq!(decode(&payload[..len], &p, limit), reference_decode(&payload[..len], &p, limit), "params={p:?} len={len} limit={limit}");
                }
            }
        }
    }

    #[test]
    fn malformed_huge_columns_with_bad_filter_or_tiny_limit_fails_closed() {
        let huge = PredictorParams { predictor: 15, colors: 3, bits_per_component: 8, columns: 100_000_000 };
        assert!(matches!(decode(&[99, 1, 2, 3], &huge, usize::MAX), Err(CodecError::Format(_))));
        assert!(matches!(decode(&[0, 1], &huge, 3), Err(CodecError::ResourceLimit { limit: 3 })));
        // Trailing lone filter byte with no payload bytes produces empty output without error.
        assert_eq!(decode(&[99], &huge, 16), Ok(Vec::new()));
        // Zero and negative parameters fall back to defaults identically to reference_decode.
        let defaulted = PredictorParams { predictor: 15, colors: -3, bits_per_component: 0, columns: -10 };
        let sample = [1u8, 10, 2, 20, 4, 30];
        assert_eq!(decode(&sample, &defaulted, usize::MAX), reference_decode(&sample, &defaulted, usize::MAX));
        // Extreme saturating i64::MAX layout values fail closed under small limits without overflow or OOM.
        for extreme in [
            PredictorParams { predictor: 15, colors: i64::MAX, bits_per_component: 8, columns: 1 },
            PredictorParams { predictor: 15, colors: 1, bits_per_component: i64::MAX, columns: 1 },
            PredictorParams { predictor: 2, colors: 1, bits_per_component: 8, columns: i64::MAX },
            PredictorParams { predictor: 2, colors: 1, bits_per_component: 16, columns: i64::MAX },
            PredictorParams { predictor: 2, colors: 1, bits_per_component: 2, columns: i64::MAX },
            PredictorParams { predictor: 2, colors: i64::MAX, bits_per_component: 16, columns: 1 },
        ] {
            let input = [1u8, 11, 22, 33, 44];
            assert_eq!(decode(&input, &extreme, 16), Err(CodecError::ResourceLimit { limit: 16 }), "extreme={extreme:?}");
            assert_eq!(decode(&[], &extreme, 0), Ok(Vec::new()), "empty extreme={extreme:?}");
        }
    }
}
