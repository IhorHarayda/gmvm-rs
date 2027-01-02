use super::canvas_draw::*;
use super::*;

impl Canvas {
    pub fn draw_canvas_shaded(
        &mut self,
        source: &Canvas,
        style: &SpriteDraw,
        shader: Option<&PreparedShader<'_>>,
    ) {
        self.draw_canvas_at_shaded(source, style, [0.0, 0.0], shader);
    }

    pub fn draw_canvas_at_shaded(
        &mut self,
        source: &Canvas,
        style: &SpriteDraw,
        origin: [f64; 2],
        shader: Option<&PreparedShader<'_>>,
    ) {
        let rectangle = [0.0, 0.0, f64::from(source.width), f64::from(source.height)];
        let page = PageItem {
            source: rectangle,
            target: rectangle,
            texture: 0,
        };
        self.draw_canvas_item_shaded(source, &page, style, origin, shader);
    }

    pub fn draw_canvas_part_shaded(
        &mut self,
        source: &Canvas,
        region: [f64; 4],
        style: &SpriteDraw,
        shader: Option<&PreparedShader<'_>>,
    ) {
        let rectangle = [0.0, 0.0, f64::from(source.width), f64::from(source.height)];
        let page = PageItem {
            source: rectangle,
            target: rectangle,
            texture: 0,
        };
        if let Some(part) = page_region(&page, region) {
            self.draw_canvas_item_shaded(source, &part, style, [0.0; 2], shader);
        }
    }

    fn draw_canvas_item_shaded(
        &mut self,
        source: &Canvas,
        page: &PageItem,
        style: &SpriteDraw,
        origin: [f64; 2],
        shader: Option<&PreparedShader<'_>>,
    ) {
        let image = ImageView {
            width: source.width as usize,
            height: source.height as usize,
            rgba: &source.pixels,
        };
        self.blit_with_shader(image, page, style, origin, shader);
    }

    #[inline]
    pub fn blit_with_shader(
        &mut self,
        image: ImageView<'_>,
        page: &PageItem,
        style: &SpriteDraw,
        origin: [f64; 2],
        shader: Option<&PreparedShader<'_>>,
    ) {
        let Some(shader) = shader else {
            self.blit(image, page, style, origin);
            return;
        };
        self.blit_shaded(image, page, style, origin, shader);
    }

