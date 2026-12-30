//! Pure `#![no_std]` + `alloc` codecs for Xbox 360 bare-metal PowerPC:
//! - BZip2 decompression via pure-Rust `#![no_std]` `libbz2-rs-sys` (for DELTARUNE `2zoq` textures!)
//! - PNG RGBA8 decoder on top of our pure-Rust `crate::inflate::inflate_zlib`
//! - RIFF WAV (PCM8/16/24/32 + IEEE-754 float32) audio decoder

use crate::inflate::inflate_zlib;
use crate::{Error, Result};
use alloc::format;
use alloc::vec;
use alloc::vec::Vec;

/// Decompress a BZip2 (`BZh...`) stream using pure-Rust `#![no_std]` `libbz2-rs-sys`.
pub fn decompress_bzip2(input: &[u8], max_out: usize) -> Result<Vec<u8>> {
    use core::ffi::{c_char, c_uint};
    use libbz2_rs_sys::{
        bz_stream, BZ2_bzDecompress, BZ2_bzDecompressEnd, BZ2_bzDecompressInit, BZ_OK,
        BZ_STREAM_END,
    };

    let mut strm: bz_stream = unsafe { core::mem::zeroed() };
    let rc = unsafe { BZ2_bzDecompressInit(&mut strm, 0, 0) };
    if rc != BZ_OK {
        return Err(Error::new(format!("BZ2_bzDecompressInit failed: {rc}")));
    }

    strm.next_in = input.as_ptr() as *mut c_char;
    strm.avail_in = input.len() as c_uint;

    let mut out = Vec::new();
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        strm.next_out = chunk.as_mut_ptr() as *mut c_char;
        strm.avail_out = chunk.len() as c_uint;
        let ret = unsafe { BZ2_bzDecompress(&mut strm) };
        let produced = chunk.len() - (strm.avail_out as usize);
        if out.len().saturating_add(produced) > max_out {
            unsafe { BZ2_bzDecompressEnd(&mut strm) };
            return Err(Error::new("bzip2 texture exceeds size limit"));
        }
        out.extend_from_slice(&chunk[..produced]);
        if ret == BZ_STREAM_END {
            break;
        }
        if ret != BZ_OK {
            unsafe { BZ2_bzDecompressEnd(&mut strm) };
            return Err(Error::new(format!("BZ2_bzDecompress failed: {ret}")));
        }
        if produced == 0 && strm.avail_in == 0 {
            break;
        }
    }
    unsafe { BZ2_bzDecompressEnd(&mut strm) };
    Ok(out)
}

