use super::math::lerp_rgb_f32;
use crate::graphics::ImageView;

/// Fast precomputed axis tables for 512×512 (8×8 cells of 64×64) 3D LUT trilinear sampling.
pub struct Lut512Tables {
    idx0: [u8; 256],
    idx1: [u8; 256],
    frac: [u16; 256], // 0..=256
}

pub static LUT512_TABLES: Lut512Tables = Lut512Tables::build();

impl Lut512Tables {
    pub const fn build() -> Self {
        let mut idx0 = [0u8; 256];
        let mut idx1 = [0u8; 256];
        let mut frac = [0u16; 256];
        let mut v = 0usize;
        while v < 256 {
            let fp = v * 63;
            let i0 = fp / 255;
            let rem = fp - i0 * 255;
            idx0[v] = i0 as u8;
            idx1[v] = if i0 + 1 < 63 { (i0 + 1) as u8 } else { 63 };
            frac[v] = ((rem * 256 + 127) / 255) as u16;
            v += 1;
        }
        Self { idx0, idx1, frac }
    }

    #[inline(always)]
    pub fn sample_rgb(&self, lut_rgba: &[u8], r: u8, g: u8, b: u8) -> [u8; 3] {
        let r0 = usize::from(self.idx0[usize::from(r)]);
        let r1 = usize::from(self.idx1[usize::from(r)]);
        let rf = u32::from(self.frac[usize::from(r)]);
        let inv_rf = 256 - rf;

        let g0 = usize::from(self.idx0[usize::from(g)]);
        let g1 = usize::from(self.idx1[usize::from(g)]);
        let gf = u32::from(self.frac[usize::from(g)]);
        let inv_gf = 256 - gf;

        let b0 = usize::from(self.idx0[usize::from(b)]);
        let b1 = usize::from(self.idx1[usize::from(b)]);
        let bf = u32::from(self.frac[usize::from(b)]);

        let w00 = inv_rf * inv_gf;
        let w10 = rf * inv_gf;
        let w01 = inv_rf * gf;
        let w11 = rf * gf;

        let sample_cell = |cell: usize| -> [u32; 3] {
            let cx = (cell & 7) * 64;
            let cy = (cell >> 3) * 64;
            let row0 = (cy + g0) * 512;
            let row1 = (cy + g1) * 512;
            let o00 = (row0 + cx + r0) * 4;
            let o10 = (row0 + cx + r1) * 4;
            let o01 = (row1 + cx + r0) * 4;
            let o11 = (row1 + cx + r1) * 4;
            [
                (u32::from(lut_rgba[o00]) * w00
                    + u32::from(lut_rgba[o10]) * w10
                    + u32::from(lut_rgba[o01]) * w01
                    + u32::from(lut_rgba[o11]) * w11
                    + 32768)
                    >> 16,
                (u32::from(lut_rgba[o00 + 1]) * w00
                    + u32::from(lut_rgba[o10 + 1]) * w10
                    + u32::from(lut_rgba[o01 + 1]) * w01
                    + u32::from(lut_rgba[o11 + 1]) * w11
                    + 32768)
                    >> 16,
                (u32::from(lut_rgba[o00 + 2]) * w00
                    + u32::from(lut_rgba[o10 + 2]) * w10
                    + u32::from(lut_rgba[o01 + 2]) * w01
                    + u32::from(lut_rgba[o11 + 2]) * w11
                    + 32768)
                    >> 16,
            ]
        };

        let lo = sample_cell(b0);
        if bf == 0 || b0 == b1 {
            return [lo[0] as u8, lo[1] as u8, lo[2] as u8];
        }
        let hi = sample_cell(b1);
        let inv_bf = 256 - bf;
        [
            ((lo[0] * inv_bf + hi[0] * bf + 128) >> 8) as u8,
            ((lo[1] * inv_bf + hi[1] * bf + 128) >> 8) as u8,
            ((lo[2] * inv_bf + hi[2] * bf + 128) >> 8) as u8,
        ]
    }
}

#[inline]
pub fn sample_lut_general(lut: ImageView<'_>, region: [f64; 4], base_rgb: [u8; 3]) -> [u8; 3] {
    let r = f64::from(base_rgb[0]) / 255.0;
    let g = f64::from(base_rgb[1]) / 255.0;
    let b = f64::from(base_rgb[2]) / 255.0;
    let blue_cell = b * 63.0;
    let lo_b = blue_cell.floor();
    let hi_b = blue_cell.ceil();
    let frac_b = (blue_cell - lo_b) as f32;
    let [rx, ry, rw, rh] = region;
    let sample_at = |cell: f64| -> [u8; 4] {
        let cy = (cell / 8.0).floor();
        let cx = cell - cy * 8.0;
        let u = cx * 0.125 + 0.000_976_562 + 0.123_046_875 * r;
        let v = cy * 0.125 + 0.000_976_562 + 0.123_046_875 * g;
        lut.sample([rx + u * rw, ry + v * rh], region, true)
            .unwrap_or([0, 0, 0, 255])
    };
    let lo = sample_at(lo_b);
    let hi = sample_at(hi_b);
    lerp_rgb_f32([lo[0], lo[1], lo[2]], [hi[0], hi[1], hi[2]], frac_b)
}
