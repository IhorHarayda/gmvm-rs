//! Pure-Rust zero-dependency RFC 1950 (Zlib) & RFC 1951 (DEFLATE) Inflater + IEEE CRC-32.
//!
//! Used by `gmpk.rs` to stream-decompress 64 KiB game chunks on Xbox 360 / x86_64 / ARM64
//! with zero C dependencies and bounded memory usage.

#[cfg(target_os = "none")]
#[allow(unused_imports)]
use crate::{float_ext::FloatMath as _, std};
#[cfg(target_os = "none")]
#[allow(unused_imports)]
use alloc::{borrow::ToOwned, boxed::Box, format, string::{String, ToString}, vec, vec::Vec};
use std::io;

pub fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
    bit_buf: u64,
    bits_left: u32,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            bit_buf: 0,
            bits_left: 0,
        }
    }

    #[inline]
    fn fill(&mut self, need: u32) {
        while self.bits_left < need && self.pos < self.data.len() {
            self.bit_buf |= u64::from(self.data[self.pos]) << self.bits_left;
            self.pos += 1;
            self.bits_left += 8;
        }
    }

    #[inline]
    fn read_bits(&mut self, n: u32) -> io::Result<u32> {
        if n == 0 {
            return Ok(0);
        }
        self.fill(n);
        if self.bits_left < n {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "deflate eof"));
        }
        let val = (self.bit_buf & ((1u64 << n) - 1)) as u32;
        self.bit_buf >>= n;
        self.bits_left -= n;
        Ok(val)
    }

    fn align_byte(&mut self) {
        let drop = self.bits_left & 7;
        self.bit_buf >>= drop;
        self.bits_left -= drop;
    }

    fn read_u16_le(&mut self) -> io::Result<u16> {
        self.align_byte();
        let lo = self.read_bits(8)? as u16;
        let hi = self.read_bits(8)? as u16;
        Ok(lo | (hi << 8))
    }

    fn read_exact_aligned(&mut self, dst: &mut [u8]) -> io::Result<()> {
        self.align_byte();
        let mut i = 0;
        while i < dst.len() && self.bits_left >= 8 {
            dst[i] = (self.bit_buf & 0xFF) as u8;
            self.bit_buf >>= 8;
            self.bits_left -= 8;
            i += 1;
        }
        let rem = dst.len() - i;
        if self.pos + rem > self.data.len() {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "deflate stored eof"));
        }
        dst[i..].copy_from_slice(&self.data[self.pos..self.pos + rem]);
        self.pos += rem;
        Ok(())
    }
}

struct HuffTable {
    counts: [u16; 16],
    symbols: Vec<u16>,
    max_bits: u32,
    fast: Vec<(u16, u8)>, // (sym, len) indexed by reversed 9-bit code
}

const FAST_BITS: u32 = 9;

fn rev_bits(mut v: u32, bits: u32) -> usize {
    let mut r = 0u32;
    for _ in 0..bits {
        r = (r << 1) | (v & 1);
        v >>= 1;
    }
    r as usize
}

impl HuffTable {
    fn build(lengths: &[u8]) -> io::Result<Self> {
        let mut counts = [0u16; 16];
        let mut max_bits = 0u32;
        for &l in lengths {
            if l > 15 {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid huffman length"));
            }
            if l > 0 {
                counts[l as usize] += 1;
                max_bits = max_bits.max(l as u32);
            }
        }
        let mut offsets = [0usize; 16];
        let mut total = 0usize;
        for b in 1..=15 {
            offsets[b] = total;
            total += counts[b] as usize;
        }
        let mut symbols = vec![0u16; total];
        let mut write_off = offsets;
        for (sym, &l) in lengths.iter().enumerate() {
            if l > 0 {
                symbols[write_off[l as usize]] = sym as u16;
                write_off[l as usize] += 1;
            }
        }

        let mut fast = vec![(0u16, 0u8); 1usize << FAST_BITS];
        let mut code = 0u32;
        for bits in 1..=15u32 {
            let cnt = counts[bits as usize] as u32;
            if bits <= FAST_BITS {
                for i in 0..cnt {
                    let sym = symbols[offsets[bits as usize] + i as usize];
                    let rev = rev_bits(code + i, bits);
                    let step = 1usize << bits;
                    let mut idx = rev;
                    while idx < fast.len() {
                        fast[idx] = (sym, bits as u8);
                        idx += step;
                    }
                }
            }
            code = (code + cnt) << 1;
        }

        Ok(Self {
            counts,
            symbols,
            max_bits,
            fast,
        })
    }

    #[inline]
    fn decode(&self, br: &mut BitReader<'_>) -> io::Result<u16> {
        br.fill(FAST_BITS);
        let peek = (br.bit_buf & ((1u64 << FAST_BITS) - 1)) as usize;
        let (sym, len) = self.fast[peek];
        if len > 0 && br.bits_left >= len as u32 {
            br.bit_buf >>= len;
            br.bits_left -= len as u32;
            return Ok(sym);
        }
        // Slow canonical path for >9-bit codes
        let mut code = 0i32;
        let mut first = 0i32;
        let mut index = 0usize;
        for bits in 1..=self.max_bits {
            code = (code << 1) | (br.read_bits(1)? as i32);
            let cnt = self.counts[bits as usize] as i32;
            if code - cnt < first {
                return Ok(self.symbols[index + (code - first) as usize]);
            }
            index += cnt as usize;
            first = (first + cnt) << 1;
        }
        Err(io::Error::new(io::ErrorKind::InvalidData, "invalid deflate huffman code"))
    }
}

