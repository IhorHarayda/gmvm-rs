#[cfg(target_os = "none")]
#[allow(unused_imports)]
use crate::{float_ext::FloatMath as _, std};
#[cfg(target_os = "none")]
#[allow(unused_imports)]
use alloc::{borrow::ToOwned, boxed::Box, format, string::{String, ToString}, vec, vec::Vec};
/// Exact fast rounded division by 255 for all `x` in `0..=65025` (`(x + 127) / 255`).
#[inline(always)]
pub(crate) const fn div255(x: u32) -> u8 {
    let t = x + 128;
    ((t + (t >> 8)) >> 8) as u8
}

/// Exact bit-for-bit `div255` across 4 packed `u16` lanes in a `u64` (each lane in `0..=65025`).
#[inline(always)]
pub(crate) const fn div255_x4(x: u64) -> u64 {
    let t = x + 0x0080_0080_0080_0080;
    (t + ((t >> 8) & 0x00ff_00ff_00ff_00ff)) >> 8
}

#[inline(always)]
pub(crate) const fn rgba_to_lanes(p: [u8; 4]) -> u64 {
    (p[0] as u64) | ((p[1] as u64) << 16) | ((p[2] as u64) << 32) | ((p[3] as u64) << 48)
}

#[inline(always)]
pub(crate) fn blend_over_swar(d: &mut [u8], s_premul: u64, inv_a: u64) {
    let dst = u64::from(d[0])
        | (u64::from(d[1]) << 16)
        | (u64::from(d[2]) << 32)
        | (u64::from(d[3]) << 48);
    let res = div255_x4(s_premul + dst * inv_a);
    d[0] = res as u8;
    d[1] = (res >> 16) as u8;
    d[2] = (res >> 32) as u8;
    d[3] = (res >> 48) as u8;
}

#[inline(always)]
pub(crate) const fn blend_over_u32(dst_px: u32, s_premul: u64, inv_a: u64) -> u32 {
    let dst = (dst_px & 0xff) as u64
        | (((dst_px >> 8) & 0xff) as u64) << 16
        | (((dst_px >> 16) & 0xff) as u64) << 32
        | ((dst_px >> 24) as u64) << 48;
    let res = div255_x4(s_premul + dst * inv_a);
    (res as u8 as u32)
        | (((res >> 16) as u8 as u32) << 8)
        | (((res >> 32) as u8 as u32) << 16)
        | (((res >> 48) as u8 as u32) << 24)
}

#[inline(always)]
pub(crate) fn blend_dest_alpha_swar(d: &mut [u8], s_lanes: u64, src_rgba: [u8; 4]) {
    let da = d[3];
    if da == 0 {
        return;
    }
    if da == 255 {
        d.copy_from_slice(&src_rgba);
        return;
    }
    let da64 = u64::from(da);
    let inv64 = 255 - da64;
    let dst = u64::from(d[0])
        | (u64::from(d[1]) << 16)
        | (u64::from(d[2]) << 32)
        | (da64 << 48);
    let res = div255_x4(s_lanes * da64 + dst * inv64);
    d[0] = res as u8;
    d[1] = (res >> 16) as u8;
    d[2] = (res >> 32) as u8;
    d[3] = (res >> 48) as u8;
}