/// Pure `#![no_std]` PNG RGBA8 decoder (supports 8-bit Gray/RGB/Indexed/GrayAlpha/RGBA + tRNS + all 5 scanline filters).
pub fn decode_png_rgba8(data: &[u8]) -> Result<(usize, usize, Vec<u8>)> {
    if data.len() < 8 || &data[..8] != b"\x89PNG\r\n\x1a\n" {
        return Err(Error::new("invalid PNG signature"));
    }
    let mut pos = 8usize;
    let mut width = 0usize;
    let mut height = 0usize;
    let mut bit_depth = 0u8;
    let mut color_type = 0u8;
    let mut interlace = 0u8;
    let mut palette: Vec<[u8; 3]> = Vec::new();
    let mut trns: Vec<u8> = Vec::new();
    let mut idat = Vec::new();

    while pos + 12 <= data.len() {
        let len = u32::from_be_bytes(data[pos..pos + 4].try_into().unwrap()) as usize;
        let kind = &data[pos + 4..pos + 8];
        let body_start = pos + 8;
        let body_end = body_start.checked_add(len).ok_or_else(|| Error::new("PNG chunk overflow"))?;
        if body_end + 4 > data.len() {
            return Err(Error::new("truncated PNG chunk"));
        }
        let body = &data[body_start..body_end];
        match kind {
            b"IHDR" => {
                if body.len() < 13 {
                    return Err(Error::new("truncated IHDR"));
                }
                width = u32::from_be_bytes(body[0..4].try_into().unwrap()) as usize;
                height = u32::from_be_bytes(body[4..8].try_into().unwrap()) as usize;
                bit_depth = body[8];
                color_type = body[9];
                interlace = body[12];
            }
            b"PLTE" => {
                for rgb in body.chunks_exact(3) {
                    palette.push([rgb[0], rgb[1], rgb[2]]);
                }
            }
            b"tRNS" => {
                trns.extend_from_slice(body);
            }
            b"IDAT" => {
                idat.extend_from_slice(body);
            }
            b"IEND" => break,
            _ => {}
        }
        pos = body_end + 4;
    }

    if width == 0 || height == 0 || interlace != 0 {
        return Err(Error::new("unsupported PNG dimensions or Adam7 interlacing"));
    }
    if bit_depth != 8 && bit_depth != 16 {
        return Err(Error::new(format!("unsupported PNG bit depth {bit_depth}")));
    }
    let samples = match color_type {
        0 => 1usize,
        2 => 3,
        3 => 1,
        4 => 2,
        6 => 4,
        _ => return Err(Error::new(format!("unsupported PNG color type {color_type}"))),
    };
    let bpp = samples * ((bit_depth as usize) / 8);
    let stride = width.checked_mul(bpp).ok_or_else(|| Error::new("PNG stride overflow"))?;
    let raw = inflate_zlib(&idat, height * (stride + 1))
        .map_err(|e| Error::new(format!("PNG inflate: {e}")))?;
    if raw.len() < height * (stride + 1) {
        return Err(Error::new("truncated PNG scanlines"));
    }

    let mut prev = vec![0u8; stride];
    let mut cur = vec![0u8; stride];
    let mut rgba = Vec::with_capacity(width * height * 4);

    #[inline]
    fn paeth(a: u8, b: u8, c: u8) -> u8 {
        let (a, b, c) = (a as i32, b as i32, c as i32);
        let p = a + b - c;
        let pa = (p - a).abs();
        let pb = (p - b).abs();
        let pc = (p - c).abs();
        if pa <= pb && pa <= pc {
            a as u8
        } else if pb <= pc {
            b as u8
        } else {
            c as u8
        }
    }

    for y in 0..height {
        let row = &raw[y * (stride + 1)..(y + 1) * (stride + 1)];
        let filter = row[0];
        let src = &row[1..];
        for i in 0..stride {
            let a = if i >= bpp { cur[i - bpp] } else { 0 };
            let b = prev[i];
            let c = if i >= bpp { prev[i - bpp] } else { 0 };
            cur[i] = match filter {
                0 => src[i],
                1 => src[i].wrapping_add(a),
                2 => src[i].wrapping_add(b),
                3 => src[i].wrapping_add(((a as u16 + b as u16) >> 1) as u8),
                4 => src[i].wrapping_add(paeth(a, b, c)),
                _ => return Err(Error::new(format!("invalid PNG filter {filter}"))),
            };
        }

        let step = if bit_depth == 16 { 2 } else { 1 };
        for x in 0..width {
            let o = x * bpp;
            let px = match color_type {
                0 => {
                    let g = cur[o];
                    [g, g, g, 255]
                }
                2 => [cur[o], cur[o + step], cur[o + 2 * step], 255],
                3 => {
                    let idx = cur[o] as usize;
                    let rgb = palette.get(idx).copied().unwrap_or([0, 0, 0]);
                    let a = trns.get(idx).copied().unwrap_or(255);
                    [rgb[0], rgb[1], rgb[2], a]
                }
                4 => {
                    let g = cur[o];
                    let a = cur[o + step];
                    [g, g, g, a]
                }
                6 => [cur[o], cur[o + step], cur[o + 2 * step], cur[o + 3 * step]],
                _ => [0, 0, 0, 255],
            };
            rgba.extend_from_slice(&px);
        }
        core::mem::swap(&mut prev, &mut cur);
    }

    Ok((width, height, rgba))
}

/// Pure `#![no_std]` RIFF WAV decoder -> `(sample_rate, channels, f32 samples in [-1, 1])`.
pub fn decode_wav_f32(bytes: &[u8]) -> Result<(u32, u16, Vec<f32>)> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(Error::new("invalid RIFF WAVE header"));
    }
    let mut pos = 12usize;
    let mut fmt_tag = 1u16;
    let mut channels = 1u16;
    let mut sample_rate = 44_100u32;
    let mut bits_per_sample = 16u16;
    let mut data_slice: Option<&[u8]> = None;

    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().unwrap()) as usize;
        let start = pos + 8;
        let end = start.saturating_add(size).min(bytes.len());
        let body = &bytes[start..end];
        if id == b"fmt " && body.len() >= 16 {
            fmt_tag = u16::from_le_bytes([body[0], body[1]]);
            channels = u16::from_le_bytes([body[2], body[3]]);
            sample_rate = u32::from_le_bytes([body[4], body[5], body[6], body[7]]);
            bits_per_sample = u16::from_le_bytes([body[14], body[15]]);
        } else if id == b"data" {
            data_slice = Some(body);
        }
        pos = start.saturating_add((size + 1) & !1);
    }

    let pcm = data_slice.ok_or_else(|| Error::new("WAV missing data chunk"))?;
    let mut out = Vec::new();
    match (fmt_tag, bits_per_sample) {
        (3, 32) => {
            for c in pcm.chunks_exact(4) {
                out.push(f32::from_le_bytes([c[0], c[1], c[2], c[3]]));
            }
        }
        (1, 8) => {
            for &b in pcm {
                out.push((b as f32 - 128.0) / 128.0);
            }
        }
        (1, 16) => {
            for c in pcm.chunks_exact(2) {
                out.push(i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0);
            }
        }
        (1, 24) => {
            for c in pcm.chunks_exact(3) {
                let s = ((c[0] as i32) | ((c[1] as i32) << 8) | ((c[2] as i32) << 16)) << 8 >> 8;
                out.push(s as f32 / 8_388_608.0);
            }
        }
        (1, 32) => {
            for c in pcm.chunks_exact(4) {
                out.push(i32::from_le_bytes([c[0], c[1], c[2], c[3]]) as f32 / 2_147_483_648.0);
            }
        }
        _ => {
            return Err(Error::new(format!(
                "unsupported WAV format tag={fmt_tag} bits={bits_per_sample}"
            )))
        }
    }
    Ok((sample_rate, channels.max(1), out))
}