    pub(super) fn blit_shaded(
        &mut self,
        image: ImageView<'_>,
        page: &PageItem,
        style: &SpriteDraw,
        origin: [f64; 2],
        shader: &PreparedShader<'_>,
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
        let ignores_tint_alpha = matches!(
            shader,
            PreparedShader::Grayscale
                | PreparedShader::Tone { .. }
                | PreparedShader::Chromakey { .. }
        );
        if (normal_blend || add_blend) && blend[3] == 0 && !ignores_tint_alpha {
            return;
        }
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

        // Specialized fast axis-aligned paths for the hottest per-frame fullscreen shaders:
        // shd_shadowblend, shd_forcefullalpha, shd_lut, shd_tower, and shd_castlereflect_layerblend.
        let add_blend = self.raster.blend && self.raster.is_add_blend();
        if style.angle == 0.0
            && style.gradient.is_none()
            && self.raster.fog.is_none()
            && !self.raster.alpha_test
            && self.raster.color_mask == [true; 4]
            && (normal_blend || add_blend || !self.raster.blend)
        {
            if let Some([ia, id, itx, ity]) = self.projection.axis_aligned_inverse() {
                let qx = style.position[0] + local_x * style.scale[0];
                let qy = style.position[1] + local_y * style.scale[1];
                let rel_tx = itx - qx;
                let rel_ty = ity - qy;
                let dlx_dx = ia / style.scale[0];
                let dly_dy = id / style.scale[1];
                let same_u = sw == dw;
                let same_v = sh == dh;
                let scale_u = sw / dw;
                let scale_v = sh / dh;
                let step_x = if same_u { dlx_dx } else { dlx_dx * scale_u };
                let step_y = if same_v { dly_dy } else { dly_dy * scale_v };
                let is_1to1 = (step_x - 1.0).abs() < 1e-6 && (step_y - 1.0).abs() < 1e-6;
                let can_nearest = !self.raster.linear || is_1to1;
                if can_nearest {
                    let src_w = image.width as i64;
                    let src_h = image.height as i64;
                    let sx_min = sx.floor().max(0.0) as i64;
                    let sx_max = ((sx + sw).ceil() as i64).min(src_w) - 1;
                    let sy_min = sy.floor().max(0.0) as i64;
                    let sy_max = ((sy + sh).ceil() as i64).min(src_h) - 1;
                    let lx_at = |x: i32| (rel_tx + (f64::from(x) + 0.5) * ia) / style.scale[0];
                    let tx_from_lx = |lx: f64| if same_u { sx + lx } else { sx + lx * scale_u };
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
                    if sx_min <= sx_max && sy_min <= sy_max && x_start < x_end {
                        let dst_stride = self.width as usize;
                        let src_stride = image.width;
                        let src_rgba = image.rgba;
                        let dx0 = x_start as usize;
                        let count = (x_end - x_start) as usize;
                        let px_start_f = tx_from_lx(lx_at(x_start));
                        let px_start_fp = (px_start_f * 65536.0).floor() as i64;
                        let dpx_dx = (step_x * 65536.0).round() as i64;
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
                        let blend_enabled = self.raster.blend;
                        let ba = u32::from(blend[3]);
                        let ba_u8 = blend[3];
                        let is_1to1_h = dpx_dx == 65536
                            && (px_start_fp >> 16) >= sx_min
                            && ((px_start_fp >> 16) + count as i64 - 1) <= sx_max;

                        match shader {
                            PreparedShader::ShadowBlend { col } if !add_blend => {
                                const ALPHA_MASK: u64 = 0xFF00_0000_FF00_0000;
                                let sc = *col;
                                let sc_a = sc[3];
                                let eff_full_a = ba_u8.min(sc_a);
                                let const_sp = rgba_to_lanes([sc[0], sc[1], sc[2], eff_full_a])
                                    * u64::from(eff_full_a);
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
                                        let dst_row =
                                            &mut self.pixels[d_start..d_start + count * 4];
                                        let mut s_chunks = src_row.chunks_exact(16);
                                        let mut d_chunks = dst_row.chunks_exact_mut(16);
                                        for (s16, d16) in (&mut s_chunks).zip(&mut d_chunks) {
                                            let lo =
                                                u64::from_le_bytes(s16[0..8].try_into().unwrap());
                                            let hi =
                                                u64::from_le_bytes(s16[8..16].try_into().unwrap());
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
                                                    blend_over_swar(
                                                        &mut d16[0..4],
                                                        const_sp,
                                                        const_inv,
                                                    );
                                                    blend_over_swar(
                                                        &mut d16[4..8],
                                                        const_sp,
                                                        const_inv,
                                                    );
                                                    blend_over_swar(
                                                        &mut d16[8..12],
                                                        const_sp,
                                                        const_inv,
                                                    );
                                                    blend_over_swar(
                                                        &mut d16[12..16],
                                                        const_sp,
                                                        const_inv,
                                                    );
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
                                                d, s[3], sc, sc_zero, sc_full, eff_full_a,
                                                const_sp, const_inv, ba, ba_u8, true,
                                            );
                                        }
                                    }
                                } else if is_2x_h {
                                    let sx0 = sx0_2x as usize;
                                    let lead_px =
                                        (px_start_fp >> 16).clamp(sx_min, sx_max) as usize;
                                    let tail_start = lead_2x + pairs_2x * 2;
                                    let has_tail = tail_start < count;
                                    let tail_px = if has_tail {
                                        (px_start_fp + (tail_start as i64) * 32768) >> 16
                                    } else {
                                        0
                                    }
                                    .clamp(sx_min, sx_max)
                                        as usize;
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
                                                let r =
                                                    blend_over_u32(a0, const_sp, const_inv) as u64;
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
                                        let src_row =
                                            &src_rgba[srow_start..srow_start + src_stride * 4];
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
                                            let d0_mid = &mut dst0
                                                [lead_2x * 4..(lead_2x + pairs_2x * 2) * 4];
                                            let d1_mid = &mut dst1
                                                [lead_2x * 4..(lead_2x + pairs_2x * 2) * 4];
                                            let mut s_chunks = src_mid.chunks_exact(16);
                                            let mut d0_chunks = d0_mid.chunks_exact_mut(32);
                                            let mut d1_chunks = d1_mid.chunks_exact_mut(32);
                                            for (s16, (d0_32, d1_32)) in (&mut s_chunks)
                                                .zip((&mut d0_chunks).zip(&mut d1_chunks))
                                            {
                                                let lo = u64::from_le_bytes(
                                                    s16[0..8].try_into().unwrap(),
                                                );
                                                let hi = u64::from_le_bytes(
                                                    s16[8..16].try_into().unwrap(),
                                                );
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
                                                            d0_32[o..o + 8]
                                                                .copy_from_slice(&sc_full_pair);
                                                            d1_32[o..o + 8]
                                                                .copy_from_slice(&sc_full_pair);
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
                                                            let p32 = u32::from_le_bytes([
                                                                sc[0], sc[1], sc[2], 255,
                                                            ])
                                                                as u64;
                                                            let p64 =
                                                                (p32 | (p32 << 32)).to_le_bytes();
                                                            d0_32[o..o + 8].copy_from_slice(&p64);
                                                            d1_32[o..o + 8].copy_from_slice(&p64);
                                                        } else if sa > 0 {
                                                            let a64 = u64::from(sa);
                                                            let sp = rgba_to_lanes([
                                                                sc[0], sc[1], sc[2], sa,
                                                            ]) * a64;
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
                                            for (s, (d0p, d1p)) in
                                                s_chunks.remainder().chunks_exact(4).zip(
                                                    d0_chunks
                                                        .into_remainder()
                                                        .chunks_exact_mut(8)
                                                        .zip(
                                                            d1_chunks
                                                                .into_remainder()
                                                                .chunks_exact_mut(8),
                                                        ),
                                                )
                                            {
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
                                                        let p32 = u32::from_le_bytes([
                                                            sc[0], sc[1], sc[2], 255,
                                                        ])
                                                            as u64;
                                                        let p64 = (p32 | (p32 << 32)).to_le_bytes();
                                                        d0p.copy_from_slice(&p64);
                                                        d1p.copy_from_slice(&p64);
                                                    } else if sa > 0 {
                                                        let a64 = u64::from(sa);
                                                        let sp = rgba_to_lanes([
                                                            sc[0], sc[1], sc[2], sa,
                                                        ]) * a64;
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
                                            let dst_row = &mut self.pixels
                                                [drow_start..drow_start + count * 4];
                                            let mut px_fp = px_start_fp;
                                            for d in dst_row.chunks_exact_mut(4) {
                                                let px = (px_fp >> 16).clamp(sx_min, sx_max)
                                                    as usize
                                                    * 4;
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
                                        let src_row =
                                            &src_rgba[srow_start..srow_start + src_stride * 4];
                                        let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                                        let dst_row =
                                            &mut self.pixels[drow_start..drow_start + count * 4];
                                        let mut px_fp = px_start_fp;
                                        for d in dst_row.chunks_exact_mut(4) {
                                            let px =
                                                (px_fp >> 16).clamp(sx_min, sx_max) as usize * 4;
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
                                crate::profile::record(
                                    t_sh,
                                    "gfx.blit_shaded.ShadowBlend_fast",
                                    area_px,
                                );
                                return;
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
                                    let src_row =
                                        &src_rgba[srow_start..srow_start + src_stride * 4];
                                    let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                                    let dst_row =
                                        &mut self.pixels[drow_start..drow_start + count * 4];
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
                                crate::profile::record(
                                    t_sh,
                                    "gfx.blit_shaded.ForceFullAlpha_fast",
                                    area_px,
                                );
                                return;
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
                                    let src_row =
                                        &src_rgba[srow_start..srow_start + src_stride * 4];
                                    let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                                    let dst_row =
                                        &mut self.pixels[drow_start..drow_start + count * 4];
                                    let mut px_fp = px_start_fp;
                                    if add_blend {
                                        for d in dst_row.chunks_exact_mut(4) {
                                            let px =
                                                (px_fp >> 16).clamp(sx_min, sx_max) as usize * 4;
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
                                                    let pr =
                                                        u32::from(div255(u32::from(fc[0]) * a));
                                                    let pg =
                                                        u32::from(div255(u32::from(fc[1]) * a));
                                                    let pb =
                                                        u32::from(div255(u32::from(fc[2]) * a));
                                                    d[0] = d[0].saturating_add(div255(pr * oa));
                                                    d[1] = d[1].saturating_add(div255(pg * oa));
                                                    d[2] = d[2].saturating_add(div255(pb * oa));
                                                    d[3] = d[3].saturating_add(div255(oa * oa));
                                                }
                                            }
                                        }
                                    } else {
                                        for d in dst_row.chunks_exact_mut(4) {
                                            let px =
                                                (px_fp >> 16).clamp(sx_min, sx_max) as usize * 4;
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
                                                let oa =
                                                    if ba_u8 == 255 { s3 } else { div255(a * ba) };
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
                                crate::profile::record(
                                    t_sh,
                                    "gfx.blit_shaded.ForceColour_fast",
                                    area_px,
                                );
                                return;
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
                                    let src_row =
                                        &src_rgba[srow_start..srow_start + src_stride * 4];
                                    let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                                    let dst_row =
                                        &mut self.pixels[drow_start..drow_start + count * 4];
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
                                crate::profile::record(
                                    t_sh,
                                    "gfx.blit_shaded.PalSwapper_fast",
                                    area_px,
                                );
                                return;
                            }
                            PreparedShader::PaletteMapper {
                                entries,
                                blend: pm_blend,
                                simple,
                            } if !add_blend => {
                                const ALPHA_MASK: u64 = 0xFF00_0000_FF00_0000;
                                let rgb_white =
                                    blend[0] == 255 && blend[1] == 255 && blend[2] == 255;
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
                                    let key =
                                        u32::from(r) | (u32::from(g) << 8) | (u32::from(b) << 16);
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
                                                        (f32::from(mapped_rgb[0]) * pm_inv
                                                            + f32::from(r) * pm_t)
                                                            .round()
                                                            .clamp(0.0, 255.0)
                                                            as u8,
                                                        (f32::from(mapped_rgb[1]) * pm_inv
                                                            + f32::from(g) * pm_t)
                                                            .round()
                                                            .clamp(0.0, 255.0)
                                                            as u8,
                                                        (f32::from(mapped_rgb[2]) * pm_inv
                                                            + f32::from(b) * pm_t)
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
                                                (f32::from(r) * pm_t).round().clamp(0.0, 255.0)
                                                    as u8,
                                                (f32::from(g) * pm_t).round().clamp(0.0, 255.0)
                                                    as u8,
                                                (f32::from(b) * pm_t).round().clamp(0.0, 255.0)
                                                    as u8,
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
                                        let dst_row =
                                            &mut self.pixels[d_start..d_start + count * 4];
                                        let mut sc = src_row.chunks_exact(16);
                                        let mut dc = dst_row.chunks_exact_mut(16);
                                        for (s16, d16) in (&mut sc).zip(&mut dc) {
                                            let lo =
                                                u64::from_le_bytes(s16[0..8].try_into().unwrap());
                                            let hi =
                                                u64::from_le_bytes(s16[8..16].try_into().unwrap());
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
                                                write_pm_px(
                                                    &mut d16[o..o + 4],
                                                    rgb,
                                                    s3,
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
                                    let lead_px =
                                        (px_start_fp >> 16).clamp(sx_min, sx_max) as usize;
                                    let tail_start = lead_2x + pairs_2x * 2;
                                    let has_tail = tail_start < count;
                                    let tail_px = if has_tail {
                                        ((px_start_fp + (tail_start as i64) * 32768) >> 16)
                                            .clamp(sx_min, sx_max)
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
                                        let src_row =
                                            &src_rgba[srow_start..srow_start + src_stride * 4];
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
                                            for (s, (dp0, dp1)) in src_mid.chunks_exact(4).zip(
                                                d0_mid
                                                    .chunks_exact_mut(8)
                                                    .zip(d1_mid.chunks_exact_mut(8)),
                                            ) {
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
                                                    let p32 = u32::from_ne_bytes([
                                                        rgb[0], rgb[1], rgb[2], oa,
                                                    ])
                                                        as u64;
                                                    let p64 = (p32 | (p32 << 32)).to_ne_bytes();
                                                    dp0.copy_from_slice(&p64);
                                                    dp1.copy_from_slice(&p64);
                                                } else if oa > 0 {
                                                    let a64 = u64::from(oa);
                                                    let sp =
                                                        rgba_to_lanes([rgb[0], rgb[1], rgb[2], oa])
                                                            * a64;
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
                                            let dst_row = &mut self.pixels
                                                [drow_start..drow_start + count * 4];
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
                                            for (s, dp) in src_mid
                                                .chunks_exact(4)
                                                .zip(d_mid.chunks_exact_mut(8))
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
                                                    let p32 = u32::from_ne_bytes([
                                                        rgb[0], rgb[1], rgb[2], oa,
                                                    ])
                                                        as u64;
                                                    dp.copy_from_slice(
                                                        &(p32 | (p32 << 32)).to_ne_bytes(),
                                                    );
                                                } else if oa > 0 {
                                                    let a64 = u64::from(oa);
                                                    let sp =
                                                        rgba_to_lanes([rgb[0], rgb[1], rgb[2], oa])
                                                            * a64;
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
                                        let src_row =
                                            &src_rgba[srow_start..srow_start + src_stride * 4];
                                        let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                                        let dst_row =
                                            &mut self.pixels[drow_start..drow_start + count * 4];
                                        let mut px_fp = px_start_fp;
                                        for d in dst_row.chunks_exact_mut(4) {
                                            let px =
                                                (px_fp >> 16).clamp(sx_min, sx_max) as usize * 4;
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
                                crate::profile::record(
                                    t_sh,
                                    "gfx.blit_shaded.PaletteMapper_fast",
                                    area_px,
                                );
                                return;
                            }
                            PreparedShader::Lut {
                                strength,
                                tex,
                                region,
                            } if !add_blend => {
                                let lut_v = tex.as_view();
                                if lut_v.width == 512
                                    && lut_v.height == 512
                                    && *region == [0.0, 0.0, 512.0, 512.0]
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
                                                    let src_row =
                                                        &src_rgba[s_start..s_start + row_bytes];
                                                    let dst_row = &mut self.pixels
                                                        [d_start..d_start + row_bytes];
                                                    if !blend_enabled {
                                                        dst_row.copy_from_slice(src_row);
                                                    } else {
                                                        let mut sc = src_row.chunks_exact(16);
                                                        let mut dc = dst_row.chunks_exact_mut(16);
                                                        for (s16, d16) in (&mut sc).zip(&mut dc) {
                                                            let lo = u64::from_le_bytes(
                                                                s16[0..8].try_into().unwrap(),
                                                            );
                                                            let hi = u64::from_le_bytes(
                                                                s16[8..16].try_into().unwrap(),
                                                            );
                                                            if (lo & hi & ALPHA_MASK) == ALPHA_MASK
                                                            {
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
                                                                    d16[off..off + 4]
                                                                        .copy_from_slice(s);
                                                                } else if s3 > 0 {
                                                                    let a64 = u64::from(s3);
                                                                    let sp = rgba_to_lanes([
                                                                        s[0], s[1], s[2], s3,
                                                                    ]) * a64;
                                                                    blend_over_swar(
                                                                        &mut d16[off..off + 4],
                                                                        sp,
                                                                        255 - a64,
                                                                    );
                                                                }
                                                            }
                                                        }
                                                        for (s, d) in
                                                            sc.remainder().chunks_exact(4).zip(
                                                                dc.into_remainder()
                                                                    .chunks_exact_mut(4),
                                                            )
                                                        {
                                                            let s3 = s[3];
                                                            if s3 == 255 {
                                                                d.copy_from_slice(s);
                                                            } else if s3 > 0 {
                                                                let a64 = u64::from(s3);
                                                                let sp = rgba_to_lanes([
                                                                    s[0], s[1], s[2], s3,
                                                                ]) * a64;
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
                                                        self.pixels.copy_within(
                                                            pd..pd + row_bytes,
                                                            d_start,
                                                        );
                                                        continue;
                                                    }
                                                }
                                                let src_row =
                                                    &src_rgba[s_start..s_start + row_bytes];
                                                let dst_row =
                                                    &mut self.pixels[d_start..d_start + row_bytes];
                                                let mut alpha_and = ALPHA_MASK;
                                                let mut s_pairs = src_row.chunks_exact(8);
                                                let mut d_pairs = dst_row.chunks_exact_mut(8);
                                                for (s8, d8) in (&mut s_pairs).zip(&mut d_pairs) {
                                                    let pair =
                                                        u64::from_le_bytes(s8.try_into().unwrap());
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
                                                            let out32 = (out_rgb
                                                                | (u32::from(a) << 24))
                                                                as u64;
                                                            d8.copy_from_slice(
                                                                &(out32 | (out32 << 32))
                                                                    .to_le_bytes(),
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
                                                    } else if !blend_enabled
                                                        || (pair & ALPHA_MASK) == ALPHA_MASK
                                                    {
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
                                                            &((o0 as u64) | ((o1 as u64) << 32))
                                                                .to_le_bytes(),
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
                                                                    &(o0 | 0xFF00_0000)
                                                                        .to_le_bytes(),
                                                                );
                                                            } else {
                                                                let a64 = u64::from(a0);
                                                                let sp = rgba_to_lanes([
                                                                    o0 as u8,
                                                                    (o0 >> 8) as u8,
                                                                    (o0 >> 16) as u8,
                                                                    a0,
                                                                ]) * a64;
                                                                blend_over_swar(
                                                                    &mut d8[0..4],
                                                                    sp,
                                                                    255 - a64,
                                                                );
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
                                                                    &(o1 | 0xFF00_0000)
                                                                        .to_le_bytes(),
                                                                );
                                                            } else {
                                                                let a64 = u64::from(a1);
                                                                let sp = rgba_to_lanes([
                                                                    o1 as u8,
                                                                    (o1 >> 8) as u8,
                                                                    (o1 >> 16) as u8,
                                                                    a1,
                                                                ]) * a64;
                                                                blend_over_swar(
                                                                    &mut d8[4..8],
                                                                    sp,
                                                                    255 - a64,
                                                                );
                                                            }
                                                        }
                                                    }
                                                }
                                                let s_rem = s_pairs.remainder();
                                                let d_rem = d_pairs.into_remainder();
                                                if s_rem.len() == 4 {
                                                    let p = u32::from_le_bytes(
                                                        s_rem.try_into().unwrap(),
                                                    );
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
                                                                &(o | (u32::from(a) << 24))
                                                                    .to_le_bytes(),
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
                                                prev_opaque_row =
                                                    if !blend_enabled || alpha_and == ALPHA_MASK {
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
                                                let src_row = &src_rgba
                                                    [srow_start..srow_start + src_stride * 4];
                                                let drow_start =
                                                    ((y as usize) * dst_stride + dx0) * 4;
                                                let dst_row = &mut self.pixels
                                                    [drow_start..drow_start + count * 4];
                                                let mut px_fp = px_start_fp;
                                                for d in dst_row.chunks_exact_mut(4) {
                                                    let px = (px_fp >> 16).clamp(sx_min, sx_max)
                                                        as usize
                                                        * 4;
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
                                                        let sp =
                                                            rgba_to_lanes([or, og, ob, oa]) * a64;
                                                        blend_over_swar(d, sp, 255 - a64);
                                                    }
                                                }
                                            }
                                        }
                                    });
                                    crate::profile::record(
                                        t_sh,
                                        "gfx.blit_shaded.Lut512_fast",
                                        area_px,
                                    );
                                    return;
                                }
                            }
                            PreparedShader::Tower {
                                rotation,
                                height,
                                scale,
                                texel_x,
                                face,
                                blend_col,
                            } if !add_blend
                                && !self.raster.linear
                                && image.width > 0
                                && image.height > 0 =>
                            {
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
                                    ((u.rem_euclid(1.0) * img_w_f).floor() as i64)
                                        .clamp(0, max_x as i64)
                                        as usize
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
                                    let uu = ((sample_x * inv_img_w * 2.0 - 1.0) * *scale)
                                        .clamp(-1.0, 1.0);
                                    let cosine = (-uu).acos() / std::f64::consts::PI;
                                    let cu = (cosine * 0.5 - 0.5 + *rotation).rem_euclid(1.0);
                                    let cu_off = u_to_off(cu) as u32;
                                    let edge_idx =
                                        if uu.abs() >= 0.985 && edges.len() < u16::MAX as usize {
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
                                            ((base_k * tint_r).round() as u32).min(u16::MAX as u32)
                                                as u16,
                                            ((base_k * tint_g).round() as u32).min(u16::MAX as u32)
                                                as u16,
                                            ((base_k * tint_b).round() as u32).min(u16::MAX as u32)
                                                as u16,
                                        ],
                                        add_rgb: [
                                            ((add_norm[0].max(0.0) * 255.0 * 256.0 + 128.0) as u32)
                                                .min(u16::MAX as u32)
                                                as u16,
                                            ((add_norm[1].max(0.0) * 255.0 * 256.0 + 128.0) as u32)
                                                .min(u16::MAX as u32)
                                                as u16,
                                            ((add_norm[2].max(0.0) * 255.0 * 256.0 + 128.0) as u32)
                                                .min(u16::MAX as u32)
                                                as u16,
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
                                    Some(((cv * img_h_f).floor() as i64).clamp(0, max_y as i64)
                                        as usize)
                                };

                                #[inline(always)]
                                fn eval_edge_sample(
                                    src_row: &[u8],
                                    eo: &[usize; 6],
                                    face_val: i32,
                                ) -> [u8; 4] {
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
                                        let src_row =
                                            &src_rgba[srow_start..srow_start + src_row_bytes];
                                        if blend_enabled
                                            && full_alpha_tint
                                            && y1 - y0 == 2
                                            && split_edges
                                        {
                                            let d0_off = ((y0 as usize) * dst_stride + dx0) * 4;
                                            let d1_off =
                                                (((y0 + 1) as usize) * dst_stride + dx0) * 4;
                                            // SAFETY: Every run has strictly disjoint y ranges,
                                            // and y0 != y0 + 1 so dst0 and dst1 never alias.
                                            let dst0 =
                                                unsafe { dst_raw.row_slice_mut(d0_off, row_bytes) };
                                            let dst1 =
                                                unsafe { dst_raw.row_slice_mut(d1_off, row_bytes) };

                                            let inner_cols = &cols_ref[first_inner..last_inner];
                                            let d0_in = &mut dst0[first_inner * 4..last_inner * 4];
                                            let d1_in = &mut dst1[first_inner * 4..last_inner * 4];
                                            for (col, (d0, d1)) in inner_cols.iter().zip(
                                                d0_in
                                                    .chunks_exact_mut(4)
                                                    .zip(d1_in.chunks_exact_mut(4)),
                                            ) {
                                                let off = col.cu_off as usize;
                                                let sa = src_row[off + 3];
                                                if sa == 0 {
                                                    continue;
                                                }
                                                let r = ((u32::from(src_row[off])
                                                    * u32::from(col.k_rgb[0])
                                                    + u32::from(col.add_rgb[0]))
                                                    >> 8)
                                                    .min(255)
                                                    as u8;
                                                let g = ((u32::from(src_row[off + 1])
                                                    * u32::from(col.k_rgb[1])
                                                    + u32::from(col.add_rgb[1]))
                                                    >> 8)
                                                    .min(255)
                                                    as u8;
                                                let b = ((u32::from(src_row[off + 2])
                                                    * u32::from(col.k_rgb[2])
                                                    + u32::from(col.add_rgb[2]))
                                                    >> 8)
                                                    .min(255)
                                                    as u8;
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
                                                    let r = ((u32::from(alb[0])
                                                        * u32::from(col.k_rgb[0])
                                                        + u32::from(col.add_rgb[0]))
                                                        >> 8)
                                                        .min(255)
                                                        as u8;
                                                    let g = ((u32::from(alb[1])
                                                        * u32::from(col.k_rgb[1])
                                                        + u32::from(col.add_rgb[1]))
                                                        >> 8)
                                                        .min(255)
                                                        as u8;
                                                    let b = ((u32::from(alb[2])
                                                        * u32::from(col.k_rgb[2])
                                                        + u32::from(col.add_rgb[2]))
                                                        >> 8)
                                                        .min(255)
                                                        as u8;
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
                                                        blend_over_swar(
                                                            &mut dst0[o..o + 4],
                                                            sp,
                                                            inv,
                                                        );
                                                        blend_over_swar(
                                                            &mut dst1[o..o + 4],
                                                            sp,
                                                            inv,
                                                        );
                                                    }
                                                }
                                            }
                                        } else if !blend_enabled {
                                            let d0_off = ((y0 as usize) * dst_stride + dx0) * 4;
                                            let dst0 =
                                                unsafe { dst_raw.row_slice_mut(d0_off, row_bytes) };
                                            for (idx, (col, d)) in cols_ref
                                                .iter()
                                                .zip(dst0.chunks_exact_mut(4))
                                                .enumerate()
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
                                                d[0] = ((u32::from(alb[0])
                                                    * u32::from(col.k_rgb[0])
                                                    + u32::from(col.add_rgb[0]))
                                                    >> 8)
                                                    .min(255)
                                                    as u8;
                                                d[1] = ((u32::from(alb[1])
                                                    * u32::from(col.k_rgb[1])
                                                    + u32::from(col.add_rgb[1]))
                                                    >> 8)
                                                    .min(255)
                                                    as u8;
                                                d[2] = ((u32::from(alb[2])
                                                    * u32::from(col.k_rgb[2])
                                                    + u32::from(col.add_rgb[2]))
                                                    >> 8)
                                                    .min(255)
                                                    as u8;
                                                d[3] = oa;
                                            }
                                            for yy in (y0 + 1)..y1 {
                                                let doff = ((yy as usize) * dst_stride + dx0) * 4;
                                                let dst_y = unsafe {
                                                    dst_raw.row_slice_mut(doff, row_bytes)
                                                };
                                                dst_y.copy_from_slice(dst0);
                                            }
                                        } else {
                                            for yy in y0..y1 {
                                                let doff = ((yy as usize) * dst_stride + dx0) * 4;
                                                let dst_row = unsafe {
                                                    dst_raw.row_slice_mut(doff, row_bytes)
                                                };
                                                for (col, d) in
                                                    cols_ref.iter().zip(dst_row.chunks_exact_mut(4))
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
                                                            continue;
                                                        }
                                                    }
                                                    let r = ((u32::from(alb[0])
                                                        * u32::from(col.k_rgb[0])
                                                        + u32::from(col.add_rgb[0]))
                                                        >> 8)
                                                        .min(255)
                                                        as u8;
                                                    let g = ((u32::from(alb[1])
                                                        * u32::from(col.k_rgb[1])
                                                        + u32::from(col.add_rgb[1]))
                                                        >> 8)
                                                        .min(255)
                                                        as u8;
                                                    let b = ((u32::from(alb[2])
                                                        * u32::from(col.k_rgb[2])
                                                        + u32::from(col.add_rgb[2]))
                                                        >> 8)
                                                        .min(255)
                                                        as u8;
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
                                return;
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
                                        .clamp(0, (dim - 1) as i64)
                                        as usize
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
                                        obj_xs.push(
                                            clamp_coord(obj_uvs[0] + obj_uvs[2] * rx, ov.width) * 4,
                                        );
                                    }
                                    if let Some(mv) = mask_view {
                                        let mx = rx * bounds[2] + bounds[0];
                                        mask_xs.push(
                                            clamp_coord(mask_uvs[0] + mask_uvs[2] * mx, mv.width)
                                                * 4,
                                        );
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
                                    let tile_row = &src_rgba
                                        [tile_y * src_stride * 4..(tile_y + 1) * src_stride * 4];
                                    let obj_row = obj_view.map(|ov| {
                                        let oy =
                                            clamp_coord(obj_uvs[1] + obj_uvs[3] * ry, ov.height);
                                        &ov.rgba[oy * ov.width * 4..(oy + 1) * ov.width * 4]
                                    });
                                    let mask_row = mask_view.map(|mv| {
                                        let my = ry * bounds[3] + bounds[1];
                                        let my_i =
                                            clamp_coord(mask_uvs[1] + mask_uvs[3] * my, mv.height);
                                        &mv.rgba[my_i * mv.width * 4..(my_i + 1) * mv.width * 4]
                                    });
                                    let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                                    let dst_row =
                                        &mut self.pixels[drow_start..drow_start + count * 4];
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
                                                d[0] =
                                                    d[0].saturating_add(div255(u32::from(r) * a32));
                                                d[1] =
                                                    d[1].saturating_add(div255(u32::from(g) * a32));
                                                d[2] =
                                                    d[2].saturating_add(div255(u32::from(b) * a32));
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
                                crate::profile::record(
                                    t_sh,
                                    "gfx.blit_shaded.CastleReflectLB_fast",
                                    area_px,
                                );
                                return;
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
                                    let t =
                                        (((fy - *pos_y) / *shadowheight) * 2.0).clamp(0.65, 1.0);
                                    let ca_row =
                                        ((0.6 * (1.0 - t)) * 255.0).round().clamp(0.0, 255.0)
                                            as u32;
                                    let srow_start = py * src_stride * 4;
                                    let src_row =
                                        &src_rgba[srow_start..srow_start + src_stride * 4];
                                    let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                                    let dst_row =
                                        &mut self.pixels[drow_start..drow_start + count * 4];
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
                                        let r =
                                            div255(u32::from(div255(u32::from(s[0]) * br)) * ca);
                                        let g =
                                            div255(u32::from(div255(u32::from(s[1]) * bg)) * ca);
                                        let b =
                                            div255(u32::from(div255(u32::from(s[2]) * bb)) * ca);
                                        d[0] = r;
                                        d[1] = g;
                                        d[2] = b;
                                        d[3] = 255;
                                    }
                                }
                                crate::profile::record(
                                    t_sh,
                                    "gfx.blit_shaded.CastleReflect_fast",
                                    area_px,
                                );
                                return;
                            }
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
                                    let px =
                                        (sx_f.floor() as i64).clamp(sx_min, sx_max) as usize * 4;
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
                                        let cy = ((v_clamped * img_h_f).floor() as i64)
                                            .clamp(0, max_y)
                                            as usize;
                                        let cstart = cy * src_row_bytes;
                                        &src_rgba[cstart..cstart + src_row_bytes]
                                    } else {
                                        src_row
                                    };
                                    let dy = v - 0.5;
                                    let dy2 = dy * dy;
                                    let fy = f64::from(y) + 0.5;
                                    let mut phase =
                                        ((fx0 + fy - *time).rem_euclid(3.0).floor() as usize) % 3;
                                    let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                                    let dst_row =
                                        &mut self.pixels[drow_start..drow_start + count * 4];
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
                                            let rx = ((ru * img_w_f).floor() as i64).clamp(0, max_x)
                                                as usize
                                                * 4;
                                            let bx = ((bu * img_w_f).floor() as i64).clamp(0, max_x)
                                                as usize
                                                * 4;
                                            (
                                                f32::from(chroma_row[rx]) * (1.0 / 255.0),
                                                f32::from(src_row[off + 1]) * inv_fa_255
                                                    + rgb_add[ph][1],
                                                f32::from(chroma_row[bx + 2]) * (1.0 / 255.0),
                                            )
                                        } else {
                                            (
                                                f32::from(src_row[off]) * inv_fa_255
                                                    + rgb_add[ph][0],
                                                f32::from(src_row[off + 1]) * inv_fa_255
                                                    + rgb_add[ph][1],
                                                f32::from(src_row[off + 2]) * inv_fa_255
                                                    + rgb_add[ph][2],
                                            )
                                        };
                                        let bri = row_bri * col_bri[i];
                                        let rr = (r_f * bri).clamp(0.0, 1.0) * 255.0;
                                        let gg = (g_f * bri).clamp(0.0, 1.0) * 255.0;
                                        let bb_f = (b_f * bri).clamp(0.0, 1.0) * 255.0;
                                        let (r, g, b, out_a) = if untinted {
                                            (
                                                rr.round() as u8,
                                                gg.round() as u8,
                                                bb_f.round() as u8,
                                                sa,
                                            )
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
                                            blend_over_swar(
                                                d,
                                                rgba_to_lanes([r, g, b, out_a]) * a64,
                                                255 - a64,
                                            );
                                        }
                                    }
                                }
                                crate::profile::record(t_sh, "gfx.blit_shaded.Crt1_fast", area_px);
                                return;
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
                                    let srow =
                                        &src_rgba[py * src_stride * 4..(py + 1) * src_stride * 4];
                                    let d_start = (y as usize * dst_stride + dx0) * 4;
                                    let dst_row = &mut self.pixels[d_start..d_start + count * 4];
                                    if is_1to1_lt {
                                        let src_slice = &srow[sx0 * 4..(sx0 + count) * 4];
                                        for (s, d) in src_slice
                                            .chunks_exact(4)
                                            .zip(dst_row.chunks_exact_mut(4))
                                        {
                                            let out_a = if ba_255 {
                                                u32::from(s[3])
                                            } else {
                                                u32::from(div255(u32::from(s[3]) * ba))
                                            };
                                            let lum_inv = 765u32
                                                - (u32::from(s[0])
                                                    + u32::from(s[1])
                                                    + u32::from(s[2]));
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
                                                d[3] = div255(
                                                    u32::from(a) * u32::from(a)
                                                        + u32::from(d[3]) * inv,
                                                );
                                            }
                                        }
                                    } else {
                                        let mut px_fp = px_start_fp;
                                        for d in dst_row.chunks_exact_mut(4) {
                                            let px =
                                                (px_fp >> 16).clamp(sx_min, sx_max) as usize * 4;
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
                                                d[3] = div255(
                                                    u32::from(a) * u32::from(a)
                                                        + u32::from(d[3]) * inv,
                                                );
                                            }
                                        }
                                    }
                                }
                                crate::profile::record(
                                    t_sh,
                                    "gfx.blit_shaded.LumToTrans_fast",
                                    area_px,
                                );
                                return;
                            }
                            PreparedShader::Rainbow { u0, inv_du, offset } if !add_blend => {
                                let inv_img_w = 1.0 / (image.width.max(1) as f64);
                                let [br, bg, bb] = [
                                    u32::from(blend[0]),
                                    u32::from(blend[1]),
                                    u32::from(blend[2]),
                                ];
                                let untinted_rgb =
                                    blend[0] == 255 && blend[1] == 255 && blend[2] == 255;
                                let mut px_off = Vec::with_capacity(count);
                                let mut col_rgb = Vec::with_capacity(count);
                                for i in 0..count {
                                    let sx_f = tx_from_lx(lx_at(x_start + i as i32));
                                    let px =
                                        (sx_f.floor() as i64).clamp(sx_min, sx_max) as usize * 4;
                                    let u = (sx_f * inv_img_w) as f32;
                                    let h = (*offset + (u - *u0) * *inv_du).rem_euclid(1.0);
                                    let r = ((((h + 1.0).rem_euclid(1.0) * 6.0 - 3.0).abs() - 1.0)
                                        .clamp(0.0, 1.0)
                                        * 255.0)
                                        .round() as u8;
                                    let g = ((((h + 2.0 / 3.0).rem_euclid(1.0) * 6.0 - 3.0).abs()
                                        - 1.0)
                                        .clamp(0.0, 1.0)
                                        * 255.0)
                                        .round() as u8;
                                    let b = ((((h + 1.0 / 3.0).rem_euclid(1.0) * 6.0 - 3.0).abs()
                                        - 1.0)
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
                                    let dst_row =
                                        &mut self.pixels[drow_start..drow_start + count * 4];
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
                                                rgba_to_lanes([rgb[0], rgb[1], rgb[2], out_a])
                                                    * a64,
                                                255 - a64,
                                            );
                                        }
                                    }
                                }
                                crate::profile::record(
                                    t_sh,
                                    "gfx.blit_shaded.Rainbow_fast",
                                    area_px,
                                );
                                return;
                            }
                            PreparedShader::BoxBlur { step, start, end }
                                if !self.raster.linear
                                    && *start <= *end
                                    && ((step[1] == 0.0
                                        && (step[0] * (image.width as f64) - 1.0).abs()
                                            < 1e-6)
                                        || (step[0] == 0.0
                                            && (step[1] * (image.height as f64) - 1.0).abs()
                                                < 1e-6)) =>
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
                                let untinted_rgb =
                                    blend[0] == 255 && blend[1] == 255 && blend[2] == 255;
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
                                    let mut r =
                                        (((u64::from(sum[0] * 2 + taps)) * recip_m) >> 32) as u8;
                                    let mut g =
                                        (((u64::from(sum[1] * 2 + taps)) * recip_m) >> 32) as u8;
                                    let mut b =
                                        (((u64::from(sum[2] * 2 + taps)) * recip_m) >> 32) as u8;
                                    let mut a =
                                        (((u64::from(sum[3] * 2 + taps)) * recip_m) >> 32) as u8;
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
                                        blend_over_swar(
                                            d,
                                            rgba_to_lanes([r, g, b, a]) * a64,
                                            255 - a64,
                                        );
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
                                        let cx = ((u_clamped * img_w_f).floor() as i64)
                                            .clamp(0, max_x)
                                            as isize;
                                        col_lo.push((cx + start_shift) as usize);
                                    }
                                    let consecutive =
                                        count > 0 && col_lo.windows(2).all(|w| w[1] == w[0] + 1);
                                    let mut last_py: Option<usize> = None;
                                    for y in ys {
                                        let ly =
                                            (rel_ty + (f64::from(y) + 0.5) * id) / style.scale[1];
                                        if !(0.0..dh).contains(&ly) {
                                            continue;
                                        }
                                        let ty = if same_v { sy + ly } else { sy + ly * scale_v };
                                        if ty < 0.0 || ty >= img_h_f {
                                            continue;
                                        }
                                        let v_clamped = (ty * inv_img_h).clamp(0.0, 1.0 - 1e-7);
                                        let py = ((v_clamped * img_h_f).floor() as i64)
                                            .clamp(0, max_y)
                                            as usize;
                                        if last_py != Some(py) {
                                            last_py = Some(py);
                                            let srow_start = py * src_row_bytes;
                                            let src_row =
                                                &src_rgba[srow_start..srow_start + src_row_bytes];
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
                                        let dst_row =
                                            &mut self.pixels[drow_start..drow_start + count * 4];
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
                                                write_sum(
                                                    d,
                                                    [
                                                        a[0] - b[0],
                                                        a[1] - b[1],
                                                        a[2] - b[2],
                                                        a[3] - b[3],
                                                    ],
                                                );
                                            }
                                        } else {
                                            for (i, d) in dst_row.chunks_exact_mut(4).enumerate() {
                                                let lo = col_lo[i];
                                                let a = prefix[lo + taps_usize];
                                                let b = prefix[lo];
                                                write_sum(
                                                    d,
                                                    [
                                                        a[0] - b[0],
                                                        a[1] - b[1],
                                                        a[2] - b[2],
                                                        a[3] - b[3],
                                                    ],
                                                );
                                            }
                                        }
                                    }
                                } else {
                                    // Vertical O(1)-per-pixel box blur via sliding column sums.
                                    let mut px_off = Vec::with_capacity(count);
                                    for i in 0..count {
                                        let sx_f = tx_from_lx(lx_at(x_start + i as i32));
                                        let u_clamped = (sx_f * inv_img_w).clamp(0.0, 1.0 - 1e-7);
                                        let cx = ((u_clamped * img_w_f).floor() as i64)
                                            .clamp(0, max_x)
                                            as usize;
                                        px_off.push(cx * 4);
                                    }
                                    let mut col_sum = vec![[0u32; 4]; count];
                                    let mut prev_py: Option<i64> = None;
                                    for y in ys {
                                        let ly =
                                            (rel_ty + (f64::from(y) + 0.5) * id) / style.scale[1];
                                        if !(0.0..dh).contains(&ly) {
                                            continue;
                                        }
                                        let ty = if same_v { sy + ly } else { sy + ly * scale_v };
                                        if ty < 0.0 || ty >= img_h_f {
                                            continue;
                                        }
                                        let v_clamped = (ty * inv_img_h).clamp(0.0, 1.0 - 1e-7);
                                        let py =
                                            ((v_clamped * img_h_f).floor() as i64).clamp(0, max_y);
                                        if prev_py == Some(py) {
                                            // Reuse column sums for repeated vertical rows.
                                        } else if prev_py == Some(py - 1) {
                                            let sub_y = (py - 1 + i64::from(*start)).clamp(0, max_y)
                                                as usize;
                                            let add_y =
                                                (py + i64::from(*end)).clamp(0, max_y) as usize;
                                            if sub_y != add_y {
                                                let sub_row = &src_rgba[sub_y * src_row_bytes
                                                    ..sub_y * src_row_bytes + src_row_bytes];
                                                let add_row = &src_rgba[add_y * src_row_bytes
                                                    ..add_y * src_row_bytes + src_row_bytes];
                                                for (sum, &off) in
                                                    col_sum.iter_mut().zip(px_off.iter())
                                                {
                                                    sum[0] = sum[0] + u32::from(add_row[off])
                                                        - u32::from(sub_row[off]);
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
                                                let ky =
                                                    (py + i64::from(k)).clamp(0, max_y) as usize;
                                                let srow = &src_rgba[ky * src_row_bytes
                                                    ..ky * src_row_bytes + src_row_bytes];
                                                for (sum, &off) in
                                                    col_sum.iter_mut().zip(px_off.iter())
                                                {
                                                    sum[0] += u32::from(srow[off]);
                                                    sum[1] += u32::from(srow[off + 1]);
                                                    sum[2] += u32::from(srow[off + 2]);
                                                    sum[3] += u32::from(srow[off + 3]);
                                                }
                                            }
                                        }
                                        prev_py = Some(py);
                                        let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                                        let dst_row =
                                            &mut self.pixels[drow_start..drow_start + count * 4];
                                        for (d, &sum) in
                                            dst_row.chunks_exact_mut(4).zip(col_sum.iter())
                                        {
                                            write_sum(d, sum);
                                        }
                                    }
                                }
                                crate::profile::record(
                                    t_sh,
                                    "gfx.blit_shaded.BoxBlur_fast",
                                    area_px,
                                );
                                return;
                            }
                            PreparedShader::FakeDepth { extents, center_x }
                                if !self.raster.linear =>
                            {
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
                                let untinted_rgb =
                                    blend[0] == 255 && blend[1] == 255 && blend[2] == 255;

                                // Precompute per-column sampling & depth math (depends only on x).
                                // Entry: (src_x_byte, adj_x_byte, ds_scale, two_dist)
                                let mut cols: Vec<(usize, usize, f32, f32)> =
                                    Vec::with_capacity(count);
                                for i in 0..count {
                                    let sx_f = tx_from_lx(lx_at(x_start + i as i32));
                                    let px = (sx_f.floor() as i64).clamp(sx_min, sx_max) as usize;
                                    let atlas_u = sx_f * inv_img_w;
                                    let dx_c = atlas_u - cx;
                                    let adj_u = (dx_c * 1.05).clamp(-ext0, hi_ext) + cx;
                                    let adj_px = ((adj_u.clamp(0.0, 1.0 - 1e-7) * img_w_f)
                                        as usize)
                                        .min(img_w - 1);
                                    let sgn = (dx_c.abs() - ext1).signum();
                                    let ds_scale = (1.0 - sgn) as f32;
                                    let two_dist = (2.0 * (adj_u - atlas_u).abs()) as f32;
                                    cols.push((px * 4, adj_px * 4, ds_scale, two_dist));
                                }

                                let mut rows: Vec<(i32, usize)> =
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
                                        let dst_row =
                                            unsafe { dst_raw.row_slice_mut(drow_start, count * 4) };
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
                                            let out_a =
                                                ((ds - two_dist).max(0.0) + c2a).clamp(0.0, 1.0);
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
                                                    div255(
                                                        u32::from(src_rgba[srow + src_xb + 1]) * bg,
                                                    ),
                                                    div255(
                                                        u32::from(src_rgba[srow + src_xb + 2]) * bb,
                                                    ),
                                                )
                                            };
                                            let c2_k = c2a * (1.0 / 255.0);
                                            let r = ((sh_term + f32::from(c2r) * c2_k)
                                                .clamp(0.0, 1.0)
                                                * 255.0)
                                                .round()
                                                as u8;
                                            let g = ((sh_term + f32::from(c2g) * c2_k)
                                                .clamp(0.0, 1.0)
                                                * 255.0)
                                                .round()
                                                as u8;
                                            let b = ((sh_term + f32::from(c2b) * c2_k)
                                                .clamp(0.0, 1.0)
                                                * 255.0)
                                                .round()
                                                as u8;
                                            let rgba = [r, g, b, out_a_u8];
                                            if !blend_enabled {
                                                d.copy_from_slice(&rgba);
                                            } else if add_blend {
                                                let a32 = u32::from(out_a_u8);
                                                d[0] =
                                                    d[0].saturating_add(div255(u32::from(r) * a32));
                                                d[1] =
                                                    d[1].saturating_add(div255(u32::from(g) * a32));
                                                d[2] =
                                                    d[2].saturating_add(div255(u32::from(b) * a32));
                                                d[3] = d[3].saturating_add(div255(a32 * a32));
                                            } else if out_a_u8 == 255 {
                                                d.copy_from_slice(&rgba);
                                            } else {
                                                let a64 = u64::from(out_a_u8);
                                                blend_over_swar(
                                                    d,
                                                    rgba_to_lanes(rgba) * a64,
                                                    255 - a64,
                                                );
                                            }
                                        }
                                    }
                                };
                                if area_px >= 32_768 && rows.len() >= 24 {
                                    parallel_pool::parallel_for(rows.len(), 24, &process_rows);
                                } else {
                                    process_rows(0, rows.len());
                                }
                                crate::profile::record(
                                    t_sh,
                                    "gfx.blit_shaded.FakeDepth_fast",
                                    area_px,
                                );
                                return;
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
                                    crate::profile::record(
                                        t_sh,
                                        "gfx.blit_shaded.Prophecy_fast",
                                        area_px,
                                    );
                                    return;
                                }
                                let t_val = *time;
                                let pulse = (0.4 * (1.0 + (t_val * 0.1).sin())) as f32;
                                let col_f = *col;
                                let col_255 = [
                                    col_f[0] * (1.0 / 255.0),
                                    col_f[1] * (1.0 / 255.0),
                                    col_f[2] * (1.0 / 255.0),
                                ];
                                let col_pulse_255 =
                                    [col_255[0] * pulse, col_255[1] * pulse, col_255[2] * pulse];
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
                                let mut cols: Vec<(usize, usize, usize)> =
                                    Vec::with_capacity(count);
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
                                        let dst_row =
                                            unsafe { dst_raw.row_slice_mut(drow_start, count * 4) };
                                        for (d, &(src_xb, x1, x2)) in
                                            dst_row.chunks_exact_mut(4).zip(cols.iter())
                                        {
                                            let sa = src_rgba[srow + src_xb + 3];
                                            if sa == 0 {
                                                if !blend_enabled {
                                                    d.copy_from_slice(&[0, 0, 0, 0]);
                                                }
                                                continue;
                                            }
                                            let out_a_u8 = ((f32::from(sa) * a_scale)
                                                .clamp(0.0, 255.0))
                                            .round()
                                                as u8;
                                            if blend_enabled && out_a_u8 == 0 {
                                                continue;
                                            }
                                            let (mut r_f, mut g_f, mut b_f) =
                                                if let Some(t1) = s1_rgba {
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
                                                d[0] =
                                                    d[0].saturating_add(div255(u32::from(r) * a32));
                                                d[1] =
                                                    d[1].saturating_add(div255(u32::from(g) * a32));
                                                d[2] =
                                                    d[2].saturating_add(div255(u32::from(b) * a32));
                                                d[3] = d[3].saturating_add(div255(a32 * a32));
                                            } else if out_a_u8 == 255 {
                                                d.copy_from_slice(&rgba);
                                            } else {
                                                let a64 = u64::from(out_a_u8);
                                                blend_over_swar(
                                                    d,
                                                    rgba_to_lanes(rgba) * a64,
                                                    255 - a64,
                                                );
                                            }
                                        }
                                    }
                                };
                                if area_px >= 32_768 && rows.len() >= 24 {
                                    parallel_pool::parallel_for(rows.len(), 24, &process_rows);
                                } else {
                                    process_rows(0, rows.len());
                                }
                                crate::profile::record(
                                    t_sh,
                                    "gfx.blit_shaded.Prophecy_fast",
                                    area_px,
                                );
                                return;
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
                                let mut cols: Vec<(f64, usize, usize, f32, f32, f32)> =
                                    Vec::with_capacity(count);
                                for i in 0..count {
                                    let sx_f = tx_from_lx(lx_at(x_start + i as i32));
                                    let atlas_u = sx_f * inv_img_w;
                                    let u = (atlas_u - uvs_val[0]) / uvs_val[2];
                                    let (u1, u2) = if is_alt {
                                        (
                                            ((pos_off[0] + time_val * 0.008 + u) * res_val[0])
                                                .rem_euclid(1.0),
                                            ((pos_off[0] - time_val * 0.009 + u) * res_val[0])
                                                .rem_euclid(1.0),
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
                                    cols.push((
                                        u,
                                        x1,
                                        x2,
                                        tr2 * falloff,
                                        tg2 * falloff,
                                        tb2 * falloff,
                                    ));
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
                                            ((pos_off[1] + (time_val + fall_val) * 0.005 + v)
                                                * res_val[1])
                                                .rem_euclid(1.0),
                                            ((pos_off[1] + (time_val + fall_val) * 0.007 + v)
                                                * res_val[1])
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
                                    let r1 =
                                        ((sv1 * img_h_f) as usize).min(img_h - 1) * src_row_bytes;
                                    let r2 =
                                        ((sv2 * img_h_f) as usize).min(img_h - 1) * src_row_bytes;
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
                                        let dst_row =
                                            unsafe { dst_raw.row_slice_mut(d_off, row_bytes) };
                                        if !blend_enabled {
                                            for (d, &(u, x1, x2, kr, kg, kb)) in
                                                dst_row.chunks_exact_mut(4).zip(cols_ref.iter())
                                            {
                                                let r = (f32::from(
                                                    u16::from(srow1[x1]) + u16::from(srow2[x2]),
                                                ) * kr)
                                                    .clamp(0.0, 255.0)
                                                    .round()
                                                    as u8;
                                                let g = (f32::from(
                                                    u16::from(srow1[x1 + 1])
                                                        + u16::from(srow2[x2 + 1]),
                                                ) * kg)
                                                    .clamp(0.0, 255.0)
                                                    .round()
                                                    as u8;
                                                let b = (f32::from(
                                                    u16::from(srow1[x1 + 2])
                                                        + u16::from(srow2[x2 + 2]),
                                                ) * kb)
                                                    .clamp(0.0, 255.0)
                                                    .round()
                                                    as u8;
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
                                                    let r = (f32::from(
                                                        u16::from(srow1[x1]) + u16::from(srow2[x2]),
                                                    ) * kr)
                                                        .clamp(0.0, 255.0)
                                                        .round()
                                                        as u8;
                                                    let g = (f32::from(
                                                        u16::from(srow1[x1 + 1])
                                                            + u16::from(srow2[x2 + 1]),
                                                    ) * kg)
                                                        .clamp(0.0, 255.0)
                                                        .round()
                                                        as u8;
                                                    let b = (f32::from(
                                                        u16::from(srow1[x1 + 2])
                                                            + u16::from(srow2[x2 + 2]),
                                                    ) * kb)
                                                        .clamp(0.0, 255.0)
                                                        .round()
                                                        as u8;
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
                                                    let r = (f32::from(
                                                        u16::from(srow1[x1]) + u16::from(srow2[x2]),
                                                    ) * kr)
                                                        .clamp(0.0, 255.0)
                                                        .round()
                                                        as u8;
                                                    let g = (f32::from(
                                                        u16::from(srow1[x1 + 1])
                                                            + u16::from(srow2[x2 + 1]),
                                                    ) * kg)
                                                        .clamp(0.0, 255.0)
                                                        .round()
                                                        as u8;
                                                    let b = (f32::from(
                                                        u16::from(srow1[x1 + 2])
                                                            + u16::from(srow2[x2 + 2]),
                                                    ) * kb)
                                                        .clamp(0.0, 255.0)
                                                        .round()
                                                        as u8;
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
                                crate::profile::record(
                                    t_sh,
                                    "gfx.blit_shaded.FountainEffect_fast",
                                    area_px,
                                );
                                return;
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
                                let untinted_rgb =
                                    blend[0] == 255 && blend[1] == 255 && blend[2] == 255;
                                let out_col = *col;
                                let [step_u, step_v] = *step;
                                let sx_min_u = sx_min as usize;
                                let sx_max_u = sx_max as usize;
                                let sy_min_u = sy_min as usize;
                                let sy_max_u = sy_max as usize;

                                let mut cols: Vec<(usize, usize, usize)> =
                                    Vec::with_capacity(count);
                                for i in 0..count {
                                    let sx_f = tx_from_lx(lx_at(x_start + i as i32));
                                    let cx = (sx_f as usize).clamp(sx_min_u, sx_max_u) * 4;
                                    let au = sx_f * inv_img_w;
                                    let xp = (((au + step_u).clamp(0.0, 1.0 - 1e-7) * img_w_f)
                                        as usize)
                                        .min(img_w - 1)
                                        * 4;
                                    let xm = (((au - step_u).clamp(0.0, 1.0 - 1e-7) * img_w_f)
                                        as usize)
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
                                    let cy =
                                        (ty as usize).clamp(sy_min_u, sy_max_u) * src_row_bytes;
                                    let av = ty * inv_img_h;
                                    let yp = (((av + step_v).clamp(0.0, 1.0 - 1e-7) * img_h_f)
                                        as usize)
                                        .min(img_h - 1)
                                        * src_row_bytes;
                                    let ym = (((av - step_v).clamp(0.0, 1.0 - 1e-7) * img_h_f)
                                        as usize)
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
                                        let dst_row =
                                            unsafe { dst_raw.row_slice_mut(d_off, row_bytes) };
                                        for (d, &(cx, xp, xm)) in
                                            dst_row.chunks_exact_mut(4).zip(cols_ref.iter())
                                        {
                                            let bo = r0 + cx;
                                            let sa = src_rgba[bo + 3];
                                            let oa = if ba_u8 == 255 {
                                                sa
                                            } else {
                                                div255(u32::from(sa) * ba)
                                            };
                                            let rgba = if oa != 0 {
                                                let (r, g, b) = if untinted_rgb {
                                                    (
                                                        src_rgba[bo],
                                                        src_rgba[bo + 1],
                                                        src_rgba[bo + 2],
                                                    )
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
                                                d[0] = d[0].saturating_add(div255(
                                                    u32::from(rgba[0]) * a32,
                                                ));
                                                d[1] = d[1].saturating_add(div255(
                                                    u32::from(rgba[1]) * a32,
                                                ));
                                                d[2] = d[2].saturating_add(div255(
                                                    u32::from(rgba[2]) * a32,
                                                ));
                                                d[3] = d[3].saturating_add(div255(
                                                    u32::from(rgba[3]) * a32,
                                                ));
                                            } else if rgba[3] == 255 {
                                                d.copy_from_slice(&rgba);
                                            } else {
                                                let a64 = u64::from(rgba[3]);
                                                blend_over_swar(
                                                    d,
                                                    rgba_to_lanes(rgba) * a64,
                                                    255 - a64,
                                                );
                                            }
                                        }
                                    }
                                };
                                if area_px >= 32_768 && rows_ref.len() >= 24 {
                                    parallel_pool::parallel_for(rows_ref.len(), 24, &process_rows);
                                } else {
                                    process_rows(0, rows_ref.len());
                                }
                                crate::profile::record(
                                    t_sh,
                                    "gfx.blit_shaded.Outline_fast",
                                    area_px,
                                );
                                return;
                            }
                            _ => {}
                        }
                    }
                }
            }
        }

        // General shaded path with scanline-clipped incremental affine stepping & parallel rows
        let [ia, ib, ic, id, itx, ity] = self.projection.inverse_matrix();
        let inv_sx = 1.0 / style.scale[0];
        let inv_sy = 1.0 / style.scale[1];
        let dlx_dx = (ia * cos - ic * sin) * inv_sx;
        let dlx_dy = (ib * cos - id * sin) * inv_sx;
        let dly_dx = (ia * sin + ic * cos) * inv_sy;
        let dly_dy = (ib * sin + id * cos) * inv_sy;

        let x0_f = f64::from(xs.start) + 0.5;
        let y0_f = f64::from(ys.start) + 0.5;
        let row_wx0 = ia * x0_f + ib * y0_f + itx;
        let row_wy0 = ic * x0_f + id * y0_f + ity;
        let rx0 = row_wx0 - style.position[0];
        let ry0 = row_wy0 - style.position[1];
        let row_lx0 = (rx0 * cos - ry0 * sin) * inv_sx - local_x;
        let row_ly0 = (rx0 * sin + ry0 * cos) * inv_sy - local_y;
        let same_u = sw == dw;
        let same_v = sh == dh;
        let scale_u = sw / dw;
        let scale_v = sh / dh;

        let skip_transparent = normal_blend && !shader.needs_transparent_pixels();
        let linear = self.raster.linear;
        let mut raster = self.raster;
        let base_alpha_test = raster.alpha_test && shader.alpha_tests_base();
        let base_alpha_ref = raster.alpha_ref;
        if base_alpha_test {
            raster.alpha_test = false;
        }
        let has_grad = style.gradient.is_some();
        let stride = self.width as usize;
        let dx0 = xs.start as usize;
        let count = (xs.end - xs.start) as usize;
        let img_w_f = image.width as f64;
        let img_h_f = image.height as f64;
        let inv_img_w = 1.0 / (image.width.max(1) as f64);
        let inv_img_h = 1.0 / (image.height.max(1) as f64);
        let sx_min_u = sx.floor().max(0.0) as usize;
        let sx_max_u = ((sx + sw).ceil() as usize)
            .saturating_sub(1)
            .min(image.width.saturating_sub(1));
        let sy_min_u = sy.floor().max(0.0) as usize;
        let sy_max_u = ((sy + sh).ceil() as usize)
            .saturating_sub(1)
            .min(image.height.saturating_sub(1));
        let nearest_valid = !linear
            && image.width > 0
            && image.height > 0
            && sx_min_u <= sx_max_u
            && sy_min_u <= sy_max_u;

        let y_start = ys.start;
        let ys_len = (ys.end - ys.start) as usize;
        let dst_raw = SendMutPixels {
            ptr: self.pixels.as_mut_ptr(),
            len: self.pixels.len(),
        };
        let process_rows = |r_start: usize, r_end: usize| {
            for ri in r_start..r_end {
                let y = y_start + ri as i32;
                let f_ri = ri as f64;
                let r_lx = row_lx0 + f_ri * dlx_dy;
                let r_ly = row_ly0 + f_ri * dly_dy;
                let Some((lo, hi)) = clip_affine_span(r_lx, dlx_dx, dw, r_ly, dly_dx, dh, count)
                else {
                    continue;
                };
                let f_lo = lo as f64;
                let fy = f64::from(y) + 0.5;
                let mut lx = r_lx + f_lo * dlx_dx;
                let mut ly = r_ly + f_lo * dly_dx;
                let mut wx = row_wx0 + f_ri * ib + f_lo * ia;
                let mut wy = row_wy0 + f_ri * id + f_lo * ic;
                let mut fx = x0_f + f_lo;
                let row_start = (y as usize * stride + dx0 + lo) * 4;
                // SAFETY: Every `ri` corresponds to a strictly distinct `y`.
                let dst_row = unsafe { dst_raw.row_slice_mut(row_start, (hi - lo) * 4) };
                for d in dst_row.chunks_exact_mut(4) {
                    if lx >= 0.0 && lx < dw && ly >= 0.0 && ly < dh {
                        let sample_x = if same_u { sx + lx } else { sx + lx * scale_u };
                        let sample_y = if same_v { sy + ly } else { sy + ly * scale_v };
                        let sample_opt = if nearest_valid {
                            if sample_x >= 0.0
                                && sample_y >= 0.0
                                && sample_x < img_w_f
                                && sample_y < img_h_f
                            {
                                Some(image.pixel(
                                    (sample_x as usize).clamp(sx_min_u, sx_max_u),
                                    (sample_y as usize).clamp(sy_min_u, sy_max_u),
                                ))
                            } else {
                                None
                            }
                        } else {
                            image.sample([sample_x, sample_y], page.source, linear)
                        };
                        if let Some(sample) = sample_opt {
                            if !(skip_transparent && sample[3] == 0)
                                && !(base_alpha_test && sample[3] <= base_alpha_ref)
                            {
                                let tint = if has_grad {
                                    style.gradient.unwrap().rgba([dx + lx, dy + ly], blend[3])
                                } else {
                                    blend
                                };
                                if let Some(rgba) = shader.shade_pixel(ShadeInput {
                                    base: sample,
                                    tint,
                                    atlas_uv: [sample_x * inv_img_w, sample_y * inv_img_h],
                                    frag_coord: [fx, fy],
                                    world_pos: [wx, wy],
                                    normal: [0.0, 0.0, 1.0],
                                    base_img: Some(image),
                                    linear,
                                }) {
                                    raster.write(d, rgba);
                                }
                            }
                        }
                    }
                    lx += dlx_dx;
                    ly += dly_dx;
                    wx += ia;
                    wy += ic;
                    fx += 1.0;
                }
            }
        };
        if area_px >= 32_768 && ys_len >= 24 {
            parallel_pool::parallel_for(ys_len, 24, &process_rows);
        } else {
            process_rows(0, ys_len);
        }
        if t_sh.is_some() {
            let label = match shader {
                PreparedShader::Shoujo { .. } => "gfx.blit_shaded.gen.Shoujo",
                PreparedShader::ShadowBlend { .. } => "gfx.blit_shaded.gen.ShadowBlend",
                PreparedShader::ShadowBlendEvening { .. } => "gfx.blit_shaded.gen.ShadowEvening",
                PreparedShader::ForceFullAlpha => "gfx.blit_shaded.gen.ForceFullAlpha",
                PreparedShader::ForceColour { .. } => "gfx.blit_shaded.gen.ForceColour",
                PreparedShader::Lut { .. } => "gfx.blit_shaded.gen.Lut",
                PreparedShader::PalSwapper { .. } => "gfx.blit_shaded.gen.PalSwapper",
                PreparedShader::PaletteMapper { .. } => "gfx.blit_shaded.gen.PaletteMapper",
                PreparedShader::Tower { .. } => "gfx.blit_shaded.gen.Tower",
                PreparedShader::CastleReflect { .. } => "gfx.blit_shaded.gen.CastleReflect",
                PreparedShader::CastleReflectLayerBlend { .. } => {
                    "gfx.blit_shaded.gen.CastleReflectLB"
                }
                PreparedShader::ChromaticReflection { .. } => {
                    "gfx.blit_shaded.gen.ChromaticReflect"
                }
                PreparedShader::DepthMap { .. } => "gfx.blit_shaded.gen.DepthMap",
                PreparedShader::FakeDepth { .. } => "gfx.blit_shaded.gen.FakeDepth",
                PreparedShader::FakeDepthTower { .. } => "gfx.blit_shaded.gen.FakeDepthTower",
                PreparedShader::Crt1 { .. } => "gfx.blit_shaded.gen.Crt1",
                PreparedShader::Rainbow { .. } => "gfx.blit_shaded.gen.Rainbow",
                PreparedShader::BoxBlur { .. } => "gfx.blit_shaded.gen.BoxBlur",
                PreparedShader::FountainEffect { .. } => "gfx.blit_shaded.gen.FountainEffect",
                PreparedShader::Outline { .. } => "gfx.blit_shaded.gen.Outline",
                PreparedShader::BlurRadial { .. } => "gfx.blit_shaded.gen.BlurRadial",
                PreparedShader::BlurDirectional { .. } => "gfx.blit_shaded.gen.BlurDirectional",
                PreparedShader::Gaussian9 { .. } => "gfx.blit_shaded.gen.Gaussian9",
                PreparedShader::MotionBlur { .. } => "gfx.blit_shaded.gen.MotionBlur",
                PreparedShader::MotionBlurAngle { .. } => "gfx.blit_shaded.gen.MotionBlurAngle",
                PreparedShader::DistortionDonut { .. } => "gfx.blit_shaded.gen.DistortionDonut",
                PreparedShader::Prophecy { .. } => "gfx.blit_shaded.gen.Prophecy",
                PreparedShader::ProphecyLegend { .. } => "gfx.blit_shaded.gen.ProphecyLegend",
                PreparedShader::TintFilter { .. } => "gfx.blit_shaded.gen.TintFilter",
                PreparedShader::Steam { .. } => "gfx.blit_shaded.gen.Steam",
                PreparedShader::Tunnel { .. } => "gfx.blit_shaded.gen.Tunnel",
                PreparedShader::ChannelChange { .. } => "gfx.blit_shaded.gen.ChannelChange",
                PreparedShader::Ripple { .. } => "gfx.blit_shaded.gen.Ripple",
                PreparedShader::LinearAlpha => "gfx.blit_shaded.gen.LinearAlpha",
                PreparedShader::LinearAlphaMask => "gfx.blit_shaded.gen.LinearAlphaMask",
                PreparedShader::Fade { .. } => "gfx.blit_shaded.gen.Fade",
                PreparedShader::LevelCorrection { .. } => "gfx.blit_shaded.gen.LevelCorrection",
                PreparedShader::HueYiq { .. } => "gfx.blit_shaded.gen.HueYiq",
                PreparedShader::HslYiq { .. } => "gfx.blit_shaded.gen.HslYiq",
                PreparedShader::HsvTransform { .. } => "gfx.blit_shaded.gen.HsvTransform",
                PreparedShader::Dissolve { .. } => "gfx.blit_shaded.gen.Dissolve",
                PreparedShader::TexScroll { .. } => "gfx.blit_shaded.gen.TexScroll",
                _ => "gfx.blit_shaded.gen.Other",
            };
            crate::profile::record(t_sh, label, area_px);
        }
    }
}
