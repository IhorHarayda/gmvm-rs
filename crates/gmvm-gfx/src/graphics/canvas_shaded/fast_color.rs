use super::super::*;
use super::ShadedBlitCtx;

impl Canvas {
    #[allow(unused_variables)]
    pub(super) fn blit_shaded_fast_color(
        &mut self,
        ctx: &ShadedBlitCtx<'_>,
        shader: &PreparedShader<'_>,
    ) -> bool {
        let ShadedBlitCtx {
            image,
            style,
            dh,
            blend,
            add_blend,
            xs,
            ys,
            t_sh,
            area_px,
            sx,
            sy,
            ia,
            id,
            itx,
            ity,
            rel_tx,
            rel_ty,
            same_u,
            same_v,
            scale_u,
            scale_v,
            src_w,
            src_h,
            sx_min,
            sx_max,
            sy_min,
            sy_max,
            x_start,
            dst_stride,
            src_stride,
            src_rgba,
            dx0,
            count,
            px_start_fp,
            dpx_dx,
            blend_enabled,
            ba,
            ba_u8,
            is_1to1_h,
        } = ctx.clone();
        let lx_at = |x: i32| (rel_tx + (f64::from(x) + 0.5) * ia) / style.scale[0];
        let tx_from_lx = |lx: f64| if same_u { sx + lx } else { sx + lx * scale_u };
        let row_py = |y: i32| -> Option<usize> {
            let ly = (rel_ty + (f64::from(y) + 0.5) * id) / style.scale[1];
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

        match shader {
            PreparedShader::ShadowBlend { col } if !add_blend => {
                const ALPHA_MASK: u64 = 0xFF00_0000_FF00_0000;
                let sc = *col;
                let sc_a = sc[3];
                let eff_full_a = ba_u8.min(sc_a);
                let const_sp =
                    rgba_to_lanes([sc[0], sc[1], sc[2], eff_full_a]) * u64::from(eff_full_a);
                let const_inv = 255 - u64::from(eff_full_a);
                let sc_full = [sc[0], sc[1], sc[2], eff_full_a];
                let sc_zero = [sc[0], sc[1], sc[2], 0];

                #[inline(always)]
                #[allow(clippy::too_many_arguments)]
                fn apply_shadow_px(
                    d: &mut [u8],
                    s3: u8,
                    sc: [u8; 4],
                    sc_zero: [u8; 4],
                    sc_full: [u8; 4],
                    eff_full_a: u8,
                    const_sp: u64,
                    const_inv: u64,
                    ba: u32,
                    ba_u8: u8,
                    blend_enabled: bool,
                ) {
                    if s3 == 0 {
                        if !blend_enabled {
                            d.copy_from_slice(&sc_zero);
                        }
                        return;
                    }
                    if s3 == 255 {
                        if !blend_enabled || eff_full_a == 255 {
                            d.copy_from_slice(&sc_full);
                        } else if eff_full_a > 0 {
                            blend_over_swar(d, const_sp, const_inv);
                        }
                        return;
                    }
                    let sa = if ba_u8 == 255 {
                        s3.min(sc[3])
                    } else {
                        let a = div255(u32::from(s3) * ba);
                        if a == 0 {
                            if !blend_enabled {
                                d.copy_from_slice(&sc_zero);
                            }
                            return;
                        }
                        a.min(sc[3])
                    };
                    if !blend_enabled || sa == 255 {
                        d[0] = sc[0];
                        d[1] = sc[1];
                        d[2] = sc[2];
                        d[3] = sa;
                    } else if sa > 0 {
                        let a64 = u64::from(sa);
                        let p = [sc[0], sc[1], sc[2], sa];
                        blend_over_swar(d, rgba_to_lanes(p) * a64, 255 - a64);
                    }
                }

                // Fast 2x horizontal + paired-row path (e.g., 320x240 shadow surface -> 640x480 view)
                let lead_2x = usize::from((px_start_fp & 0xFFFF) >= 32768);
                let pairs_2x = count.saturating_sub(lead_2x) / 2;
                let sx0_2x = (px_start_fp + (lead_2x as i64) * 32768) >> 16;
                let is_2x_h = dpx_dx == 32768
                    && blend_enabled
                    && pairs_2x > 0
                    && (px_start_fp >> 16) >= sx_min
                    && sx0_2x + pairs_2x as i64 <= sx_max + 1;

                if is_1to1_h && blend_enabled {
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
                            let lo = u64::from_le_bytes(s16[0..8].try_into().unwrap());
                            let hi = u64::from_le_bytes(s16[8..16].try_into().unwrap());
                            if ((lo | hi) & ALPHA_MASK) == 0 {
                                continue;
                            }
                            if (lo & hi & ALPHA_MASK) == ALPHA_MASK {
                                if eff_full_a == 255 {
                                    let p32 = u32::from_le_bytes(sc_full) as u64;
                                    let p64 = (p32 | (p32 << 32)).to_le_bytes();
                                    d16[0..8].copy_from_slice(&p64);
                                    d16[8..16].copy_from_slice(&p64);
                                } else if eff_full_a > 0 {
                                    blend_over_swar(&mut d16[0..4], const_sp, const_inv);
                                    blend_over_swar(&mut d16[4..8], const_sp, const_inv);
                                    blend_over_swar(&mut d16[8..12], const_sp, const_inv);
                                    blend_over_swar(&mut d16[12..16], const_sp, const_inv);
                                }
                                continue;
                            }
                            for i in 0..4 {
                                let off = i * 4;
                                apply_shadow_px(
                                    &mut d16[off..off + 4],
                                    s16[off + 3],
                                    sc,
                                    sc_zero,
                                    sc_full,
                                    eff_full_a,
                                    const_sp,
                                    const_inv,
                                    ba,
                                    ba_u8,
                                    true,
                                );
                            }
                        }
                        for (s, d) in s_chunks
                            .remainder()
                            .chunks_exact(4)
                            .zip(d_chunks.into_remainder().chunks_exact_mut(4))
                        {
                            apply_shadow_px(
                                d, s[3], sc, sc_zero, sc_full, eff_full_a, const_sp, const_inv, ba,
                                ba_u8, true,
                            );
                        }
                    }
                } else if is_2x_h {
                    let sx0 = sx0_2x as usize;
                    let lead_px = (px_start_fp >> 16).clamp(sx_min, sx_max) as usize;
                    let tail_start = lead_2x + pairs_2x * 2;
                    let has_tail = tail_start < count;
                    let tail_px = if has_tail {
                        (px_start_fp + (tail_start as i64) * 32768) >> 16
                    } else {
                        0
                    }
                    .clamp(sx_min, sx_max) as usize;
                    let sc_full_pair = {
                        let p32 = u32::from_le_bytes(sc_full) as u64;
                        (p32 | (p32 << 32)).to_le_bytes()
                    };
                    let mut prev_dst_key: u32 = u32::MAX;
                    let mut prev_dst_valid = false;
                    let mut prev_dst_out = [0u8; 8];
                    #[inline(always)]
                    fn blend_const_shadow_2x2(
                        d0p: &mut [u8],
                        d1p: &mut [u8],
                        const_sp: u64,
                        const_inv: u64,
                        prev_key: &mut u32,
                        prev_valid: &mut bool,
                        prev_out: &mut [u8; 8],
                    ) {
                        let a = u64::from_le_bytes(d0p.try_into().unwrap());
                        let b = u64::from_le_bytes(d1p.try_into().unwrap());
                        let a0 = a as u32;
                        if a == b && a0 == (a >> 32) as u32 {
                            if !*prev_valid || a0 != *prev_key {
                                let r = blend_over_u32(a0, const_sp, const_inv) as u64;
                                *prev_key = a0;
                                *prev_valid = true;
                                *prev_out = (r | (r << 32)).to_le_bytes();
                            }
                            d0p.copy_from_slice(prev_out);
                            d1p.copy_from_slice(prev_out);
                        } else {
                            blend_over_swar(&mut d0p[0..4], const_sp, const_inv);
                            blend_over_swar(&mut d0p[4..8], const_sp, const_inv);
                            blend_over_swar(&mut d1p[0..4], const_sp, const_inv);
                            blend_over_swar(&mut d1p[4..8], const_sp, const_inv);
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
                        let paired = y + 1 < ys.end && row_py(y + 1) == Some(py);
                        if paired {
                            let d0_start = (y as usize * dst_stride + dx0) * 4;
                            let split_at = (y as usize + 1) * dst_stride * 4;
                            let (top, bot) = self.pixels.split_at_mut(split_at);
                            let dst0 = &mut top[d0_start..d0_start + count * 4];
                            let dst1 = &mut bot[dx0 * 4..dx0 * 4 + count * 4];
                            if lead_2x == 1 {
                                let s3 = src_row[lead_px * 4 + 3];
                                if s3 != 0 {
                                    apply_shadow_px(
                                        &mut dst0[0..4],
                                        s3,
                                        sc,
                                        sc_zero,
                                        sc_full,
                                        eff_full_a,
                                        const_sp,
                                        const_inv,
                                        ba,
                                        ba_u8,
                                        true,
                                    );
                                    apply_shadow_px(
                                        &mut dst1[0..4],
                                        s3,
                                        sc,
                                        sc_zero,
                                        sc_full,
                                        eff_full_a,
                                        const_sp,
                                        const_inv,
                                        ba,
                                        ba_u8,
                                        true,
                                    );
                                }
                            }
                            let src_mid = &src_row[sx0 * 4..(sx0 + pairs_2x) * 4];
                            let d0_mid = &mut dst0[lead_2x * 4..(lead_2x + pairs_2x * 2) * 4];
                            let d1_mid = &mut dst1[lead_2x * 4..(lead_2x + pairs_2x * 2) * 4];
                            let mut s_chunks = src_mid.chunks_exact(16);
                            let mut d0_chunks = d0_mid.chunks_exact_mut(32);
                            let mut d1_chunks = d1_mid.chunks_exact_mut(32);
                            for (s16, (d0_32, d1_32)) in
                                (&mut s_chunks).zip((&mut d0_chunks).zip(&mut d1_chunks))
                            {
                                let lo = u64::from_le_bytes(s16[0..8].try_into().unwrap());
                                let hi = u64::from_le_bytes(s16[8..16].try_into().unwrap());
                                if ((lo | hi) & ALPHA_MASK) == 0 {
                                    continue;
                                }
                                if (lo & hi & ALPHA_MASK) == ALPHA_MASK {
                                    if eff_full_a == 255 {
                                        for c in d0_32.chunks_exact_mut(8) {
                                            c.copy_from_slice(&sc_full_pair);
                                        }
                                        for c in d1_32.chunks_exact_mut(8) {
                                            c.copy_from_slice(&sc_full_pair);
                                        }
                                    } else if eff_full_a > 0 {
                                        for i in 0..4 {
                                            let o = i * 8;
                                            blend_const_shadow_2x2(
                                                &mut d0_32[o..o + 8],
                                                &mut d1_32[o..o + 8],
                                                const_sp,
                                                const_inv,
                                                &mut prev_dst_key,
                                                &mut prev_dst_valid,
                                                &mut prev_dst_out,
                                            );
                                        }
                                    }
                                    continue;
                                }
                                for i in 0..4 {
                                    let s3 = s16[i * 4 + 3];
                                    if s3 == 0 {
                                        continue;
                                    }
                                    let o = i * 8;
                                    if s3 == 255 {
                                        if eff_full_a == 255 {
                                            d0_32[o..o + 8].copy_from_slice(&sc_full_pair);
                                            d1_32[o..o + 8].copy_from_slice(&sc_full_pair);
                                        } else if eff_full_a > 0 {
                                            blend_const_shadow_2x2(
                                                &mut d0_32[o..o + 8],
                                                &mut d1_32[o..o + 8],
                                                const_sp,
                                                const_inv,
                                                &mut prev_dst_key,
                                                &mut prev_dst_valid,
                                                &mut prev_dst_out,
                                            );
                                        }
                                    } else {
                                        let sa = if ba_u8 == 255 {
                                            s3.min(sc_a)
                                        } else {
                                            div255(u32::from(s3) * ba).min(sc_a)
                                        };
                                        if sa == 255 {
                                            let p32 = u32::from_le_bytes([sc[0], sc[1], sc[2], 255])
                                                as u64;
                                            let p64 = (p32 | (p32 << 32)).to_le_bytes();
                                            d0_32[o..o + 8].copy_from_slice(&p64);
                                            d1_32[o..o + 8].copy_from_slice(&p64);
                                        } else if sa > 0 {
                                            let a64 = u64::from(sa);
                                            let sp = rgba_to_lanes([sc[0], sc[1], sc[2], sa]) * a64;
                                            blend_over_2x2(
                                                &mut d0_32[o..o + 8],
                                                &mut d1_32[o..o + 8],
                                                sp,
                                                255 - a64,
                                            );
                                        }
                                    }
                                }
                            }
                            for (s, (d0p, d1p)) in s_chunks.remainder().chunks_exact(4).zip(
                                d0_chunks
                                    .into_remainder()
                                    .chunks_exact_mut(8)
                                    .zip(d1_chunks.into_remainder().chunks_exact_mut(8)),
                            ) {
                                let s3 = s[3];
                                if s3 == 0 {
                                    continue;
                                }
                                if s3 == 255 {
                                    if eff_full_a == 255 {
                                        d0p.copy_from_slice(&sc_full_pair);
                                        d1p.copy_from_slice(&sc_full_pair);
                                    } else if eff_full_a > 0 {
                                        blend_const_shadow_2x2(
                                            d0p,
                                            d1p,
                                            const_sp,
                                            const_inv,
                                            &mut prev_dst_key,
                                            &mut prev_dst_valid,
                                            &mut prev_dst_out,
                                        );
                                    }
                                } else {
                                    let sa = if ba_u8 == 255 {
                                        s3.min(sc_a)
                                    } else {
                                        div255(u32::from(s3) * ba).min(sc_a)
                                    };
                                    if sa == 255 {
                                        let p32 =
                                            u32::from_le_bytes([sc[0], sc[1], sc[2], 255]) as u64;
                                        let p64 = (p32 | (p32 << 32)).to_le_bytes();
                                        d0p.copy_from_slice(&p64);
                                        d1p.copy_from_slice(&p64);
                                    } else if sa > 0 {
                                        let a64 = u64::from(sa);
                                        let sp = rgba_to_lanes([sc[0], sc[1], sc[2], sa]) * a64;
                                        blend_over_2x2(d0p, d1p, sp, 255 - a64);
                                    }
                                }
                            }
                            if has_tail {
                                let s3 = src_row[tail_px * 4 + 3];
                                if s3 != 0 {
                                    let off = tail_start * 4;
                                    apply_shadow_px(
                                        &mut dst0[off..off + 4],
                                        s3,
                                        sc,
                                        sc_zero,
                                        sc_full,
                                        eff_full_a,
                                        const_sp,
                                        const_inv,
                                        ba,
                                        ba_u8,
                                        true,
                                    );
                                    apply_shadow_px(
                                        &mut dst1[off..off + 4],
                                        s3,
                                        sc,
                                        sc_zero,
                                        sc_full,
                                        eff_full_a,
                                        const_sp,
                                        const_inv,
                                        ba,
                                        ba_u8,
                                        true,
                                    );
                                }
                            }
                            y += 2;
                        } else {
                            let drow_start = (y as usize * dst_stride + dx0) * 4;
                            let dst_row = &mut self.pixels[drow_start..drow_start + count * 4];
                            let mut px_fp = px_start_fp;
                            for d in dst_row.chunks_exact_mut(4) {
                                let px = (px_fp >> 16).clamp(sx_min, sx_max) as usize * 4;
                                px_fp += dpx_dx;
                                apply_shadow_px(
                                    d,
                                    src_row[px + 3],
                                    sc,
                                    sc_zero,
                                    sc_full,
                                    eff_full_a,
                                    const_sp,
                                    const_inv,
                                    ba,
                                    ba_u8,
                                    true,
                                );
                            }
                            y += 1;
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
                            apply_shadow_px(
                                d,
                                src_row[px + 3],
                                sc,
                                sc_zero,
                                sc_full,
                                eff_full_a,
                                const_sp,
                                const_inv,
                                ba,
                                ba_u8,
                                blend_enabled,
                            );
                        }
                    }
                }
                crate::profile::record(t_sh, "gfx.blit_shaded.ShadowBlend_fast", area_px);
                true
            }
            PreparedShader::ForceFullAlpha if !add_blend => {
                let br = u32::from(blend[0]);
                let bg = u32::from(blend[1]);
                let bb = u32::from(blend[2]);
                let untinted = blend == [255, 255, 255, 255];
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
                        let s = &src_row[px..px + 4];
                        let sa = if ba_u8 == 255 {
                            s[3]
                        } else {
                            div255(u32::from(s[3]) * ba)
                        };
                        if sa == 0 {
                            if !blend_enabled {
                                d.copy_from_slice(&[0, 0, 0, 0]);
                            }
                            continue;
                        }
                        if untinted {
                            d[0] = s[0];
                            d[1] = s[1];
                            d[2] = s[2];
                            d[3] = 255;
                        } else {
                            d[0] = div255(u32::from(s[0]) * br);
                            d[1] = div255(u32::from(s[1]) * bg);
                            d[2] = div255(u32::from(s[2]) * bb);
                            d[3] = 255;
                        }
                    }
                }
                crate::profile::record(t_sh, "gfx.blit_shaded.ForceFullAlpha_fast", area_px);
                true
            }
            PreparedShader::ForceColour { rgb } => {
                let fc = *rgb;
                let c_full = [fc[0], fc[1], fc[2], ba_u8];
                let ba64 = u64::from(ba_u8);
                let const_sp = rgba_to_lanes(c_full) * ba64;
                let const_inv = 255 - ba64;
                let add_full = [
                    div255(u32::from(fc[0]) * ba),
                    div255(u32::from(fc[1]) * ba),
                    div255(u32::from(fc[2]) * ba),
                    div255(ba * ba),
                ];
                for y in ys {
                    let Some(py) = row_py(y) else {
                        continue;
                    };
                    let srow_start = py * src_stride * 4;
                    let src_row = &src_rgba[srow_start..srow_start + src_stride * 4];
                    let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                    let dst_row = &mut self.pixels[drow_start..drow_start + count * 4];
                    let mut px_fp = px_start_fp;
                    if add_blend {
                        for d in dst_row.chunks_exact_mut(4) {
                            let px = (px_fp >> 16).clamp(sx_min, sx_max) as usize * 4;
                            px_fp += dpx_dx;
                            let s3 = src_row[px + 3];
                            if s3 == 0 {
                                continue;
                            }
                            if s3 == 255 {
                                if ba_u8 > 0 {
                                    d[0] = d[0].saturating_add(add_full[0]);
                                    d[1] = d[1].saturating_add(add_full[1]);
                                    d[2] = d[2].saturating_add(add_full[2]);
                                    d[3] = d[3].saturating_add(add_full[3]);
                                }
                            } else {
                                let a = u32::from(s3);
                                let oa = if ba_u8 == 255 {
                                    a
                                } else {
                                    u32::from(div255(a * ba))
                                };
                                if oa > 0 {
                                    let pr = u32::from(div255(u32::from(fc[0]) * a));
                                    let pg = u32::from(div255(u32::from(fc[1]) * a));
                                    let pb = u32::from(div255(u32::from(fc[2]) * a));
                                    d[0] = d[0].saturating_add(div255(pr * oa));
                                    d[1] = d[1].saturating_add(div255(pg * oa));
                                    d[2] = d[2].saturating_add(div255(pb * oa));
                                    d[3] = d[3].saturating_add(div255(oa * oa));
                                }
                            }
                        }
                    } else {
                        for d in dst_row.chunks_exact_mut(4) {
                            let px = (px_fp >> 16).clamp(sx_min, sx_max) as usize * 4;
                            px_fp += dpx_dx;
                            let s3 = src_row[px + 3];
                            if s3 == 0 {
                                if !blend_enabled {
                                    d.copy_from_slice(&[0, 0, 0, 0]);
                                }
                                continue;
                            }
                            if s3 == 255 {
                                if !blend_enabled || ba_u8 == 255 {
                                    d.copy_from_slice(&c_full);
                                } else if ba_u8 > 0 {
                                    blend_over_swar(d, const_sp, const_inv);
                                }
                            } else {
                                let a = u32::from(s3);
                                let oa = if ba_u8 == 255 { s3 } else { div255(a * ba) };
                                let pr = div255(u32::from(fc[0]) * a);
                                let pg = div255(u32::from(fc[1]) * a);
                                let pb = div255(u32::from(fc[2]) * a);
                                if !blend_enabled || oa == 255 {
                                    d[0] = pr;
                                    d[1] = pg;
                                    d[2] = pb;
                                    d[3] = oa;
                                } else if oa > 0 {
                                    let a64 = u64::from(oa);
                                    let sp = rgba_to_lanes([pr, pg, pb, oa]) * a64;
                                    blend_over_swar(d, sp, 255 - a64);
                                }
                            }
                        }
                    }
                }
                crate::profile::record(t_sh, "gfx.blit_shaded.ForceColour_fast", area_px);
                true
            }
            PreparedShader::PalSwapper { entries } if !add_blend => {
                let untinted = blend == [255, 255, 255, 255];
                let [br, bg, bb] = [
                    u32::from(blend[0]),
                    u32::from(blend[1]),
                    u32::from(blend[2]),
                ];
                let mut prev_raw: u32 = 0;
                let mut prev_mapped = [0u8; 4];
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
                        let s = &src_row[px..px + 4];
                        if s[3] == 0 {
                            if !blend_enabled {
                                d.copy_from_slice(&[0, 0, 0, 0]);
                            }
                            continue;
                        }
                        let raw = u32::from_le_bytes([s[0], s[1], s[2], s[3]]);
                        let out = if raw == prev_raw {
                            prev_mapped
                        } else {
                            let mut col = [s[0], s[1], s[2], s[3]];
                            for &(src_c, dst_c) in entries {
                                let dr = i32::from(col[0]) - i32::from(src_c[0]);
                                let dg = i32::from(col[1]) - i32::from(src_c[1]);
                                let db = i32::from(col[2]) - i32::from(src_c[2]);
                                let da = i32::from(col[3]) - i32::from(src_c[3]);
                                if dr * dr + dg * dg + db * db + da * da <= 1 {
                                    col = dst_c;
                                    break;
                                }
                            }
                            let res = if untinted {
                                col
                            } else {
                                [
                                    div255(u32::from(col[0]) * br),
                                    div255(u32::from(col[1]) * bg),
                                    div255(u32::from(col[2]) * bb),
                                    div255(u32::from(col[3]) * ba),
                                ]
                            };
                            prev_raw = raw;
                            prev_mapped = res;
                            res
                        };
                        let oa = out[3];
                        if !blend_enabled || oa == 255 {
                            d.copy_from_slice(&out);
                        } else if oa > 0 {
                            let a64 = u64::from(oa);
                            let sp = rgba_to_lanes(out) * a64;
                            blend_over_swar(d, sp, 255 - a64);
                        }
                    }
                }
                crate::profile::record(t_sh, "gfx.blit_shaded.PalSwapper_fast", area_px);
                true
            }
            PreparedShader::PaletteMapper {
                entries,
                blend: pm_blend,
                simple,
            } if !add_blend => {
                const ALPHA_MASK: u64 = 0xFF00_0000_FF00_0000;
                let rgb_white = blend[0] == 255 && blend[1] == 255 && blend[2] == 255;
                let [br, bg, bb] = [
                    u32::from(blend[0]),
                    u32::from(blend[1]),
                    u32::from(blend[2]),
                ];
                let pm_t = *pm_blend;
                let pm_inv = 1.0 - pm_t;
                let is_simple = *simple;
                let mut prev_key = u32::MAX;
                let mut prev_rgb = [0u8; 3];
                let mut cache_key = [u32::MAX; 256];
                let mut cache_val = [[0u8; 3]; 256];

                #[inline(always)]
                #[allow(clippy::too_many_arguments)]
                fn lookup_pm(
                    r: u8,
                    g: u8,
                    b: u8,
                    entries: &[([u8; 3], [u8; 3])],
                    is_simple: bool,
                    pm_t: f32,
                    pm_inv: f32,
                    rgb_white: bool,
                    br: u32,
                    bg: u32,
                    bb: u32,
                    prev_key: &mut u32,
                    prev_rgb: &mut [u8; 3],
                    cache_key: &mut [u32; 256],
                    cache_val: &mut [[u8; 3]; 256],
                ) -> [u8; 3] {
                    let key = u32::from(r) | (u32::from(g) << 8) | (u32::from(b) << 16);
                    if key == *prev_key {
                        return *prev_rgb;
                    }
                    let slot = (key.wrapping_mul(0x9E37_79B1) >> 24) as usize;
                    let out = if cache_key[slot] == key {
                        cache_val[slot]
                    } else {
                        let mut rgb = [r, g, b];
                        let mut matched = false;
                        for &(src_rgb, mapped_rgb) in entries {
                            if r.abs_diff(src_rgb[0]) <= 1
                                && g.abs_diff(src_rgb[1]) <= 1
                                && b.abs_diff(src_rgb[2]) <= 1
                            {
                                rgb = if is_simple {
                                    [
                                        (f32::from(mapped_rgb[0]) * pm_inv + f32::from(r) * pm_t)
                                            .round()
                                            .clamp(0.0, 255.0)
                                            as u8,
                                        (f32::from(mapped_rgb[1]) * pm_inv + f32::from(g) * pm_t)
                                            .round()
                                            .clamp(0.0, 255.0)
                                            as u8,
                                        (f32::from(mapped_rgb[2]) * pm_inv + f32::from(b) * pm_t)
                                            .round()
                                            .clamp(0.0, 255.0)
                                            as u8,
                                    ]
                                } else {
                                    mapped_rgb
                                };
                                matched = true;
                                break;
                            }
                        }
                        if !matched && !is_simple {
                            rgb = [
                                (f32::from(r) * pm_t).round().clamp(0.0, 255.0) as u8,
                                (f32::from(g) * pm_t).round().clamp(0.0, 255.0) as u8,
                                (f32::from(b) * pm_t).round().clamp(0.0, 255.0) as u8,
                            ];
                        }
                        let tinted = if rgb_white {
                            rgb
                        } else {
                            [
                                div255(u32::from(rgb[0]) * br),
                                div255(u32::from(rgb[1]) * bg),
                                div255(u32::from(rgb[2]) * bb),
                            ]
                        };
                        cache_key[slot] = key;
                        cache_val[slot] = tinted;
                        tinted
                    };
                    *prev_key = key;
                    *prev_rgb = out;
                    out
                }

                #[inline(always)]
                fn write_pm_px(
                    d: &mut [u8],
                    rgb: [u8; 3],
                    s3: u8,
                    ba: u32,
                    ba_u8: u8,
                    blend_enabled: bool,
                ) {
                    let oa = if ba_u8 == 255 {
                        s3
                    } else if s3 == 255 {
                        ba_u8
                    } else {
                        div255(u32::from(s3) * ba)
                    };
                    if !blend_enabled || oa == 255 {
                        d[0] = rgb[0];
                        d[1] = rgb[1];
                        d[2] = rgb[2];
                        d[3] = oa;
                    } else if oa > 0 {
                        let a64 = u64::from(oa);
                        let sp = rgba_to_lanes([rgb[0], rgb[1], rgb[2], oa]) * a64;
                        blend_over_swar(d, sp, 255 - a64);
                    }
                }

                let lead_2x = usize::from((px_start_fp & 0xFFFF) >= 32768);
                let pairs_2x = count.saturating_sub(lead_2x) / 2;
                let sx0_2x = (px_start_fp + (lead_2x as i64) * 32768) >> 16;
                let is_2x_h = dpx_dx == 32768
                    && pairs_2x > 0
                    && (px_start_fp >> 16) >= sx_min
                    && sx0_2x + pairs_2x as i64 <= sx_max + 1;

                if is_1to1_h {
                    let sx0 = (px_start_fp >> 16) as usize;
                    for y in ys {
                        let Some(py) = row_py(y) else {
                            continue;
                        };
                        let s_start = (py * src_stride + sx0) * 4;
                        let d_start = ((y as usize) * dst_stride + dx0) * 4;
                        let src_row = &src_rgba[s_start..s_start + count * 4];
                        let dst_row = &mut self.pixels[d_start..d_start + count * 4];
                        let mut sc = src_row.chunks_exact(16);
                        let mut dc = dst_row.chunks_exact_mut(16);
                        for (s16, d16) in (&mut sc).zip(&mut dc) {
                            let lo = u64::from_le_bytes(s16[0..8].try_into().unwrap());
                            let hi = u64::from_le_bytes(s16[8..16].try_into().unwrap());
                            if ((lo | hi) & ALPHA_MASK) == 0 {
                                continue;
                            }
                            for i in 0..4 {
                                let o = i * 4;
                                let s3 = s16[o + 3];
                                if s3 < 3 {
                                    continue;
                                }
                                let rgb = lookup_pm(
                                    s16[o],
                                    s16[o + 1],
                                    s16[o + 2],
                                    entries,
                                    is_simple,
                                    pm_t,
                                    pm_inv,
                                    rgb_white,
                                    br,
                                    bg,
                                    bb,
                                    &mut prev_key,
                                    &mut prev_rgb,
                                    &mut cache_key,
                                    &mut cache_val,
                                );
                                write_pm_px(&mut d16[o..o + 4], rgb, s3, ba, ba_u8, blend_enabled);
                            }
                        }
                        for (s, d) in sc
                            .remainder()
                            .chunks_exact(4)
                            .zip(dc.into_remainder().chunks_exact_mut(4))
                        {
                            if s[3] < 3 {
                                continue;
                            }
                            let rgb = lookup_pm(
                                s[0],
                                s[1],
                                s[2],
                                entries,
                                is_simple,
                                pm_t,
                                pm_inv,
                                rgb_white,
                                br,
                                bg,
                                bb,
                                &mut prev_key,
                                &mut prev_rgb,
                                &mut cache_key,
                                &mut cache_val,
                            );
                            write_pm_px(d, rgb, s[3], ba, ba_u8, blend_enabled);
                        }
                    }
                } else if is_2x_h {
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
                    let mut y = ys.start;
                    while y < ys.end {
                        let Some(py) = row_py(y) else {
                            y += 1;
                            continue;
                        };
                        let srow_start = py * src_stride * 4;
                        let src_row = &src_rgba[srow_start..srow_start + src_stride * 4];
                        let src_mid = &src_row[sx0 * 4..(sx0 + pairs_2x) * 4];
                        if y + 1 < ys.end && row_py(y + 1) == Some(py) {
                            let d0_start = ((y as usize) * dst_stride + dx0) * 4;
                            let split_at = ((y + 1) as usize) * dst_stride * 4;
                            let (top, bot) = self.pixels.split_at_mut(split_at);
                            let dst0 = &mut top[d0_start..d0_start + count * 4];
                            let dst1 = &mut bot[dx0 * 4..dx0 * 4 + count * 4];
                            if lead_2x == 1 {
                                let s = &src_row[lead_px * 4..lead_px * 4 + 4];
                                if s[3] >= 3 {
                                    let rgb = lookup_pm(
                                        s[0],
                                        s[1],
                                        s[2],
                                        entries,
                                        is_simple,
                                        pm_t,
                                        pm_inv,
                                        rgb_white,
                                        br,
                                        bg,
                                        bb,
                                        &mut prev_key,
                                        &mut prev_rgb,
                                        &mut cache_key,
                                        &mut cache_val,
                                    );
                                    write_pm_px(
                                        &mut dst0[0..4],
                                        rgb,
                                        s[3],
                                        ba,
                                        ba_u8,
                                        blend_enabled,
                                    );
                                    write_pm_px(
                                        &mut dst1[0..4],
                                        rgb,
                                        s[3],
                                        ba,
                                        ba_u8,
                                        blend_enabled,
                                    );
                                }
                            }
                            let d0_mid = &mut dst0[lead_2x * 4..tail_start * 4];
                            let d1_mid = &mut dst1[lead_2x * 4..tail_start * 4];
                            for (s, (dp0, dp1)) in src_mid
                                .chunks_exact(4)
                                .zip(d0_mid.chunks_exact_mut(8).zip(d1_mid.chunks_exact_mut(8)))
                            {
                                let s3 = s[3];
                                if s3 < 3 {
                                    continue;
                                }
                                let rgb = lookup_pm(
                                    s[0],
                                    s[1],
                                    s[2],
                                    entries,
                                    is_simple,
                                    pm_t,
                                    pm_inv,
                                    rgb_white,
                                    br,
                                    bg,
                                    bb,
                                    &mut prev_key,
                                    &mut prev_rgb,
                                    &mut cache_key,
                                    &mut cache_val,
                                );
                                let oa = if ba_u8 == 255 {
                                    s3
                                } else if s3 == 255 {
                                    ba_u8
                                } else {
                                    div255(u32::from(s3) * ba)
                                };
                                if !blend_enabled || oa == 255 {
                                    let p32 =
                                        u32::from_ne_bytes([rgb[0], rgb[1], rgb[2], oa]) as u64;
                                    let p64 = (p32 | (p32 << 32)).to_ne_bytes();
                                    dp0.copy_from_slice(&p64);
                                    dp1.copy_from_slice(&p64);
                                } else if oa > 0 {
                                    let a64 = u64::from(oa);
                                    let sp = rgba_to_lanes([rgb[0], rgb[1], rgb[2], oa]) * a64;
                                    let inv = 255 - a64;
                                    blend_over_2x2(dp0, dp1, sp, inv);
                                }
                            }
                            if has_tail {
                                let s = &src_row[tail_px * 4..tail_px * 4 + 4];
                                if s[3] >= 3 {
                                    let rgb = lookup_pm(
                                        s[0],
                                        s[1],
                                        s[2],
                                        entries,
                                        is_simple,
                                        pm_t,
                                        pm_inv,
                                        rgb_white,
                                        br,
                                        bg,
                                        bb,
                                        &mut prev_key,
                                        &mut prev_rgb,
                                        &mut cache_key,
                                        &mut cache_val,
                                    );
                                    let o = tail_start * 4;
                                    write_pm_px(
                                        &mut dst0[o..o + 4],
                                        rgb,
                                        s[3],
                                        ba,
                                        ba_u8,
                                        blend_enabled,
                                    );
                                    write_pm_px(
                                        &mut dst1[o..o + 4],
                                        rgb,
                                        s[3],
                                        ba,
                                        ba_u8,
                                        blend_enabled,
                                    );
                                }
                            }
                            y += 2;
                        } else {
                            let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                            let dst_row = &mut self.pixels[drow_start..drow_start + count * 4];
                            if lead_2x == 1 {
                                let s = &src_row[lead_px * 4..lead_px * 4 + 4];
                                if s[3] >= 3 {
                                    let rgb = lookup_pm(
                                        s[0],
                                        s[1],
                                        s[2],
                                        entries,
                                        is_simple,
                                        pm_t,
                                        pm_inv,
                                        rgb_white,
                                        br,
                                        bg,
                                        bb,
                                        &mut prev_key,
                                        &mut prev_rgb,
                                        &mut cache_key,
                                        &mut cache_val,
                                    );
                                    write_pm_px(
                                        &mut dst_row[0..4],
                                        rgb,
                                        s[3],
                                        ba,
                                        ba_u8,
                                        blend_enabled,
                                    );
                                }
                            }
                            let d_mid = &mut dst_row[lead_2x * 4..tail_start * 4];
                            for (s, dp) in src_mid.chunks_exact(4).zip(d_mid.chunks_exact_mut(8)) {
                                let s3 = s[3];
                                if s3 < 3 {
                                    continue;
                                }
                                let rgb = lookup_pm(
                                    s[0],
                                    s[1],
                                    s[2],
                                    entries,
                                    is_simple,
                                    pm_t,
                                    pm_inv,
                                    rgb_white,
                                    br,
                                    bg,
                                    bb,
                                    &mut prev_key,
                                    &mut prev_rgb,
                                    &mut cache_key,
                                    &mut cache_val,
                                );
                                let oa = if ba_u8 == 255 {
                                    s3
                                } else if s3 == 255 {
                                    ba_u8
                                } else {
                                    div255(u32::from(s3) * ba)
                                };
                                if !blend_enabled || oa == 255 {
                                    let p32 =
                                        u32::from_ne_bytes([rgb[0], rgb[1], rgb[2], oa]) as u64;
                                    dp.copy_from_slice(&(p32 | (p32 << 32)).to_ne_bytes());
                                } else if oa > 0 {
                                    let a64 = u64::from(oa);
                                    let sp = rgba_to_lanes([rgb[0], rgb[1], rgb[2], oa]) * a64;
                                    let inv = 255 - a64;
                                    blend_over_swar(&mut dp[0..4], sp, inv);
                                    blend_over_swar(&mut dp[4..8], sp, inv);
                                }
                            }
                            if has_tail {
                                let s = &src_row[tail_px * 4..tail_px * 4 + 4];
                                if s[3] >= 3 {
                                    let rgb = lookup_pm(
                                        s[0],
                                        s[1],
                                        s[2],
                                        entries,
                                        is_simple,
                                        pm_t,
                                        pm_inv,
                                        rgb_white,
                                        br,
                                        bg,
                                        bb,
                                        &mut prev_key,
                                        &mut prev_rgb,
                                        &mut cache_key,
                                        &mut cache_val,
                                    );
                                    let o = tail_start * 4;
                                    write_pm_px(
                                        &mut dst_row[o..o + 4],
                                        rgb,
                                        s[3],
                                        ba,
                                        ba_u8,
                                        blend_enabled,
                                    );
                                }
                            }
                            y += 1;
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
                            let s3 = src_row[px + 3];
                            if s3 < 3 {
                                continue;
                            }
                            let rgb = lookup_pm(
                                src_row[px],
                                src_row[px + 1],
                                src_row[px + 2],
                                entries,
                                is_simple,
                                pm_t,
                                pm_inv,
                                rgb_white,
                                br,
                                bg,
                                bb,
                                &mut prev_key,
                                &mut prev_rgb,
                                &mut cache_key,
                                &mut cache_val,
                            );
                            write_pm_px(d, rgb, s3, ba, ba_u8, blend_enabled);
                        }
                    }
                }
                crate::profile::record(t_sh, "gfx.blit_shaded.PaletteMapper_fast", area_px);
                true
            }

            _ => false,
        }
    }
}
