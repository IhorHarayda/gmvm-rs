mod fast_color;
mod fast_fx;
mod fast_lut_tower;

use super::canvas_draw::*;
use super::*;

#[derive(Clone)]
pub(super) struct ShadedBlitCtx<'a> {
    pub(super) image: ImageView<'a>,
    pub(super) style: &'a SpriteDraw,
    pub(super) dh: f64,
    pub(super) blend: [u8; 4],
    pub(super) add_blend: bool,
    pub(super) xs: std::ops::Range<i32>,
    pub(super) ys: std::ops::Range<i32>,
    pub(super) t_sh: Option<std::time::Instant>,
    pub(super) area_px: u64,
    pub(super) sx: f64,
    pub(super) sy: f64,
    pub(super) ia: f64,
    pub(super) id: f64,
    pub(super) itx: f64,
    pub(super) ity: f64,
    pub(super) rel_tx: f64,
    pub(super) rel_ty: f64,
    pub(super) same_u: bool,
    pub(super) same_v: bool,
    pub(super) scale_u: f64,
    pub(super) scale_v: f64,
    pub(super) src_w: i64,
    pub(super) src_h: i64,
    pub(super) sx_min: i64,
    pub(super) sx_max: i64,
    pub(super) sy_min: i64,
    pub(super) sy_max: i64,
    pub(super) x_start: i32,
    pub(super) dst_stride: usize,
    pub(super) src_stride: usize,
    pub(super) src_rgba: &'a [u8],
    pub(super) dx0: usize,
    pub(super) count: usize,
    pub(super) px_start_fp: i64,
    pub(super) dpx_dx: i64,
    pub(super) blend_enabled: bool,
    pub(super) ba: u32,
    pub(super) ba_u8: u8,
    pub(super) is_1to1_h: bool,
}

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
                        let blend_enabled = self.raster.blend;
                        let ba = u32::from(blend[3]);
                        let ba_u8 = blend[3];
                        let is_1to1_h = dpx_dx == 65536
                            && (px_start_fp >> 16) >= sx_min
                            && ((px_start_fp >> 16) + count as i64 - 1) <= sx_max;

                        let ctx = ShadedBlitCtx {
                            image,
                            style,
                            dh,
                            blend,
                            add_blend,
                            xs: xs.clone(),
                            ys: ys.clone(),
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
                        };
                        if self.blit_shaded_fast_color(&ctx, shader)
                            || self.blit_shaded_fast_lut_tower(&ctx, shader)
                            || self.blit_shaded_fast_fx(&ctx, shader)
                        {
                            return;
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