const LEN_BASE: [usize; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31,
    35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258,
];
const LEN_EXTRA: [u32; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2,
    3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [usize; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193,
    257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u32; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6,
    7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13,
];
const CL_ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

/// Decompress an RFC 1950 Zlib-wrapped DEFLATE stream (as emitted by Python `zlib.compress`).
pub fn inflate_zlib(input: &[u8], expected_len: usize) -> io::Result<Vec<u8>> {
    if input.len() < 6 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "zlib stream too short"));
    }
    let cmf = input[0];
    let flg = input[1];
    if (cmf & 0x0F) != 8 || (((cmf as u16) << 8 | flg as u16) % 31) != 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid zlib header"));
    }
    let start = if (flg & 0x20) != 0 { 6 } else { 2 };
    inflate_raw(&input[start..input.len() - 4], expected_len)
}

/// Decompress a raw RFC 1951 DEFLATE stream.
pub fn inflate_raw(input: &[u8], expected_len: usize) -> io::Result<Vec<u8>> {
    let mut br = BitReader::new(input);
    let mut out = Vec::with_capacity(expected_len);

    loop {
        let bfinal = br.read_bits(1)?;
        let btype = br.read_bits(2)?;
        match btype {
            0 => {
                let len = br.read_u16_le()? as usize;
                let nlen = br.read_u16_le()? as usize;
                if (len ^ nlen) != 0xFFFF {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, "stored block nlen mismatch"));
                }
                let start = out.len();
                out.resize(start + len, 0);
                br.read_exact_aligned(&mut out[start..start + len])?;
            }
            1 | 2 => {
                let (lit_tree, dist_tree) = if btype == 1 {
                    let mut lits = [0u8; 288];
                    lits[0..144].fill(8);
                    lits[144..256].fill(9);
                    lits[256..280].fill(7);
                    lits[280..288].fill(8);
                    let dists = [5u8; 32];
                    (HuffTable::build(&lits)?, HuffTable::build(&dists)?)
                } else {
                    let hlit = br.read_bits(5)? as usize + 257;
                    let hdist = br.read_bits(5)? as usize + 1;
                    let hclen = br.read_bits(4)? as usize + 4;
                    let mut cl_lens = [0u8; 19];
                    for i in 0..hclen {
                        cl_lens[CL_ORDER[i]] = br.read_bits(3)? as u8;
                    }
                    let cl_tree = HuffTable::build(&cl_lens)?;
                    let total = hlit + hdist;
                    let mut lens = vec![0u8; total];
                    let mut i = 0usize;
                    while i < total {
                        let sym = cl_tree.decode(&mut br)?;
                        match sym {
                            0..=15 => {
                                lens[i] = sym as u8;
                                i += 1;
                            }
                            16 => {
                                if i == 0 {
                                    return Err(io::Error::new(io::ErrorKind::InvalidData, "bad rle 16"));
                                }
                                let rep = br.read_bits(2)? as usize + 3;
                                let prev = lens[i - 1];
                                let end = (i + rep).min(total);
                                lens[i..end].fill(prev);
                                i = end;
                            }
                            17 => {
                                let rep = br.read_bits(3)? as usize + 3;
                                let end = (i + rep).min(total);
                                lens[i..end].fill(0);
                                i = end;
                            }
                            18 => {
                                let rep = br.read_bits(7)? as usize + 11;
                                let end = (i + rep).min(total);
                                lens[i..end].fill(0);
                                i = end;
                            }
                            _ => return Err(io::Error::new(io::ErrorKind::InvalidData, "bad cl sym")),
                        }
                    }
                    (HuffTable::build(&lens[..hlit])?, HuffTable::build(&lens[hlit..])?)
                };

                loop {
                    let sym = lit_tree.decode(&mut br)? as usize;
                    if sym < 256 {
                        out.push(sym as u8);
                    } else if sym == 256 {
                        break;
                    } else {
                        let lidx = sym - 257;
                        if lidx >= LEN_BASE.len() {
                            return Err(io::Error::new(io::ErrorKind::InvalidData, "bad len sym"));
                        }
                        let length = LEN_BASE[lidx] + br.read_bits(LEN_EXTRA[lidx])? as usize;
                        let didx = dist_tree.decode(&mut br)? as usize;
                        if didx >= DIST_BASE.len() {
                            return Err(io::Error::new(io::ErrorKind::InvalidData, "bad dist sym"));
                        }
                        let dist = DIST_BASE[didx] + br.read_bits(DIST_EXTRA[didx])? as usize;
                        if dist == 0 || dist > out.len() {
                            return Err(io::Error::new(io::ErrorKind::InvalidData, "bad lz77 dist"));
                        }
                        let start = out.len() - dist;
                        for j in 0..length {
                            let b = out[start + (j % dist)];
                            out.push(b);
                        }
                    }
                }
            }
            _ => return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid deflate btype 3")),
        }
        if bfinal != 0 {
            break;
        }
    }

    Ok(out)
}
