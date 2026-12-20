//! CRC-32C (Castagnoli), FORMAT.md §2: reflected polynomial `0x82F63B78`, init and final
//! XOR `0xFFFF_FFFF`. Uses runtime-detected hardware CRC-32C (`aarch64` `crc`, `x86_64` `sse4.2`)
//! with compile-time Slicing-by-8 tables as the portable fallback.

use crate::schema::frame::CRC32C_POLY_REFLECTED;

const fn tables() -> [[u32; 256]; 8] {
    let mut t = [[0u32; 256]; 8];
    let mut i = 0;
    while i < 256 {
        let mut crc = i as u32;
        let mut bit = 0;
        while bit < 8 {
            crc = if crc & 1 == 1 { (crc >> 1) ^ CRC32C_POLY_REFLECTED } else { crc >> 1 };
            bit += 1;
        }
        t[0][i] = crc;
        i += 1;
    }
    let mut k = 1;
    while k < 8 {
        let mut i = 0;
        while i < 256 {
            let prev = t[k - 1][i];
            t[k][i] = (prev >> 8) ^ t[0][(prev & 0xff) as usize];
            i += 1;
        }
        k += 1;
    }
    t
}

static TABLES: [[u32; 256]; 8] = tables();

/// CRC-32C of `data`.
pub fn crc32c(data: &[u8]) -> u32 {
    !update(!0, data)
}

fn update(crc: u32, data: &[u8]) -> u32 {
    #[cfg(target_arch = "aarch64")]
    if std::arch::is_aarch64_feature_detected!("crc") {
        // SAFETY: `std::arch::is_aarch64_feature_detected!("crc")` confirmed hardware CRC-32C instructions are available.
        return unsafe { update_aarch64(crc, data) };
    }
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("sse4.2") {
        // SAFETY: `std::arch::is_x86_feature_detected!("sse4.2")` confirmed SSE4.2 CRC-32C instructions are available.
        return unsafe { update_sse42(crc, data) };
    }
    update_sw(crc, data)
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "crc")]
fn update_aarch64(mut crc: u32, data: &[u8]) -> u32 {
    use core::arch::aarch64::__crc32cb;
    use core::arch::aarch64::__crc32cd;
    use core::arch::aarch64::__crc32ch;
    use core::arch::aarch64::__crc32cw;

    let (chunks, mut rem) = data.as_chunks::<8>();
    for c in chunks {
        crc = __crc32cd(crc, u64::from_le_bytes(*c));
    }
    if let Some((c, rest)) = rem.split_first_chunk::<4>() {
        crc = __crc32cw(crc, u32::from_le_bytes(*c));
        rem = rest;
    }
    if let Some((c, rest)) = rem.split_first_chunk::<2>() {
        crc = __crc32ch(crc, u16::from_le_bytes(*c));
        rem = rest;
    }
    if let Some(&b) = rem.first() {
        crc = __crc32cb(crc, b);
    }
    crc
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse4.2")]
fn update_sse42(mut crc: u32, data: &[u8]) -> u32 {
    use core::arch::x86_64::_mm_crc32_u8;
    use core::arch::x86_64::_mm_crc32_u16;
    use core::arch::x86_64::_mm_crc32_u32;
    use core::arch::x86_64::_mm_crc32_u64;

    let (chunks, mut rem) = data.as_chunks::<8>();
    for c in chunks {
        crc = _mm_crc32_u64(u64::from(crc), u64::from_le_bytes(*c)) as u32;
    }
    if let Some((c, rest)) = rem.split_first_chunk::<4>() {
        crc = _mm_crc32_u32(crc, u32::from_le_bytes(*c));
        rem = rest;
    }
    if let Some((c, rest)) = rem.split_first_chunk::<2>() {
        crc = _mm_crc32_u16(crc, u16::from_le_bytes(*c));
        rem = rest;
    }
    if let Some(&b) = rem.first() {
        crc = _mm_crc32_u8(crc, b);
    }
    crc
}

fn update_sw(mut crc: u32, data: &[u8]) -> u32 {
    let t = &TABLES;
    let (chunks, remainder) = data.as_chunks::<8>();
    for c in chunks {
        let lo = crc ^ u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
        let hi = u32::from_le_bytes([c[4], c[5], c[6], c[7]]);
        crc = t[7][(lo & 0xff) as usize]
            ^ t[6][((lo >> 8) & 0xff) as usize]
            ^ t[5][((lo >> 16) & 0xff) as usize]
            ^ t[4][(lo >> 24) as usize]
            ^ t[3][(hi & 0xff) as usize]
            ^ t[2][((hi >> 8) & 0xff) as usize]
            ^ t[1][((hi >> 16) & 0xff) as usize]
            ^ t[0][(hi >> 24) as usize];
    }
    for &b in remainder {
        crc = t[0][((crc ^ u32::from(b)) & 0xff) as usize] ^ (crc >> 8);
    }
    crc
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::frame::CRC32C_CHECK;

    #[test]
    fn check_value_and_bitwise_agreement() {
        assert_eq!(crc32c(b"123456789"), CRC32C_CHECK);
        assert_eq!(!update_sw(!0, b"123456789"), CRC32C_CHECK);
        let data: Vec<u8> = (0..1000u32).map(|i| (i * 31 % 251) as u8).collect();
        for n in [0, 1, 7, 8, 9, 63, 1000] {
            let mut crc = u32::MAX;
            for &byte in &data[..n] {
                crc ^= u32::from(byte);
                for _ in 0..8 {
                    crc = if crc & 1 == 1 { (crc >> 1) ^ CRC32C_POLY_REFLECTED } else { crc >> 1 };
                }
            }
            assert_eq!(crc32c(&data[..n]), !crc, "{n}");
            assert_eq!(!update_sw(!0, &data[..n]), !crc, "sw {n}");
        }
    }

    #[test]
    fn hardware_and_software_agree_across_lengths_and_alignments() {
        let mut buf = vec![0u8; 4096 + 8];
        let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
        for byte in &mut buf {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            *byte = (state >> 56) as u8;
        }
        for align in 0..8 {
            for len in 0..=4096 {
                let slice = &buf[align..align + len];
                assert_eq!(crc32c(slice), !update_sw(!0, slice), "align={align}, len={len}");
            }
        }
        for seed in [0u32, 0x1234_5678, 0xdead_beef, u32::MAX] {
            for len in 0..=64 {
                let slice = &buf[3..3 + len];
                assert_eq!(update(seed, slice), update_sw(seed, slice), "seed={seed:#x}, len={len}");
            }
        }
    }
}