/// Blends a single source pixel `(s_premul, inv_a)` over a 2×2 destination block (`d0p`, `d1p`,
/// each 8 bytes = 2 pixels). When all 4 destination pixels share the same color (typical of 2×2
/// upscaled pixel art), computes the SWAR blend once instead of 4 times. Bit-exact to 4 calls.
#[inline(always)]
pub(crate) fn blend_over_2x2(d0p: &mut [u8], d1p: &mut [u8], s_premul: u64, inv_a: u64) {
    let a = u64::from_le_bytes(d0p.try_into().unwrap());
    let b = u64::from_le_bytes(d1p.try_into().unwrap());
    let a0 = a as u32;
    if a == b && a0 == (a >> 32) as u32 {
        let r = blend_over_u32(a0, s_premul, inv_a) as u64;
        let out = (r | (r << 32)).to_le_bytes();
        d0p.copy_from_slice(&out);
        d1p.copy_from_slice(&out);
    } else {
        blend_over_swar(&mut d0p[0..4], s_premul, inv_a);
        blend_over_swar(&mut d0p[4..8], s_premul, inv_a);
        blend_over_swar(&mut d1p[0..4], s_premul, inv_a);
        blend_over_swar(&mut d1p[4..8], s_premul, inv_a);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct RasterState {
    pub blend: bool,
    pub factors: [u8; 4],
    pub equations: [u8; 2],
    pub color_mask: [bool; 4],
    pub alpha_test: bool,
    pub alpha_ref: u8,
    pub linear: bool,
    pub repeat: bool,
    pub ztest: bool,
    pub zwrite: bool,
    pub cullmode: i32,
    pub fog: Option<([u8; 4], u8)>,
}

impl Default for RasterState {
    fn default() -> Self {
        Self {
            blend: true,
            factors: [5, 6, 5, 6],
            equations: [1, 1],
            color_mask: [true; 4],
            alpha_test: false,
            alpha_ref: 0,
            linear: false,
            repeat: false,
            ztest: false,
            zwrite: false,
            cullmode: 0,
            fog: None,
        }
    }
}

impl RasterState {
    pub fn set_blend_mode(&mut self, mode: i32) {
        let (source, destination, equation) = match mode {
            0 => (5, 6, 1), // bm_normal: src_alpha, inv_src_alpha, bm_eq_add
            1 => (5, 2, 1), // bm_add: src_alpha, one, bm_eq_add
            2 => (5, 4, 1), // bm_max: src_alpha, inv_src_color, bm_eq_add
            3 => (1, 4, 1), // bm_subtract: zero, inv_src_color, bm_eq_add
            4 => (2, 2, 4), // bm_min: one, one, bm_eq_min
            5 => (5, 2, 2), // bm_reverse_subtract / subtract eq: src_alpha, one, bm_eq_subtract
            _ => return,
        };
        self.factors = [source, destination, source, destination];
        self.equations = [equation; 2];
    }

    pub fn blend_mode(&self) -> i32 {
        let mut preset = Self::default();
        (0..=5)
            .find(|&mode| {
                preset.set_blend_mode(mode);
                self.factors == preset.factors && self.equations == preset.equations
            })
            .unwrap_or(-1)
    }

    #[inline(always)]
    pub fn is_normal_blend(&self) -> bool {
        self.factors == [5, 6, 5, 6] && self.equations == [1, 1]
    }

    #[inline(always)]
    pub fn is_add_blend(&self) -> bool {
        self.factors == [5, 2, 5, 2] && self.equations == [1, 1]
    }

    #[inline(always)]
    pub fn is_subtract_blend(&self) -> bool {
        self.factors == [1, 4, 1, 4] && self.equations == [1, 1]
    }

    #[inline(always)]
    pub fn is_dest_alpha_blend(&self) -> bool {
        self.factors == [7, 8, 7, 8] && self.equations == [1, 1]
    }

    #[inline]
    pub fn write(self, destination: &mut [u8], mut source: [u8; 4]) {
        if self.alpha_test && source[3] <= self.alpha_ref {
            return;
        }
        let normal = self.is_normal_blend();
        if normal && self.blend && source[3] == 0 {
            return;
        }
        if let Some((fog, amount)) = self.fog {
            let amt = u32::from(amount);
            let inv_amt = 255 - amt;
            source[0] = div255(u32::from(source[0]) * inv_amt + u32::from(fog[0]) * amt);
            source[1] = div255(u32::from(source[1]) * inv_amt + u32::from(fog[1]) * amt);
            source[2] = div255(u32::from(source[2]) * inv_amt + u32::from(fog[2]) * amt);
        }
        let all_mask = self.color_mask == [true; 4];
        if (!self.blend || (normal && source[3] == 255)) && all_mask {
            destination.copy_from_slice(&source);
            return;
        }
        if normal && self.blend && all_mask {
            let a64 = u64::from(source[3]);
            let s_premul = rgba_to_lanes(source) * a64;
            blend_over_swar(destination, s_premul, 255 - a64);
            return;
        }
        let old: [u8; 4] = [destination[0], destination[1], destination[2], destination[3]];
        for i in 0..4 {
            if !self.color_mask[i] {
                continue;
            }
            let src = i32::from(source[i]);
            let dst = i32::from(old[i]);
            destination[i] = if self.blend {
                let component = usize::from(i == 3);
                let a = src * factor(self.factors[component * 2], source, old, i);
                let b = dst * factor(self.factors[component * 2 + 1], source, old, i);
                let value = match self.equations[component] {
                    2 => a - b,
                    3 => b - a,
                    4 => src.min(dst) * 255,
                    5 => src.max(dst) * 255,
                    _ => a + b,
                };
                div255(value.clamp(0, 255 * 255) as u32)
            } else {
                source[i]
            };
        }
    }
}

#[inline(always)]
fn factor(kind: u8, source: [u8; 4], dest: [u8; 4], channel: usize) -> i32 {
    i32::from(match kind {
        1 => 0,
        2 => 255,
        3 => source[channel],
        4 => 255 - source[channel],
        5 => source[3],
        6 => 255 - source[3],
        7 => dest[3],
        8 => 255 - dest[3],
        9 => dest[channel],
        10 => 255 - dest[channel],
        11 if channel != 3 => source[3].min(255 - dest[3]),
        _ => 255,
    })
}

#[derive(Clone, Copy)]
pub(crate) struct Projection {
    forward: [f64; 6],
    inverse: [f64; 6],
}

impl Default for Projection {
    fn default() -> Self {
        let identity = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
        Self {
            forward: identity,
            inverse: identity,
        }
    }
}

impl Projection {
    pub fn view([x, y, width, height]: [f64; 4], [px, py, pw, ph]: [f64; 4], angle: f64) -> Self {
        if angle == 0.0 {
            let sx = pw / width;
            let sy = ph / height;
            let isx = width / pw;
            let isy = height / ph;
            return Self {
                forward: [sx, 0.0, 0.0, sy, px - x * sx, py - y * sy],
                inverse: [isx, 0.0, 0.0, isy, x - px * isx, y - py * isy],
            };
        }
        let (sin, cos) = angle.to_radians().sin_cos();
        let sx = pw / width;
        let sy = ph / height;
        let cx = x + width / 2.0;
        let cy = y + height / 2.0;
        let (a, b, c, d) = (cos * sx, -sin * sx, sin * sy, cos * sy);
        let (tx, ty) = (
            px + pw / 2.0 - a * cx - b * cy,
            py + ph / 2.0 - c * cx - d * cy,
        );
        let det = a * d - b * c;
        Self {
            forward: [a, b, c, d, tx, ty],
            inverse: [
                d / det,
                -b / det,
                -c / det,
                a / det,
                (b * ty - d * tx) / det,
                (c * tx - a * ty) / det,
            ],
        }
    }

    #[inline(always)]
    pub fn to_device(self, point: [f64; 2]) -> [f64; 2] {
        transform(self.forward, point)
    }

    #[inline(always)]
    pub fn to_world(self, point: [f64; 2]) -> [f64; 2] {
        transform(self.inverse, point)
    }

    #[inline(always)]
    pub fn forward_matrix(self) -> [f64; 6] {
        self.forward
    }

    #[inline(always)]
    pub fn inverse_matrix(self) -> [f64; 6] {
        self.inverse
    }

    #[inline(always)]
    pub fn axis_aligned_inverse(self) -> Option<[f64; 4]> {
        if self.inverse[1] == 0.0 && self.inverse[2] == 0.0 {
            Some([
                self.inverse[0],
                self.inverse[3],
                self.inverse[4],
                self.inverse[5],
            ])
        } else {
            None
        }
    }
}

#[inline(always)]
fn transform([a, b, c, d, tx, ty]: [f64; 6], [x, y]: [f64; 2]) -> [f64; 2] {
    [a * x + b * y + tx, c * x + d * y + ty]
}

#[cfg(test)]
mod tests {
    use super::{div255, div255_x4};

    #[test]
    fn div255_is_exact_across_full_u8_product_range() {
        for x in 0..=65025u32 {
            assert_eq!(div255(x), ((x + 127) / 255) as u8, "mismatch at {x}");
        }
        for &(a, b, c, d) in &[
            (0u32, 0, 0, 0),
            (65025, 65025, 65025, 65025),
            (127, 128, 32512, 65025),
            (255 * 17, 255 * 128, 255 * 254, 1),
        ] {
            let packed = u64::from(a)
                | (u64::from(b) << 16)
                | (u64::from(c) << 32)
                | (u64::from(d) << 48);
            let res = div255_x4(packed);
            assert_eq!(res as u8, div255(a));
            assert_eq!((res >> 16) as u8, div255(b));
            assert_eq!((res >> 32) as u8, div255(c));
            assert_eq!((res >> 48) as u8, div255(d));
        }
    }
}
