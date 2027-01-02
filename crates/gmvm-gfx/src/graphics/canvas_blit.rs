use super::canvas_draw::*;
use super::*;

impl Canvas {
    pub fn blit(
        &mut self,
        image: ImageView<'_>,
        page: &PageItem,
        style: &SpriteDraw,
        origin: [f64; 2],
    ) {
        if style.scale.contains(&0.0) || !style.scale.iter().all(|n| n.is_finite()) {
            return;
        }
        let [dx, dy, dw, dh] = page.target;
        if dw == 0.0 || dh == 0.0 {
            return;
        }
        let blend = style.blend.rgba(style.alpha);
        let normal_blend = self.raster.blend && self.raster.is_normal_blend();
        let add_blend = self.raster.blend && self.raster.is_add_blend();
        let subtract_blend = self.raster.blend && self.raster.is_subtract_blend();
        let dest_alpha_blend = self.raster.blend && self.raster.is_dest_alpha_blend();
        let replace_blend = self.raster.blend
            && self.raster.factors == [2, 1, 2, 1]
            && self.raster.equations == [1, 1];
        if (normal_blend || add_blend || replace_blend) && blend[3] == 0 {
            return;
        }
        if self.raster.alpha_test && blend[3] <= self.raster.alpha_ref {
            return;
        }
        let full_mask = self.raster.color_mask == [true; 4];
        let alpha_only_mask = self.raster.color_mask == [false, false, false, true];
        let rgb_only_mask = self.raster.color_mask == [true, true, true, false];
        let multiply_blend = self.raster.blend
            && self.raster.factors == [1, 3, 1, 3]
            && self.raster.equations == [1, 1];
        let (sin, cos) = if style.angle == 0.0 {
            (0.0, 1.0)
        } else {
            style.angle.to_radians().sin_cos()
        };
        let local_x = dx - origin[0];
        let local_y = dy - origin[1];
        let corners = [(0.0, 0.0), (dw, 0.0), (0.0, dh), (dw, dh)].map(|(x, y)| {
            let x = (x + local_x) * style.scale[0];
            let y = (y + local_y) * style.scale[1];
            self.projection.to_device([
                style.position[0] + x * cos + y * sin,
                style.position[1] - x * sin + y * cos,
            ])
        });
        let [xs, ys] = self.device_bounds(corners);
        if xs.start >= xs.end || ys.start >= ys.end {
            return;
        }
        let t_sh = crate::profile::start();
        let area_px = ((xs.end - xs.start) as u64) * ((ys.end - ys.start) as u64);
        let [sx, sy, sw, sh] = page.source;

        // Ultra-fast axis-aligned nearest-neighbor path
        let solid_fog = matches!(self.raster.fog, Some((_, 255)))
            && full_mask
            && (normal_blend || !self.raster.blend);
        let alpha_write_fast = alpha_only_mask && !self.raster.blend && self.raster.fog.is_none();
        let alpha_blend_mask_fast = alpha_only_mask
            && !self.raster.alpha_test
            && self.raster.fog.is_none()
            && (normal_blend || add_blend);
        let dest_alpha_fast = full_mask && dest_alpha_blend && self.raster.fog.is_none();
        let multiply_fast = (full_mask || rgb_only_mask)
            && multiply_blend
            && !self.raster.alpha_test
            && self.raster.fog.is_none();
        let rgb_mask_fast = rgb_only_mask
            && !self.raster.alpha_test
            && self.raster.fog.is_none()
            && (normal_blend || add_blend || !self.raster.blend);
        let sepalpha_cone_add = full_mask
            && self.raster.blend
            && self.raster.factors == [5, 2, 7, 1]
            && self.raster.equations == [1, 1]
            && self.raster.fog.is_none();
        let sepalpha_cone_normal = full_mask
            && self.raster.blend
            && self.raster.factors == [5, 6, 7, 1]
            && self.raster.equations == [1, 1]
            && self.raster.fog.is_none();
        let sepalpha_over = full_mask
            && self.raster.blend
            && self.raster.factors == [5, 6, 2, 6]
            && self.raster.equations == [1, 1]
            && self.raster.fog.is_none();
        let sepalpha_cone_fast = sepalpha_cone_add || sepalpha_cone_normal || sepalpha_over;
        let subtract_fast =
            (full_mask || alpha_only_mask) && subtract_blend && self.raster.fog.is_none();
        if style.angle == 0.0
            && style.gradient.is_none()
            && !self.raster.linear
            && (self.raster.fog.is_none() || solid_fog)
            && ((!self.raster.alpha_test
                && full_mask
                && (normal_blend || add_blend || !self.raster.blend))
                || subtract_fast
                || alpha_write_fast
                || alpha_blend_mask_fast
                || dest_alpha_fast
                || multiply_fast
                || rgb_mask_fast
                || sepalpha_cone_fast)
        {
            if let Some([inv_a, inv_d, inv_tx, inv_ty]) = self.projection.axis_aligned_inverse() {
                let qx = style.position[0] + local_x * style.scale[0];
                let qy = style.position[1] + local_y * style.scale[1];
                let rel_tx = inv_tx - qx;
                let rel_ty = inv_ty - qy;
                let dlx_dx = inv_a / style.scale[0];
                let same_u = sw == dw;
                let same_v = sh == dh;
                let scale_u = sw / dw;
                let scale_v = sh / dh;
                let step_x = if same_u { dlx_dx } else { dlx_dx * scale_u };
                let untinted = blend == [255, 255, 255, 255];
                let dst_stride = self.width as usize;
                let src_stride = image.width;
                let src_w = image.width as i64;
                let src_h = image.height as i64;
                let blend_enabled = self.raster.blend;
                let sx_min = sx.floor().max(0.0) as i64;
                let sx_max = ((sx + sw).ceil() as i64).min(src_w) - 1;
                let sy_min = sy.floor().max(0.0) as i64;
                let sy_max = ((sy + sh).ceil() as i64).min(src_h) - 1;
                if sx_min > sx_max || sy_min > sy_max {
                    return;
                }
                let dpx_dx = (step_x * 65536.0).round() as i64;
                let lx_at = |x: i32| (rel_tx + (f64::from(x) + 0.5) * inv_a) / style.scale[0];
                let tx_from_lx = |lx: f64| if same_u { sx + lx } else { sx + lx * scale_u };
                // O(1) horizontal clipping before exact boundary trim
                let lx_start = lx_at(xs.start);
                let lx_end = lx_at(xs.end - 1);
                let (mut x_start, mut x_end) = (xs.start, xs.end);
                if dlx_dx > 0.0 {
                    if lx_start < 0.0 {
                        x_start += ((-lx_start / dlx_dx).floor() as i32 - 1).max(0);
                    }
                    if lx_end >= dw {
                        x_end -= (((lx_end - dw) / dlx_dx).floor() as i32 - 1).max(0);
                    }
                } else if dlx_dx < 0.0 {
                    if lx_start >= dw {
                        x_start += (((lx_start - dw) / (-dlx_dx)).floor() as i32 - 1).max(0);
                    }
                    if lx_end < 0.0 {
                        x_end -= ((lx_end / dlx_dx).floor() as i32 - 1).max(0);
                    }
                }
                x_start = x_start.max(xs.start);
                x_end = x_end.min(xs.end);
                while x_start < x_end {
                    let lx = lx_at(x_start);
                    let px = tx_from_lx(lx).floor() as i64;
                    if (0.0..dw).contains(&lx) && px >= sx_min && px <= sx_max {
                        break;
                    }
                    x_start += 1;
                }
                while x_end > x_start {
                    let lx = lx_at(x_end - 1);
                    let px = tx_from_lx(lx).floor() as i64;
                    if (0.0..dw).contains(&lx) && px >= sx_min && px <= sx_max {
                        break;
                    }
                    x_end -= 1;
                }
                if x_start >= x_end {
                    return;
                }
                let count = (x_end - x_start) as usize;
                let px_start_fp = (tx_from_lx(lx_at(x_start)) * 65536.0).floor() as i64;
                let row_py = |y: i32| -> Option<usize> {
                    let ly = (rel_ty + (f64::from(y) + 0.5) * inv_d) / style.scale[1];
                    if !(0.0..dh).contains(&ly) {
                        return None;
                    }
                    let ty = if same_v { sy + ly } else { sy + ly * scale_v };
                    let py = ty.floor() as i64;
                    if py < 0 || py >= src_h {
                        return None;
                    }
                    Some(py.clamp(sy_min, sy_max) as usize)
                };
                let src_rgba = image.rgba;
                let [br, bg, bb, ba] = blend.map(u32::from);
                let rgb_white = blend[0] == 255 && blend[1] == 255 && blend[2] == 255;
                let ba_u8 = blend[3];
                let ba64 = u64::from(ba_u8);
                let inv_ba64 = 255 - ba64;
                let dx0 = x_start as usize;

                // Dedicated multiplicative blend fast path: gpu_set_blendmode_ext(bm_zero/bm_add(1), bm_src_color(3))
                // Used heavily by Deltarune Ch3 obj_knight_roaring2.
                if multiply_fast {
                    let is_1to1_m = dpx_dx == 65536
                        && (px_start_fp >> 16) >= sx_min
                        && ((px_start_fp >> 16) + count as i64 - 1) <= sx_max;
                    for y in ys {
                        let Some(py) = row_py(y) else {
                            continue;
                        };
                        let srow_start = py * src_stride * 4;
                        let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                        let dst_row = &mut self.pixels[drow_start..drow_start + count * 4];
                        if is_1to1_m {
                            let sx0 = (px_start_fp >> 16) as usize;
                            let src_row =
                                &src_rgba[srow_start + sx0 * 4..srow_start + (sx0 + count) * 4];
                            for (d, s) in dst_row.chunks_exact_mut(4).zip(src_row.chunks_exact(4)) {
                                let (sr, sg, sb, sa) = if untinted {
                                    (
                                        u32::from(s[0]),
                                        u32::from(s[1]),
                                        u32::from(s[2]),
                                        u32::from(s[3]),
                                    )
                                } else {
                                    (
                                        u32::from(div255(u32::from(s[0]) * br)),
                                        u32::from(div255(u32::from(s[1]) * bg)),
                                        u32::from(div255(u32::from(s[2]) * bb)),
                                        u32::from(div255(u32::from(s[3]) * ba)),
                                    )
                                };
                                d[0] = div255(u32::from(d[0]) * sr);
                                d[1] = div255(u32::from(d[1]) * sg);
                                d[2] = div255(u32::from(d[2]) * sb);
                                if full_mask {
                                    d[3] = div255(u32::from(d[3]) * sa);
                                }
                            }
                        } else {
                            let mut px_fp = px_start_fp;
                            for d in dst_row.chunks_exact_mut(4) {
                                let px = (px_fp >> 16).clamp(sx_min, sx_max) as usize;
                                px_fp += dpx_dx;
                                let off = srow_start + px * 4;
                                let (sr, sg, sb, sa) = if untinted {
                                    (
                                        u32::from(src_rgba[off]),
                                        u32::from(src_rgba[off + 1]),
                                        u32::from(src_rgba[off + 2]),
                                        u32::from(src_rgba[off + 3]),
                                    )
                                } else {
                                    (
                                        u32::from(div255(u32::from(src_rgba[off]) * br)),
                                        u32::from(div255(u32::from(src_rgba[off + 1]) * bg)),
                                        u32::from(div255(u32::from(src_rgba[off + 2]) * bb)),
                                        u32::from(div255(u32::from(src_rgba[off + 3]) * ba)),
                                    )
                                };
                                d[0] = div255(u32::from(d[0]) * sr);
                                d[1] = div255(u32::from(d[1]) * sg);
                                d[2] = div255(u32::from(d[2]) * sb);
                                if full_mask {
                                    d[3] = div255(u32::from(d[3]) * sa);
                                }
                            }
                        }
                    }
                    crate::profile::record(t_sh, "gfx.blit.multiply", area_px);
                    return;
                }

                // Dedicated RGB-only color mask fast path: gpu_set_colorwriteenable(true, true, true, false)
                if rgb_mask_fast {
                    for y in ys {
                        let Some(py) = row_py(y) else {
                            continue;
                        };
                        let srow_start = py * src_stride * 4;
                        let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                        let dst_row = &mut self.pixels[drow_start..drow_start + count * 4];
                        let mut px_fp = px_start_fp;
                        for d in dst_row.chunks_exact_mut(4) {
                            let px = (px_fp >> 16).clamp(sx_min, sx_max) as usize;
                            px_fp += dpx_dx;
                            let off = srow_start + px * 4;
                            let s3 = src_rgba[off + 3];
                            if blend_enabled && s3 == 0 {
                                continue;
                            }
                            let sa = if ba_u8 == 255 {
                                s3
                            } else if s3 == 255 {
                                ba_u8
                            } else {
                                div255(u32::from(s3) * ba)
                            };
                            if blend_enabled && sa == 0 {
                                continue;
                            }
                            let (sr, sg, sb) = if rgb_white {
                                (src_rgba[off], src_rgba[off + 1], src_rgba[off + 2])
                            } else {
                                (
                                    div255(u32::from(src_rgba[off]) * br),
                                    div255(u32::from(src_rgba[off + 1]) * bg),
                                    div255(u32::from(src_rgba[off + 2]) * bb),
                                )
                            };
                            if !blend_enabled || (normal_blend && sa == 255) {
                                d[0] = sr;
                                d[1] = sg;
                                d[2] = sb;
                            } else if add_blend {
                                let a32 = u32::from(sa);
                                d[0] = d[0].saturating_add(div255(u32::from(sr) * a32));
                                d[1] = d[1].saturating_add(div255(u32::from(sg) * a32));
                                d[2] = d[2].saturating_add(div255(u32::from(sb) * a32));
                            } else {
                                let old_a = d[3];
                                let a64 = u64::from(sa);
                                blend_over_swar(
                                    d,
                                    rgba_to_lanes([sr, sg, sb, sa]) * a64,
                                    255 - a64,
                                );
                                d[3] = old_a;
                            }
                        }
                    }
                    crate::profile::record(t_sh, "gfx.blit.rgb_mask", area_px);
                    return;
                }

                // Dedicated alpha-only color mask with normal/add blend:
                // gpu_set_colorwriteenable(false, false, false, true) (e.g. Ch4 obj_texturescroller_prophecy)
                if alpha_blend_mask_fast {
                    for y in ys {
                        let Some(py) = row_py(y) else {
                            continue;
                        };
                        let srow_start = py * src_stride * 4;
                        let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                        let dst_row = &mut self.pixels[drow_start..drow_start + count * 4];
                        let mut px_fp = px_start_fp;
                        for d in dst_row.chunks_exact_mut(4) {
                            let px = (px_fp >> 16).clamp(sx_min, sx_max) as usize;
                            px_fp += dpx_dx;
                            let s3 = src_rgba[srow_start + px * 4 + 3];
                            if s3 == 0 {
                                continue;
                            }
                            let sa = if ba_u8 == 255 {
                                s3
                            } else if s3 == 255 {
                                ba_u8
                            } else {
                                div255(u32::from(s3) * ba)
                            };
                            if sa == 0 {
                                continue;
                            }
                            if add_blend {
                                let a32 = u32::from(sa);
                                d[3] = d[3].saturating_add(div255(a32 * a32));
                            } else if sa == 255 {
                                d[3] = 255;
                            } else {
                                let a32 = u32::from(sa);
                                d[3] = div255(a32 * a32 + u32::from(d[3]) * (255 - a32));
                            }
                        }
                    }
                    crate::profile::record(t_sh, "gfx.blit.alpha_blend_mask", area_px);
                    return;
                }

                // Dedicated solid-fog fast path (d3d_set_fog / gpu_set_fog with full fog amount 255).
                if let Some((fc, 255)) = self.raster.fog {
                    const ALPHA_MASK: u64 = 0xFF00_0000_FF00_0000;
                    let fc_full = [fc[0], fc[1], fc[2], ba_u8];
                    let fc_zero = [fc[0], fc[1], fc[2], 0];
                    let fc_full_32 = u32::from_ne_bytes(fc_full) as u64;
                    let fc_full_64 = (fc_full_32 | (fc_full_32 << 32)).to_ne_bytes();
                    let const_sp = rgba_to_lanes(fc_full) * ba64;
                    let is_1to1_fog = dpx_dx == 65536
                        && (px_start_fp >> 16) >= sx_min
                        && ((px_start_fp >> 16) + count as i64 - 1) <= sx_max;
                    let is_flip1_fog = dpx_dx == -65536
                        && (px_start_fp >> 16) <= sx_max
                        && ((px_start_fp >> 16) - (count as i64 - 1)) >= sx_min;

                    #[inline(always)]
                    #[allow(clippy::too_many_arguments)]
                    fn apply_fog_px(
                        d: &mut [u8],
                        s3: u8,
                        fc: [u8; 4],
                        fc_full: [u8; 4],
                        fc_zero: [u8; 4],
                        const_sp: u64,
                        inv_ba64: u64,
                        ba: u32,
                        ba_u8: u8,
                        blend_enabled: bool,
                    ) {
                        if s3 == 0 {
                            if !blend_enabled {
                                d.copy_from_slice(&fc_zero);
                            }
                            return;
                        }
                        if s3 == 255 {
                            if !blend_enabled || ba_u8 == 255 {
                                d.copy_from_slice(&fc_full);
                            } else if ba_u8 > 0 {
                                blend_over_swar(d, const_sp, inv_ba64);
                            }
                            return;
                        }
                        let sa = if ba_u8 == 255 {
                            s3
                        } else {
                            div255(u32::from(s3) * ba)
                        };
                        if !blend_enabled || sa == 255 {
                            d[0] = fc[0];
                            d[1] = fc[1];
                            d[2] = fc[2];
                            d[3] = sa;
                        } else if sa > 0 {
                            let a64 = u64::from(sa);
                            let sp = rgba_to_lanes([fc[0], fc[1], fc[2], sa]) * a64;
                            blend_over_swar(d, sp, 255 - a64);
                        }
                    }

                    for y in ys {
                        let Some(py) = row_py(y) else {
                            continue;
                        };
                        let srow_start = py * src_stride * 4;
                        let src_row = &src_rgba[srow_start..srow_start + src_stride * 4];
                        let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                        let dst_row = &mut self.pixels[drow_start..drow_start + count * 4];
                        if is_1to1_fog {
                            let sx0 = (px_start_fp >> 16) as usize;
                            let s_slice = &src_row[sx0 * 4..(sx0 + count) * 4];
                            let mut sc = s_slice.chunks_exact(16);
                            let mut dc = dst_row.chunks_exact_mut(16);
                            for (s16, d16) in (&mut sc).zip(&mut dc) {
                                let lo = u64::from_le_bytes(s16[0..8].try_into().unwrap());
                                let hi = u64::from_le_bytes(s16[8..16].try_into().unwrap());
                                if blend_enabled && ((lo | hi) & ALPHA_MASK) == 0 {
                                    continue;
                                }
                                if (lo & hi & ALPHA_MASK) == ALPHA_MASK {
                                    if !blend_enabled || ba_u8 == 255 {
                                        d16[0..8].copy_from_slice(&fc_full_64);
                                        d16[8..16].copy_from_slice(&fc_full_64);
                                    } else if ba_u8 > 0 {
                                        blend_over_swar(&mut d16[0..4], const_sp, inv_ba64);
                                        blend_over_swar(&mut d16[4..8], const_sp, inv_ba64);
                                        blend_over_swar(&mut d16[8..12], const_sp, inv_ba64);
                                        blend_over_swar(&mut d16[12..16], const_sp, inv_ba64);
                                    }
                                    continue;
                                }
                                for i in 0..4 {
                                    let o = i * 4;
                                    apply_fog_px(
                                        &mut d16[o..o + 4],
                                        s16[o + 3],
                                        fc,
                                        fc_full,
                                        fc_zero,
                                        const_sp,
                                        inv_ba64,
                                        ba,
                                        ba_u8,
                                        blend_enabled,
                                    );
                                }
                            }
                            for (s, d) in sc
                                .remainder()
                                .chunks_exact(4)
                                .zip(dc.into_remainder().chunks_exact_mut(4))
                            {
                                apply_fog_px(
                                    d,
                                    s[3],
                                    fc,
                                    fc_full,
                                    fc_zero,
                                    const_sp,
                                    inv_ba64,
                                    ba,
                                    ba_u8,
                                    blend_enabled,
                                );
                            }
                        } else if is_flip1_fog {
                            let mut sp = ((px_start_fp >> 16) as usize) * 4;
                            for d in dst_row.chunks_exact_mut(4) {
                                apply_fog_px(
                                    d,
                                    src_row[sp + 3],
                                    fc,
                                    fc_full,
                                    fc_zero,
                                    const_sp,
                                    inv_ba64,
                                    ba,
                                    ba_u8,
                                    blend_enabled,
                                );
                                sp = sp.wrapping_sub(4);
                            }
                        } else {
                            let mut px_fp = px_start_fp;
                            for d in dst_row.chunks_exact_mut(4) {
                                let px = (px_fp >> 16).clamp(sx_min, sx_max) as usize * 4;
                                px_fp += dpx_dx;
                                apply_fog_px(
                                    d,
                                    src_row[px + 3],
                                    fc,
                                    fc_full,
                                    fc_zero,
                                    const_sp,
                                    inv_ba64,
                                    ba,
                                    ba_u8,
                                    blend_enabled,
                                );
                            }
                        }
                    }
                    crate::profile::record(t_sh, "gfx.blit.solid_fog", area_px);
                    return;
                }

                // Dedicated bm_subtract fast path (zero, inv_src_color), supporting full mask, alpha-only mask, and alpha_test.
                if subtract_blend {
                    let alpha_test = self.raster.alpha_test;
                    let alpha_ref = self.raster.alpha_ref;
                    let is_1to1_sub = dpx_dx == 65536
                        && (px_start_fp >> 16) >= sx_min
                        && ((px_start_fp >> 16) + count as i64 - 1) <= sx_max;
                    #[inline(always)]
                    #[allow(clippy::too_many_arguments)]
                    fn sub_px_full(
                        d: &mut [u8],
                        s: &[u8],
                        untinted: bool,
                        br: u32,
                        bg: u32,
                        bb: u32,
                        ba: u32,
                        alpha_test: bool,
                        alpha_ref: u8,
                    ) {
                        let raw = u32::from_ne_bytes([s[0], s[1], s[2], s[3]]);
                        if raw == 0 {
                            return;
                        }
                        if untinted {
                            if alpha_test && s[3] <= alpha_ref {
                                return;
                            }
                            if raw == u32::MAX {
                                d.copy_from_slice(&[0, 0, 0, 0]);
                                return;
                            }
                            if s[0] != 0 {
                                d[0] = div255(u32::from(d[0]) * u32::from(255 - s[0]));
                            }
                            if s[1] != 0 {
                                d[1] = div255(u32::from(d[1]) * u32::from(255 - s[1]));
                            }
                            if s[2] != 0 {
                                d[2] = div255(u32::from(d[2]) * u32::from(255 - s[2]));
                            }
                            if s[3] != 0 {
                                d[3] = div255(u32::from(d[3]) * u32::from(255 - s[3]));
                            }
                        } else {
                            let sa = div255(u32::from(s[3]) * ba);
                            if alpha_test && sa <= alpha_ref {
                                return;
                            }
                            let sr = div255(u32::from(s[0]) * br);
                            let sg = div255(u32::from(s[1]) * bg);
                            let sb = div255(u32::from(s[2]) * bb);
                            if sr != 0 {
                                d[0] = div255(u32::from(d[0]) * u32::from(255 - sr));
                            }
                            if sg != 0 {
                                d[1] = div255(u32::from(d[1]) * u32::from(255 - sg));
                            }
                            if sb != 0 {
                                d[2] = div255(u32::from(d[2]) * u32::from(255 - sb));
                            }
                            if sa != 0 {
                                d[3] = div255(u32::from(d[3]) * u32::from(255 - sa));
                            }
                        }
                    }
                    if is_1to1_sub {
                        let sx0 = (px_start_fp >> 16) as usize;
                        for y in ys {
                            let Some(py) = row_py(y) else {
                                continue;
                            };
                            let s_start = (py * src_stride + sx0) * 4;
                            let d_start = (y as usize * dst_stride + dx0) * 4;
                            let src_row = &src_rgba[s_start..s_start + count * 4];
                            let dst_row = &mut self.pixels[d_start..d_start + count * 4];
                            if alpha_only_mask {
                                for (s, d) in
                                    src_row.chunks_exact(4).zip(dst_row.chunks_exact_mut(4))
                                {
                                    let sa = if ba_u8 == 255 {
                                        s[3]
                                    } else {
                                        div255(u32::from(s[3]) * ba)
                                    };
                                    if alpha_test && sa <= alpha_ref {
                                        continue;
                                    }
                                    if sa == 255 {
                                        d[3] = 0;
                                    } else if sa != 0 {
                                        d[3] = div255(u32::from(d[3]) * u32::from(255 - sa));
                                    }
                                }
                            } else {
                                let mut s_chunks = src_row.chunks_exact(16);
                                let mut d_chunks = dst_row.chunks_exact_mut(16);
                                for (s16, d16) in (&mut s_chunks).zip(&mut d_chunks) {
                                    let lo = u64::from_ne_bytes(s16[0..8].try_into().unwrap());
                                    let hi = u64::from_ne_bytes(s16[8..16].try_into().unwrap());
                                    if (lo | hi) == 0 {
                                        continue;
                                    }
                                    if untinted && (lo & hi) == u64::MAX {
                                        d16.fill(0);
                                        continue;
                                    }
                                    for i in 0..4 {
                                        let off = i * 4;
                                        sub_px_full(
                                            &mut d16[off..off + 4],
                                            &s16[off..off + 4],
                                            untinted,
                                            br,
                                            bg,
                                            bb,
                                            ba,
                                            alpha_test,
                                            alpha_ref,
                                        );
                                    }
                                }
                                for (s, d) in s_chunks
                                    .remainder()
                                    .chunks_exact(4)
                                    .zip(d_chunks.into_remainder().chunks_exact_mut(4))
                                {
                                    sub_px_full(
                                        d, s, untinted, br, bg, bb, ba, alpha_test, alpha_ref,
                                    );
                                }
                            }
                        }
                    } else {
                        for y in ys {
                            let Some(py) = row_py(y) else {
                                continue;
                            };
                            let srow_start = py * src_stride * 4;
                            let src_row = &src_rgba[srow_start..srow_start + src_stride * 4];
                            let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                            let dst_row = &mut self.pixels[drow_start..drow_start + count * 4];
                            let mut px_fp = px_start_fp;
                            if alpha_only_mask {
                                for d in dst_row.chunks_exact_mut(4) {
                                    let px = (px_fp >> 16).clamp(sx_min, sx_max) as usize * 4;
                                    px_fp += dpx_dx;
                                    let s3 = src_row[px + 3];
                                    if s3 == 0 {
                                        continue;
                                    }
                                    let sa = if ba_u8 == 255 {
                                        s3
                                    } else {
                                        div255(u32::from(s3) * ba)
                                    };
                                    if alpha_test && sa <= alpha_ref {
                                        continue;
                                    }
                                    if sa == 255 {
                                        d[3] = 0;
                                    } else if sa != 0 {
                                        d[3] = div255(u32::from(d[3]) * u32::from(255 - sa));
                                    }
                                }
                            } else {
                                for d in dst_row.chunks_exact_mut(4) {
                                    let px = (px_fp >> 16).clamp(sx_min, sx_max) as usize * 4;
                                    px_fp += dpx_dx;
                                    sub_px_full(
                                        d,
                                        &src_row[px..px + 4],
                                        untinted,
                                        br,
                                        bg,
                                        bb,
                                        ba,
                                        alpha_test,
                                        alpha_ref,
                                    );
                                }
                            }
                        }
                    }
                    crate::profile::record(t_sh, "gfx.blit.subtract", area_px);
                    return;
                }

                // Dedicated sepalpha cone mask fast paths:
                // gpu_set_blendmode_ext_sepalpha(bm_src_alpha, bm_one / bm_inv_src_alpha, bm_dest_alpha, bm_zero)
                // used by obj_knight_pointing_cone in Chapter 3.
                if sepalpha_cone_fast {
                    let alpha_test = self.raster.alpha_test;
                    let alpha_ref = self.raster.alpha_ref;
                    let is_1to1_sc = dpx_dx == 65536
                        && (px_start_fp >> 16) >= sx_min
                        && ((px_start_fp >> 16) + count as i64 - 1) <= sx_max;
                    let is_2x_sc = dpx_dx == 32768
                        && (px_start_fp >> 16) >= sx_min
                        && (((px_start_fp + (count as i64 - 1) * 32768) >> 16) <= sx_max);
                    #[inline(always)]
                    #[allow(clippy::too_many_arguments)]
                    fn apply_sepalpha_cone_px(
                        d: &mut [u8],
                        s: &[u8],
                        untinted: bool,
                        rgb_white: bool,
                        br: u32,
                        bg: u32,
                        bb: u32,
                        ba: u32,
                        ba_u8: u8,
                        alpha_test: bool,
                        alpha_ref: u8,
                        mode: u8,
                    ) {
                        let sa_u8 = if ba_u8 == 255 {
                            s[3]
                        } else {
                            div255(u32::from(s[3]) * ba)
                        };
                        if alpha_test && sa_u8 <= alpha_ref {
                            return;
                        }
                        let (sr, sg, sb) = if untinted || rgb_white {
                            (u32::from(s[0]), u32::from(s[1]), u32::from(s[2]))
                        } else {
                            (
                                u32::from(div255(u32::from(s[0]) * br)),
                                u32::from(div255(u32::from(s[1]) * bg)),
                                u32::from(div255(u32::from(s[2]) * bb)),
                            )
                        };
                        let sa = u32::from(sa_u8);
                        if mode == 2 {
                            if sa == 0 {
                                return;
                            }
                            if sa == 255 {
                                d[0] = sr as u8;
                                d[1] = sg as u8;
                                d[2] = sb as u8;
                                d[3] = 255;
                            } else {
                                let inv = 255 - sa;
                                d[0] = div255(sr * sa + u32::from(d[0]) * inv);
                                d[1] = div255(sg * sa + u32::from(d[1]) * inv);
                                d[2] = div255(sb * sa + u32::from(d[2]) * inv);
                                d[3] =
                                    (sa + u32::from(div255(u32::from(d[3]) * inv))).min(255) as u8;
                            }
                        } else if mode == 1 {
                            if sa != 0 {
                                d[0] = d[0].saturating_add(div255(sr * sa));
                                d[1] = d[1].saturating_add(div255(sg * sa));
                                d[2] = d[2].saturating_add(div255(sb * sa));
                            }
                            d[3] = div255(sa * u32::from(d[3]));
                        } else {
                            if sa == 255 {
                                d[0] = sr as u8;
                                d[1] = sg as u8;
                                d[2] = sb as u8;
                                // sa == 255 -> div255(255 * d[3]) == d[3]
                            } else if sa == 0 {
                                d[3] = 0;
                            } else {
                                let inv = 255 - sa;
                                d[0] = div255(sr * sa + u32::from(d[0]) * inv);
                                d[1] = div255(sg * sa + u32::from(d[1]) * inv);
                                d[2] = div255(sb * sa + u32::from(d[2]) * inv);
                                d[3] = div255(sa * u32::from(d[3]));
                            }
                        }
                    }
                    if is_1to1_sc {
                        const ALPHA_MASK: u64 = 0xFF00_0000_FF00_0000;
                        let sx0 = (px_start_fp >> 16) as usize;
                        for y in ys {
                            let Some(py) = row_py(y) else {
                                continue;
                            };
                            let s_start = (py * src_stride + sx0) * 4;
                            let d_start = (y as usize * dst_stride + dx0) * 4;
                            let src_row = &src_rgba[s_start..s_start + count * 4];
                            let dst_row = &mut self.pixels[d_start..d_start + count * 4];
                            let mut s_chunks = src_row.chunks_exact(16);
                            let mut d_chunks = dst_row.chunks_exact_mut(16);
                            for (s16, d16) in (&mut s_chunks).zip(&mut d_chunks) {
                                if alpha_test {
                                    let slo = u64::from_ne_bytes(s16[0..8].try_into().unwrap());
                                    let shi = u64::from_ne_bytes(s16[8..16].try_into().unwrap());
                                    if ((slo | shi) & ALPHA_MASK) == 0 {
                                        continue;
                                    }
                                }
                                for i in 0..4 {
                                    let off = i * 4;
                                    apply_sepalpha_cone_px(
                                        &mut d16[off..off + 4],
                                        &s16[off..off + 4],
                                        untinted,
                                        rgb_white,
                                        br,
                                        bg,
                                        bb,
                                        ba,
                                        ba_u8,
                                        alpha_test,
                                        alpha_ref,
                                        if sepalpha_over {
                                            2
                                        } else if sepalpha_cone_add {
                                            1
                                        } else {
                                            0
                                        },
                                    );
                                }
                            }
                            for (s, d) in s_chunks
                                .remainder()
                                .chunks_exact(4)
                                .zip(d_chunks.into_remainder().chunks_exact_mut(4))
                            {
                                apply_sepalpha_cone_px(
                                    d,
                                    s,
                                    untinted,
                                    rgb_white,
                                    br,
                                    bg,
                                    bb,
                                    ba,
                                    ba_u8,
                                    alpha_test,
                                    alpha_ref,
                                    if sepalpha_over {
                                        2
                                    } else if sepalpha_cone_add {
                                        1
                                    } else {
                                        0
                                    },
                                );
                            }
                        }
                    } else if is_2x_sc {
                        for y in ys {
                            let Some(py) = row_py(y) else {
                                continue;
                            };
                            let srow_start = py * src_stride * 4;
                            let src_row = &src_rgba[srow_start..srow_start + src_stride * 4];
                            let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                            let dst_row = &mut self.pixels[drow_start..drow_start + count * 4];
                            let mut px_fp = px_start_fp;
                            for d in dst_row.chunks_exact_mut(4) {
                                let px = (px_fp >> 16) as usize * 4;
                                px_fp += 32768;
                                if alpha_test && src_row[px + 3] == 0 {
                                    continue;
                                }
                                apply_sepalpha_cone_px(
                                    d,
                                    &src_row[px..px + 4],
                                    untinted,
                                    rgb_white,
                                    br,
                                    bg,
                                    bb,
                                    ba,
                                    ba_u8,
                                    alpha_test,
                                    alpha_ref,
                                    if sepalpha_over {
                                        2
                                    } else if sepalpha_cone_add {
                                        1
                                    } else {
                                        0
                                    },
                                );
                            }
                        }
                    } else {
                        for y in ys {
                            let Some(py) = row_py(y) else {
                                continue;
                            };
                            let srow_start = py * src_stride * 4;
                            let src_row = &src_rgba[srow_start..srow_start + src_stride * 4];
                            let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                            let dst_row = &mut self.pixels[drow_start..drow_start + count * 4];
                            let mut px_fp = px_start_fp;
                            for d in dst_row.chunks_exact_mut(4) {
                                let px = (px_fp >> 16).clamp(sx_min, sx_max) as usize * 4;
                                px_fp += dpx_dx;
                                if alpha_test && src_row[px + 3] == 0 {
                                    continue;
                                }
                                apply_sepalpha_cone_px(
                                    d,
                                    &src_row[px..px + 4],
                                    untinted,
                                    rgb_white,
                                    br,
                                    bg,
                                    bb,
                                    ba,
                                    ba_u8,
                                    alpha_test,
                                    alpha_ref,
                                    if sepalpha_over {
                                        2
                                    } else if sepalpha_cone_add {
                                        1
                                    } else {
                                        0
                                    },
                                );
                            }
                        }
                    }
                    crate::profile::record(t_sh, "gfx.blit.sepalpha_cone", area_px);
                    return;
                }

                // Dedicated alpha-only mask write fast path (gpu_set_colorwriteenable(0,0,0,1) + !blend,
                // used by scr_draw_set_mask in Chapter 3).
                if alpha_write_fast {
                    let alpha_test = self.raster.alpha_test;
                    let alpha_ref = self.raster.alpha_ref;
                    let is_1to1_am = dpx_dx == 65536
                        && (px_start_fp >> 16) >= sx_min
                        && ((px_start_fp >> 16) + count as i64 - 1) <= sx_max;
                    if is_1to1_am {
                        let sx0 = (px_start_fp >> 16) as usize;
                        for y in ys {
                            let Some(py) = row_py(y) else {
                                continue;
                            };
                            let s_start = (py * src_stride + sx0) * 4;
                            let d_start = (y as usize * dst_stride + dx0) * 4;
                            let src_row = &src_rgba[s_start..s_start + count * 4];
                            let dst_row = &mut self.pixels[d_start..d_start + count * 4];
                            if !alpha_test && ba_u8 == 255 {
                                for (s, d) in
                                    src_row.chunks_exact(4).zip(dst_row.chunks_exact_mut(4))
                                {
                                    d[3] = s[3];
                                }
                            } else if !alpha_test {
                                for (s, d) in
                                    src_row.chunks_exact(4).zip(dst_row.chunks_exact_mut(4))
                                {
                                    d[3] = div255(u32::from(s[3]) * ba);
                                }
                            } else {
                                for (s, d) in
                                    src_row.chunks_exact(4).zip(dst_row.chunks_exact_mut(4))
                                {
                                    let out_a = if ba_u8 == 255 {
                                        s[3]
                                    } else {
                                        div255(u32::from(s[3]) * ba)
                                    };
                                    if out_a > alpha_ref {
                                        d[3] = out_a;
                                    }
                                }
                            }
                        }
                    } else {
                        for y in ys {
                            let Some(py) = row_py(y) else {
                                continue;
                            };
                            let srow_start = py * src_stride * 4;
                            let src_row = &src_rgba[srow_start..srow_start + src_stride * 4];
                            let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                            let dst_row = &mut self.pixels[drow_start..drow_start + count * 4];
                            let mut px_fp = px_start_fp;
                            if !alpha_test && ba_u8 == 255 {
                                for d in dst_row.chunks_exact_mut(4) {
                                    let px = (px_fp >> 16).clamp(sx_min, sx_max) as usize * 4;
                                    px_fp += dpx_dx;
                                    d[3] = src_row[px + 3];
                                }
                            } else if !alpha_test {
                                for d in dst_row.chunks_exact_mut(4) {
                                    let px = (px_fp >> 16).clamp(sx_min, sx_max) as usize * 4;
                                    px_fp += dpx_dx;
                                    d[3] = div255(u32::from(src_row[px + 3]) * ba);
                                }
                            } else {
                                for d in dst_row.chunks_exact_mut(4) {
                                    let px = (px_fp >> 16).clamp(sx_min, sx_max) as usize * 4;
                                    px_fp += dpx_dx;
                                    let out_a = if ba_u8 == 255 {
                                        src_row[px + 3]
                                    } else {
                                        div255(u32::from(src_row[px + 3]) * ba)
                                    };
                                    if out_a > alpha_ref {
                                        d[3] = out_a;
                                    }
                                }
                            }
                        }
                    }
                    crate::profile::record(t_sh, "gfx.blit.alpha_mask", area_px);
                    return;
                }

                // Dedicated bm_dest_alpha / bm_inv_dest_alpha fast path (used by scr_draw_in_mask_begin
                // in Chapter 3, typically with alpha_test enabled).
                if dest_alpha_fast {
                    const ALPHA_MASK: u64 = 0xFF00_0000_FF00_0000;
                    let alpha_test = self.raster.alpha_test;
                    let alpha_ref = self.raster.alpha_ref;
                    #[inline(always)]
                    #[allow(clippy::too_many_arguments)]
                    fn apply_dest_alpha_px(
                        d: &mut [u8],
                        s: &[u8],
                        untinted: bool,
                        rgb_white: bool,
                        br: u32,
                        bg: u32,
                        bb: u32,
                        ba: u32,
                        ba_u8: u8,
                        alpha_test: bool,
                        alpha_ref: u8,
                    ) {
                        let da = d[3];
                        if da == 0 {
                            return;
                        }
                        let out_a = if ba_u8 == 255 {
                            s[3]
                        } else {
                            div255(u32::from(s[3]) * ba)
                        };
                        if alpha_test && out_a <= alpha_ref {
                            return;
                        }
                        let src = if untinted {
                            [s[0], s[1], s[2], s[3]]
                        } else if rgb_white {
                            [s[0], s[1], s[2], out_a]
                        } else {
                            [
                                div255(u32::from(s[0]) * br),
                                div255(u32::from(s[1]) * bg),
                                div255(u32::from(s[2]) * bb),
                                out_a,
                            ]
                        };
                        if da == 255 {
                            d.copy_from_slice(&src);
                        } else {
                            blend_dest_alpha_swar(d, rgba_to_lanes(src), src);
                        }
                    }

                    let is_1to1_da = dpx_dx == 65536
                        && (px_start_fp >> 16) >= sx_min
                        && ((px_start_fp >> 16) + count as i64 - 1) <= sx_max;
                    if is_1to1_da {
                        let sx0 = (px_start_fp >> 16) as usize;
                        for y in ys {
                            let Some(py) = row_py(y) else {
                                continue;
                            };
                            let s_start = (py * src_stride + sx0) * 4;
                            let d_start = (y as usize * dst_stride + dx0) * 4;
                            let src_row = &src_rgba[s_start..s_start + count * 4];
                            let dst_row = &mut self.pixels[d_start..d_start + count * 4];
                            let mut s_chunks = src_row.chunks_exact(16);
                            let mut d_chunks = dst_row.chunks_exact_mut(16);
                            for (s16, d16) in (&mut s_chunks).zip(&mut d_chunks) {
                                let dlo = u64::from_ne_bytes(d16[0..8].try_into().unwrap());
                                let dhi = u64::from_ne_bytes(d16[8..16].try_into().unwrap());
                                if ((dlo | dhi) & ALPHA_MASK) == 0 {
                                    continue;
                                }
                                if untinted && ((dlo & dhi) & ALPHA_MASK) == ALPHA_MASK {
                                    if !alpha_test {
                                        d16.copy_from_slice(s16);
                                        continue;
                                    }
                                    let slo = u64::from_ne_bytes(s16[0..8].try_into().unwrap());
                                    let shi = u64::from_ne_bytes(s16[8..16].try_into().unwrap());
                                    if ((slo | shi) & ALPHA_MASK) == 0 {
                                        continue;
                                    }
                                    if ((slo & shi) & ALPHA_MASK) == ALPHA_MASK && alpha_ref < 255 {
                                        d16.copy_from_slice(s16);
                                        continue;
                                    }
                                }
                                for i in 0..4 {
                                    let off = i * 4;
                                    apply_dest_alpha_px(
                                        &mut d16[off..off + 4],
                                        &s16[off..off + 4],
                                        untinted,
                                        rgb_white,
                                        br,
                                        bg,
                                        bb,
                                        ba,
                                        ba_u8,
                                        alpha_test,
                                        alpha_ref,
                                    );
                                }
                            }
                            for (s, d) in s_chunks
                                .remainder()
                                .chunks_exact(4)
                                .zip(d_chunks.into_remainder().chunks_exact_mut(4))
                            {
                                apply_dest_alpha_px(
                                    d, s, untinted, rgb_white, br, bg, bb, ba, ba_u8, alpha_test,
                                    alpha_ref,
                                );
                            }
                        }
                    } else {
                        for y in ys {
                            let Some(py) = row_py(y) else {
                                continue;
                            };
                            let srow_start = py * src_stride * 4;
                            let src_row = &src_rgba[srow_start..srow_start + src_stride * 4];
                            let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                            let dst_row = &mut self.pixels[drow_start..drow_start + count * 4];
                            let mut px_fp = px_start_fp;
                            let mut d_chunks = dst_row.chunks_exact_mut(16);
                            for d16 in &mut d_chunks {
                                let dlo = u64::from_ne_bytes(d16[0..8].try_into().unwrap());
                                let dhi = u64::from_ne_bytes(d16[8..16].try_into().unwrap());
                                if ((dlo | dhi) & ALPHA_MASK) == 0 {
                                    px_fp += dpx_dx * 4;
                                    continue;
                                }
                                for i in 0..4 {
                                    let px = (px_fp >> 16).clamp(sx_min, sx_max) as usize * 4;
                                    px_fp += dpx_dx;
                                    let off = i * 4;
                                    apply_dest_alpha_px(
                                        &mut d16[off..off + 4],
                                        &src_row[px..px + 4],
                                        untinted,
                                        rgb_white,
                                        br,
                                        bg,
                                        bb,
                                        ba,
                                        ba_u8,
                                        alpha_test,
                                        alpha_ref,
                                    );
                                }
                            }
                            for d in d_chunks.into_remainder().chunks_exact_mut(4) {
                                let px = (px_fp >> 16).clamp(sx_min, sx_max) as usize * 4;
                                px_fp += dpx_dx;
                                apply_dest_alpha_px(
                                    d,
                                    &src_row[px..px + 4],
                                    untinted,
                                    rgb_white,
                                    br,
                                    bg,
                                    bb,
                                    ba,
                                    ba_u8,
                                    alpha_test,
                                    alpha_ref,
                                );
                            }
                        }
                    }
                    crate::profile::record(t_sh, "gfx.blit.dest_alpha", area_px);
                    return;
                }

                // Dedicated 1:1 unscaled horizontal contiguous slice path
                let is_1to1 = dpx_dx == 65536
                    && (px_start_fp >> 16) >= sx_min
                    && ((px_start_fp >> 16) + count as i64 - 1) <= sx_max;
                if is_1to1 {
                    const ALPHA_MASK: u64 = 0xFF00_0000_FF00_0000;
                    let sx0 = (px_start_fp >> 16) as usize;
                    if add_blend {
                        let y_start = ys.start;
                        let ys_len = (ys.end - ys.start) as usize;
                        let dst_raw = SendMutPixels {
                            ptr: self.pixels.as_mut_ptr(),
                            len: self.pixels.len(),
                        };
                        let ba_sq = div255(ba * ba);
                        let process_add_rows = |r_start: usize, r_end: usize| {
                            for ri in r_start..r_end {
                                let y = y_start + ri as i32;
                                let Some(py) = row_py(y) else {
                                    continue;
                                };
                                let s_start = (py * src_stride + sx0) * 4;
                                let d_start = (y as usize * dst_stride + dx0) * 4;
                                let src_row = &src_rgba[s_start..s_start + count * 4];
                                // SAFETY: Every `ri` maps to a strictly distinct `y` row.
                                let dst_row = unsafe { dst_raw.row_slice_mut(d_start, count * 4) };
                                let mut s_chunks = src_row.chunks_exact(16);
                                let mut d_chunks = dst_row.chunks_exact_mut(16);
                                if rgb_white && ba_u8 == 255 {
                                    for (s16, d16) in (&mut s_chunks).zip(&mut d_chunks) {
                                        let lo = u64::from_le_bytes(s16[0..8].try_into().unwrap());
                                        let hi = u64::from_le_bytes(s16[8..16].try_into().unwrap());
                                        if ((lo | hi) & ALPHA_MASK) == 0 {
                                            continue;
                                        }
                                        if (lo & hi & ALPHA_MASK) == ALPHA_MASK {
                                            for i in 0..4 {
                                                let off = i * 4;
                                                d16[off] = d16[off].saturating_add(s16[off]);
                                                d16[off + 1] =
                                                    d16[off + 1].saturating_add(s16[off + 1]);
                                                d16[off + 2] =
                                                    d16[off + 2].saturating_add(s16[off + 2]);
                                                d16[off + 3] = 255;
                                            }
                                            continue;
                                        }
                                        for i in 0..4 {
                                            let off = i * 4;
                                            let s = &s16[off..off + 4];
                                            let sa = s[3];
                                            if sa == 0 {
                                                continue;
                                            }
                                            let d = &mut d16[off..off + 4];
                                            if sa == 255 {
                                                d[0] = d[0].saturating_add(s[0]);
                                                d[1] = d[1].saturating_add(s[1]);
                                                d[2] = d[2].saturating_add(s[2]);
                                                d[3] = 255;
                                            } else {
                                                let a = u32::from(sa);
                                                if (s[0] | s[1] | s[2]) != 0 {
                                                    d[0] = d[0].saturating_add(div255(
                                                        u32::from(s[0]) * a,
                                                    ));
                                                    d[1] = d[1].saturating_add(div255(
                                                        u32::from(s[1]) * a,
                                                    ));
                                                    d[2] = d[2].saturating_add(div255(
                                                        u32::from(s[2]) * a,
                                                    ));
                                                }
                                                d[3] = d[3].saturating_add(div255(a * a));
                                            }
                                        }
                                    }
                                    for (s, d) in s_chunks
                                        .remainder()
                                        .chunks_exact(4)
                                        .zip(d_chunks.into_remainder().chunks_exact_mut(4))
                                    {
                                        let sa = s[3];
                                        if sa == 0 {
                                            continue;
                                        }
                                        if sa == 255 {
                                            d[0] = d[0].saturating_add(s[0]);
                                            d[1] = d[1].saturating_add(s[1]);
                                            d[2] = d[2].saturating_add(s[2]);
                                            d[3] = 255;
                                        } else {
                                            let a = u32::from(sa);
                                            if (s[0] | s[1] | s[2]) != 0 {
                                                d[0] = d[0]
                                                    .saturating_add(div255(u32::from(s[0]) * a));
                                                d[1] = d[1]
                                                    .saturating_add(div255(u32::from(s[1]) * a));
                                                d[2] = d[2]
                                                    .saturating_add(div255(u32::from(s[2]) * a));
                                            }
                                            d[3] = d[3].saturating_add(div255(a * a));
                                        }
                                    }
                                } else {
                                    for (s16, d16) in (&mut s_chunks).zip(&mut d_chunks) {
                                        let lo = u64::from_le_bytes(s16[0..8].try_into().unwrap());
                                        let hi = u64::from_le_bytes(s16[8..16].try_into().unwrap());
                                        if ((lo | hi) & ALPHA_MASK) == 0 {
                                            continue;
                                        }
                                        for i in 0..4 {
                                            let off = i * 4;
                                            let s = &s16[off..off + 4];
                                            let s3 = s[3];
                                            if s3 == 0 {
                                                continue;
                                            }
                                            let sa = if ba_u8 == 255 {
                                                s3
                                            } else if s3 == 255 {
                                                ba_u8
                                            } else {
                                                div255(u32::from(s3) * ba)
                                            };
                                            if sa == 0 {
                                                continue;
                                            }
                                            let d = &mut d16[off..off + 4];
                                            let a = u32::from(sa);
                                            if (s[0] | s[1] | s[2]) != 0 {
                                                let (sr, sg, sb) = if rgb_white {
                                                    (
                                                        u32::from(s[0]),
                                                        u32::from(s[1]),
                                                        u32::from(s[2]),
                                                    )
                                                } else {
                                                    (
                                                        u32::from(div255(u32::from(s[0]) * br)),
                                                        u32::from(div255(u32::from(s[1]) * bg)),
                                                        u32::from(div255(u32::from(s[2]) * bb)),
                                                    )
                                                };
                                                d[0] = d[0].saturating_add(div255(sr * a));
                                                d[1] = d[1].saturating_add(div255(sg * a));
                                                d[2] = d[2].saturating_add(div255(sb * a));
                                            }
                                            d[3] = d[3].saturating_add(if s3 == 255 {
                                                ba_sq
                                            } else {
                                                div255(a * a)
                                            });
                                        }
                                    }
                                    for (s, d) in s_chunks
                                        .remainder()
                                        .chunks_exact(4)
                                        .zip(d_chunks.into_remainder().chunks_exact_mut(4))
                                    {
                                        let s3 = s[3];
                                        if s3 == 0 {
                                            continue;
                                        }
                                        let sa = if ba_u8 == 255 {
                                            s3
                                        } else if s3 == 255 {
                                            ba_u8
                                        } else {
                                            div255(u32::from(s3) * ba)
                                        };
                                        if sa == 0 {
                                            continue;
                                        }
                                        let a = u32::from(sa);
                                        if (s[0] | s[1] | s[2]) != 0 {
                                            let (sr, sg, sb) = if rgb_white {
                                                (u32::from(s[0]), u32::from(s[1]), u32::from(s[2]))
                                            } else {
                                                (
                                                    u32::from(div255(u32::from(s[0]) * br)),
                                                    u32::from(div255(u32::from(s[1]) * bg)),
                                                    u32::from(div255(u32::from(s[2]) * bb)),
                                                )
                                            };
                                            d[0] = d[0].saturating_add(div255(sr * a));
                                            d[1] = d[1].saturating_add(div255(sg * a));
                                            d[2] = d[2].saturating_add(div255(sb * a));
                                        }
                                        d[3] = d[3].saturating_add(if s3 == 255 {
                                            ba_sq
                                        } else {
                                            div255(a * a)
                                        });
                                    }
                                }
                            }
                        };
                        if area_px >= 65_536 && ys_len >= 48 {
                            parallel_pool::parallel_for(ys_len, 24, &process_add_rows);
                        } else {
                            process_add_rows(0, ys_len);
                        }
                        crate::profile::record(t_sh, "gfx.blit.1to1", area_px);
                        return;
                    }
                    for y in ys {
                        let Some(py) = row_py(y) else {
                            continue;
                        };
                        let s_start = (py * src_stride + sx0) * 4;
                        let d_start = (y as usize * dst_stride + dx0) * 4;
                        let src_row = &src_rgba[s_start..s_start + count * 4];
                        let dst_row = &mut self.pixels[d_start..d_start + count * 4];
                        if !blend_enabled && untinted {
                            dst_row.copy_from_slice(src_row);
                        } else if untinted {
                            let mut s_chunks = src_row.chunks_exact(16);
                            let mut d_chunks = dst_row.chunks_exact_mut(16);
                            for (s16, d16) in (&mut s_chunks).zip(&mut d_chunks) {
                                let lo = u64::from_le_bytes(s16[0..8].try_into().unwrap());
                                let hi = u64::from_le_bytes(s16[8..16].try_into().unwrap());
                                if (lo & hi & ALPHA_MASK) == ALPHA_MASK {
                                    d16.copy_from_slice(s16);
                                    continue;
                                }
                                if ((lo | hi) & ALPHA_MASK) == 0 {
                                    continue;
                                }
                                for i in 0..4 {
                                    let off = i * 4;
                                    let s = &s16[off..off + 4];
                                    let sa = s[3];
                                    if sa == 0 {
                                        continue;
                                    }
                                    let d = &mut d16[off..off + 4];
                                    if sa == 255 {
                                        d.copy_from_slice(s);
                                    } else {
                                        let a64 = u64::from(sa);
                                        let sp = rgba_to_lanes([s[0], s[1], s[2], sa]) * a64;
                                        blend_over_swar(d, sp, 255 - a64);
                                    }
                                }
                            }
                            for (s, d) in s_chunks
                                .remainder()
                                .chunks_exact(4)
                                .zip(d_chunks.into_remainder().chunks_exact_mut(4))
                            {
                                let sa = s[3];
                                if sa == 0 {
                                    continue;
                                }
                                if sa == 255 {
                                    d.copy_from_slice(s);
                                } else {
                                    let a64 = u64::from(sa);
                                    let sp = rgba_to_lanes([s[0], s[1], s[2], sa]) * a64;
                                    blend_over_swar(d, sp, 255 - a64);
                                }
                            }
                        } else if rgb_white {
                            let mut s_chunks = src_row.chunks_exact(16);
                            let mut d_chunks = dst_row.chunks_exact_mut(16);
                            for (s16, d16) in (&mut s_chunks).zip(&mut d_chunks) {
                                let lo = u64::from_le_bytes(s16[0..8].try_into().unwrap());
                                let hi = u64::from_le_bytes(s16[8..16].try_into().unwrap());
                                if blend_enabled && ((lo | hi) & ALPHA_MASK) == 0 {
                                    continue;
                                }
                                if blend_enabled
                                    && ba_u8 < 255
                                    && (lo & hi & ALPHA_MASK) == ALPHA_MASK
                                {
                                    for i in 0..4 {
                                        let o = i * 4;
                                        let sp =
                                            rgba_to_lanes([s16[o], s16[o + 1], s16[o + 2], ba_u8])
                                                * ba64;
                                        blend_over_swar(&mut d16[o..o + 4], sp, inv_ba64);
                                    }
                                    continue;
                                }
                                for i in 0..4 {
                                    let o = i * 4;
                                    let s = &s16[o..o + 4];
                                    if blend_enabled && s[3] == 0 {
                                        continue;
                                    }
                                    let sa = if s[3] == 255 {
                                        ba_u8
                                    } else {
                                        div255(u32::from(s[3]) * ba)
                                    };
                                    if blend_enabled && sa == 0 {
                                        continue;
                                    }
                                    let d = &mut d16[o..o + 4];
                                    if !blend_enabled || sa == 255 {
                                        d[0] = s[0];
                                        d[1] = s[1];
                                        d[2] = s[2];
                                        d[3] = sa;
                                    } else if s[3] == 255 {
                                        let sp = rgba_to_lanes([s[0], s[1], s[2], ba_u8]) * ba64;
                                        blend_over_swar(d, sp, inv_ba64);
                                    } else {
                                        let a64 = u64::from(sa);
                                        let sp = rgba_to_lanes([s[0], s[1], s[2], sa]) * a64;
                                        blend_over_swar(d, sp, 255 - a64);
                                    }
                                }
                            }
                            for (s, d) in s_chunks
                                .remainder()
                                .chunks_exact(4)
                                .zip(d_chunks.into_remainder().chunks_exact_mut(4))
                            {
                                if blend_enabled && s[3] == 0 {
                                    continue;
                                }
                                let sa = if s[3] == 255 {
                                    ba_u8
                                } else {
                                    div255(u32::from(s[3]) * ba)
                                };
                                if blend_enabled && sa == 0 {
                                    continue;
                                }
                                if !blend_enabled || sa == 255 {
                                    d[0] = s[0];
                                    d[1] = s[1];
                                    d[2] = s[2];
                                    d[3] = sa;
                                } else if s[3] == 255 {
                                    let sp = rgba_to_lanes([s[0], s[1], s[2], ba_u8]) * ba64;
                                    blend_over_swar(d, sp, inv_ba64);
                                } else {
                                    let a64 = u64::from(sa);
                                    let sp = rgba_to_lanes([s[0], s[1], s[2], sa]) * a64;
                                    blend_over_swar(d, sp, 255 - a64);
                                }
                            }
                        } else {
                            let mut s_chunks = src_row.chunks_exact(16);
                            let mut d_chunks = dst_row.chunks_exact_mut(16);
                            for (s16, d16) in (&mut s_chunks).zip(&mut d_chunks) {
                                if blend_enabled {
                                    let lo = u64::from_le_bytes(s16[0..8].try_into().unwrap());
                                    let hi = u64::from_le_bytes(s16[8..16].try_into().unwrap());
                                    if ((lo | hi) & ALPHA_MASK) == 0 {
                                        continue;
                                    }
                                }
                                for i in 0..4 {
                                    let o = i * 4;
                                    let s = &s16[o..o + 4];
                                    if blend_enabled && s[3] == 0 {
                                        continue;
                                    }
                                    let sa = if ba_u8 == 255 {
                                        s[3]
                                    } else if s[3] == 255 {
                                        ba_u8
                                    } else {
                                        div255(u32::from(s[3]) * ba)
                                    };
                                    if blend_enabled && sa == 0 {
                                        continue;
                                    }
                                    let sr = div255(u32::from(s[0]) * br);
                                    let sg = div255(u32::from(s[1]) * bg);
                                    let sb = div255(u32::from(s[2]) * bb);
                                    let d = &mut d16[o..o + 4];
                                    if !blend_enabled || sa == 255 {
                                        d[0] = sr;
                                        d[1] = sg;
                                        d[2] = sb;
                                        d[3] = sa;
                                    } else {
                                        let a64 = u64::from(sa);
                                        let sp = rgba_to_lanes([sr, sg, sb, sa]) * a64;
                                        blend_over_swar(d, sp, 255 - a64);
                                    }
                                }
                            }
                            for (s, d) in s_chunks
                                .remainder()
                                .chunks_exact(4)
                                .zip(d_chunks.into_remainder().chunks_exact_mut(4))
                            {
                                if blend_enabled && s[3] == 0 {
                                    continue;
                                }
                                let sa = if ba_u8 == 255 {
                                    s[3]
                                } else if s[3] == 255 {
                                    ba_u8
                                } else {
                                    div255(u32::from(s[3]) * ba)
                                };
                                if blend_enabled && sa == 0 {
                                    continue;
                                }
                                let sr = div255(u32::from(s[0]) * br);
                                let sg = div255(u32::from(s[1]) * bg);
                                let sb = div255(u32::from(s[2]) * bb);
                                if !blend_enabled || sa == 255 {
                                    d[0] = sr;
                                    d[1] = sg;
                                    d[2] = sb;
                                    d[3] = sa;
                                } else {
                                    let a64 = u64::from(sa);
                                    let sp = rgba_to_lanes([sr, sg, sb, sa]) * a64;
                                    blend_over_swar(d, sp, 255 - a64);
                                }
                            }
                        }
                    }
                    crate::profile::record(t_sh, "gfx.blit.1to1", area_px);
                    return;
                }

                // Dedicated exact 2x horizontal + paired 2x vertical path (320x240 -> 640x480 view).
                let lead_2x = usize::from((px_start_fp & 0xFFFF) >= 32768);
                let pairs_2x = count.saturating_sub(lead_2x) / 2;
                let sx0_2x = (px_start_fp + (lead_2x as i64) * 32768) >> 16;
                if dpx_dx == 32768
                    && pairs_2x > 0
                    && (px_start_fp >> 16) >= sx_min
                    && sx0_2x + pairs_2x as i64 <= sx_max + 1
                {
                    let sx0 = sx0_2x as usize;
                    let lead_px = (px_start_fp >> 16).clamp(sx_min, sx_max) as usize;
                    let tail_start = lead_2x + pairs_2x * 2;
                    let has_tail = tail_start < count;
                    let tail_px = if has_tail {
                        ((px_start_fp + (tail_start as i64) * 32768) >> 16).clamp(sx_min, sx_max)
                            as usize
                    } else {
                        0
                    };
                    #[inline(always)]
                    #[allow(clippy::too_many_arguments)]
                    fn blit_one_px(
                        d: &mut [u8],
                        s: &[u8],
                        blend_enabled: bool,
                        add_blend: bool,
                        untinted: bool,
                        rgb_white: bool,
                        br: u32,
                        bg: u32,
                        bb: u32,
                        ba: u32,
                        ba_u8: u8,
                        ba64: u64,
                        inv_ba64: u64,
                    ) {
                        if add_blend {
                            if s[3] == 0 {
                                return;
                            }
                            let sa = if ba_u8 == 255 {
                                s[3]
                            } else if s[3] == 255 {
                                ba_u8
                            } else {
                                div255(u32::from(s[3]) * ba)
                            };
                            if sa == 0 {
                                return;
                            }
                            let a = u32::from(sa);
                            let (sr, sg, sb) = if rgb_white {
                                (u32::from(s[0]), u32::from(s[1]), u32::from(s[2]))
                            } else {
                                (
                                    u32::from(div255(u32::from(s[0]) * br)),
                                    u32::from(div255(u32::from(s[1]) * bg)),
                                    u32::from(div255(u32::from(s[2]) * bb)),
                                )
                            };
                            d[0] = d[0].saturating_add(div255(sr * a));
                            d[1] = d[1].saturating_add(div255(sg * a));
                            d[2] = d[2].saturating_add(div255(sb * a));
                            d[3] = d[3].saturating_add(div255(a * a));
                        } else if untinted {
                            let sa = s[3];
                            if !blend_enabled || sa == 255 {
                                d.copy_from_slice(s);
                            } else if sa != 0 {
                                let a64 = u64::from(sa);
                                let sp = rgba_to_lanes([s[0], s[1], s[2], sa]) * a64;
                                blend_over_swar(d, sp, 255 - a64);
                            }
                        } else if rgb_white {
                            let s3 = s[3];
                            if !blend_enabled {
                                let sa = if s3 == 255 {
                                    ba_u8
                                } else {
                                    div255(u32::from(s3) * ba)
                                };
                                d[0] = s[0];
                                d[1] = s[1];
                                d[2] = s[2];
                                d[3] = sa;
                            } else if s3 == 255 {
                                let sp = rgba_to_lanes([s[0], s[1], s[2], ba_u8]) * ba64;
                                blend_over_swar(d, sp, inv_ba64);
                            } else if s3 != 0 {
                                let sa = div255(u32::from(s3) * ba);
                                if sa != 0 {
                                    let a64 = u64::from(sa);
                                    let sp = rgba_to_lanes([s[0], s[1], s[2], sa]) * a64;
                                    blend_over_swar(d, sp, 255 - a64);
                                }
                            }
                        } else {
                            let s3 = s[3];
                            if blend_enabled && s3 == 0 {
                                return;
                            }
                            let sa = if ba_u8 == 255 {
                                s3
                            } else if s3 == 255 {
                                ba_u8
                            } else {
                                div255(u32::from(s3) * ba)
                            };
                            if !blend_enabled || sa == 255 {
                                d[0] = div255(u32::from(s[0]) * br);
                                d[1] = div255(u32::from(s[1]) * bg);
                                d[2] = div255(u32::from(s[2]) * bb);
                                d[3] = sa;
                            } else if sa != 0 {
                                let sr = div255(u32::from(s[0]) * br);
                                let sg = div255(u32::from(s[1]) * bg);
                                let sb = div255(u32::from(s[2]) * bb);
                                let a64 = u64::from(sa);
                                let sp = rgba_to_lanes([sr, sg, sb, sa]) * a64;
                                blend_over_swar(d, sp, 255 - a64);
                            }
                        }
                    }

                    let mut y = ys.start;
                    while y < ys.end {
                        let Some(py) = row_py(y) else {
                            y += 1;
                            continue;
                        };
                        let srow_start = py * src_stride * 4;
                        let src_row = &src_rgba[srow_start..srow_start + src_stride * 4];
                        let src_mid = &src_row[sx0 * 4..(sx0 + pairs_2x) * 4];
                        let paired = y + 1 < ys.end && row_py(y + 1) == Some(py);
                        if paired {
                            let d0_start = (y as usize * dst_stride + dx0) * 4;
                            let split_at = (y as usize + 1) * dst_stride * 4;
                            let (top, bot) = self.pixels.split_at_mut(split_at);
                            let dst0 = &mut top[d0_start..d0_start + count * 4];
                            let dst1 = &mut bot[dx0 * 4..dx0 * 4 + count * 4];
                            if lead_2x == 1 {
                                let s = &src_row[lead_px * 4..lead_px * 4 + 4];
                                blit_one_px(
                                    &mut dst0[0..4],
                                    s,
                                    blend_enabled,
                                    add_blend,
                                    untinted,
                                    rgb_white,
                                    br,
                                    bg,
                                    bb,
                                    ba,
                                    ba_u8,
                                    ba64,
                                    inv_ba64,
                                );
                                blit_one_px(
                                    &mut dst1[0..4],
                                    s,
                                    blend_enabled,
                                    add_blend,
                                    untinted,
                                    rgb_white,
                                    br,
                                    bg,
                                    bb,
                                    ba,
                                    ba_u8,
                                    ba64,
                                    inv_ba64,
                                );
                            }
                            const ALPHA_MASK: u64 = 0xFF00_0000_FF00_0000;
                            let d0_mid = &mut dst0[lead_2x * 4..(lead_2x + pairs_2x * 2) * 4];
                            let d1_mid = &mut dst1[lead_2x * 4..(lead_2x + pairs_2x * 2) * 4];
                            if untinted && !add_blend {
                                let mut s_chunks = src_mid.chunks_exact(16);
                                let mut d0_chunks = d0_mid.chunks_exact_mut(32);
                                let mut d1_chunks = d1_mid.chunks_exact_mut(32);
                                for (s16, (d0_32, d1_32)) in
                                    (&mut s_chunks).zip((&mut d0_chunks).zip(&mut d1_chunks))
                                {
                                    let lo = u64::from_le_bytes(s16[0..8].try_into().unwrap());
                                    let hi = u64::from_le_bytes(s16[8..16].try_into().unwrap());
                                    if blend_enabled && ((lo | hi) & ALPHA_MASK) == 0 {
                                        continue;
                                    }
                                    if !blend_enabled || (lo & hi & ALPHA_MASK) == ALPHA_MASK {
                                        let p0 = lo & 0xFFFF_FFFF;
                                        let p1 = lo >> 32;
                                        let p2 = hi & 0xFFFF_FFFF;
                                        let p3 = hi >> 32;
                                        let w0 = (p0 | (p0 << 32)).to_le_bytes();
                                        let w1 = (p1 | (p1 << 32)).to_le_bytes();
                                        let w2 = (p2 | (p2 << 32)).to_le_bytes();
                                        let w3 = (p3 | (p3 << 32)).to_le_bytes();
                                        d0_32[0..8].copy_from_slice(&w0);
                                        d0_32[8..16].copy_from_slice(&w1);
                                        d0_32[16..24].copy_from_slice(&w2);
                                        d0_32[24..32].copy_from_slice(&w3);
                                        d1_32[0..8].copy_from_slice(&w0);
                                        d1_32[8..16].copy_from_slice(&w1);
                                        d1_32[16..24].copy_from_slice(&w2);
                                        d1_32[24..32].copy_from_slice(&w3);
                                        continue;
                                    }
                                    for i in 0..4 {
                                        let s = &s16[i * 4..i * 4 + 4];
                                        let sa = s[3];
                                        let o = i * 8;
                                        if sa == 255 {
                                            let p32 =
                                                u32::from_le_bytes([s[0], s[1], s[2], 255]) as u64;
                                            let p64 = (p32 | (p32 << 32)).to_le_bytes();
                                            d0_32[o..o + 8].copy_from_slice(&p64);
                                            d1_32[o..o + 8].copy_from_slice(&p64);
                                        } else if sa != 0 {
                                            let a64 = u64::from(sa);
                                            let sp = rgba_to_lanes([s[0], s[1], s[2], sa]) * a64;
                                            blend_over_2x2(
                                                &mut d0_32[o..o + 8],
                                                &mut d1_32[o..o + 8],
                                                sp,
                                                255 - a64,
                                            );
                                        }
                                    }
                                }
                                for (s, (d0p, d1p)) in s_chunks.remainder().chunks_exact(4).zip(
                                    d0_chunks
                                        .into_remainder()
                                        .chunks_exact_mut(8)
                                        .zip(d1_chunks.into_remainder().chunks_exact_mut(8)),
                                ) {
                                    let sa = s[3];
                                    if !blend_enabled || sa == 255 {
                                        let p32 = u32::from_le_bytes([s[0], s[1], s[2], sa]) as u64;
                                        let p64 = (p32 | (p32 << 32)).to_le_bytes();
                                        d0p.copy_from_slice(&p64);
                                        d1p.copy_from_slice(&p64);
                                    } else if sa != 0 {
                                        let a64 = u64::from(sa);
                                        let sp = rgba_to_lanes([s[0], s[1], s[2], sa]) * a64;
                                        blend_over_2x2(d0p, d1p, sp, 255 - a64);
                                    }
                                }
                            } else if add_blend {
                                for (s, (d0p, d1p)) in src_mid
                                    .chunks_exact(4)
                                    .zip(d0_mid.chunks_exact_mut(8).zip(d1_mid.chunks_exact_mut(8)))
                                {
                                    if s[3] == 0 {
                                        continue;
                                    }
                                    let sa = if ba_u8 == 255 {
                                        s[3]
                                    } else if s[3] == 255 {
                                        ba_u8
                                    } else {
                                        div255(u32::from(s[3]) * ba)
                                    };
                                    if sa == 0 {
                                        continue;
                                    }
                                    let a = u32::from(sa);
                                    let (sr, sg, sb) = if rgb_white {
                                        (u32::from(s[0]), u32::from(s[1]), u32::from(s[2]))
                                    } else {
                                        (
                                            u32::from(div255(u32::from(s[0]) * br)),
                                            u32::from(div255(u32::from(s[1]) * bg)),
                                            u32::from(div255(u32::from(s[2]) * bb)),
                                        )
                                    };
                                    let ar = div255(sr * a);
                                    let ag = div255(sg * a);
                                    let ab = div255(sb * a);
                                    let aa = div255(a * a);
                                    let (d0a, d0b) = d0p.split_at_mut(4);
                                    let (d1a, d1b) = d1p.split_at_mut(4);
                                    for d in [d0a, d0b, d1a, d1b] {
                                        d[0] = d[0].saturating_add(ar);
                                        d[1] = d[1].saturating_add(ag);
                                        d[2] = d[2].saturating_add(ab);
                                        d[3] = d[3].saturating_add(aa);
                                    }
                                }
                            } else if rgb_white {
                                for (s, (d0p, d1p)) in src_mid
                                    .chunks_exact(4)
                                    .zip(d0_mid.chunks_exact_mut(8).zip(d1_mid.chunks_exact_mut(8)))
                                {
                                    let s3 = s[3];
                                    if !blend_enabled {
                                        let sa = if s3 == 255 {
                                            ba_u8
                                        } else {
                                            div255(u32::from(s3) * ba)
                                        };
                                        let p32 = u32::from_le_bytes([s[0], s[1], s[2], sa]) as u64;
                                        let p64 = (p32 | (p32 << 32)).to_le_bytes();
                                        d0p.copy_from_slice(&p64);
                                        d1p.copy_from_slice(&p64);
                                    } else if s3 == 255 {
                                        let sp = rgba_to_lanes([s[0], s[1], s[2], ba_u8]) * ba64;
                                        blend_over_2x2(d0p, d1p, sp, inv_ba64);
                                    } else if s3 != 0 {
                                        let sa = div255(u32::from(s3) * ba);
                                        if sa != 0 {
                                            let a64 = u64::from(sa);
                                            let sp = rgba_to_lanes([s[0], s[1], s[2], sa]) * a64;
                                            blend_over_2x2(d0p, d1p, sp, 255 - a64);
                                        }
                                    }
                                }
                            } else {
                                for (s, (d0p, d1p)) in src_mid
                                    .chunks_exact(4)
                                    .zip(d0_mid.chunks_exact_mut(8).zip(d1_mid.chunks_exact_mut(8)))
                                {
                                    let s3 = s[3];
                                    if blend_enabled && s3 == 0 {
                                        continue;
                                    }
                                    let sa = if ba_u8 == 255 {
                                        s3
                                    } else if s3 == 255 {
                                        ba_u8
                                    } else {
                                        div255(u32::from(s3) * ba)
                                    };
                                    if !blend_enabled || sa == 255 {
                                        let px = [
                                            div255(u32::from(s[0]) * br),
                                            div255(u32::from(s[1]) * bg),
                                            div255(u32::from(s[2]) * bb),
                                            sa,
                                        ];
                                        let p32 = u32::from_le_bytes(px) as u64;
                                        let p64 = (p32 | (p32 << 32)).to_le_bytes();
                                        d0p.copy_from_slice(&p64);
                                        d1p.copy_from_slice(&p64);
                                    } else if sa != 0 {
                                        let sr = div255(u32::from(s[0]) * br);
                                        let sg = div255(u32::from(s[1]) * bg);
                                        let sb = div255(u32::from(s[2]) * bb);
                                        let a64 = u64::from(sa);
                                        let sp = rgba_to_lanes([sr, sg, sb, sa]) * a64;
                                        blend_over_2x2(d0p, d1p, sp, 255 - a64);
                                    }
                                }
                            }
                            if has_tail {
                                let s = &src_row[tail_px * 4..tail_px * 4 + 4];
                                let off = tail_start * 4;
                                blit_one_px(
                                    &mut dst0[off..off + 4],
                                    s,
                                    blend_enabled,
                                    add_blend,
                                    untinted,
                                    rgb_white,
                                    br,
                                    bg,
                                    bb,
                                    ba,
                                    ba_u8,
                                    ba64,
                                    inv_ba64,
                                );
                                blit_one_px(
                                    &mut dst1[off..off + 4],
                                    s,
                                    blend_enabled,
                                    add_blend,
                                    untinted,
                                    rgb_white,
                                    br,
                                    bg,
                                    bb,
                                    ba,
                                    ba_u8,
                                    ba64,
                                    inv_ba64,
                                );
                            }
                            y += 2;
                        } else {
                            let drow_start = (y as usize * dst_stride + dx0) * 4;
                            let dst_row = &mut self.pixels[drow_start..drow_start + count * 4];
                            if lead_2x == 1 {
                                blit_one_px(
                                    &mut dst_row[0..4],
                                    &src_row[lead_px * 4..lead_px * 4 + 4],
                                    blend_enabled,
                                    add_blend,
                                    untinted,
                                    rgb_white,
                                    br,
                                    bg,
                                    bb,
                                    ba,
                                    ba_u8,
                                    ba64,
                                    inv_ba64,
                                );
                            }
                            let d_mid = &mut dst_row[lead_2x * 4..(lead_2x + pairs_2x * 2) * 4];
                            for (s, dp) in src_mid.chunks_exact(4).zip(d_mid.chunks_exact_mut(8)) {
                                if untinted && !add_blend {
                                    let sa = s[3];
                                    if !blend_enabled || sa == 255 {
                                        let p32 = u32::from_ne_bytes([s[0], s[1], s[2], sa]) as u64;
                                        dp.copy_from_slice(&(p32 | (p32 << 32)).to_ne_bytes());
                                    } else if sa != 0 {
                                        let a64 = u64::from(sa);
                                        let sp = rgba_to_lanes([s[0], s[1], s[2], sa]) * a64;
                                        let inv = 255 - a64;
                                        blend_over_swar(&mut dp[0..4], sp, inv);
                                        blend_over_swar(&mut dp[4..8], sp, inv);
                                    }
                                } else {
                                    blit_one_px(
                                        &mut dp[0..4],
                                        s,
                                        blend_enabled,
                                        add_blend,
                                        untinted,
                                        rgb_white,
                                        br,
                                        bg,
                                        bb,
                                        ba,
                                        ba_u8,
                                        ba64,
                                        inv_ba64,
                                    );
                                    blit_one_px(
                                        &mut dp[4..8],
                                        s,
                                        blend_enabled,
                                        add_blend,
                                        untinted,
                                        rgb_white,
                                        br,
                                        bg,
                                        bb,
                                        ba,
                                        ba_u8,
                                        ba64,
                                        inv_ba64,
                                    );
                                }
                            }
                            if has_tail {
                                let off = tail_start * 4;
                                blit_one_px(
                                    &mut dst_row[off..off + 4],
                                    &src_row[tail_px * 4..tail_px * 4 + 4],
                                    blend_enabled,
                                    add_blend,
                                    untinted,
                                    rgb_white,
                                    br,
                                    bg,
                                    bb,
                                    ba,
                                    ba_u8,
                                    ba64,
                                    inv_ba64,
                                );
                            }
                            y += 1;
                        }
                    }
                    crate::profile::record(t_sh, "gfx.blit.2x", area_px);
                    return;
                }

                // Upscaled horizontal run-length fast path (for scale > 2.0 where runs average >= 2px):
                // precompute (src_byte_offset, run_len) ONCE across all rows so transparent source pixels
                // skip entire spans and tint/premul is computed once per source pixel instead of per dst pixel.
                // Near-1x upscales (1.0 < scale <= 2.0, e.g. obj_afterimage_screen) fall through to the
                // direct fixed-point loop below to avoid RLE table + nested-slice overhead on 1px runs.
                if dpx_dx != 0 && dpx_dx.abs() < 32768 {
                    let mut stack_runs = [(0u32, 0u16); 1024];
                    let mut heap_runs: Vec<(u32, u16)> = Vec::new();
                    let mut run_count = 0usize;
                    let mut px_fp = px_start_fp;
                    let mut rem = count;
                    while rem > 0 {
                        let cur_px = (px_fp >> 16).clamp(sx_min, sx_max);
                        let mut span = 1usize;
                        px_fp += dpx_dx;
                        while span < rem && span < u16::MAX as usize {
                            let next_px = (px_fp >> 16).clamp(sx_min, sx_max);
                            if next_px != cur_px {
                                break;
                            }
                            span += 1;
                            px_fp += dpx_dx;
                        }
                        let entry = ((cur_px as u32) * 4, span as u16);
                        if heap_runs.is_empty() && run_count < stack_runs.len() {
                            stack_runs[run_count] = entry;
                            run_count += 1;
                        } else {
                            if heap_runs.is_empty() {
                                heap_runs.reserve(run_count + 256);
                                heap_runs.extend_from_slice(&stack_runs[..run_count]);
                            }
                            heap_runs.push(entry);
                        }
                        rem -= span;
                    }
                    let runs: &[(u32, u16)] = if heap_runs.is_empty() {
                        &stack_runs[..run_count]
                    } else {
                        &heap_runs
                    };
                    let y_start = ys.start;
                    let ys_len = (ys.end - ys.start) as usize;
                    let dst_raw = SendMutPixels {
                        ptr: self.pixels.as_mut_ptr(),
                        len: self.pixels.len(),
                    };
                    let process_upscaled_rows = |r_start: usize, r_end: usize| {
                        for ri in r_start..r_end {
                            let y = y_start + ri as i32;
                            let Some(py) = row_py(y) else {
                                continue;
                            };
                            let srow_start = py * src_stride * 4;
                            let src_row = &src_rgba[srow_start..srow_start + src_stride * 4];
                            let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                            // SAFETY: Every `ri` maps to a strictly distinct `y` row.
                            let dst_row = unsafe { dst_raw.row_slice_mut(drow_start, count * 4) };
                            let mut dpos = 0usize;
                            if add_blend {
                                for &(soff, rlen) in runs {
                                    let byte_len = usize::from(rlen) * 4;
                                    let s = &src_row[soff as usize..soff as usize + 4];
                                    if s[3] != 0 {
                                        let sa = if ba_u8 == 255 {
                                            s[3]
                                        } else if s[3] == 255 {
                                            ba_u8
                                        } else {
                                            div255(u32::from(s[3]) * ba)
                                        };
                                        if sa != 0 {
                                            let a = u32::from(sa);
                                            let (sr, sg, sb) = if rgb_white {
                                                (u32::from(s[0]), u32::from(s[1]), u32::from(s[2]))
                                            } else {
                                                (
                                                    u32::from(div255(u32::from(s[0]) * br)),
                                                    u32::from(div255(u32::from(s[1]) * bg)),
                                                    u32::from(div255(u32::from(s[2]) * bb)),
                                                )
                                            };
                                            let ar = div255(sr * a);
                                            let ag = div255(sg * a);
                                            let ab = div255(sb * a);
                                            let aa = div255(a * a);
                                            for d in
                                                dst_row[dpos..dpos + byte_len].chunks_exact_mut(4)
                                            {
                                                d[0] = d[0].saturating_add(ar);
                                                d[1] = d[1].saturating_add(ag);
                                                d[2] = d[2].saturating_add(ab);
                                                d[3] = d[3].saturating_add(aa);
                                            }
                                        }
                                    }
                                    dpos += byte_len;
                                }
                            } else if untinted {
                                for &(soff, rlen) in runs {
                                    let byte_len = usize::from(rlen) * 4;
                                    let s = &src_row[soff as usize..soff as usize + 4];
                                    let sa = s[3];
                                    if !blend_enabled || sa == 255 {
                                        fill_rgba(
                                            &mut dst_row[dpos..dpos + byte_len],
                                            [s[0], s[1], s[2], sa],
                                        );
                                    } else if sa != 0 {
                                        let a64 = u64::from(sa);
                                        let sp = rgba_to_lanes([s[0], s[1], s[2], sa]) * a64;
                                        let inv = 255 - a64;
                                        for d in dst_row[dpos..dpos + byte_len].chunks_exact_mut(4)
                                        {
                                            blend_over_swar(d, sp, inv);
                                        }
                                    }
                                    dpos += byte_len;
                                }
                            } else if rgb_white {
                                for &(soff, rlen) in runs {
                                    let byte_len = usize::from(rlen) * 4;
                                    let s = &src_row[soff as usize..soff as usize + 4];
                                    let s3 = s[3];
                                    if !blend_enabled {
                                        let sa = if s3 == 255 {
                                            ba_u8
                                        } else {
                                            div255(u32::from(s3) * ba)
                                        };
                                        fill_rgba(
                                            &mut dst_row[dpos..dpos + byte_len],
                                            [s[0], s[1], s[2], sa],
                                        );
                                    } else if s3 == 255 {
                                        let sp = rgba_to_lanes([s[0], s[1], s[2], ba_u8]) * ba64;
                                        for d in dst_row[dpos..dpos + byte_len].chunks_exact_mut(4)
                                        {
                                            blend_over_swar(d, sp, inv_ba64);
                                        }
                                    } else if s3 != 0 {
                                        let sa = div255(u32::from(s3) * ba);
                                        if sa != 0 {
                                            let a64 = u64::from(sa);
                                            let sp = rgba_to_lanes([s[0], s[1], s[2], sa]) * a64;
                                            let inv = 255 - a64;
                                            for d in
                                                dst_row[dpos..dpos + byte_len].chunks_exact_mut(4)
                                            {
                                                blend_over_swar(d, sp, inv);
                                            }
                                        }
                                    }
                                    dpos += byte_len;
                                }
                            } else {
                                for &(soff, rlen) in runs {
                                    let byte_len = usize::from(rlen) * 4;
                                    let s = &src_row[soff as usize..soff as usize + 4];
                                    let s3 = s[3];
                                    if !(blend_enabled && s3 == 0) {
                                        let sa = if ba_u8 == 255 {
                                            s3
                                        } else if s3 == 255 {
                                            ba_u8
                                        } else {
                                            div255(u32::from(s3) * ba)
                                        };
                                        if !blend_enabled || sa == 255 {
                                            let px = [
                                                div255(u32::from(s[0]) * br),
                                                div255(u32::from(s[1]) * bg),
                                                div255(u32::from(s[2]) * bb),
                                                sa,
                                            ];
                                            fill_rgba(&mut dst_row[dpos..dpos + byte_len], px);
                                        } else if sa != 0 {
                                            let sr = div255(u32::from(s[0]) * br);
                                            let sg = div255(u32::from(s[1]) * bg);
                                            let sb = div255(u32::from(s[2]) * bb);
                                            let a64 = u64::from(sa);
                                            let sp = rgba_to_lanes([sr, sg, sb, sa]) * a64;
                                            let inv = 255 - a64;
                                            for d in
                                                dst_row[dpos..dpos + byte_len].chunks_exact_mut(4)
                                            {
                                                blend_over_swar(d, sp, inv);
                                            }
                                        }
                                    }
                                    dpos += byte_len;
                                }
                            }
                        }
                    };
                    if area_px >= 65_536 && ys_len >= 48 {
                        parallel_pool::parallel_for(ys_len, 24, &process_upscaled_rows);
                    } else {
                        process_upscaled_rows(0, ys_len);
                    }
                    crate::profile::record(t_sh, "gfx.blit.upscaled", area_px);
                    return;
                }

                // Direct fixed-point scaled / flipped horizontal axis-aligned path with SWAR blending
                // and parallel row dispatch for large blits (e.g. obj_afterimage_screen).
                let sx_end_px = (px_start_fp + dpx_dx * (count.saturating_sub(1) as i64)) >> 16;
                let sx_start_px = px_start_fp >> 16;
                let sx_in_bounds = sx_start_px >= sx_min
                    && sx_start_px <= sx_max
                    && sx_end_px >= sx_min
                    && sx_end_px <= sx_max;
                let y_start = ys.start;
                let ys_len = (ys.end - ys.start) as usize;
                let dst_raw = SendMutPixels {
                    ptr: self.pixels.as_mut_ptr(),
                    len: self.pixels.len(),
                };
                let process_scaled_rows = |r_start: usize, r_end: usize| {
                    for ri in r_start..r_end {
                        let y = y_start + ri as i32;
                        let Some(py) = row_py(y) else {
                            continue;
                        };
                        let srow_start = py * src_stride * 4;
                        let src_row = &src_rgba[srow_start..srow_start + src_stride * 4];
                        let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                        // SAFETY: Every `ri` maps to a strictly distinct `y` row.
                        let dst_row = unsafe { dst_raw.row_slice_mut(drow_start, count * 4) };
                        let mut px_fp = px_start_fp;
                        if add_blend {
                            for d in dst_row.chunks_exact_mut(4) {
                                let px = (px_fp >> 16).clamp(sx_min, sx_max) as usize * 4;
                                px_fp += dpx_dx;
                                let s = &src_row[px..px + 4];
                                if s[3] == 0 {
                                    continue;
                                }
                                let sa = if ba_u8 == 255 {
                                    s[3]
                                } else if s[3] == 255 {
                                    ba_u8
                                } else {
                                    div255(u32::from(s[3]) * ba)
                                };
                                if sa == 0 {
                                    continue;
                                }
                                let a = u32::from(sa);
                                let (sr, sg, sb) = if rgb_white {
                                    (u32::from(s[0]), u32::from(s[1]), u32::from(s[2]))
                                } else {
                                    (
                                        u32::from(div255(u32::from(s[0]) * br)),
                                        u32::from(div255(u32::from(s[1]) * bg)),
                                        u32::from(div255(u32::from(s[2]) * bb)),
                                    )
                                };
                                d[0] = d[0].saturating_add(div255(sr * a));
                                d[1] = d[1].saturating_add(div255(sg * a));
                                d[2] = d[2].saturating_add(div255(sb * a));
                                d[3] = d[3].saturating_add(div255(a * a));
                            }
                        } else if untinted {
                            for d in dst_row.chunks_exact_mut(4) {
                                let px = (px_fp >> 16).clamp(sx_min, sx_max) as usize * 4;
                                px_fp += dpx_dx;
                                let s = &src_row[px..px + 4];
                                let sa = s[3];
                                if blend_enabled && sa == 0 {
                                    continue;
                                }
                                if !blend_enabled || sa == 255 {
                                    d.copy_from_slice(s);
                                } else {
                                    let a64 = u64::from(sa);
                                    let sp = rgba_to_lanes([s[0], s[1], s[2], sa]) * a64;
                                    blend_over_swar(d, sp, 255 - a64);
                                }
                            }
                        } else if rgb_white {
                            if blend_enabled && sx_in_bounds {
                                for d in dst_row.chunks_exact_mut(4) {
                                    let px = (px_fp >> 16) as usize * 4;
                                    px_fp += dpx_dx;
                                    let s = &src_row[px..px + 4];
                                    let s3 = s[3];
                                    if s3 == 255 {
                                        let sp = rgba_to_lanes([s[0], s[1], s[2], ba_u8]) * ba64;
                                        blend_over_swar(d, sp, inv_ba64);
                                    } else if s3 != 0 {
                                        let sa = div255(u32::from(s3) * ba);
                                        if sa != 0 {
                                            let a64 = u64::from(sa);
                                            let sp = rgba_to_lanes([s[0], s[1], s[2], sa]) * a64;
                                            blend_over_swar(d, sp, 255 - a64);
                                        }
                                    }
                                }
                            } else {
                                for d in dst_row.chunks_exact_mut(4) {
                                    let px = (px_fp >> 16).clamp(sx_min, sx_max) as usize * 4;
                                    px_fp += dpx_dx;
                                    let s = &src_row[px..px + 4];
                                    let s3 = s[3];
                                    if blend_enabled && s3 == 0 {
                                        continue;
                                    }
                                    if !blend_enabled {
                                        let sa = if s3 == 255 {
                                            ba_u8
                                        } else {
                                            div255(u32::from(s3) * ba)
                                        };
                                        d[0] = s[0];
                                        d[1] = s[1];
                                        d[2] = s[2];
                                        d[3] = sa;
                                    } else if s3 == 255 {
                                        let sp = rgba_to_lanes([s[0], s[1], s[2], ba_u8]) * ba64;
                                        blend_over_swar(d, sp, inv_ba64);
                                    } else {
                                        let sa = div255(u32::from(s3) * ba);
                                        if sa != 0 {
                                            let a64 = u64::from(sa);
                                            let sp = rgba_to_lanes([s[0], s[1], s[2], sa]) * a64;
                                            blend_over_swar(d, sp, 255 - a64);
                                        }
                                    }
                                }
                            }
                        } else {
                            for d in dst_row.chunks_exact_mut(4) {
                                let px = (px_fp >> 16).clamp(sx_min, sx_max) as usize * 4;
                                px_fp += dpx_dx;
                                let s = &src_row[px..px + 4];
                                if blend_enabled && s[3] == 0 {
                                    continue;
                                }
                                let sa = if ba_u8 == 255 {
                                    s[3]
                                } else if s[3] == 255 {
                                    ba_u8
                                } else {
                                    div255(u32::from(s[3]) * ba)
                                };
                                if blend_enabled && sa == 0 {
                                    continue;
                                }
                                let sr = div255(u32::from(s[0]) * br);
                                let sg = div255(u32::from(s[1]) * bg);
                                let sb = div255(u32::from(s[2]) * bb);
                                if !blend_enabled || sa == 255 {
                                    d[0] = sr;
                                    d[1] = sg;
                                    d[2] = sb;
                                    d[3] = sa;
                                } else {
                                    let a64 = u64::from(sa);
                                    let sp = rgba_to_lanes([sr, sg, sb, sa]) * a64;
                                    blend_over_swar(d, sp, 255 - a64);
                                }
                            }
                        }
                    }
                };
                if area_px >= 65_536 && ys_len >= 48 {
                    parallel_pool::parallel_for(ys_len, 24, &process_scaled_rows);
                } else {
                    process_scaled_rows(0, ys_len);
                }
                crate::profile::record(t_sh, "gfx.blit.downscaled", area_px);
                return;
            }
        }

        // General / rotated / linear / fog / gradient path using incremental affine local-space stepping!
        let [ia, ib, ic, id, itx, ity] = self.projection.inverse_matrix();
        let inv_sx = 1.0 / style.scale[0];
        let inv_sy = 1.0 / style.scale[1];
        let dlx_dx = (ia * cos - ic * sin) * inv_sx;
        let dlx_dy = (ib * cos - id * sin) * inv_sx;
        let dly_dx = (ia * sin + ic * cos) * inv_sy;
        let dly_dy = (ib * sin + id * cos) * inv_sy;

        let x0_f = f64::from(xs.start) + 0.5;
        let y0_f = f64::from(ys.start) + 0.5;
        let wx0 = ia * x0_f + ib * y0_f + itx;
        let wy0 = ic * x0_f + id * y0_f + ity;
        let rx0 = wx0 - style.position[0];
        let ry0 = wy0 - style.position[1];
        let mut row_lx = (rx0 * cos - ry0 * sin) * inv_sx - local_x;
        let mut row_ly = (rx0 * sin + ry0 * cos) * inv_sy - local_y;
        let same_u = sw == dw;
        let same_v = sh == dh;
        let scale_u = sw / dw;
        let scale_v = sh / dh;

        let linear = self.raster.linear;
        let raster = self.raster;
        let untinted = blend == [255, 255, 255, 255] && style.gradient.is_none();
        let has_grad = style.gradient.is_some();
        let stride = self.width as usize;
        let dx0 = xs.start as usize;
        let count = (xs.end - xs.start) as usize;

        // Fast rotated / affine nearest-neighbor path with O(1) per-scanline clipping & SWAR blend
        // (also handles 100% solid fog from d3d_set_fog/draw_sprite_ext_flash).
        if !linear
            && !has_grad
            && (raster.fog.is_none() || matches!(raster.fog, Some((_, 255))))
            && full_mask
            && (normal_blend || add_blend || dest_alpha_blend || !raster.blend)
            && image.width > 0
            && image.height > 0
        {
            let sx_min = sx.floor().max(0.0) as usize;
            let sx_max = ((sx + sw).ceil() as usize)
                .saturating_sub(1)
                .min(image.width - 1);
            let sy_min = sy.floor().max(0.0) as usize;
            let sy_max = ((sy + sh).ceil() as usize)
                .saturating_sub(1)
                .min(image.height - 1);
            if sx_min <= sx_max && sy_min <= sy_max {
                let img_w_f = image.width as f64;
                let img_h_f = image.height as f64;
                let src_stride = image.width;
                let src_rgba = image.rgba;
                let blend_enabled = raster.blend;
                let solid_fog: Option<[u8; 3]> = raster.fog.map(|(fc, _)| [fc[0], fc[1], fc[2]]);
                let untinted_rgb = blend[0] == 255 && blend[1] == 255 && blend[2] == 255;
                let [br, bg, bb, ba] = [
                    u32::from(blend[0]),
                    u32::from(blend[1]),
                    u32::from(blend[2]),
                    u32::from(blend[3]),
                ];
                let ba_u8 = blend[3];
                for y in ys {
                    if let Some((lo, hi)) =
                        clip_affine_span(row_lx, dlx_dx, dw, row_ly, dly_dx, dh, count)
                    {
                        let f_lo = lo as f64;
                        let mut lx = row_lx + f_lo * dlx_dx;
                        let mut ly = row_ly + f_lo * dly_dx;
                        let row_start = (y as usize * stride + dx0 + lo) * 4;
                        let dst_row = &mut self.pixels[row_start..row_start + (hi - lo) * 4];
                        for d in dst_row.chunks_exact_mut(4) {
                            if lx >= 0.0 && lx < dw && ly >= 0.0 && ly < dh {
                                let sample_x = if same_u { sx + lx } else { sx + lx * scale_u };
                                let sample_y = if same_v { sy + ly } else { sy + ly * scale_v };
                                if sample_x >= 0.0
                                    && sample_y >= 0.0
                                    && sample_x < img_w_f
                                    && sample_y < img_h_f
                                {
                                    let px = (sample_x as usize).clamp(sx_min, sx_max);
                                    let py = (sample_y as usize).clamp(sy_min, sy_max);
                                    let off = (py * src_stride + px) * 4;
                                    if dest_alpha_blend && d[3] == 0 {
                                        lx += dlx_dx;
                                        ly += dly_dx;
                                        continue;
                                    }
                                    let sa = src_rgba[off + 3];
                                    let alpha_test = raster.alpha_test;
                                    let alpha_ref = raster.alpha_ref;
                                    if !((normal_blend || add_blend || alpha_test) && sa == 0) {
                                        let a = if ba_u8 == 255 {
                                            sa
                                        } else {
                                            div255(u32::from(sa) * ba)
                                        };
                                        if (!alpha_test || a > alpha_ref)
                                            && !((normal_blend || add_blend) && a == 0)
                                        {
                                            let (r, g, b) = if let Some([fr, fg, fb]) = solid_fog {
                                                (fr, fg, fb)
                                            } else if untinted_rgb {
                                                (
                                                    src_rgba[off],
                                                    src_rgba[off + 1],
                                                    src_rgba[off + 2],
                                                )
                                            } else {
                                                (
                                                    div255(u32::from(src_rgba[off]) * br),
                                                    div255(u32::from(src_rgba[off + 1]) * bg),
                                                    div255(u32::from(src_rgba[off + 2]) * bb),
                                                )
                                            };
                                            if !blend_enabled {
                                                d[0] = r;
                                                d[1] = g;
                                                d[2] = b;
                                                d[3] = a;
                                            } else if dest_alpha_blend {
                                                if d[3] == 255 {
                                                    d[0] = r;
                                                    d[1] = g;
                                                    d[2] = b;
                                                    d[3] = a;
                                                } else {
                                                    let rgba = [r, g, b, a];
                                                    blend_dest_alpha_swar(
                                                        d,
                                                        rgba_to_lanes(rgba),
                                                        rgba,
                                                    );
                                                }
                                            } else if add_blend {
                                                let a32 = u32::from(a);
                                                d[0] =
                                                    d[0].saturating_add(div255(u32::from(r) * a32));
                                                d[1] =
                                                    d[1].saturating_add(div255(u32::from(g) * a32));
                                                d[2] =
                                                    d[2].saturating_add(div255(u32::from(b) * a32));
                                                d[3] =
                                                    d[3].saturating_add(div255(u32::from(a) * a32));
                                            } else if a == 255 {
                                                d[0] = r;
                                                d[1] = g;
                                                d[2] = b;
                                                d[3] = 255;
                                            } else {
                                                let a64 = u64::from(a);
                                                blend_over_swar(
                                                    d,
                                                    rgba_to_lanes([r, g, b, a]) * a64,
                                                    255 - a64,
                                                );
                                            }
                                        }
                                    }
                                }
                            }
                            lx += dlx_dx;
                            ly += dly_dx;
                        }
                    }
                    row_lx += dlx_dy;
                    row_ly += dly_dy;
                }
                crate::profile::record(t_sh, "gfx.blit.rotated", area_px);
                return;
            }
        }

        for y in ys {
            if let Some((lo, hi)) = clip_affine_span(row_lx, dlx_dx, dw, row_ly, dly_dx, dh, count)
            {
                let f_lo = lo as f64;
                let mut lx = row_lx + f_lo * dlx_dx;
                let mut ly = row_ly + f_lo * dly_dx;
                let row_start = (y as usize * stride + dx0 + lo) * 4;
                let dst_row = &mut self.pixels[row_start..row_start + (hi - lo) * 4];
                for d in dst_row.chunks_exact_mut(4) {
                    if lx >= 0.0 && lx < dw && ly >= 0.0 && ly < dh {
                        let sample_x = if same_u { sx + lx } else { sx + lx * scale_u };
                        let sample_y = if same_v { sy + ly } else { sy + ly * scale_v };
                        if let Some(sample) =
                            image.sample([sample_x, sample_y], page.source, linear)
                        {
                            if !((normal_blend || replace_blend) && sample[3] == 0)
                                && !(subtract_blend && sample == [0, 0, 0, 0])
                            {
                                let rgba = if untinted {
                                    sample
                                } else {
                                    let b = if has_grad {
                                        style.gradient.unwrap().rgba([dx + lx, dy + ly], blend[3])
                                    } else {
                                        blend
                                    };
                                    [
                                        div255(u32::from(sample[0]) * u32::from(b[0])),
                                        div255(u32::from(sample[1]) * u32::from(b[1])),
                                        div255(u32::from(sample[2]) * u32::from(b[2])),
                                        div255(u32::from(sample[3]) * u32::from(b[3])),
                                    ]
                                };
                                raster.write(d, rgba);
                            }
                        }
                    }
                    lx += dlx_dx;
                    ly += dly_dx;
                }
            }
            row_lx += dlx_dy;
            row_ly += dly_dy;
        }
        crate::profile::record(t_sh, "gfx.blit.general", area_px);
    }
}
