use super::super::*;
use super::ShadedBlitCtx;

impl Canvas {
    #[allow(unused_variables)]
    pub(super) fn blit_shaded_fast_lut_tower(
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
            PreparedShader::Lut {
                strength,
                tex,
                region,
            } if !add_blend => {
                let lut_v = tex.as_view();
                if lut_v.width == 512 && lut_v.height == 512 && *region == [0.0, 0.0, 512.0, 512.0]
                {
                    const ALPHA_MASK: u64 = 0xFF00_0000_FF00_0000;
                    let s256 = (strength.clamp(0.0, 1.0) * 256.0).round() as u32;
                    let inv_s256 = 256 - s256;
                    let full_strength = s256 >= 256;
                    let zero_strength = s256 == 0;
                    let untinted = blend == [255, 255, 255, 255];
                    let br = u32::from(blend[0]);
                    let bg = u32::from(blend[1]);
                    let bb = u32::from(blend[2]);
                    let lut_rgba = lut_v.rgba;

                    // Persistent cross-frame 8192-entry RGB LUT cache + 2-pixel pair & duplicate-row
                    // fast paths: 100% bit-exact to full trilinear LUT sampling.
                    LUT512_CACHE.with(|cell| {
                        let mut cache = cell.borrow_mut();
                        if !zero_strength {
                            cache.prepare(lut_rgba, s256);
                        }
                        let Lut512Cache {
                            keys: cache_key,
                            vals: cache_val,
                            ..
                        } = &mut *cache;
                        let mut prev_key = u32::MAX;
                        let mut prev_val = 0u32;

                        if is_1to1_h && untinted {
                            let sx0 = (px_start_fp >> 16) as usize;
                            let row_bytes = count * 4;
                            let mut prev_opaque_row: Option<(usize, usize)> = None;
                            for y in ys {
                                let Some(py) = row_py(y) else {
                                    continue;
                                };
                                let s_start = (py * src_stride + sx0) * 4;
                                let d_start = (y as usize * dst_stride + dx0) * 4;
                                if zero_strength {
                                    let src_row = &src_rgba[s_start..s_start + row_bytes];
                                    let dst_row = &mut self.pixels[d_start..d_start + row_bytes];
                                    if !blend_enabled {
                                        dst_row.copy_from_slice(src_row);
                                    } else {
                                        let mut sc = src_row.chunks_exact(16);
                                        let mut dc = dst_row.chunks_exact_mut(16);
                                        for (s16, d16) in (&mut sc).zip(&mut dc) {
                                            let lo =
                                                u64::from_le_bytes(s16[0..8].try_into().unwrap());
                                            let hi =
                                                u64::from_le_bytes(s16[8..16].try_into().unwrap());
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
                                                let s3 = s[3];
                                                if s3 == 255 {
                                                    d16[off..off + 4].copy_from_slice(s);
                                                } else if s3 > 0 {
                                                    let a64 = u64::from(s3);
                                                    let sp =
                                                        rgba_to_lanes([s[0], s[1], s[2], s3]) * a64;
                                                    blend_over_swar(
                                                        &mut d16[off..off + 4],
                                                        sp,
                                                        255 - a64,
                                                    );
                                                }
                                            }
                                        }
                                        for (s, d) in sc
                                            .remainder()
                                            .chunks_exact(4)
                                            .zip(dc.into_remainder().chunks_exact_mut(4))
                                        {
                                            let s3 = s[3];
                                            if s3 == 255 {
                                                d.copy_from_slice(s);
                                            } else if s3 > 0 {
                                                let a64 = u64::from(s3);
                                                let sp =
                                                    rgba_to_lanes([s[0], s[1], s[2], s3]) * a64;
                                                blend_over_swar(d, sp, 255 - a64);
                                            }
                                        }
                                    }
                                    continue;
                                }
                                if let Some((ps, pd)) = prev_opaque_row {
                                    if s_start == ps
                                        || src_rgba[s_start..s_start + row_bytes]
                                            == src_rgba[ps..ps + row_bytes]
                                    {
                                        self.pixels.copy_within(pd..pd + row_bytes, d_start);
                                        continue;
                                    }
                                }
                                let src_row = &src_rgba[s_start..s_start + row_bytes];
                                let dst_row = &mut self.pixels[d_start..d_start + row_bytes];
                                let mut alpha_and = ALPHA_MASK;
                                let mut s_pairs = src_row.chunks_exact(8);
                                let mut d_pairs = dst_row.chunks_exact_mut(8);
                                for (s8, d8) in (&mut s_pairs).zip(&mut d_pairs) {
                                    let pair = u64::from_le_bytes(s8.try_into().unwrap());
                                    alpha_and &= pair;
                                    let p0 = pair as u32;
                                    let p1 = (pair >> 32) as u32;
                                    if p0 == p1 {
                                        let a = (p0 >> 24) as u8;
                                        if blend_enabled && a == 0 {
                                            continue;
                                        }
                                        let out_rgb = lookup_lut_u32(
                                            p0 & 0x00FF_FFFF,
                                            lut_rgba,
                                            s256,
                                            inv_s256,
                                            full_strength,
                                            cache_key,
                                            cache_val,
                                            &mut prev_key,
                                            &mut prev_val,
                                        );
                                        if !blend_enabled || a == 255 {
                                            let out32 = (out_rgb | (u32::from(a) << 24)) as u64;
                                            d8.copy_from_slice(
                                                &(out32 | (out32 << 32)).to_le_bytes(),
                                            );
                                        } else {
                                            let a64 = u64::from(a);
                                            let sp = rgba_to_lanes([
                                                out_rgb as u8,
                                                (out_rgb >> 8) as u8,
                                                (out_rgb >> 16) as u8,
                                                a,
                                            ]) * a64;
                                            let inv = 255 - a64;
                                            blend_over_swar(&mut d8[0..4], sp, inv);
                                            blend_over_swar(&mut d8[4..8], sp, inv);
                                        }
                                    } else if !blend_enabled || (pair & ALPHA_MASK) == ALPHA_MASK {
                                        let o0 = lookup_lut_u32(
                                            p0 & 0x00FF_FFFF,
                                            lut_rgba,
                                            s256,
                                            inv_s256,
                                            full_strength,
                                            cache_key,
                                            cache_val,
                                            &mut prev_key,
                                            &mut prev_val,
                                        ) | (p0 & 0xFF00_0000);
                                        let o1 = lookup_lut_u32(
                                            p1 & 0x00FF_FFFF,
                                            lut_rgba,
                                            s256,
                                            inv_s256,
                                            full_strength,
                                            cache_key,
                                            cache_val,
                                            &mut prev_key,
                                            &mut prev_val,
                                        ) | (p1 & 0xFF00_0000);
                                        d8.copy_from_slice(
                                            &((o0 as u64) | ((o1 as u64) << 32)).to_le_bytes(),
                                        );
                                    } else {
                                        let a0 = (p0 >> 24) as u8;
                                        if a0 != 0 {
                                            let o0 = lookup_lut_u32(
                                                p0 & 0x00FF_FFFF,
                                                lut_rgba,
                                                s256,
                                                inv_s256,
                                                full_strength,
                                                cache_key,
                                                cache_val,
                                                &mut prev_key,
                                                &mut prev_val,
                                            );
                                            if a0 == 255 {
                                                d8[0..4].copy_from_slice(
                                                    &(o0 | 0xFF00_0000).to_le_bytes(),
                                                );
                                            } else {
                                                let a64 = u64::from(a0);
                                                let sp = rgba_to_lanes([
                                                    o0 as u8,
                                                    (o0 >> 8) as u8,
                                                    (o0 >> 16) as u8,
                                                    a0,
                                                ]) * a64;
                                                blend_over_swar(&mut d8[0..4], sp, 255 - a64);
                                            }
                                        }
                                        let a1 = (p1 >> 24) as u8;
                                        if a1 != 0 {
                                            let o1 = lookup_lut_u32(
                                                p1 & 0x00FF_FFFF,
                                                lut_rgba,
                                                s256,
                                                inv_s256,
                                                full_strength,
                                                cache_key,
                                                cache_val,
                                                &mut prev_key,
                                                &mut prev_val,
                                            );
                                            if a1 == 255 {
                                                d8[4..8].copy_from_slice(
                                                    &(o1 | 0xFF00_0000).to_le_bytes(),
                                                );
                                            } else {
                                                let a64 = u64::from(a1);
                                                let sp = rgba_to_lanes([
                                                    o1 as u8,
                                                    (o1 >> 8) as u8,
                                                    (o1 >> 16) as u8,
                                                    a1,
                                                ]) * a64;
                                                blend_over_swar(&mut d8[4..8], sp, 255 - a64);
                                            }
                                        }
                                    }
                                }
                                let s_rem = s_pairs.remainder();
                                let d_rem = d_pairs.into_remainder();
                                if s_rem.len() == 4 {
                                    let p = u32::from_le_bytes(s_rem.try_into().unwrap());
                                    let a = (p >> 24) as u8;
                                    if a != 255 {
                                        alpha_and = 0;
                                    }
                                    if !(blend_enabled && a == 0) {
                                        let o = lookup_lut_u32(
                                            p & 0x00FF_FFFF,
                                            lut_rgba,
                                            s256,
                                            inv_s256,
                                            full_strength,
                                            cache_key,
                                            cache_val,
                                            &mut prev_key,
                                            &mut prev_val,
                                        );
                                        if !blend_enabled || a == 255 {
                                            d_rem.copy_from_slice(
                                                &(o | (u32::from(a) << 24)).to_le_bytes(),
                                            );
                                        } else {
                                            let a64 = u64::from(a);
                                            let sp = rgba_to_lanes([
                                                o as u8,
                                                (o >> 8) as u8,
                                                (o >> 16) as u8,
                                                a,
                                            ]) * a64;
                                            blend_over_swar(d_rem, sp, 255 - a64);
                                        }
                                    }
                                }
                                prev_opaque_row = if !blend_enabled || alpha_and == ALPHA_MASK {
                                    Some((s_start, d_start))
                                } else {
                                    None
                                };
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
                                    let s = &src_row[px..px + 4];
                                    let s3 = s[3];
                                    if blend_enabled && s3 == 0 {
                                        continue;
                                    }
                                    let [r, g, b] = if zero_strength {
                                        [s[0], s[1], s[2]]
                                    } else {
                                        let key = u32::from(s[0])
                                            | (u32::from(s[1]) << 8)
                                            | (u32::from(s[2]) << 16);
                                        let o = lookup_lut_u32(
                                            key,
                                            lut_rgba,
                                            s256,
                                            inv_s256,
                                            full_strength,
                                            cache_key,
                                            cache_val,
                                            &mut prev_key,
                                            &mut prev_val,
                                        );
                                        [o as u8, (o >> 8) as u8, (o >> 16) as u8]
                                    };
                                    let (or, og, ob, oa) = if untinted {
                                        (r, g, b, s3)
                                    } else {
                                        (
                                            div255(u32::from(r) * br),
                                            div255(u32::from(g) * bg),
                                            div255(u32::from(b) * bb),
                                            div255(u32::from(s3) * ba),
                                        )
                                    };
                                    if !blend_enabled || oa == 255 {
                                        d[0] = or;
                                        d[1] = og;
                                        d[2] = ob;
                                        d[3] = oa;
                                    } else if oa > 0 {
                                        let a64 = u64::from(oa);
                                        let sp = rgba_to_lanes([or, og, ob, oa]) * a64;
                                        blend_over_swar(d, sp, 255 - a64);
                                    }
                                }
                            }
                        }
                    });
                    crate::profile::record(t_sh, "gfx.blit_shaded.Lut512_fast", area_px);
                    return true;
                }
                false
            }
            PreparedShader::Tower {
                rotation,
                height,
                scale,
                texel_x,
                face,
                blend_col,
            } if !add_blend && !self.raster.linear && image.width > 0 && image.height > 0 => {
                #[derive(Clone, Copy)]
                struct TowerCol {
                    cu_off: u32,
                    k_rgb: [u16; 3],
                    add_rgb: [u16; 3],
                    edge_idx: u16,
                }
                const NO_EDGE: u16 = u16::MAX;
                let img_w_f = image.width as f64;
                let img_h_f = image.height as f64;
                let inv_img_w = 1.0 / img_w_f;
                let inv_img_h = 1.0 / img_h_f;
                let max_x = image.width - 1;
                let max_y = image.height - 1;
                let u_to_off = |u: f64| -> usize {
                    ((u.rem_euclid(1.0) * img_w_f).floor() as i64).clamp(0, max_x as i64) as usize
                        * 4
                };
                let tint_r = f32::from(blend[0]) / 255.0;
                let tint_g = f32::from(blend[1]) / 255.0;
                let tint_b = f32::from(blend[2]) / 255.0;
                let mut cols = Vec::with_capacity(count);
                let mut edges: Vec<[usize; 6]> = Vec::new();
                let mut zero_rgbs: Vec<[u8; 3]> = if !blend_enabled {
                    Vec::with_capacity(count)
                } else {
                    Vec::new()
                };
                for i in 0..count {
                    let sample_x = tx_from_lx(lx_at(x_start + i as i32));
                    let uu = ((sample_x * inv_img_w * 2.0 - 1.0) * *scale).clamp(-1.0, 1.0);
                    let cosine = (-uu).acos() / std::f64::consts::PI;
                    let cu = (cosine * 0.5 - 0.5 + *rotation).rem_euclid(1.0);
                    let cu_off = u_to_off(cu) as u32;
                    let edge_idx = if uu.abs() >= 0.985 && edges.len() < u16::MAX as usize {
                        let uoff = if uu > 0.0 { 0.0 } else { -0.5 };
                        let tx = if uu > 0.0 {
                            -1.0 / *texel_x
                        } else {
                            1.0 / *texel_x
                        };
                        let idx = edges.len() as u16;
                        edges.push([
                            u_to_off(*rotation + uoff + tx * 2.0),
                            u_to_off(*rotation + uoff),
                            u_to_off(*rotation + uoff + tx * 1.0),
                            u_to_off(*rotation + uoff + tx * 2.0),
                            u_to_off(*rotation + uoff + tx * 4.0),
                            u_to_off(*rotation + uoff + tx * 6.0),
                        ]);
                        idx
                    } else {
                        NO_EDGE
                    };
                    let cb = ((uu.abs().powi(3) * 0.5) * 10.0).floor() / 10.0;
                    let cb_f = cb as f32;
                    let bf = if *face < 1 {
                        (cb * 2.0 + (1.0 - cb * 2.0) * uu.abs()) as f32
                    } else {
                        1.0
                    };
                    let add_norm = [
                        blend_col[0] * cb_f * bf,
                        blend_col[1] * cb_f * bf,
                        blend_col[2] * cb_f * bf,
                    ];
                    if !blend_enabled {
                        zero_rgbs.push([
                            (add_norm[0].clamp(0.0, 1.0) * 255.0).round() as u8,
                            (add_norm[1].clamp(0.0, 1.0) * 255.0).round() as u8,
                            (add_norm[2].clamp(0.0, 1.0) * 255.0).round() as u8,
                        ]);
                    }
                    let base_k = ((1.0 - cb_f) * bf * 256.0).max(0.0);
                    cols.push(TowerCol {
                        cu_off,
                        k_rgb: [
                            ((base_k * tint_r).round() as u32).min(u16::MAX as u32) as u16,
                            ((base_k * tint_g).round() as u32).min(u16::MAX as u32) as u16,
                            ((base_k * tint_b).round() as u32).min(u16::MAX as u32) as u16,
                        ],
                        add_rgb: [
                            ((add_norm[0].max(0.0) * 255.0 * 256.0 + 128.0) as u32)
                                .min(u16::MAX as u32) as u16,
                            ((add_norm[1].max(0.0) * 255.0 * 256.0 + 128.0) as u32)
                                .min(u16::MAX as u32) as u16,
                            ((add_norm[2].max(0.0) * 255.0 * 256.0 + 128.0) as u32)
                                .min(u16::MAX as u32) as u16,
                        ],
                        edge_idx,
                    });
                }
                let face_val = *face;

                let row_cv = |y: i32| -> Option<usize> {
                    let ly = (rel_ty + (f64::from(y) + 0.5) * id) / style.scale[1];
                    if !(0.0..dh).contains(&ly) {
                        return None;
                    }
                    let ty = if same_v { sy + ly } else { sy + ly * scale_v };
                    let py_i = ty.floor() as i64;
                    if py_i < sy_min || py_i > sy_max {
                        return None;
                    }
                    let cv = (ty * inv_img_h - *height).rem_euclid(1.0);
                    Some(((cv * img_h_f).floor() as i64).clamp(0, max_y as i64) as usize)
                };

                #[inline(always)]
                fn eval_edge_sample(src_row: &[u8], eo: &[usize; 6], face_val: i32) -> [u8; 4] {
                    let e0 = &src_row[eo[0]..eo[0] + 4];
                    let mut cur = [
                        f32::from(e0[0]) / 255.0,
                        f32::from(e0[1]) / 255.0,
                        f32::from(e0[2]) / 255.0,
                        f32::from(e0[3]) / 255.0,
                    ];
                    for &off in &eo[1..6] {
                        let en = &src_row[off..off + 4];
                        let nxt = [
                            f32::from(en[0]) / 255.0,
                            f32::from(en[1]) / 255.0,
                            f32::from(en[2]) / 255.0,
                            f32::from(en[3]) / 255.0,
                        ];
                        let m = if face_val == 1 { nxt[3] } else { cur[3] };
                        let inv = 1.0 - m;
                        for c in 0..4 {
                            cur[c] = cur[c] * inv + nxt[c] * m;
                        }
                    }
                    [
                        (cur[0].clamp(0.0, 1.0) * 255.0).round() as u8,
                        (cur[1].clamp(0.0, 1.0) * 255.0).round() as u8,
                        (cur[2].clamp(0.0, 1.0) * 255.0).round() as u8,
                        (cur[3].clamp(0.0, 1.0) * 255.0).round() as u8,
                    ]
                }

                // Build contiguous runs of destination rows sharing the same source row.
                let mut runs: Vec<(i32, i32, usize)> =
                    Vec::with_capacity((ys.end - ys.start) as usize);
                for y in ys {
                    let Some(cv_px) = row_cv(y) else {
                        continue;
                    };
                    if let Some(last) = runs.last_mut() {
                        if last.1 == y && last.2 == cv_px {
                            last.1 = y + 1;
                            continue;
                        }
                    }
                    runs.push((y, y + 1, cv_px));
                }

                let first_inner = cols
                    .iter()
                    .position(|c| c.edge_idx == NO_EDGE)
                    .unwrap_or(count);
                let last_inner = cols
                    .iter()
                    .rposition(|c| c.edge_idx == NO_EDGE)
                    .map_or(first_inner, |p| p + 1);
                let split_edges = first_inner <= last_inner
                    && cols[first_inner..last_inner]
                        .iter()
                        .all(|c| c.edge_idx == NO_EDGE);

                let dst_raw = SendMutPixels {
                    ptr: self.pixels.as_mut_ptr(),
                    len: self.pixels.len(),
                };
                let row_bytes = count * 4;
                let src_row_bytes = src_stride * 4;
                let cols_ref = cols.as_slice();
                let edges_ref = edges.as_slice();
                let zero_ref = zero_rgbs.as_slice();
                let runs_ref = runs.as_slice();
                let full_alpha_tint = ba_u8 == 255;

                let process_runs = |r_start: usize, r_end: usize| {
                    for &(y0, y1, cv_px) in &runs_ref[r_start..r_end] {
                        let srow_start = cv_px * src_row_bytes;
                        let src_row = &src_rgba[srow_start..srow_start + src_row_bytes];
                        if blend_enabled && full_alpha_tint && y1 - y0 == 2 && split_edges {
                            let d0_off = ((y0 as usize) * dst_stride + dx0) * 4;
                            let d1_off = (((y0 + 1) as usize) * dst_stride + dx0) * 4;
                            // SAFETY: Every run has strictly disjoint y ranges,
                            // and y0 != y0 + 1 so dst0 and dst1 never alias.
                            let dst0 = unsafe { dst_raw.row_slice_mut(d0_off, row_bytes) };
                            let dst1 = unsafe { dst_raw.row_slice_mut(d1_off, row_bytes) };

                            let inner_cols = &cols_ref[first_inner..last_inner];
                            let d0_in = &mut dst0[first_inner * 4..last_inner * 4];
                            let d1_in = &mut dst1[first_inner * 4..last_inner * 4];
                            for (col, (d0, d1)) in inner_cols
                                .iter()
                                .zip(d0_in.chunks_exact_mut(4).zip(d1_in.chunks_exact_mut(4)))
                            {
                                let off = col.cu_off as usize;
                                let sa = src_row[off + 3];
                                if sa == 0 {
                                    continue;
                                }
                                let r = ((u32::from(src_row[off]) * u32::from(col.k_rgb[0])
                                    + u32::from(col.add_rgb[0]))
                                    >> 8)
                                    .min(255) as u8;
                                let g = ((u32::from(src_row[off + 1]) * u32::from(col.k_rgb[1])
                                    + u32::from(col.add_rgb[1]))
                                    >> 8)
                                    .min(255) as u8;
                                let b = ((u32::from(src_row[off + 2]) * u32::from(col.k_rgb[2])
                                    + u32::from(col.add_rgb[2]))
                                    >> 8)
                                    .min(255) as u8;
                                if sa == 255 {
                                    let px = [r, g, b, 255];
                                    d0.copy_from_slice(&px);
                                    d1.copy_from_slice(&px);
                                } else {
                                    let a64 = u64::from(sa);
                                    let sp = rgba_to_lanes([r, g, b, sa]) * a64;
                                    let inv = 255 - a64;
                                    blend_over_swar(d0, sp, inv);
                                    blend_over_swar(d1, sp, inv);
                                }
                            }
                            for range in [0..first_inner, last_inner..count] {
                                for i in range {
                                    let col = cols_ref[i];
                                    let off = col.cu_off as usize;
                                    let mut alb = [
                                        src_row[off],
                                        src_row[off + 1],
                                        src_row[off + 2],
                                        src_row[off + 3],
                                    ];
                                    if alb[3] == 0 {
                                        if col.edge_idx != NO_EDGE {
                                            alb = eval_edge_sample(
                                                src_row,
                                                &edges_ref[col.edge_idx as usize],
                                                face_val,
                                            );
                                        }
                                        if alb[3] == 0 {
                                            continue;
                                        }
                                    }
                                    let r = ((u32::from(alb[0]) * u32::from(col.k_rgb[0])
                                        + u32::from(col.add_rgb[0]))
                                        >> 8)
                                        .min(255) as u8;
                                    let g = ((u32::from(alb[1]) * u32::from(col.k_rgb[1])
                                        + u32::from(col.add_rgb[1]))
                                        >> 8)
                                        .min(255) as u8;
                                    let b = ((u32::from(alb[2]) * u32::from(col.k_rgb[2])
                                        + u32::from(col.add_rgb[2]))
                                        >> 8)
                                        .min(255) as u8;
                                    let oa = alb[3];
                                    let o = i * 4;
                                    if oa == 255 {
                                        let px = [r, g, b, 255];
                                        dst0[o..o + 4].copy_from_slice(&px);
                                        dst1[o..o + 4].copy_from_slice(&px);
                                    } else {
                                        let a64 = u64::from(oa);
                                        let sp = rgba_to_lanes([r, g, b, oa]) * a64;
                                        let inv = 255 - a64;
                                        blend_over_swar(&mut dst0[o..o + 4], sp, inv);
                                        blend_over_swar(&mut dst1[o..o + 4], sp, inv);
                                    }
                                }
                            }
                        } else if !blend_enabled {
                            let d0_off = ((y0 as usize) * dst_stride + dx0) * 4;
                            let dst0 = unsafe { dst_raw.row_slice_mut(d0_off, row_bytes) };
                            for (idx, (col, d)) in
                                cols_ref.iter().zip(dst0.chunks_exact_mut(4)).enumerate()
                            {
                                let off = col.cu_off as usize;
                                let mut alb = [
                                    src_row[off],
                                    src_row[off + 1],
                                    src_row[off + 2],
                                    src_row[off + 3],
                                ];
                                let mut oa = if full_alpha_tint {
                                    alb[3]
                                } else {
                                    div255(u32::from(alb[3]) * ba)
                                };
                                if oa == 0 {
                                    if col.edge_idx != NO_EDGE {
                                        alb = eval_edge_sample(
                                            src_row,
                                            &edges_ref[col.edge_idx as usize],
                                            face_val,
                                        );
                                        oa = if full_alpha_tint {
                                            alb[3]
                                        } else {
                                            div255(u32::from(alb[3]) * ba)
                                        };
                                    }
                                    if oa == 0 {
                                        let z = zero_ref[idx];
                                        d[0] = z[0];
                                        d[1] = z[1];
                                        d[2] = z[2];
                                        d[3] = 0;
                                        continue;
                                    }
                                }
                                d[0] = ((u32::from(alb[0]) * u32::from(col.k_rgb[0])
                                    + u32::from(col.add_rgb[0]))
                                    >> 8)
                                    .min(255) as u8;
                                d[1] = ((u32::from(alb[1]) * u32::from(col.k_rgb[1])
                                    + u32::from(col.add_rgb[1]))
                                    >> 8)
                                    .min(255) as u8;
                                d[2] = ((u32::from(alb[2]) * u32::from(col.k_rgb[2])
                                    + u32::from(col.add_rgb[2]))
                                    >> 8)
                                    .min(255) as u8;
                                d[3] = oa;
                            }
                            for yy in (y0 + 1)..y1 {
                                let doff = ((yy as usize) * dst_stride + dx0) * 4;
                                let dst_y = unsafe { dst_raw.row_slice_mut(doff, row_bytes) };
                                dst_y.copy_from_slice(dst0);
                            }
                        } else {
                            for yy in y0..y1 {
                                let doff = ((yy as usize) * dst_stride + dx0) * 4;
                                let dst_row = unsafe { dst_raw.row_slice_mut(doff, row_bytes) };
                                for (col, d) in cols_ref.iter().zip(dst_row.chunks_exact_mut(4)) {
                                    let off = col.cu_off as usize;
                                    let mut alb = [
                                        src_row[off],
                                        src_row[off + 1],
                                        src_row[off + 2],
                                        src_row[off + 3],
                                    ];
                                    let mut oa = if full_alpha_tint {
                                        alb[3]
                                    } else {
                                        div255(u32::from(alb[3]) * ba)
                                    };
                                    if oa == 0 {
                                        if col.edge_idx != NO_EDGE {
                                            alb = eval_edge_sample(
                                                src_row,
                                                &edges_ref[col.edge_idx as usize],
                                                face_val,
                                            );
                                            oa = if full_alpha_tint {
                                                alb[3]
                                            } else {
                                                div255(u32::from(alb[3]) * ba)
                                            };
                                        }
                                        if oa == 0 {
                                            continue;
                                        }
                                    }
                                    let r = ((u32::from(alb[0]) * u32::from(col.k_rgb[0])
                                        + u32::from(col.add_rgb[0]))
                                        >> 8)
                                        .min(255) as u8;
                                    let g = ((u32::from(alb[1]) * u32::from(col.k_rgb[1])
                                        + u32::from(col.add_rgb[1]))
                                        >> 8)
                                        .min(255) as u8;
                                    let b = ((u32::from(alb[2]) * u32::from(col.k_rgb[2])
                                        + u32::from(col.add_rgb[2]))
                                        >> 8)
                                        .min(255) as u8;
                                    if oa == 255 {
                                        d.copy_from_slice(&[r, g, b, 255]);
                                    } else {
                                        let a64 = u64::from(oa);
                                        let sp = rgba_to_lanes([r, g, b, oa]) * a64;
                                        blend_over_swar(d, sp, 255 - a64);
                                    }
                                }
                            }
                        }
                    }
                };

                if area_px >= 32_768 && runs_ref.len() >= 24 {
                    parallel_pool::parallel_for(runs_ref.len(), 24, &process_runs);
                } else {
                    process_runs(0, runs_ref.len());
                }
                crate::profile::record(t_sh, "gfx.blit_shaded.Tower_fast", area_px);
                true
            }
            PreparedShader::CastleReflectLayerBlend {
                obj_tex,
                mask_tex,
                obj_uvs,
                tile_uvs,
                mask_uvs,
                bounds,
            } if !self.raster.linear && image.width > 0 && image.height > 0 => {
                let img_w = image.width;
                let img_h = image.height;
                let inv_img_w = 1.0 / img_w as f64;
                let inv_img_h = 1.0 / img_h as f64;
                let obj_view = obj_tex
                    .as_ref()
                    .map(|t| t.as_view())
                    .filter(|v| v.width > 0 && v.height > 0);
                let mask_view = mask_tex
                    .as_ref()
                    .map(|t| t.as_view())
                    .filter(|v| v.width > 0 && v.height > 0);
                let clamp_coord = |u: f64, dim: usize| -> usize {
                    ((u.clamp(0.0, 1.0 - 1e-7) * dim as f64).floor() as i64)
                        .clamp(0, (dim - 1) as i64) as usize
                };
                let mut tile_xs = Vec::with_capacity(count);
                let mut obj_xs = Vec::with_capacity(count);
                let mut mask_xs = Vec::with_capacity(count);
                for i in 0..count {
                    let x = x_start + i as i32;
                    let fx = f64::from(x) + 0.5;
                    let rx = fx / 640.0;
                    let sx_i = tx_from_lx(lx_at(x));
                    let tu = tile_uvs[0] + (sx_i * inv_img_w) * tile_uvs[2];
                    tile_xs.push(clamp_coord(tu, img_w) * 4);
                    if let Some(ov) = obj_view {
                        obj_xs.push(clamp_coord(obj_uvs[0] + obj_uvs[2] * rx, ov.width) * 4);
                    }
                    if let Some(mv) = mask_view {
                        let mx = rx * bounds[2] + bounds[0];
                        mask_xs.push(clamp_coord(mask_uvs[0] + mask_uvs[2] * mx, mv.width) * 4);
                    }
                }
                let va = u32::from(blend[3]);
                for y in ys {
                    let ly = (rel_ty + (f64::from(y) + 0.5) * id) / style.scale[1];
                    if !(0.0..dh).contains(&ly) {
                        continue;
                    }
                    let ty = if same_v { sy + ly } else { sy + ly * scale_v };
                    let py_i = ty.floor() as i64;
                    if py_i < sy_min || py_i > sy_max {
                        continue;
                    }
                    let fy = f64::from(y) + 0.5;
                    let ry = fy / 480.0;
                    let tv = tile_uvs[1] + (ty * inv_img_h) * tile_uvs[3];
                    let tile_y = clamp_coord(tv, img_h);
                    let tile_row =
                        &src_rgba[tile_y * src_stride * 4..(tile_y + 1) * src_stride * 4];
                    let obj_row = obj_view.map(|ov| {
                        let oy = clamp_coord(obj_uvs[1] + obj_uvs[3] * ry, ov.height);
                        &ov.rgba[oy * ov.width * 4..(oy + 1) * ov.width * 4]
                    });
                    let mask_row = mask_view.map(|mv| {
                        let my = ry * bounds[3] + bounds[1];
                        let my_i = clamp_coord(mask_uvs[1] + mask_uvs[3] * my, mv.height);
                        &mv.rgba[my_i * mv.width * 4..(my_i + 1) * mv.width * 4]
                    });
                    let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                    let dst_row = &mut self.pixels[drow_start..drow_start + count * 4];
                    for (i, d) in dst_row.chunks_exact_mut(4).enumerate() {
                        let inv_ma = if let Some(mr) = mask_row {
                            255 - u32::from(mr[mask_xs[i] + 3])
                        } else {
                            255
                        };
                        if inv_ma == 0 {
                            if !blend_enabled {
                                d.copy_from_slice(&[0, 0, 0, 0]);
                            }
                            continue;
                        }
                        let obj_px = if let Some(or) = obj_row {
                            let o = obj_xs[i];
                            [or[o], or[o + 1], or[o + 2], or[o + 3]]
                        } else {
                            [0; 4]
                        };
                        let (r0, g0, b0, a0) = if obj_px[3] > 0 {
                            let t_a = tile_row[tile_xs[i] + 3];
                            (
                                u32::from(obj_px[0]),
                                u32::from(obj_px[1]),
                                u32::from(obj_px[2]),
                                (u32::from(obj_px[3]) + u32::from(t_a)).min(255),
                            )
                        } else {
                            let t = tile_xs[i];
                            let ta = tile_row[t + 3];
                            if ta == 0 && blend_enabled {
                                continue;
                            }
                            (
                                u32::from(tile_row[t]),
                                u32::from(tile_row[t + 1]),
                                u32::from(tile_row[t + 2]),
                                u32::from(ta),
                            )
                        };
                        let scale_a = if inv_ma == 255 {
                            va
                        } else {
                            u32::from(div255(va * inv_ma))
                        };
                        let (r, g, b, oa) = if scale_a == 255 {
                            (r0 as u8, g0 as u8, b0 as u8, a0 as u8)
                        } else {
                            (
                                div255(r0 * scale_a),
                                div255(g0 * scale_a),
                                div255(b0 * scale_a),
                                div255(a0 * scale_a),
                            )
                        };
                        if add_blend {
                            if oa > 0 {
                                let a32 = u32::from(oa);
                                d[0] = d[0].saturating_add(div255(u32::from(r) * a32));
                                d[1] = d[1].saturating_add(div255(u32::from(g) * a32));
                                d[2] = d[2].saturating_add(div255(u32::from(b) * a32));
                                d[3] = d[3].saturating_add(div255(a32 * a32));
                            }
                        } else if !blend_enabled || oa == 255 {
                            d[0] = r;
                            d[1] = g;
                            d[2] = b;
                            d[3] = oa;
                        } else if oa > 0 {
                            let a64 = u64::from(oa);
                            let sp = rgba_to_lanes([r, g, b, oa]) * a64;
                            blend_over_swar(d, sp, 255 - a64);
                        }
                    }
                }
                crate::profile::record(t_sh, "gfx.blit_shaded.CastleReflectLB_fast", area_px);
                true
            }
            PreparedShader::CastleReflect {
                shadowheight,
                pos_y,
            } if !add_blend => {
                let br = u32::from(blend[0]);
                let bg = u32::from(blend[1]);
                let bb = u32::from(blend[2]);
                for y in ys {
                    let Some(py) = row_py(y) else {
                        continue;
                    };
                    let fy = f64::from(y) + 0.5;
                    let t = (((fy - *pos_y) / *shadowheight) * 2.0).clamp(0.65, 1.0);
                    let ca_row = ((0.6 * (1.0 - t)) * 255.0).round().clamp(0.0, 255.0) as u32;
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
                        let ca = u32::from(div255(u32::from(s[3]) * ca_row));
                        let r = div255(u32::from(div255(u32::from(s[0]) * br)) * ca);
                        let g = div255(u32::from(div255(u32::from(s[1]) * bg)) * ca);
                        let b = div255(u32::from(div255(u32::from(s[2]) * bb)) * ca);
                        d[0] = r;
                        d[1] = g;
                        d[2] = b;
                        d[3] = 255;
                    }
                }
                crate::profile::record(t_sh, "gfx.blit_shaded.CastleReflect_fast", area_px);
                true
            }

            _ => false,
        }
    }
}
