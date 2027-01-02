use super::super::*;
use super::ShadedBlitCtx;

impl Canvas {
    #[allow(unused_variables)]
    pub(super) fn blit_shaded_fast_fx(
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
            PreparedShader::Crt1 {
                texel,
                vig_scale,
                vig_int,
                chroma,
                filter_amt,
                time,
            } if !self.raster.linear && !add_blend => {
                let img_w_f = image.width.max(1) as f64;
                let img_h_f = image.height.max(1) as f64;
                let inv_img_w = 1.0 / img_w_f;
                let inv_img_h = 1.0 / img_h_f;
                let max_x = image.width.saturating_sub(1) as i64;
                let max_y = image.height.saturating_sub(1) as i64;
                let vig_s = *vig_scale;
                let vig_i = *vig_int;
                let chr = *chroma;
                let has_chroma = chr != 0.0;
                let chr_sgn = chr.signum();
                let texel_x = texel[0];
                let fa = *filter_amt;
                let inv_fa_255 = (1.0 - fa) * (1.0 / 255.0);
                let rgb_add = [
                    [fa, 0.0f32, 0.0f32],
                    [0.0f32, 0.5 * fa, 0.0f32],
                    [0.0f32, 0.0f32, fa],
                ];
                let untinted = blend == [255, 255, 255, 255];
                let [br, bg, bb] = [
                    u32::from(blend[0]),
                    u32::from(blend[1]),
                    u32::from(blend[2]),
                ];
                let mut px_off = Vec::with_capacity(count);
                let mut col_u = Vec::with_capacity(count);
                let mut col_dx2 = Vec::with_capacity(count);
                let mut col_bri = Vec::with_capacity(count);
                for i in 0..count {
                    let sx_f = tx_from_lx(lx_at(x_start + i as i32));
                    let px = (sx_f.floor() as i64).clamp(sx_min, sx_max) as usize * 4;
                    let u = sx_f * inv_img_w;
                    let u32_f = u as f32;
                    let du = u - 0.5;
                    px_off.push(px);
                    col_u.push(u);
                    col_dx2.push(du * du);
                    col_bri.push(if vig_s == 0.0 {
                        1.0f32
                    } else {
                        (u32_f * (1.0 - u32_f)).max(0.0).powf(vig_s)
                    });
                }
                let fx0 = f64::from(x_start) + 0.5;
                let src_row_bytes = src_stride * 4;
                for y in ys {
                    let ly = (rel_ty + (f64::from(y) + 0.5) * id) / style.scale[1];
                    if !(0.0..dh).contains(&ly) {
                        continue;
                    }
                    let ty = if same_v { sy + ly } else { sy + ly * scale_v };
                    let py_i = ty.floor() as i64;
                    if py_i < 0 || py_i >= src_h {
                        continue;
                    }
                    let py = py_i.clamp(sy_min, sy_max) as usize;
                    let srow_start = py * src_row_bytes;
                    let src_row = &src_rgba[srow_start..srow_start + src_row_bytes];
                    let v = ty * inv_img_h;
                    let v32 = v as f32;
                    let row_bri = if vig_s == 0.0 {
                        1.0f32
                    } else {
                        (v32 * (1.0 - v32) * vig_i).max(0.0).powf(vig_s)
                    };
                    let chroma_row = if has_chroma {
                        let v_clamped = v.clamp(0.0, 1.0 - 1e-7);
                        let cy = ((v_clamped * img_h_f).floor() as i64).clamp(0, max_y) as usize;
                        let cstart = cy * src_row_bytes;
                        &src_rgba[cstart..cstart + src_row_bytes]
                    } else {
                        src_row
                    };
                    let dy = v - 0.5;
                    let dy2 = dy * dy;
                    let fy = f64::from(y) + 0.5;
                    let mut phase = ((fx0 + fy - *time).rem_euclid(3.0).floor() as usize) % 3;
                    let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                    let dst_row = &mut self.pixels[drow_start..drow_start + count * 4];
                    for (i, d) in dst_row.chunks_exact_mut(4).enumerate() {
                        let off = px_off[i];
                        let sa = src_row[off + 3];
                        let ph = phase;
                        phase = if phase == 2 { 0 } else { phase + 1 };
                        if blend_enabled && sa == 0 {
                            continue;
                        }
                        let (r_f, g_f, b_f) = if has_chroma {
                            let u = col_u[i];
                            let dist = (col_dx2[i] + dy2).sqrt() * chr;
                            let shift = texel_x * (chr_sgn + dist);
                            let ru = (u + shift).clamp(0.0, 1.0 - 1e-7);
                            let bu = (u - shift).clamp(0.0, 1.0 - 1e-7);
                            let rx = ((ru * img_w_f).floor() as i64).clamp(0, max_x) as usize * 4;
                            let bx = ((bu * img_w_f).floor() as i64).clamp(0, max_x) as usize * 4;
                            (
                                f32::from(chroma_row[rx]) * (1.0 / 255.0),
                                f32::from(src_row[off + 1]) * inv_fa_255 + rgb_add[ph][1],
                                f32::from(chroma_row[bx + 2]) * (1.0 / 255.0),
                            )
                        } else {
                            (
                                f32::from(src_row[off]) * inv_fa_255 + rgb_add[ph][0],
                                f32::from(src_row[off + 1]) * inv_fa_255 + rgb_add[ph][1],
                                f32::from(src_row[off + 2]) * inv_fa_255 + rgb_add[ph][2],
                            )
                        };
                        let bri = row_bri * col_bri[i];
                        let rr = (r_f * bri).clamp(0.0, 1.0) * 255.0;
                        let gg = (g_f * bri).clamp(0.0, 1.0) * 255.0;
                        let bb_f = (b_f * bri).clamp(0.0, 1.0) * 255.0;
                        let (r, g, b, out_a) = if untinted {
                            (rr.round() as u8, gg.round() as u8, bb_f.round() as u8, sa)
                        } else {
                            (
                                div255(u32::from(rr.round() as u8) * br),
                                div255(u32::from(gg.round() as u8) * bg),
                                div255(u32::from(bb_f.round() as u8) * bb),
                                div255(u32::from(sa) * ba),
                            )
                        };
                        if !blend_enabled || out_a == 255 {
                            d[0] = r;
                            d[1] = g;
                            d[2] = b;
                            d[3] = out_a;
                        } else if out_a != 0 {
                            let a64 = u64::from(out_a);
                            blend_over_swar(d, rgba_to_lanes([r, g, b, out_a]) * a64, 255 - a64);
                        }
                    }
                }
                crate::profile::record(t_sh, "gfx.blit_shaded.Crt1_fast", area_px);
                true
            }
            PreparedShader::LuminosityToTransparency if !add_blend => {
                let ba = u32::from(blend[3]);
                let ba_255 = blend[3] == 255;
                let blend_enabled = self.raster.blend;
                let src_rgba = image.rgba;
                let src_stride = image.width;
                let dst_stride = self.width as usize;
                let dx0 = xs.start as usize;
                let is_1to1_lt = dpx_dx == 65536
                    && (px_start_fp >> 16) >= sx_min
                    && ((px_start_fp >> 16) + count as i64 - 1) <= sx_max;
                let sx0 = (px_start_fp >> 16).max(0) as usize;
                for y in ys {
                    let fy = f64::from(y) + 0.5;
                    let ly = (fy * id + rel_ty) / style.scale[1];
                    if ly < 0.0 || ly >= dh {
                        continue;
                    }
                    let sample_y = if same_v { sy + ly } else { sy + ly * scale_v };
                    if sample_y < 0.0 || sample_y >= image.height as f64 {
                        continue;
                    }
                    let py = (sample_y as i64).clamp(sy_min, sy_max) as usize;
                    let srow = &src_rgba[py * src_stride * 4..(py + 1) * src_stride * 4];
                    let d_start = (y as usize * dst_stride + dx0) * 4;
                    let dst_row = &mut self.pixels[d_start..d_start + count * 4];
                    if is_1to1_lt {
                        let src_slice = &srow[sx0 * 4..(sx0 + count) * 4];
                        for (s, d) in src_slice.chunks_exact(4).zip(dst_row.chunks_exact_mut(4)) {
                            let out_a = if ba_255 {
                                u32::from(s[3])
                            } else {
                                u32::from(div255(u32::from(s[3]) * ba))
                            };
                            let lum_inv =
                                765u32 - (u32::from(s[0]) + u32::from(s[1]) + u32::from(s[2]));
                            let a = ((lum_inv * out_a + 382) / 765) as u8;
                            if !blend_enabled {
                                d[0] = 0;
                                d[1] = 0;
                                d[2] = 0;
                                d[3] = a;
                            } else if a == 255 {
                                d[0] = 0;
                                d[1] = 0;
                                d[2] = 0;
                                d[3] = 255;
                            } else if a != 0 {
                                let inv = 255 - u32::from(a);
                                d[0] = div255(u32::from(d[0]) * inv);
                                d[1] = div255(u32::from(d[1]) * inv);
                                d[2] = div255(u32::from(d[2]) * inv);
                                d[3] = div255(u32::from(a) * u32::from(a) + u32::from(d[3]) * inv);
                            }
                        }
                    } else {
                        let mut px_fp = px_start_fp;
                        for d in dst_row.chunks_exact_mut(4) {
                            let px = (px_fp >> 16).clamp(sx_min, sx_max) as usize * 4;
                            px_fp += dpx_dx;
                            let out_a = if ba_255 {
                                u32::from(srow[px + 3])
                            } else {
                                u32::from(div255(u32::from(srow[px + 3]) * ba))
                            };
                            let lum_inv = 765u32
                                - (u32::from(srow[px])
                                    + u32::from(srow[px + 1])
                                    + u32::from(srow[px + 2]));
                            let a = ((lum_inv * out_a + 382) / 765) as u8;
                            if !blend_enabled {
                                d[0] = 0;
                                d[1] = 0;
                                d[2] = 0;
                                d[3] = a;
                            } else if a == 255 {
                                d[0] = 0;
                                d[1] = 0;
                                d[2] = 0;
                                d[3] = 255;
                            } else if a != 0 {
                                let inv = 255 - u32::from(a);
                                d[0] = div255(u32::from(d[0]) * inv);
                                d[1] = div255(u32::from(d[1]) * inv);
                                d[2] = div255(u32::from(d[2]) * inv);
                                d[3] = div255(u32::from(a) * u32::from(a) + u32::from(d[3]) * inv);
                            }
                        }
                    }
                }
                crate::profile::record(t_sh, "gfx.blit_shaded.LumToTrans_fast", area_px);
                true
            }
            PreparedShader::Rainbow { u0, inv_du, offset } if !add_blend => {
                let inv_img_w = 1.0 / (image.width.max(1) as f64);
                let [br, bg, bb] = [
                    u32::from(blend[0]),
                    u32::from(blend[1]),
                    u32::from(blend[2]),
                ];
                let untinted_rgb = blend[0] == 255 && blend[1] == 255 && blend[2] == 255;
                let mut px_off = Vec::with_capacity(count);
                let mut col_rgb = Vec::with_capacity(count);
                for i in 0..count {
                    let sx_f = tx_from_lx(lx_at(x_start + i as i32));
                    let px = (sx_f.floor() as i64).clamp(sx_min, sx_max) as usize * 4;
                    let u = (sx_f * inv_img_w) as f32;
                    let h = (*offset + (u - *u0) * *inv_du).rem_euclid(1.0);
                    let r = ((((h + 1.0).rem_euclid(1.0) * 6.0 - 3.0).abs() - 1.0).clamp(0.0, 1.0)
                        * 255.0)
                        .round() as u8;
                    let g = ((((h + 2.0 / 3.0).rem_euclid(1.0) * 6.0 - 3.0).abs() - 1.0)
                        .clamp(0.0, 1.0)
                        * 255.0)
                        .round() as u8;
                    let b = ((((h + 1.0 / 3.0).rem_euclid(1.0) * 6.0 - 3.0).abs() - 1.0)
                        .clamp(0.0, 1.0)
                        * 255.0)
                        .round() as u8;
                    let rgb = if untinted_rgb {
                        [r, g, b]
                    } else {
                        [
                            div255(u32::from(r) * br),
                            div255(u32::from(g) * bg),
                            div255(u32::from(b) * bb),
                        ]
                    };
                    px_off.push(px);
                    col_rgb.push(rgb);
                }
                let src_row_bytes = src_stride * 4;
                for y in ys {
                    let Some(py) = row_py(y) else {
                        continue;
                    };
                    let srow_start = py * src_row_bytes;
                    let src_row = &src_rgba[srow_start..srow_start + src_row_bytes];
                    let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                    let dst_row = &mut self.pixels[drow_start..drow_start + count * 4];
                    for (i, d) in dst_row.chunks_exact_mut(4).enumerate() {
                        let sa = src_row[px_off[i] + 3];
                        if blend_enabled && sa == 0 {
                            continue;
                        }
                        let out_a = if ba_u8 == 255 {
                            sa
                        } else {
                            div255(u32::from(sa) * ba)
                        };
                        let rgb = col_rgb[i];
                        if !blend_enabled || out_a == 255 {
                            d[0] = rgb[0];
                            d[1] = rgb[1];
                            d[2] = rgb[2];
                            d[3] = out_a;
                        } else if out_a != 0 {
                            let a64 = u64::from(out_a);
                            blend_over_swar(
                                d,
                                rgba_to_lanes([rgb[0], rgb[1], rgb[2], out_a]) * a64,
                                255 - a64,
                            );
                        }
                    }
                }
                crate::profile::record(t_sh, "gfx.blit_shaded.Rainbow_fast", area_px);
                true
            }
            PreparedShader::BoxBlur { step, start, end }
                if !self.raster.linear
                    && *start <= *end
                    && ((step[1] == 0.0
                        && (step[0] * (image.width as f64) - 1.0).abs() < 1e-6)
                        || (step[0] == 0.0
                            && (step[1] * (image.height as f64) - 1.0).abs() < 1e-6)) =>
            {
                let taps = (*end - *start + 1) as u32;
                let taps_usize = taps as usize;
                let q = u64::from(taps) * 2;
                let recip_m = (1u64 << 32).div_ceil(q);
                let [br, bg, bb] = [
                    u32::from(blend[0]),
                    u32::from(blend[1]),
                    u32::from(blend[2]),
                ];
                let untinted_rgb = blend[0] == 255 && blend[1] == 255 && blend[2] == 255;
                let untinted_all = untinted_rgb && ba_u8 == 255;
                let img_w = image.width;
                let img_h = image.height;
                let img_w_f = img_w as f64;
                let img_h_f = img_h as f64;
                let inv_img_w = 1.0 / img_w_f;
                let inv_img_h = 1.0 / img_h_f;
                let max_x = src_w - 1;
                let max_y = src_h - 1;
                let src_row_bytes = src_stride * 4;

                let write_sum = |d: &mut [u8], sum: [u32; 4]| {
                    let mut r = (((u64::from(sum[0] * 2 + taps)) * recip_m) >> 32) as u8;
                    let mut g = (((u64::from(sum[1] * 2 + taps)) * recip_m) >> 32) as u8;
                    let mut b = (((u64::from(sum[2] * 2 + taps)) * recip_m) >> 32) as u8;
                    let mut a = (((u64::from(sum[3] * 2 + taps)) * recip_m) >> 32) as u8;
                    if !untinted_all {
                        if !untinted_rgb {
                            r = div255(u32::from(r) * br);
                            g = div255(u32::from(g) * bg);
                            b = div255(u32::from(b) * bb);
                        }
                        if ba_u8 != 255 {
                            a = div255(u32::from(a) * ba);
                        }
                    }
                    if !blend_enabled {
                        d[0] = r;
                        d[1] = g;
                        d[2] = b;
                        d[3] = a;
                    } else if add_blend {
                        if a != 0 {
                            let a32 = u32::from(a);
                            d[0] = d[0].saturating_add(div255(u32::from(r) * a32));
                            d[1] = d[1].saturating_add(div255(u32::from(g) * a32));
                            d[2] = d[2].saturating_add(div255(u32::from(b) * a32));
                            d[3] = d[3].saturating_add(div255(u32::from(a) * a32));
                        }
                    } else if a == 255 {
                        d[0] = r;
                        d[1] = g;
                        d[2] = b;
                        d[3] = 255;
                    } else if a != 0 {
                        let a64 = u64::from(a);
                        blend_over_swar(d, rgba_to_lanes([r, g, b, a]) * a64, 255 - a64);
                    }
                };

                if step[1] == 0.0 {
                    // Horizontal O(1)-per-pixel box blur via padded row prefix sums.
                    let pad_l = (-*start).max(0) as usize;
                    let pad_r = (*end).max(0) as usize;
                    let padded_len = pad_l + img_w + pad_r;
                    let mut prefix = vec![[0u32; 4]; padded_len + 1];
                    let mut col_lo = Vec::with_capacity(count);
                    let start_shift = *start as isize + pad_l as isize;
                    for i in 0..count {
                        let sx_f = tx_from_lx(lx_at(x_start + i as i32));
                        let u_clamped = (sx_f * inv_img_w).clamp(0.0, 1.0 - 1e-7);
                        let cx = ((u_clamped * img_w_f).floor() as i64).clamp(0, max_x) as isize;
                        col_lo.push((cx + start_shift) as usize);
                    }
                    let consecutive = count > 0 && col_lo.windows(2).all(|w| w[1] == w[0] + 1);
                    let mut last_py: Option<usize> = None;
                    for y in ys {
                        let ly = (rel_ty + (f64::from(y) + 0.5) * id) / style.scale[1];
                        if !(0.0..dh).contains(&ly) {
                            continue;
                        }
                        let ty = if same_v { sy + ly } else { sy + ly * scale_v };
                        if ty < 0.0 || ty >= img_h_f {
                            continue;
                        }
                        let v_clamped = (ty * inv_img_h).clamp(0.0, 1.0 - 1e-7);
                        let py = ((v_clamped * img_h_f).floor() as i64).clamp(0, max_y) as usize;
                        if last_py != Some(py) {
                            last_py = Some(py);
                            let srow_start = py * src_row_bytes;
                            let src_row = &src_rgba[srow_start..srow_start + src_row_bytes];
                            let mut s0 = 0u32;
                            let mut s1 = 0u32;
                            let mut s2 = 0u32;
                            let mut s3 = 0u32;
                            prefix[0] = [0; 4];
                            let mut idx = 1usize;
                            let first = [
                                u32::from(src_row[0]),
                                u32::from(src_row[1]),
                                u32::from(src_row[2]),
                                u32::from(src_row[3]),
                            ];
                            for _ in 0..pad_l {
                                s0 += first[0];
                                s1 += first[1];
                                s2 += first[2];
                                s3 += first[3];
                                prefix[idx] = [s0, s1, s2, s3];
                                idx += 1;
                            }
                            for p in src_row.chunks_exact(4) {
                                s0 += u32::from(p[0]);
                                s1 += u32::from(p[1]);
                                s2 += u32::from(p[2]);
                                s3 += u32::from(p[3]);
                                prefix[idx] = [s0, s1, s2, s3];
                                idx += 1;
                            }
                            let last_off = (img_w - 1) * 4;
                            let last = [
                                u32::from(src_row[last_off]),
                                u32::from(src_row[last_off + 1]),
                                u32::from(src_row[last_off + 2]),
                                u32::from(src_row[last_off + 3]),
                            ];
                            for _ in 0..pad_r {
                                s0 += last[0];
                                s1 += last[1];
                                s2 += last[2];
                                s3 += last[3];
                                prefix[idx] = [s0, s1, s2, s3];
                                idx += 1;
                            }
                        }
                        let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                        let dst_row = &mut self.pixels[drow_start..drow_start + count * 4];
                        if consecutive {
                            let lo0 = col_lo[0];
                            let hi0 = lo0 + taps_usize;
                            let p_lo = &prefix[lo0..lo0 + count];
                            let p_hi = &prefix[hi0..hi0 + count];
                            for ((d, a), b) in dst_row
                                .chunks_exact_mut(4)
                                .zip(p_hi.iter())
                                .zip(p_lo.iter())
                            {
                                write_sum(d, [a[0] - b[0], a[1] - b[1], a[2] - b[2], a[3] - b[3]]);
                            }
                        } else {
                            for (i, d) in dst_row.chunks_exact_mut(4).enumerate() {
                                let lo = col_lo[i];
                                let a = prefix[lo + taps_usize];
                                let b = prefix[lo];
                                write_sum(d, [a[0] - b[0], a[1] - b[1], a[2] - b[2], a[3] - b[3]]);
                            }
                        }
                    }
                } else {
                    // Vertical O(1)-per-pixel box blur via sliding column sums.
                    let mut px_off = Vec::with_capacity(count);
                    for i in 0..count {
                        let sx_f = tx_from_lx(lx_at(x_start + i as i32));
                        let u_clamped = (sx_f * inv_img_w).clamp(0.0, 1.0 - 1e-7);
                        let cx = ((u_clamped * img_w_f).floor() as i64).clamp(0, max_x) as usize;
                        px_off.push(cx * 4);
                    }
                    let mut col_sum = vec![[0u32; 4]; count];
                    let mut prev_py: Option<i64> = None;
                    for y in ys {
                        let ly = (rel_ty + (f64::from(y) + 0.5) * id) / style.scale[1];
                        if !(0.0..dh).contains(&ly) {
                            continue;
                        }
                        let ty = if same_v { sy + ly } else { sy + ly * scale_v };
                        if ty < 0.0 || ty >= img_h_f {
                            continue;
                        }
                        let v_clamped = (ty * inv_img_h).clamp(0.0, 1.0 - 1e-7);
                        let py = ((v_clamped * img_h_f).floor() as i64).clamp(0, max_y);
                        if prev_py == Some(py) {
                            // Reuse column sums for repeated vertical rows.
                        } else if prev_py == Some(py - 1) {
                            let sub_y = (py - 1 + i64::from(*start)).clamp(0, max_y) as usize;
                            let add_y = (py + i64::from(*end)).clamp(0, max_y) as usize;
                            if sub_y != add_y {
                                let sub_row = &src_rgba
                                    [sub_y * src_row_bytes..sub_y * src_row_bytes + src_row_bytes];
                                let add_row = &src_rgba
                                    [add_y * src_row_bytes..add_y * src_row_bytes + src_row_bytes];
                                for (sum, &off) in col_sum.iter_mut().zip(px_off.iter()) {
                                    sum[0] =
                                        sum[0] + u32::from(add_row[off]) - u32::from(sub_row[off]);
                                    sum[1] = sum[1] + u32::from(add_row[off + 1])
                                        - u32::from(sub_row[off + 1]);
                                    sum[2] = sum[2] + u32::from(add_row[off + 2])
                                        - u32::from(sub_row[off + 2]);
                                    sum[3] = sum[3] + u32::from(add_row[off + 3])
                                        - u32::from(sub_row[off + 3]);
                                }
                            }
                        } else {
                            col_sum.fill([0; 4]);
                            for k in *start..=*end {
                                let ky = (py + i64::from(k)).clamp(0, max_y) as usize;
                                let srow = &src_rgba
                                    [ky * src_row_bytes..ky * src_row_bytes + src_row_bytes];
                                for (sum, &off) in col_sum.iter_mut().zip(px_off.iter()) {
                                    sum[0] += u32::from(srow[off]);
                                    sum[1] += u32::from(srow[off + 1]);
                                    sum[2] += u32::from(srow[off + 2]);
                                    sum[3] += u32::from(srow[off + 3]);
                                }
                            }
                        }
                        prev_py = Some(py);
                        let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                        let dst_row = &mut self.pixels[drow_start..drow_start + count * 4];
                        for (d, &sum) in dst_row.chunks_exact_mut(4).zip(col_sum.iter()) {
                            write_sum(d, sum);
                        }
                    }
                }
                crate::profile::record(t_sh, "gfx.blit_shaded.BoxBlur_fast", area_px);
                true
            }
            PreparedShader::FakeDepth { extents, center_x } if !self.raster.linear => {
                let img_w = image.width;
                let img_h = image.height;
                let img_w_f = img_w as f64;
                let img_h_f = img_h as f64;
                let inv_img_w = 1.0 / img_w_f;
                let src_row_bytes = src_stride * 4;
                let ext0 = extents[0];
                let ext1 = extents[1];
                let hi_ext = ext1.max(-ext0);
                let cx = *center_x;
                let [br, bg, bb, _] = blend.map(u32::from);
                let untinted_rgb = blend[0] == 255 && blend[1] == 255 && blend[2] == 255;

                // Precompute per-column sampling & depth math (depends only on x).
                // Entry: (src_x_byte, adj_x_byte, ds_scale, two_dist)
                let mut cols: Vec<(usize, usize, f32, f32)> = Vec::with_capacity(count);
                for i in 0..count {
                    let sx_f = tx_from_lx(lx_at(x_start + i as i32));
                    let px = (sx_f.floor() as i64).clamp(sx_min, sx_max) as usize;
                    let atlas_u = sx_f * inv_img_w;
                    let dx_c = atlas_u - cx;
                    let adj_u = (dx_c * 1.05).clamp(-ext0, hi_ext) + cx;
                    let adj_px = ((adj_u.clamp(0.0, 1.0 - 1e-7) * img_w_f) as usize).min(img_w - 1);
                    let sgn = (dx_c.abs() - ext1).signum();
                    let ds_scale = (1.0 - sgn) as f32;
                    let two_dist = (2.0 * (adj_u - atlas_u).abs()) as f32;
                    cols.push((px * 4, adj_px * 4, ds_scale, two_dist));
                }

                let mut rows: Vec<(i32, usize)> = Vec::with_capacity((ys.end - ys.start) as usize);
                for y in ys {
                    let ly = (rel_ty + (f64::from(y) + 0.5) * id) / style.scale[1];
                    if !(0.0..dh).contains(&ly) {
                        continue;
                    }
                    let ty = if same_v { sy + ly } else { sy + ly * scale_v };
                    if ty < 0.0 || ty >= img_h_f {
                        continue;
                    }
                    let py = (ty.floor() as i64).clamp(sy_min, sy_max) as usize;
                    rows.push((y, py * src_row_bytes));
                }

                let dst_raw = SendMutPixels {
                    ptr: self.pixels.as_mut_ptr(),
                    len: self.pixels.len(),
                };
                let process_rows = |start: usize, end: usize| {
                    for &(y, srow) in &rows[start..end] {
                        let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                        // SAFETY: distinct `y` per row.
                        let dst_row = unsafe { dst_raw.row_slice_mut(drow_start, count * 4) };
                        for (d, &(src_xb, adj_xb, ds_scale, two_dist)) in
                            dst_row.chunks_exact_mut(4).zip(cols.iter())
                        {
                            let base_a = src_rgba[srow + src_xb + 3];
                            let adj_a = if ds_scale != 0.0 {
                                src_rgba[srow + adj_xb + 3]
                            } else {
                                0
                            };
                            if base_a == 0 && adj_a == 0 {
                                if !blend_enabled {
                                    d.copy_from_slice(&[0, 0, 0, 0]);
                                }
                                continue;
                            }
                            let ds = (f32::from(adj_a) * (1.0 / 255.0)) * ds_scale;
                            let c2a_u8 = if ba_u8 == 255 {
                                base_a
                            } else if base_a == 255 {
                                ba_u8
                            } else {
                                div255(u32::from(base_a) * ba)
                            };
                            let c2a = f32::from(c2a_u8) * (1.0 / 255.0);
                            let out_a = ((ds - two_dist).max(0.0) + c2a).clamp(0.0, 1.0);
                            let out_a_u8 = (out_a * 255.0).round() as u8;
                            if blend_enabled && out_a_u8 == 0 {
                                continue;
                            }
                            let shade = ds * (0.08 - two_dist);
                            let sh_term = shade * (1.0 - c2a);
                            let (c2r, c2g, c2b) = if c2a_u8 == 0 {
                                (0u8, 0u8, 0u8)
                            } else if untinted_rgb {
                                (
                                    src_rgba[srow + src_xb],
                                    src_rgba[srow + src_xb + 1],
                                    src_rgba[srow + src_xb + 2],
                                )
                            } else {
                                (
                                    div255(u32::from(src_rgba[srow + src_xb]) * br),
                                    div255(u32::from(src_rgba[srow + src_xb + 1]) * bg),
                                    div255(u32::from(src_rgba[srow + src_xb + 2]) * bb),
                                )
                            };
                            let c2_k = c2a * (1.0 / 255.0);
                            let r = ((sh_term + f32::from(c2r) * c2_k).clamp(0.0, 1.0) * 255.0)
                                .round() as u8;
                            let g = ((sh_term + f32::from(c2g) * c2_k).clamp(0.0, 1.0) * 255.0)
                                .round() as u8;
                            let b = ((sh_term + f32::from(c2b) * c2_k).clamp(0.0, 1.0) * 255.0)
                                .round() as u8;
                            let rgba = [r, g, b, out_a_u8];
                            if !blend_enabled {
                                d.copy_from_slice(&rgba);
                            } else if add_blend {
                                let a32 = u32::from(out_a_u8);
                                d[0] = d[0].saturating_add(div255(u32::from(r) * a32));
                                d[1] = d[1].saturating_add(div255(u32::from(g) * a32));
                                d[2] = d[2].saturating_add(div255(u32::from(b) * a32));
                                d[3] = d[3].saturating_add(div255(a32 * a32));
                            } else if out_a_u8 == 255 {
                                d.copy_from_slice(&rgba);
                            } else {
                                let a64 = u64::from(out_a_u8);
                                blend_over_swar(d, rgba_to_lanes(rgba) * a64, 255 - a64);
                            }
                        }
                    }
                };
                if area_px >= 32_768 && rows.len() >= 24 {
                    parallel_pool::parallel_for(rows.len(), 24, &process_rows);
                } else {
                    process_rows(0, rows.len());
                }
                crate::profile::record(t_sh, "gfx.blit_shaded.FakeDepth_fast", area_px);
                true
            }
            PreparedShader::Prophecy {
                s1,
                s2,
                time,
                opacity,
                col,
            } if !self.raster.linear => {
                let op_val = *opacity;
                if blend_enabled && (op_val <= 0.0 || ba_u8 == 0) {
                    crate::profile::record(t_sh, "gfx.blit_shaded.Prophecy_fast", area_px);
                    return true;
                }
                let t_val = *time;
                let pulse = (0.4 * (1.0 + (t_val * 0.1).sin())) as f32;
                let col_f = *col;
                let col_255 = [
                    col_f[0] * (1.0 / 255.0),
                    col_f[1] * (1.0 / 255.0),
                    col_f[2] * (1.0 / 255.0),
                ];
                let col_pulse_255 = [col_255[0] * pulse, col_255[1] * pulse, col_255[2] * pulse];
                let s1_view = s1.as_ref().map(|t| t.as_view());
                let s2_view = s2.as_ref().map(|t| t.as_view());
                let s1_w = s1_view.map_or(1, |v| v.width);
                let s1_h = s1_view.map_or(1, |v| v.height);
                let s2_w = s2_view.map_or(1, |v| v.width);
                let s2_h = s2_view.map_or(1, |v| v.height);
                let s1_wf = s1_w as f64;
                let s1_hf = s1_h as f64;
                let s2_wf = s2_w as f64;
                let s2_hf = s2_h as f64;
                let src_row_bytes = src_stride * 4;
                let a_scale = op_val * (f32::from(ba_u8) / 255.0);

                // Precompute per-column byte offsets: (src_x_b, s1_x_b, s2_x_b)
                let mut cols: Vec<(usize, usize, usize)> = Vec::with_capacity(count);
                for i in 0..count {
                    let x = x_start + i as i32;
                    let sx_f = tx_from_lx(lx_at(x));
                    let px = (sx_f.floor() as i64).clamp(sx_min, sx_max) as usize;
                    let wx = itx + (f64::from(x) + 0.5) * ia;
                    let u = (wx * 0.5 + t_val).rem_euclid(256.0) * (1.0 / 256.0);
                    let x1 = ((u * s1_wf) as usize).min(s1_w - 1) * 4;
                    let x2 = ((u * s2_wf) as usize).min(s2_w - 1) * 4;
                    cols.push((px * 4, x1, x2));
                }

                // Precompute per-row byte offsets: (y, src_row, s1_row, s2_row)
                let mut rows: Vec<(i32, usize, usize, usize)> =
                    Vec::with_capacity((ys.end - ys.start) as usize);
                for y in ys {
                    let Some(py) = row_py(y) else {
                        continue;
                    };
                    let wy = ity + (f64::from(y) + 0.5) * id;
                    let v = (wy * 0.5 + t_val).rem_euclid(256.0) * (1.0 / 256.0);
                    let y1 = ((v * s1_hf) as usize).min(s1_h - 1) * s1_w * 4;
                    let y2 = ((v * s2_hf) as usize).min(s2_h - 1) * s2_w * 4;
                    rows.push((y, py * src_row_bytes, y1, y2));
                }

                let s1_rgba = s1_view.map(|v| v.rgba);
                let s2_rgba = s2_view.map(|v| v.rgba);
                let dst_raw = SendMutPixels {
                    ptr: self.pixels.as_mut_ptr(),
                    len: self.pixels.len(),
                };
                let process_rows = |start: usize, end: usize| {
                    for &(y, srow, r1, r2) in &rows[start..end] {
                        let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                        // SAFETY: distinct `y` per row.
                        let dst_row = unsafe { dst_raw.row_slice_mut(drow_start, count * 4) };
                        for (d, &(src_xb, x1, x2)) in dst_row.chunks_exact_mut(4).zip(cols.iter()) {
                            let sa = src_rgba[srow + src_xb + 3];
                            if sa == 0 {
                                if !blend_enabled {
                                    d.copy_from_slice(&[0, 0, 0, 0]);
                                }
                                continue;
                            }
                            let out_a_u8 =
                                ((f32::from(sa) * a_scale).clamp(0.0, 255.0)).round() as u8;
                            if blend_enabled && out_a_u8 == 0 {
                                continue;
                            }
                            let (mut r_f, mut g_f, mut b_f) = if let Some(t1) = s1_rgba {
                                let o1 = r1 + x1;
                                (
                                    f32::from(t1[o1]) * col_255[0],
                                    f32::from(t1[o1 + 1]) * col_255[1],
                                    f32::from(t1[o1 + 2]) * col_255[2],
                                )
                            } else {
                                (col_f[0], col_f[1], col_f[2])
                            };
                            if let Some(t2) = s2_rgba {
                                let o2 = r2 + x2;
                                r_f += f32::from(t2[o2]) * col_pulse_255[0];
                                g_f += f32::from(t2[o2 + 1]) * col_pulse_255[1];
                                b_f += f32::from(t2[o2 + 2]) * col_pulse_255[2];
                            }
                            let r = (r_f.clamp(0.0, 1.0) * 255.0).round() as u8;
                            let g = (g_f.clamp(0.0, 1.0) * 255.0).round() as u8;
                            let b = (b_f.clamp(0.0, 1.0) * 255.0).round() as u8;
                            let rgba = [r, g, b, out_a_u8];
                            if !blend_enabled {
                                d.copy_from_slice(&rgba);
                            } else if add_blend {
                                let a32 = u32::from(out_a_u8);
                                d[0] = d[0].saturating_add(div255(u32::from(r) * a32));
                                d[1] = d[1].saturating_add(div255(u32::from(g) * a32));
                                d[2] = d[2].saturating_add(div255(u32::from(b) * a32));
                                d[3] = d[3].saturating_add(div255(a32 * a32));
                            } else if out_a_u8 == 255 {
                                d.copy_from_slice(&rgba);
                            } else {
                                let a64 = u64::from(out_a_u8);
                                blend_over_swar(d, rgba_to_lanes(rgba) * a64, 255 - a64);
                            }
                        }
                    }
                };
                if area_px >= 32_768 && rows.len() >= 24 {
                    parallel_pool::parallel_for(rows.len(), 24, &process_rows);
                } else {
                    process_rows(0, rows.len());
                }
                crate::profile::record(t_sh, "gfx.blit_shaded.Prophecy_fast", area_px);
                true
            }
            PreparedShader::FountainEffect {
                time,
                fall,
                pos_offset,
                res,
                uvs,
                alt,
            } if !self.raster.linear && uvs[2] != 0.0 && uvs[3] != 0.0 => {
                let img_w = image.width;
                let img_h = image.height;
                let img_w_f = img_w as f64;
                let img_h_f = img_h as f64;
                let inv_img_w = 1.0 / img_w_f;
                let inv_img_h = 1.0 / img_h_f;
                let tr = f32::from(blend[0]) / 255.0;
                let tg = f32::from(blend[1]) / 255.0;
                let tb = f32::from(blend[2]) / 255.0;
                let tr2 = tr * tr;
                let tg2 = tg * tg;
                let tb2 = tb * tb;
                let uvs_val = *uvs;
                let pos_off = *pos_offset;
                let res_val = *res;
                let time_val = *time;
                let fall_val = *fall;
                let is_alt = *alt;
                let src_row_bytes = src_stride * 4;

                // Separable X precomputation: (u, x1_byte, x2_byte, kr, kg, kb)
                let mut cols: Vec<(f64, usize, usize, f32, f32, f32)> = Vec::with_capacity(count);
                for i in 0..count {
                    let sx_f = tx_from_lx(lx_at(x_start + i as i32));
                    let atlas_u = sx_f * inv_img_w;
                    let u = (atlas_u - uvs_val[0]) / uvs_val[2];
                    let (u1, u2) = if is_alt {
                        (
                            ((pos_off[0] + time_val * 0.008 + u) * res_val[0]).rem_euclid(1.0),
                            ((pos_off[0] - time_val * 0.009 + u) * res_val[0]).rem_euclid(1.0),
                        )
                    } else {
                        (
                            (pos_off[0] + time_val * 0.008 + u).rem_euclid(1.0),
                            (pos_off[0] - time_val * 0.009 + u).rem_euclid(1.0),
                        )
                    };
                    let su1 = (u1 * uvs_val[2] + uvs_val[0]).clamp(0.0, 1.0 - 1e-7);
                    let su2 = (u2 * uvs_val[2] + uvs_val[0]).clamp(0.0, 1.0 - 1e-7);
                    let x1 = ((su1 * img_w_f) as usize).min(img_w - 1) * 4;
                    let x2 = ((su2 * img_w_f) as usize).min(img_w - 1) * 4;
                    let falloff = (1.0 - (u - 0.5).abs() * 0.75) as f32;
                    cols.push((u, x1, x2, tr2 * falloff, tg2 * falloff, tb2 * falloff));
                }

                // Separable Y precomputation: (y, row1_byte, row2_byte, u_lo, u_hi)
                let mut rows: Vec<(i32, usize, usize, f64, f64)> =
                    Vec::with_capacity((ys.end - ys.start) as usize);
                for y in ys {
                    let ly = (rel_ty + (f64::from(y) + 0.5) * id) / style.scale[1];
                    if !(0.0..dh).contains(&ly) {
                        continue;
                    }
                    let ty = if same_v { sy + ly } else { sy + ly * scale_v };
                    if ty < 0.0 || ty >= img_h_f {
                        continue;
                    }
                    let atlas_v = ty * inv_img_h;
                    let v = (atlas_v - uvs_val[1]) / uvs_val[3];
                    let (v1, v2) = if is_alt {
                        (
                            ((pos_off[1] + (time_val + fall_val) * 0.005 + v) * res_val[1])
                                .rem_euclid(1.0),
                            ((pos_off[1] + (time_val + fall_val) * 0.007 + v) * res_val[1])
                                .rem_euclid(1.0),
                        )
                    } else {
                        (
                            (pos_off[1] + time_val * 0.005 + v).rem_euclid(1.0),
                            (pos_off[1] + time_val * 0.007 + v).rem_euclid(1.0),
                        )
                    };
                    let sv1 = (v1 * uvs_val[3] + uvs_val[1]).clamp(0.0, 1.0 - 1e-7);
                    let sv2 = (v2 * uvs_val[3] + uvs_val[1]).clamp(0.0, 1.0 - 1e-7);
                    let r1 = ((sv1 * img_h_f) as usize).min(img_h - 1) * src_row_bytes;
                    let r2 = ((sv2 * img_h_f) as usize).min(img_h - 1) * src_row_bytes;
                    let wave = (time_val + v * 6.0).sin() * 0.005 + 0.005;
                    rows.push((y, r1, r2, wave, 1.0 - wave));
                }

                let dst_raw = SendMutPixels {
                    ptr: self.pixels.as_mut_ptr(),
                    len: self.pixels.len(),
                };
                let cols_ref = cols.as_slice();
                let rows_ref = rows.as_slice();
                let row_bytes = count * 4;
                let process_rows = |r_start: usize, r_end: usize| {
                    for &(y, r1, r2, u_lo, u_hi) in &rows_ref[r_start..r_end] {
                        let srow1 = &src_rgba[r1..r1 + src_row_bytes];
                        let srow2 = &src_rgba[r2..r2 + src_row_bytes];
                        let d_off = ((y as usize) * dst_stride + dx0) * 4;
                        // SAFETY: Every row entry has a strictly distinct `y`.
                        let dst_row = unsafe { dst_raw.row_slice_mut(d_off, row_bytes) };
                        if !blend_enabled {
                            for (d, &(u, x1, x2, kr, kg, kb)) in
                                dst_row.chunks_exact_mut(4).zip(cols_ref.iter())
                            {
                                let r = (f32::from(u16::from(srow1[x1]) + u16::from(srow2[x2]))
                                    * kr)
                                    .clamp(0.0, 255.0)
                                    .round() as u8;
                                let g =
                                    (f32::from(u16::from(srow1[x1 + 1]) + u16::from(srow2[x2 + 1]))
                                        * kg)
                                        .clamp(0.0, 255.0)
                                        .round() as u8;
                                let b =
                                    (f32::from(u16::from(srow1[x1 + 2]) + u16::from(srow2[x2 + 2]))
                                        * kb)
                                        .clamp(0.0, 255.0)
                                        .round() as u8;
                                let a = if u > u_lo && u < u_hi { 255 } else { 0 };
                                d[0] = r;
                                d[1] = g;
                                d[2] = b;
                                d[3] = a;
                            }
                        } else if add_blend {
                            for (d, &(u, x1, x2, kr, kg, kb)) in
                                dst_row.chunks_exact_mut(4).zip(cols_ref.iter())
                            {
                                if u > u_lo && u < u_hi {
                                    let r = (f32::from(u16::from(srow1[x1]) + u16::from(srow2[x2]))
                                        * kr)
                                        .clamp(0.0, 255.0)
                                        .round() as u8;
                                    let g = (f32::from(
                                        u16::from(srow1[x1 + 1]) + u16::from(srow2[x2 + 1]),
                                    ) * kg)
                                        .clamp(0.0, 255.0)
                                        .round() as u8;
                                    let b = (f32::from(
                                        u16::from(srow1[x1 + 2]) + u16::from(srow2[x2 + 2]),
                                    ) * kb)
                                        .clamp(0.0, 255.0)
                                        .round() as u8;
                                    d[0] = d[0].saturating_add(r);
                                    d[1] = d[1].saturating_add(g);
                                    d[2] = d[2].saturating_add(b);
                                    d[3] = 255;
                                }
                            }
                        } else {
                            for (d, &(u, x1, x2, kr, kg, kb)) in
                                dst_row.chunks_exact_mut(4).zip(cols_ref.iter())
                            {
                                if u > u_lo && u < u_hi {
                                    let r = (f32::from(u16::from(srow1[x1]) + u16::from(srow2[x2]))
                                        * kr)
                                        .clamp(0.0, 255.0)
                                        .round() as u8;
                                    let g = (f32::from(
                                        u16::from(srow1[x1 + 1]) + u16::from(srow2[x2 + 1]),
                                    ) * kg)
                                        .clamp(0.0, 255.0)
                                        .round() as u8;
                                    let b = (f32::from(
                                        u16::from(srow1[x1 + 2]) + u16::from(srow2[x2 + 2]),
                                    ) * kb)
                                        .clamp(0.0, 255.0)
                                        .round() as u8;
                                    d[0] = r;
                                    d[1] = g;
                                    d[2] = b;
                                    d[3] = 255;
                                }
                            }
                        }
                    }
                };
                if area_px >= 32_768 && rows_ref.len() >= 24 {
                    parallel_pool::parallel_for(rows_ref.len(), 24, &process_rows);
                } else {
                    process_rows(0, rows_ref.len());
                }
                crate::profile::record(t_sh, "gfx.blit_shaded.FountainEffect_fast", area_px);
                true
            }
            PreparedShader::Outline { col, step } if !self.raster.linear => {
                let img_w = image.width;
                let img_h = image.height;
                let img_w_f = img_w as f64;
                let img_h_f = img_h as f64;
                let inv_img_w = 1.0 / img_w_f;
                let inv_img_h = 1.0 / img_h_f;
                let src_row_bytes = src_stride * 4;
                let [br, bg, bb] = [
                    u32::from(blend[0]),
                    u32::from(blend[1]),
                    u32::from(blend[2]),
                ];
                let untinted_rgb = blend[0] == 255 && blend[1] == 255 && blend[2] == 255;
                let out_col = *col;
                let [step_u, step_v] = *step;
                let sx_min_u = sx_min as usize;
                let sx_max_u = sx_max as usize;
                let sy_min_u = sy_min as usize;
                let sy_max_u = sy_max as usize;

                let mut cols: Vec<(usize, usize, usize)> = Vec::with_capacity(count);
                for i in 0..count {
                    let sx_f = tx_from_lx(lx_at(x_start + i as i32));
                    let cx = (sx_f as usize).clamp(sx_min_u, sx_max_u) * 4;
                    let au = sx_f * inv_img_w;
                    let xp = (((au + step_u).clamp(0.0, 1.0 - 1e-7) * img_w_f) as usize)
                        .min(img_w - 1)
                        * 4;
                    let xm = (((au - step_u).clamp(0.0, 1.0 - 1e-7) * img_w_f) as usize)
                        .min(img_w - 1)
                        * 4;
                    cols.push((cx, xp, xm));
                }

                let mut rows: Vec<(i32, usize, usize, usize)> =
                    Vec::with_capacity((ys.end - ys.start) as usize);
                for y in ys {
                    let ly = (rel_ty + (f64::from(y) + 0.5) * id) / style.scale[1];
                    if !(0.0..dh).contains(&ly) {
                        continue;
                    }
                    let ty = if same_v { sy + ly } else { sy + ly * scale_v };
                    if ty < 0.0 || ty >= img_h_f {
                        continue;
                    }
                    let cy = (ty as usize).clamp(sy_min_u, sy_max_u) * src_row_bytes;
                    let av = ty * inv_img_h;
                    let yp = (((av + step_v).clamp(0.0, 1.0 - 1e-7) * img_h_f) as usize)
                        .min(img_h - 1)
                        * src_row_bytes;
                    let ym = (((av - step_v).clamp(0.0, 1.0 - 1e-7) * img_h_f) as usize)
                        .min(img_h - 1)
                        * src_row_bytes;
                    rows.push((y, cy, yp, ym));
                }

                let dst_raw = SendMutPixels {
                    ptr: self.pixels.as_mut_ptr(),
                    len: self.pixels.len(),
                };
                let cols_ref = cols.as_slice();
                let rows_ref = rows.as_slice();
                let row_bytes = count * 4;
                let process_rows = |r_start: usize, r_end: usize| {
                    for &(y, r0, rp, rm) in &rows_ref[r_start..r_end] {
                        let d_off = ((y as usize) * dst_stride + dx0) * 4;
                        // SAFETY: Every row entry has a strictly distinct `y`.
                        let dst_row = unsafe { dst_raw.row_slice_mut(d_off, row_bytes) };
                        for (d, &(cx, xp, xm)) in dst_row.chunks_exact_mut(4).zip(cols_ref.iter()) {
                            let bo = r0 + cx;
                            let sa = src_rgba[bo + 3];
                            let oa = if ba_u8 == 255 {
                                sa
                            } else {
                                div255(u32::from(sa) * ba)
                            };
                            let rgba = if oa != 0 {
                                let (r, g, b) = if untinted_rgb {
                                    (src_rgba[bo], src_rgba[bo + 1], src_rgba[bo + 2])
                                } else {
                                    (
                                        div255(u32::from(src_rgba[bo]) * br),
                                        div255(u32::from(src_rgba[bo + 1]) * bg),
                                        div255(u32::from(src_rgba[bo + 2]) * bb),
                                    )
                                };
                                [r, g, b, oa]
                            } else {
                                let mut max_a = src_rgba[r0 + xp + 3]
                                    .max(src_rgba[r0 + xm + 3])
                                    .max(src_rgba[rp + cx + 3])
                                    .max(src_rgba[rm + cx + 3]);
                                if max_a != 255 {
                                    max_a = max_a
                                        .max(src_rgba[rp + xp + 3])
                                        .max(src_rgba[rm + xp + 3])
                                        .max(src_rgba[rp + xm + 3])
                                        .max(src_rgba[rm + xm + 3]);
                                }
                                if max_a == 0 {
                                    if !blend_enabled {
                                        d.copy_from_slice(&[0, 0, 0, 0]);
                                    }
                                    continue;
                                }
                                [out_col[0], out_col[1], out_col[2], max_a]
                            };
                            if !blend_enabled {
                                d.copy_from_slice(&rgba);
                            } else if add_blend {
                                let a32 = u32::from(rgba[3]);
                                d[0] = d[0].saturating_add(div255(u32::from(rgba[0]) * a32));
                                d[1] = d[1].saturating_add(div255(u32::from(rgba[1]) * a32));
                                d[2] = d[2].saturating_add(div255(u32::from(rgba[2]) * a32));
                                d[3] = d[3].saturating_add(div255(u32::from(rgba[3]) * a32));
                            } else if rgba[3] == 255 {
                                d.copy_from_slice(&rgba);
                            } else {
                                let a64 = u64::from(rgba[3]);
                                blend_over_swar(d, rgba_to_lanes(rgba) * a64, 255 - a64);
                            }
                        }
                    }
                };
                if area_px >= 32_768 && rows_ref.len() >= 24 {
                    parallel_pool::parallel_for(rows_ref.len(), 24, &process_rows);
                } else {
                    process_rows(0, rows_ref.len());
                }
                crate::profile::record(t_sh, "gfx.blit_shaded.Outline_fast", area_px);
                true
            }

            _ => false,
        }
    }
}
