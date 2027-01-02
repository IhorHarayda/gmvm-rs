use super::lut::sample_lut_general;
use super::math::*;
use super::{PreparedShader, ShadeInput};
use crate::raster::div255;

impl PreparedShader<'_> {
    /// Returns true if this shader may produce non-zero alpha even when the base texel at
    /// `atlas_uv` has `alpha == 0` (e.g., outlines, blurs, UV distortions, procedural fills).
    /// Returns true for shaders whose GLSL calls `DoAlphaTest(col)` on the raw
    /// texture sample before multiplying by `v_vColour` (e.g. `shd_pal_swapper`,
    /// `shd_grayscale_pal_swapper`).
    #[inline(always)]
    pub fn alpha_tests_base(&self) -> bool {
        matches!(
            self,
            Self::PalSwapper { .. } | Self::GrayscalePalSwapper { .. }
        )
    }

    #[inline(always)]
    pub fn needs_transparent_pixels(&self) -> bool {
        matches!(
            self,
            Self::Outline { .. }
                | Self::Footprint { .. }
                | Self::BoxBlur { .. }
                | Self::BlurDirectional { .. }
                | Self::BlurRadial { .. }
                | Self::Gaussian9 { .. }
                | Self::MotionBlur { .. }
                | Self::MotionBlurAngle { .. }
                | Self::Perspective
                | Self::DistortionDonut { .. }
                | Self::FakeDepth { .. }
                | Self::FakeDepthTower { .. }
                | Self::FountainEffect { .. }
                | Self::Steam { .. }
                | Self::CastleReflectLayerBlend { .. }
                | Self::WaterReflect { .. }
                | Self::Underwater { .. }
                | Self::Wobble { .. }
                | Self::Wind { .. }
                | Self::WindWave { .. }
                | Self::Ripple { .. }
                | Self::Pinwheel { .. }
                | Self::PlatDashBlend { .. }
                | Self::PaletteMapperWave { .. }
                | Self::Tunnel { .. }
                | Self::ChannelChange { .. }
                | Self::Crt1 { .. }
                | Self::Crt2 { .. }
                | Self::Cylinder { .. }
                | Self::Orb
                | Self::Tower { .. }
                | Self::Prophecy { .. }
                | Self::ProphecyLegend { .. }
                | Self::VideoYuv { .. }
        )
    }

    #[inline]
    pub fn shade_pixel(&self, input: ShadeInput<'_>) -> Option<[u8; 4]> {
        let ShadeInput {
            base,
            tint,
            atlas_uv,
            frag_coord,
            world_pos,
            normal,
            base_img,
            linear,
        } = input;
        match self {
            Self::Shoujo {
                time,
                app_surf_width,
                grad,
                bubl,
                star,
            } => {
                if base[3] == 0 {
                    return Some([0, 0, 0, 0]);
                }
                let fx = frag_coord[0];
                let fy = frag_coord[1];
                let inv_app_w = 1.0 / *app_surf_width;
                let mut rgb = [
                    f64::from(base[0]) / 255.0,
                    f64::from(base[1]) / 255.0,
                    f64::from(base[2]) / 255.0,
                ];
                if let Some(grad_img) = grad {
                    let grad_v = grad_img.as_view();
                    let grad_pos = (fx * inv_app_w + *time).rem_euclid(1.0);
                    let c0 = sample_wrap_rgb(grad_v, grad_pos, 0.0);
                    let c1 = sample_wrap_rgb(grad_v, grad_pos + 0.5 / 128.0, 0.0);
                    let mixp = (fx / (*app_surf_width / 128.0)).fract();
                    rgb = [
                        c0[0] + (c1[0] - c0[0]) * mixp,
                        c0[1] + (c1[1] - c0[1]) * mixp,
                        c0[2] + (c1[2] - c0[2]) * mixp,
                    ];
                }
                let edge = (-1.0 + (fx * inv_app_w).rem_euclid(1.0) * 2.0).abs() * 0.5;
                rgb[0] += edge;
                rgb[1] += edge;
                rgb[2] += edge;
                if let Some(bubl_img) = bubl {
                    let bv = bubl_img.as_view();
                    let b1 = sample_wrap_rgb(
                        bv,
                        fx * inv_app_w * 4.0 + *time * 1.25,
                        fy * inv_app_w * 4.0 + *time * 1.20,
                    );
                    let b2 = sample_wrap_rgb(
                        bv,
                        fx * inv_app_w * 4.0 + *time * 2.65,
                        fy * inv_app_w * 4.0 + *time * 2.60,
                    );
                    for i in 0..3 {
                        rgb[i] += b1[i] + b2[i] * 0.15;
                    }
                }
                if let Some(star_img) = star {
                    let sv = star_img.as_view();
                    let st = sample_wrap_rgb(
                        sv,
                        fx * inv_app_w * 4.0 + *time * 1.95,
                        fy * inv_app_w * 4.0 + *time * 1.90,
                    );
                    for i in 0..3 {
                        rgb[i] += st[i];
                    }
                }
                let [br, bg, bb, ba] = tint.map(|c| f64::from(c) / 255.0);
                Some([
                    ((rgb[0].clamp(0.0, 1.0) * br) * 255.0).round() as u8,
                    ((rgb[1].clamp(0.0, 1.0) * bg) * 255.0).round() as u8,
                    ((rgb[2].clamp(0.0, 1.0) * bb) * 255.0).round() as u8,
                    (f64::from(base[3]) * ba).round() as u8,
                ])
            }
            Self::ShadowBlend { col } => {
                let a = div255(u32::from(base[3]) * u32::from(tint[3]));
                let out_a = if a > 0 { a.min(col[3]) } else { 0 };
                Some([col[0], col[1], col[2], out_a])
            }
            Self::ShadowBlendEvening { col, pixelw } => {
                let mut out = mul_rgba(base, tint);
                let px = atlas_uv[0] - pixelw[0] * 6.0;
                let is_edge = if px < pixelw[1] {
                    true
                } else if let Some(img) = base_img {
                    let sx = px * img.width as f64;
                    let sy = atlas_uv[1] * img.height as f64;
                    img.sample(
                        [sx, sy],
                        [0.0, 0.0, img.width as f64, img.height as f64],
                        linear,
                    )
                    .is_none_or(|p| p[3] == 0)
                } else {
                    false
                };
                if is_edge {
                    out[0] = col[0];
                    out[1] = col[1];
                    out[2] = col[2];
                    if out[3] > 0 {
                        out[3] = out[3].min(col[3]);
                    }
                }
                Some(out)
            }
            Self::ForceFullAlpha => {
                let mut out = mul_rgba(base, tint);
                if out[3] > 0 {
                    out[3] = 255;
                }
                Some(out)
            }
            Self::ForceColour { rgb } => {
                let a = u32::from(base[3]);
                let out_a = div255(a * u32::from(tint[3]));
                Some([
                    div255(u32::from(rgb[0]) * a),
                    div255(u32::from(rgb[1]) * a),
                    div255(u32::from(rgb[2]) * a),
                    out_a,
                ])
            }
            Self::Lut {
                strength,
                tex,
                region,
            } => {
                let lut_rgb =
                    sample_lut_general(tex.as_view(), *region, [base[0], base[1], base[2]]);
                let mixed = lerp_rgb_f32([base[0], base[1], base[2]], lut_rgb, *strength);
                Some(mul_rgba([mixed[0], mixed[1], mixed[2], base[3]], tint))
            }
            Self::PalSwapper { entries } => {
                if base[3] == 0 {
                    return Some([0, 0, 0, 0]);
                }
                let mut col = base;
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
                Some(mul_rgba(col, tint))
            }
            Self::PaletteMapper {
                entries,
                blend,
                simple,
            } => {
                if base[3] < 3 {
                    return None;
                }
                let mut rgb = [base[0], base[1], base[2]];
                let mut matched = false;
                for &(src_rgb, mapped_rgb) in entries {
                    if rgb[0].abs_diff(src_rgb[0]) <= 1
                        && rgb[1].abs_diff(src_rgb[1]) <= 1
                        && rgb[2].abs_diff(src_rgb[2]) <= 1
                    {
                        rgb = if *simple {
                            lerp_rgb_f32(mapped_rgb, rgb, *blend)
                        } else {
                            mapped_rgb
                        };
                        matched = true;
                        break;
                    }
                }
                if !matched && !*simple {
                    rgb = lerp_rgb_f32([0, 0, 0], rgb, *blend);
                }
                Some(mul_rgba([rgb[0], rgb[1], rgb[2], base[3]], tint))
            }
            Self::Alpha { max_a } => {
                let mut out = mul_rgba(base, tint);
                out[3] = out[3].min(*max_a);
                Some(out)
            }
            Self::AlphaCeil => {
                let mut out = mul_rgba(base, tint);
                if out[3] > 0 {
                    out[3] = 255;
                }
                Some(out)
            }
            Self::Grayscale => {
                let g = (0.21 * f32::from(base[0])
                    + 0.71 * f32::from(base[1])
                    + 0.07 * f32::from(base[2]))
                .round()
                .clamp(0.0, 255.0) as u8;
                Some([g, g, g, base[3]])
            }
            Self::GrayscaleFade { fade } => {
                let out = mul_rgba(base, tint);
                let g =
                    0.21 * f32::from(out[0]) + 0.72 * f32::from(out[1]) + 0.07 * f32::from(out[2]);
                let f = *fade;
                let inv = 1.0 - f;
                Some([
                    (g * inv + f32::from(out[0]) * f).round().clamp(0.0, 255.0) as u8,
                    (g * inv + f32::from(out[1]) * f).round().clamp(0.0, 255.0) as u8,
                    (g * inv + f32::from(out[2]) * f).round().clamp(0.0, 255.0) as u8,
                    out[3],
                ])
            }
            Self::Recolour => {
                let g = (0.21 * f32::from(base[0])
                    + 0.71 * f32::from(base[1])
                    + 0.07 * f32::from(base[2]))
                .round()
                .clamp(0.0, 255.0) as u8;
                Some(mul_rgba([g, g, g, base[3]], tint))
            }
            Self::Invert => {
                let out = mul_rgba(base, tint);
                Some([255 - out[0], 255 - out[1], 255 - out[2], out[3]])
            }
            Self::Tone {
                saturation,
                brightness,
                tone_factor,
                tone_dark,
                tone_light,
            } => {
                let r = f32::from(base[0]) / 255.0;
                let g = f32::from(base[1]) / 255.0;
                let b = f32::from(base[2]) / 255.0;
                let lum = r * 0.3 + g * 0.59 + b * 0.11;
                let inv_sat = 1.0 - *saturation;
                let inv_tf = 1.0 - *tone_factor;
                let mut out_rgb = [0u8; 3];
                let ch = [r, g, b];
                for i in 0..3 {
                    let base_c = lum * inv_sat + ch[i] * *saturation;
                    let tone_c = tone_dark[i] * (1.0 - lum) + tone_light[i] * lum;
                    let toned = base_c * (inv_tf + tone_c * *tone_factor) * *brightness;
                    out_rgb[i] = f32_to_u8(toned);
                }
                Some([out_rgb[0], out_rgb[1], out_rgb[2], base[3]])
            }
            Self::OverlayBlend => {
                let overlay = |b: u8, t: u8| -> u8 {
                    let bf = f32::from(b) / 255.0;
                    let tf = f32::from(t) / 255.0;
                    let v = if bf <= 0.5 {
                        2.0 * bf * tf
                    } else {
                        1.0 - 2.0 * (1.0 - bf) * (1.0 - tf)
                    };
                    f32_to_u8(v)
                };
                Some([
                    overlay(base[0], tint[0]),
                    overlay(base[1], tint[1]),
                    overlay(base[2], tint[2]),
                    div255(u32::from(base[3]) * u32::from(tint[3])),
                ])
            }
            Self::ScreenBlend => {
                let screen = |b: u8, t: u8| -> u8 {
                    let inv_b = 255 - u32::from(b);
                    let inv_t = 255 - u32::from(t);
                    255 - div255(inv_b * inv_t)
                };
                Some([
                    screen(base[0], tint[0]),
                    screen(base[1], tint[1]),
                    screen(base[2], tint[2]),
                    div255(u32::from(base[3]) * u32::from(tint[3])),
                ])
            }
            Self::BrightnessToAlpha => {
                let bright = (u32::from(base[0]) + u32::from(base[1]) + u32::from(base[2])) / 3;
                let a = div255(u32::from(base[3]) * u32::from(tint[3]));
                Some([tint[0], tint[1], tint[2], div255(u32::from(a) * bright)])
            }
            Self::FadeToBlack {
                starty,
                endy,
                starta,
                enda,
                fadeamount,
                col,
            } => {
                let out = mul_rgba(base, tint);
                let v = atlas_uv[1] as f32;
                let faded = *starty + (*endy - *starty) * v;
                let factor = (1.0 - faded) * *fadeamount;
                let a_scale = *starta + (*enda - *starta) * (*fadeamount * v);
                Some([
                    f32_to_u8((f32::from(out[0]) / 255.0) * (1.0 + (col[0] - 1.0) * factor)),
                    f32_to_u8((f32::from(out[1]) / 255.0) * (1.0 + (col[1] - 1.0) * factor)),
                    f32_to_u8((f32::from(out[2]) / 255.0) * (1.0 + (col[2] - 1.0) * factor)),
                    f32_to_u8((f32::from(out[3]) / 255.0) * a_scale),
                ])
            }
            Self::Chromakey {
                key_u,
                key_v,
                similarity,
            } => {
                if base[3] == 0 {
                    return None;
                }
                let (u, v) = rgb_to_yuv_uv(
                    f32::from(base[0]) / 255.0,
                    f32::from(base[1]) / 255.0,
                    f32::from(base[2]) / 255.0,
                );
                let dist = (u - *key_u).hypot(v - *key_v);
                let sim = *similarity + 0.001;
                let t = ((dist - sim) / sim).clamp(0.0, 1.0);
                let mask_alpha = (1.0 - t.powf(1.5).clamp(0.0, 1.0)).clamp(0.0, 1.0);
                Some([255, 255, 255, f32_to_u8(mask_alpha)])
            }
            Self::Saturation { position } => {
                let r = f32::from(base[0]) / 255.0;
                let g = f32::from(base[1]) / 255.0;
                let mut b = f32::from(base[2]) / 255.0;
                let max_c = r.max(g).max(b);
                let min_c = r.min(g).min(b);
                if max_c > 0.0 {
                    let sat = 1.0 - min_c / max_c;
                    if sat > 0.0 {
                        b = (max_c - (max_c - b) / sat * (sat + *position)).clamp(0.0, max_c);
                    }
                }
                Some(mul_rgba([base[0], base[1], f32_to_u8(b), base[3]], tint))
            }
            Self::ColorMask { uv } => {
                let mask_rgb = if let Some(img) = base_img {
                    let p = img
                        .sample(
                            [uv[0] * img.width as f64, uv[1] * img.height as f64],
                            [0.0, 0.0, img.width as f64, img.height as f64],
                            linear,
                        )
                        .unwrap_or([0, 0, 0, 0]);
                    [p[0], p[1], p[2]]
                } else {
                    [255, 255, 255]
                };
                Some([
                    div255(u32::from(tint[0]) * u32::from(mask_rgb[0])),
                    div255(u32::from(tint[1]) * u32::from(mask_rgb[1])),
                    div255(u32::from(tint[2]) * u32::from(mask_rgb[2])),
                    div255(u32::from(base[3]) * u32::from(tint[3])),
                ])
            }
            Self::TintFilter { col } => {
                let out = mul_rgba(base, tint);
                Some([
                    f32_to_u8((f32::from(out[0]) / 255.0) * col[0]),
                    f32_to_u8((f32::from(out[1]) / 255.0) * col[1]),
                    f32_to_u8((f32::from(out[2]) / 255.0) * col[2]),
                    f32_to_u8((f32::from(out[3]) / 255.0) * col[3]),
                ])
            }
            Self::AlphaFloor => {
                let mut out = mul_rgba(base, tint);
                out[3] = if out[3] == 255 { 255 } else { 0 };
                Some(out)
            }
            Self::Fade { alpha } => {
                let mut out = mul_rgba(base, tint);
                out[3] = f32_to_u8((f32::from(out[3]) / 255.0) * *alpha);
                Some(out)
            }
            Self::LinearAlpha => {
                let out = mul_rgba(base, tint);
                let a = (f32::from(base[3]) / 255.0 - 1.0 + f32::from(tint[3]) / 255.0).max(0.0);
                Some([out[0], out[1], out[2], f32_to_u8(a)])
            }
            Self::LinearAlphaMask => {
                let br = f32::from(base[0]) / 255.0;
                let ba = f32::from(base[3]) / 255.0;
                let ta = f32::from(tint[3]) / 255.0;
                let a = (br * ba - 1.0 + ta).max(0.0);
                Some([tint[0], tint[1], tint[2], f32_to_u8(a)])
            }
            Self::LuminosityToTransparency => {
                let out_a = f32::from(div255(u32::from(base[3]) * u32::from(tint[3]))) / 255.0;
                let lum =
                    (f32::from(base[0]) + f32::from(base[1]) + f32::from(base[2])) / (3.0 * 255.0);
                Some([0, 0, 0, f32_to_u8((1.0 - lum) * out_a)])
            }
            Self::Desaturation { amount } => {
                let r = f32::from(base[0]) / 255.0;
                let g = f32::from(base[1]) / 255.0;
                let b = f32::from(base[2]) / 255.0;
                let lum = 0.299 * r + 0.587 * g + 0.114 * b;
                let d = *amount;
                let inv = 1.0 - d;
                let col = [
                    f32_to_u8(r * inv + lum * d),
                    f32_to_u8(g * inv + lum * d),
                    f32_to_u8(b * inv + lum * d),
                    base[3],
                ];
                Some(mul_rgba(col, tint))
            }
            Self::HueYiq { shift } => {
                let out = mul_rgba(base, tint);
                let [r, g, b] = [
                    f32::from(out[0]) / 255.0,
                    f32::from(out[1]) / 255.0,
                    f32::from(out[2]) / 255.0,
                ];
                let y = 0.299 * r + 0.587 * g + 0.114 * b;
                let i = 0.595716 * r - 0.274453 * g - 0.321263 * b;
                let q = 0.211456 * r - 0.522591 * g + 0.311135 * b;
                let hue = q.atan2(i) + *shift;
                let chroma = i.hypot(q);
                let i2 = chroma * hue.cos();
                let q2 = chroma * hue.sin();
                Some([
                    f32_to_u8(y + 0.9563 * i2 + 0.6210 * q2),
                    f32_to_u8(y - 0.2721 * i2 - 0.6474 * q2),
                    f32_to_u8(y - 1.1070 * i2 + 1.7046 * q2),
                    out[3],
                ])
            }
            Self::HslYiq { hsl } => {
                let out = mul_rgba(base, tint);
                let [r, g, b] = [
                    f32::from(out[0]) / 255.0,
                    f32::from(out[1]) / 255.0,
                    f32::from(out[2]) / 255.0,
                ];
                let y = 0.299 * r + 0.587 * g + 0.114 * b + hsl[2];
                let i = 0.595716 * r - 0.274453 * g - 0.321263 * b;
                let q = 0.211456 * r - 0.522591 * g + 0.311135 * b;
                let hue = q.atan2(i) + hsl[0] * std::f32::consts::PI;
                let chroma = i.hypot(q) + hsl[1];
                let i2 = chroma * hue.cos();
                let q2 = chroma * hue.sin();
                Some([
                    f32_to_u8(y + 0.9563 * i2 + 0.6210 * q2),
                    f32_to_u8(y - 0.2721 * i2 - 0.6474 * q2),
                    f32_to_u8(y - 1.1070 * i2 + 1.7046 * q2),
                    out[3],
                ])
            }
            Self::HsvTransform { mat } => {
                let out = mul_rgba(base, tint);
                let [r, g, b] = [
                    f32::from(out[0]) / 255.0,
                    f32::from(out[1]) / 255.0,
                    f32::from(out[2]) / 255.0,
                ];
                Some([
                    f32_to_u8(mat[0][0] * r + mat[0][1] * g + mat[0][2] * b),
                    f32_to_u8(mat[1][0] * r + mat[1][1] * g + mat[1][2] * b),
                    f32_to_u8(mat[2][0] * r + mat[2][1] * g + mat[2][2] * b),
                    out[3],
                ])
            }
            Self::RgbReplace {
                r: ir,
                g: ig,
                b: ib,
            } => {
                let out = mul_rgba(base, tint);
                let [r, g, b] = [
                    f32::from(out[0]) / 255.0,
                    f32::from(out[1]) / 255.0,
                    f32::from(out[2]) / 255.0,
                ];
                Some([
                    f32_to_u8(ir[0] * r + ig[0] * g + ib[0] * b),
                    f32_to_u8(ir[1] * r + ig[1] * g + ib[1] * b),
                    f32_to_u8(ir[2] * r + ig[2] * g + ib[2] * b),
                    out[3],
                ])
            }
            Self::RgbHsvShift { shift, wrap_sv } => {
                let out = mul_rgba(base, tint);
                let mut hsv = rgb_to_hsv_f32([
                    f32::from(out[0]) / 255.0,
                    f32::from(out[1]) / 255.0,
                    f32::from(out[2]) / 255.0,
                ]);
                hsv[0] = (hsv[0] + shift[0]).rem_euclid(1.0);
                if *wrap_sv {
                    hsv[1] = (hsv[1] + shift[1]).rem_euclid(1.0);
                    hsv[2] = (hsv[2] + shift[2]).rem_euclid(1.0);
                }
                let rgb = hsv_to_rgb_f32(hsv);
                Some([
                    f32_to_u8(rgb[0]),
                    f32_to_u8(rgb[1]),
                    f32_to_u8(rgb[2]),
                    out[3],
                ])
            }
            Self::RgbYiqMatShift { cos_s, sin_s } => {
                let out = mul_rgba(base, tint);
                let [r, g, b] = [
                    f32::from(out[0]) / 255.0,
                    f32::from(out[1]) / 255.0,
                    f32::from(out[2]) / 255.0,
                ];
                let y = 0.299 * r + 0.587 * g + 0.114 * b;
                let i = 0.596 * r - 0.274 * g - 0.322 * b;
                let q = 0.211 * r - 0.523 * g + 0.312 * b;
                let i2 = i * *cos_s + q * *sin_s;
                let q2 = -i * *sin_s + q * *cos_s;
                Some([
                    f32_to_u8(y + 0.956 * i2 + 0.621 * q2),
                    f32_to_u8(y - 0.272 * i2 - 0.647 * q2),
                    f32_to_u8(y - 1.106 * i2 + 1.703 * q2),
                    out[3],
                ])
            }
            Self::LevelCorrection {
                in_min,
                in_max,
                out_min,
                out_max,
            } => {
                let out = mul_rgba(base, tint);
                Some(std::array::from_fn(|i| {
                    let c = f32::from(out[i]) / 255.0;
                    let denom = in_max[i] - in_min[i];
                    let v = if denom.abs() < 1e-6 {
                        out_min[i]
                    } else {
                        out_min[i] + (c - in_min[i]) * (out_max[i] - out_min[i]) / denom
                    };
                    f32_to_u8(v)
                }))
            }
            Self::Rainbow { u0, inv_du, offset } => {
                let pos = (atlas_uv[0] as f32 - *u0) * *inv_du;
                let rgb = hsv_to_rgb_f32([(*offset + pos).rem_euclid(1.0), 1.0, 1.0]);
                Some(mul_rgba(
                    [
                        f32_to_u8(rgb[0]),
                        f32_to_u8(rgb[1]),
                        f32_to_u8(rgb[2]),
                        base[3],
                    ],
                    tint,
                ))
            }
            Self::DepthMap { top, modifier } => {
                let mut col = mul_rgba(base, tint);
                let comp = (f32::from(col[3]) / 255.0) * *modifier;
                if comp < *top || (col[0] == 0 && col[1] == 0 && col[2] == 0) {
                    col[3] = 0;
                } else if col[3] > 2 {
                    col[3] = 255;
                } else {
                    col[3] = 0;
                }
                Some(col)
            }
            Self::DepthMapTrippy {
                top,
                thickness,
                modifier,
            } => {
                let mut col = mul_rgba(base, tint);
                let comp = (f32::from(col[0]) / 255.0) * *modifier;
                if comp > *top || comp < *top - *thickness {
                    col[3] = 0;
                }
                Some(col)
            }
            Self::GrayscalePalSwapper { entries } => {
                if base[3] == 0 {
                    return Some([0, 0, 0, 0]);
                }
                for &(src_c, dst_c) in entries {
                    let dr = i32::from(base[0]) - i32::from(src_c[0]);
                    let dg = i32::from(base[1]) - i32::from(src_c[1]);
                    let db = i32::from(base[2]) - i32::from(src_c[2]);
                    let da = i32::from(base[3]) - i32::from(src_c[3]);
                    if dr * dr + dg * dg + db * db + da * da <= 1 {
                        return Some(mul_rgba(dst_c, tint));
                    }
                }
                let g = (0.3 * f32::from(base[0])
                    + 0.59 * f32::from(base[1])
                    + 0.11 * f32::from(base[2]))
                .round()
                .clamp(0.0, 255.0) as u8;
                Some(mul_rgba([g, g, g, base[3]], tint))
            }
            Self::GrayscaleSand {
                sands,
                sandcol,
                tol,
            } => {
                let r = f32::from(base[0]);
                let g = f32::from(base[1]);
                let b = f32::from(base[2]);
                let matched = sands.iter().any(|s| {
                    let dr = r - s[0];
                    let dg = g - s[1];
                    let db = b - s[2];
                    (dr * dr + dg * dg + db * db).sqrt() <= *tol
                });
                if matched {
                    Some([sandcol[0], sandcol[1], sandcol[2], base[3]])
                } else {
                    let lum = (0.3 * r + 0.59 * g + 0.11 * b).round().clamp(0.0, 255.0) as u8;
                    Some([lum, lum, lum, base[3]])
                }
            }
            Self::PaletteMapperWave {
                entries,
                blend,
                wave,
            } => {
                let shifted = if let Some(img) = base_img {
                    let du = (wave[0] + atlas_uv[1] * wave[2]).sin() * wave[1];
                    sample_uv_u8(img, atlas_uv[0] + du, atlas_uv[1], linear, false)
                } else {
                    base
                };
                if shifted[3] < 3 {
                    return None;
                }
                let mut rgb = [shifted[0], shifted[1], shifted[2]];
                let mut matched = false;
                for &(src_rgb, mapped_rgb) in entries {
                    if rgb[0].abs_diff(src_rgb[0]) <= 1
                        && rgb[1].abs_diff(src_rgb[1]) <= 1
                        && rgb[2].abs_diff(src_rgb[2]) <= 1
                    {
                        rgb = mapped_rgb;
                        matched = true;
                        break;
                    }
                }
                if !matched {
                    rgb = lerp_rgb_f32([0, 0, 0], rgb, *blend);
                }
                Some(mul_rgba([rgb[0], rgb[1], rgb[2], shifted[3]], tint))
            }
            Self::Outline { col, step } => {
                let orig = mul_rgba(base, tint);
                if orig[3] != 0 {
                    return Some(orig);
                }
                let Some(img) = base_img else {
                    return Some(orig);
                };
                let [sx, sy] = *step;
                let mut max_a = 0u8;
                for (dx, dy) in [
                    (sx, 0.0),
                    (-sx, 0.0),
                    (0.0, sy),
                    (0.0, -sy),
                    (sx, sy),
                    (sx, -sy),
                    (-sx, sy),
                    (-sx, -sy),
                ] {
                    let a = sample_uv_u8(img, atlas_uv[0] + dx, atlas_uv[1] + dy, linear, false)[3];
                    if a > max_a {
                        max_a = a;
                        if max_a == 255 {
                            break;
                        }
                    }
                }
                if max_a == 0 {
                    Some([0, 0, 0, 0])
                } else {
                    Some([col[0], col[1], col[2], max_a])
                }
            }
            Self::Footprint {
                shadow_col,
                texel_y,
            } => {
                let orig = mul_rgba(base, tint);
                if orig[3] != 0 {
                    return Some([shadow_col[0], shadow_col[1], shadow_col[2], 255]);
                }
                let Some(img) = base_img else {
                    return Some([0, 0, 0, 0]);
                };
                let above_a =
                    sample_uv_u8(img, atlas_uv[0], atlas_uv[1] - *texel_y, linear, false)[3];
                if above_a > 0 {
                    Some([shadow_col[0], shadow_col[1], shadow_col[2], 255])
                } else {
                    Some([0, 0, 0, 0])
                }
            }
            Self::BoxBlur { step, start, end } => {
                let Some(img) = base_img else {
                    return Some(mul_rgba(base, tint));
                };
                let count = (*end - *start + 1).max(1) as f32;
                let mut acc = [0.0f32; 4];
                for i in *start..=*end {
                    let fi = f64::from(i);
                    let s = sample_uv_f32(
                        img,
                        atlas_uv[0] + fi * step[0],
                        atlas_uv[1] + fi * step[1],
                        linear,
                        false,
                    );
                    for c in 0..4 {
                        acc[c] += s[c];
                    }
                }
                let avg = [
                    f32_to_u8(acc[0] / count),
                    f32_to_u8(acc[1] / count),
                    f32_to_u8(acc[2] / count),
                    f32_to_u8(acc[3] / count),
                ];
                Some(mul_rgba(avg, tint))
            }
            Self::BlurDirectional { delta, quality } => {
                let Some(img) = base_img else {
                    return Some(mul_rgba(base, tint));
                };
                let q = *quality as f64;
                let mut acc = [0.0f32; 4];
                for i in 0..*quality {
                    let p = i as f64 / q;
                    let s = sample_uv_f32(
                        img,
                        atlas_uv[0] + delta[0] * p,
                        atlas_uv[1] + delta[1] * p,
                        linear,
                        false,
                    );
                    for c in 0..4 {
                        acc[c] += s[c];
                    }
                }
                let inv = 1.0 / (*quality as f32);
                Some(mul_rgba(
                    [
                        f32_to_u8(acc[0] * inv),
                        f32_to_u8(acc[1] * inv),
                        f32_to_u8(acc[2] * inv),
                        f32_to_u8(acc[3] * inv),
                    ],
                    tint,
                ))
            }
            Self::BlurRadial {
                texel,
                radius,
                samples,
            } => {
                let Some(img) = base_img else {
                    return Some(mul_rgba(base, tint));
                };
                let scale = *radius / (*samples as f64).sqrt();
                let d0 = (atlas_uv[0] * 0.861340446 + atlas_uv[1] * 0.3840795681).cos();
                let rx = (d0 * 9517.1063).rem_euclid(1.0) - 0.5;
                let ry = (d0 * 4375.5453).rem_euclid(1.0) - 0.5;
                let rlen = rx.hypot(ry).max(1e-6);
                let mut rcx = (rx / rlen) * scale;
                let mut rcy = (ry / rlen) * scale;
                let mut cur_r = 1.0f64;
                let mut total_w = 0.0f32;
                let mut acc = [0.0f32; 4];
                for _ in 0..*samples {
                    cur_r += 1.0 / cur_r;
                    let nx = -0.7373688 * rcx + 0.6754904 * rcy;
                    let ny = -0.6754904 * rcx - 0.7373688 * rcy;
                    rcx = nx;
                    rcy = ny;
                    let su = atlas_uv[0] + rcx * texel[0] * (cur_r - 1.0);
                    let sv = atlas_uv[1] + rcy * texel[1] * (cur_r - 1.0);
                    let w = (1.0 / cur_r) as f32;
                    let s = sample_uv_f32(img, su, sv, linear, false);
                    total_w += w;
                    for c in 0..4 {
                        acc[c] += s[c] * w;
                    }
                }
                let inv = 1.0 / total_w.max(1e-6);
                Some(mul_rgba(
                    [
                        f32_to_u8(acc[0] * inv),
                        f32_to_u8(acc[1] * inv),
                        f32_to_u8(acc[2] * inv),
                        f32_to_u8(acc[3] * inv),
                    ],
                    tint,
                ))
            }
            Self::Gaussian9 { step } => {
                let Some(img) = base_img else {
                    return Some(base);
                };
                const W: [f32; 9] = [0.05, 0.09, 0.12, 0.15, 0.16, 0.15, 0.12, 0.09, 0.05];
                let mut acc = [0.0f32; 4];
                for (idx, &w) in W.iter().enumerate() {
                    let off = idx as f64 - 4.0;
                    let s = sample_uv_f32(
                        img,
                        atlas_uv[0] + off * step[0],
                        atlas_uv[1] + off * step[1],
                        linear,
                        false,
                    );
                    for c in 0..4 {
                        acc[c] += s[c] * w;
                    }
                }
                Some([
                    f32_to_u8(acc[0]),
                    f32_to_u8(acc[1]),
                    f32_to_u8(acc[2]),
                    f32_to_u8(acc[3]),
                ])
            }
            Self::MotionBlur { vec, samples } => {
                let Some(img) = base_img else {
                    return Some(mul_rgba(base, tint));
                };
                let half = (*samples as f64 - 1.0) * 0.5;
                let mut u = atlas_uv[0] - vec[0] * half;
                let mut v = atlas_uv[1] - vec[1] * half;
                let mut acc = [0.0f32; 4];
                for _ in 0..*samples {
                    let s = sample_uv_f32(img, u, v, linear, false);
                    for c in 0..4 {
                        acc[c] += s[c];
                    }
                    u += vec[0];
                    v += vec[1];
                }
                let inv = 1.0 / (*samples as f32);
                Some(mul_rgba(
                    [
                        f32_to_u8(acc[0] * inv),
                        f32_to_u8(acc[1] * inv),
                        f32_to_u8(acc[2] * inv),
                        f32_to_u8(acc[3] * inv),
                    ],
                    tint,
                ))
            }
            Self::MotionBlurAngle { step, samples } => {
                let Some(img) = base_img else {
                    return Some([base[0], base[1], base[2], 255]);
                };
                let mut acc = [0.0f32; 3];
                for i in 0..*samples {
                    let fi = i as f64;
                    let s = sample_uv_f32(
                        img,
                        atlas_uv[0] + step[0] * fi,
                        atlas_uv[1] + step[1] * fi,
                        linear,
                        false,
                    );
                    acc[0] += s[0];
                    acc[1] += s[1];
                    acc[2] += s[2];
                }
                let inv = 1.0 / (*samples as f32);
                Some([
                    f32_to_u8(acc[0] * inv),
                    f32_to_u8(acc[1] * inv),
                    f32_to_u8(acc[2] * inv),
                    255,
                ])
            }
            Self::Perspective => {
                let Some(img) = base_img else {
                    return Some(mul_rgba(base, tint));
                };
                let q = if normal[2].abs() < 1e-9 {
                    1.0
                } else {
                    normal[2]
                };
                let s = sample_uv_u8(img, normal[0] / q, normal[1] / q, linear, false);
                Some(mul_rgba(s, tint))
            }
            Self::Dissolve {
                tex,
                dissolve,
                edge,
                dissolve_uv,
                default_uv,
                c1,
                c2,
            } => {
                let conv_u = atlas_uv[0] - default_uv[0] + dissolve_uv[0];
                let conv_v = atlas_uv[1] - default_uv[1] + dissolve_uv[1];
                let dcol = sample_uv_f32(tex.as_view(), conv_u, conv_v, linear, false);
                let d_shift = (*dissolve * (1.0 + *edge)) - 1.0;
                let pix = mul_rgba(base, tint);
                let pix_a = f32::from(pix[3]) / 255.0;
                let cur_a = (dcol[0] + d_shift).min(pix_a);
                let rgb = if cur_a <= *edge {
                    let t = (cur_a / *edge).clamp(0.0, 1.0);
                    let inv = 1.0 - t;
                    [
                        f32_to_u8(c1[0] * inv + c2[0] * t),
                        f32_to_u8(c1[1] * inv + c2[1] * t),
                        f32_to_u8(c1[2] * inv + c2[2] * t),
                    ]
                } else {
                    [pix[0], pix[1], pix[2]]
                };
                let out_a = cur_a.ceil().min(pix_a).max(0.0);
                Some([rgb[0], rgb[1], rgb[2], f32_to_u8(out_a)])
            }
            Self::DistortionDonut { pos, donut } => {
                let Some(img) = base_img else {
                    return Some(mul_rgba(base, tint));
                };
                let vx = frag_coord[0] - pos[0];
                let vy = frag_coord[1] - pos[1];
                let dist = vx.hypot(vy);
                let angle = vy.atan2(-vx) / std::f64::consts::PI;
                let t = ((dist - donut[0]).clamp(0.0, donut[1].max(0.0)) / donut[1].max(1e-6))
                    * std::f64::consts::PI;
                let shift = t.sin() * donut[2] * angle.cos() * 0.1;
                let s = sample_uv_u8(img, atlas_uv[0] + shift, atlas_uv[1] + shift, linear, false);
                let mut out = mul_rgba(s, tint);
                let denom = (donut[0] + donut[1] * 0.5).max(1e-6);
                out[3] = f32_to_u8((f32::from(out[3]) / 255.0) * (dist / denom) as f32);
                Some(out)
            }
            Self::FakeDepth { extents, center_x } => {
                let Some(img) = base_img else {
                    return Some(mul_rgba(base, tint));
                };
                let dx_c = atlas_uv[0] - *center_x;
                let adj_u =
                    (dx_c * 1.05).clamp(-extents[0], extents[1].max(-extents[0])) + *center_x;
                let mut ds = sample_uv_f32(img, adj_u, atlas_uv[1], linear, false)[3];
                let sgn = (dx_c.abs() - extents[1]).signum();
                ds *= (1.0 - sgn) as f32;
                let col2 = mul_rgba(base, tint);
                let c2a = f32::from(col2[3]) / 255.0;
                let dist = (adj_u - atlas_uv[0]).abs() as f32;
                let shade = ds * (0.08 - 2.0 * dist);
                let out_a = ((ds - 2.0 * dist).max(0.0) + c2a).clamp(0.0, 1.0);
                Some([
                    f32_to_u8(shade * (1.0 - c2a) + (f32::from(col2[0]) / 255.0) * c2a),
                    f32_to_u8(shade * (1.0 - c2a) + (f32::from(col2[1]) / 255.0) * c2a),
                    f32_to_u8(shade * (1.0 - c2a) + (f32::from(col2[2]) / 255.0) * c2a),
                    f32_to_u8(out_a),
                ])
            }
            Self::FakeDepthTower { extents, offset } => {
                let Some(img) = base_img else {
                    return Some(mul_rgba(base, tint));
                };
                let dx_c = atlas_uv[0] - 0.5;
                let adj_u = (dx_c * *offset).clamp(-extents[0], extents[1].max(-extents[0])) + 0.5;
                let c1 = mul_rgba(sample_uv_u8(img, adj_u, atlas_uv[1], linear, false), tint);
                let mut ds = f32::from(c1[3]) / 255.0;
                let sgn = (dx_c.abs() - extents[1]).signum();
                ds *= (1.0 - sgn) as f32;
                let c2 = mul_rgba(base, tint);
                let c2a = f32::from(c2[3]) / 255.0;
                let dist = (adj_u - atlas_uv[0]).abs() as f32;
                let out_a = ((ds - 2.0 * dist).max(0.0) + c2a).clamp(0.0, 1.0);
                Some([
                    f32_to_u8(
                        (f32::from(c1[0]) / 255.0) * (1.0 - c2a) + (f32::from(c2[0]) / 255.0) * c2a,
                    ),
                    f32_to_u8(
                        (f32::from(c1[1]) / 255.0) * (1.0 - c2a) + (f32::from(c2[1]) / 255.0) * c2a,
                    ),
                    f32_to_u8(
                        (f32::from(c1[2]) / 255.0) * (1.0 - c2a) + (f32::from(c2[2]) / 255.0) * c2a,
                    ),
                    f32_to_u8(out_a),
                ])
            }
            Self::FountainEffect {
                time,
                fall,
                pos_offset,
                res,
                uvs,
                alt,
            } => {
                let Some(img) = base_img else {
                    return Some(mul_rgba(base, tint));
                };
                let u = (atlas_uv[0] - uvs[0]) / uvs[2];
                let v = (atlas_uv[1] - uvs[1]) / uvs[3];
                let (u1, v1, u2, v2) = if *alt {
                    (
                        ((pos_offset[0] + time * 0.008 + u) * res[0]).rem_euclid(1.0),
                        ((pos_offset[1] + (time + fall) * 0.005 + v) * res[1]).rem_euclid(1.0),
                        ((pos_offset[0] - time * 0.009 + u) * res[0]).rem_euclid(1.0),
                        ((pos_offset[1] + (time + fall) * 0.007 + v) * res[1]).rem_euclid(1.0),
                    )
                } else {
                    (
                        (pos_offset[0] + time * 0.008 + u).rem_euclid(1.0),
                        (pos_offset[1] + time * 0.005 + v).rem_euclid(1.0),
                        (pos_offset[0] - time * 0.009 + u).rem_euclid(1.0),
                        (pos_offset[1] + time * 0.007 + v).rem_euclid(1.0),
                    )
                };
                let s1 = sample_uv_f32(
                    img,
                    u1 * uvs[2] + uvs[0],
                    v1 * uvs[3] + uvs[1],
                    linear,
                    false,
                );
                let s2 = sample_uv_f32(
                    img,
                    u2 * uvs[2] + uvs[0],
                    v2 * uvs[3] + uvs[1],
                    linear,
                    false,
                );
                let tr = f32::from(tint[0]) / 255.0;
                let tg = f32::from(tint[1]) / 255.0;
                let tb = f32::from(tint[2]) / 255.0;
                let falloff = (1.0 - (u - 0.5).abs() * 0.75) as f32;
                let indent = 0.005;
                let wave = (time + v * 6.0).sin() * indent + indent;
                let a = if u > wave && u < 1.0 - wave {
                    1.0f32
                } else {
                    0.0f32
                };
                Some([
                    f32_to_u8((s1[0] + s2[0]) * tr * tr * falloff),
                    f32_to_u8((s1[1] + s2[1]) * tg * tg * falloff),
                    f32_to_u8((s1[2] + s2[2]) * tb * tb * falloff),
                    f32_to_u8(a),
                ])
            }
            Self::Steam {
                time,
                pos_offset,
                stretch,
                uvs,
            } => {
                let Some(img) = base_img else {
                    return Some([0, 0, 0, 0]);
                };
                let su = (atlas_uv[0] * stretch[0] - uvs[0]) / uvs[2];
                let sv = (atlas_uv[1] * stretch[1] - uvs[1]) / uvs[3];
                let puv1 = [
                    (pos_offset[0] + su + time * 0.003).rem_euclid(1.0),
                    (pos_offset[1] + sv + time * 0.002).rem_euclid(1.0),
                ];
                let puv2 = [
                    (pos_offset[0] + su - time * 0.002).rem_euclid(1.0),
                    (pos_offset[1] + sv + time * 0.001).rem_euclid(1.0),
                ];
                let su2 = (atlas_uv[0] - uvs[0]) / uvs[2];
                let sv2 = (atlas_uv[1] - uvs[1]) / uvs[3];
                let n1 = sample_uv_f32(
                    img,
                    puv1[0] * uvs[2] + uvs[0],
                    puv1[1] * uvs[3] + uvs[1],
                    linear,
                    false,
                )[0];
                let n2 = sample_uv_f32(
                    img,
                    puv2[0] * uvs[2] + uvs[0],
                    puv2[1] * uvs[3] + uvs[1],
                    linear,
                    false,
                )[0];
                let parabola = ((su2 - 0.5) * (su2 - 0.5) * 4.0) as f32;
                let n = ((n1 + n2) * (1.0 - sv2 as f32 * 1.25 + parabola)).clamp(0.0, 1.0);
                let s = 0.6 * n;
                Some([
                    f32_to_u8((f32::from(tint[0]) / 255.0) * s),
                    f32_to_u8((f32::from(tint[1]) / 255.0) * s),
                    f32_to_u8((f32::from(tint[2]) / 255.0) * s),
                    f32_to_u8((f32::from(tint[3]) / 255.0) * s),
                ])
            }
            Self::CastleReflect {
                shadowheight,
                pos_y,
            } => {
                if base[3] == 0 {
                    return Some([0, 0, 0, 0]);
                }
                let t = (((frag_coord[1] - *pos_y) / *shadowheight) * 2.0).clamp(0.65, 1.0) as f32;
                let ca = 0.6 * (f32::from(base[3]) / 255.0) * (1.0 - t);
                Some([
                    f32_to_u8((f32::from(tint[0]) / 255.0) * (f32::from(base[0]) / 255.0) * ca),
                    f32_to_u8((f32::from(tint[1]) / 255.0) * (f32::from(base[1]) / 255.0) * ca),
                    f32_to_u8((f32::from(tint[2]) / 255.0) * (f32::from(base[2]) / 255.0) * ca),
                    255,
                ])
            }
            Self::CastleReflectLayerBlend {
                obj_tex,
                mask_tex,
                obj_uvs,
                tile_uvs,
                mask_uvs,
                bounds,
            } => {
                let tile = if let Some(img) = base_img {
                    sample_uv_f32(
                        img,
                        tile_uvs[0] + atlas_uv[0] * tile_uvs[2],
                        tile_uvs[1] + atlas_uv[1] * tile_uvs[3],
                        linear,
                        false,
                    )
                } else {
                    [0.0; 4]
                };
                let rx = frag_coord[0] / 640.0;
                let ry = frag_coord[1] / 480.0;
                let obj = if let Some(ot) = obj_tex {
                    sample_uv_f32(
                        ot.as_view(),
                        obj_uvs[0] + obj_uvs[2] * rx,
                        obj_uvs[1] + obj_uvs[3] * ry,
                        linear,
                        false,
                    )
                } else {
                    [0.0; 4]
                };
                let va = f32::from(tint[3]) / 255.0;
                let keep_tile = if obj[3] > 0.0 { 0.0f32 } else { 1.0f32 };
                let mut out = [
                    tile[0] * va * keep_tile + obj[0] * va,
                    tile[1] * va * keep_tile + obj[1] * va,
                    tile[2] * va * keep_tile + obj[2] * va,
                    tile[3] * va + obj[3] * va,
                ];
                if let Some(mt) = mask_tex {
                    let mx = rx * bounds[2] + bounds[0];
                    let my = ry * bounds[3] + bounds[1];
                    let ma = sample_uv_f32(
                        mt.as_view(),
                        mask_uvs[0] + mask_uvs[2] * mx,
                        mask_uvs[1] + mask_uvs[3] * my,
                        linear,
                        false,
                    )[3];
                    let inv = 1.0 - ma;
                    for c in &mut out {
                        *c *= inv;
                    }
                }
                Some([
                    f32_to_u8(out[0]),
                    f32_to_u8(out[1]),
                    f32_to_u8(out[2]),
                    f32_to_u8(out[3]),
                ])
            }
            Self::ChromaticReflection {
                cos_a,
                sin_a,
                pattern_count,
                holo_rad,
                alpha,
                time_x,
            } => {
                if base[3] == 0 {
                    return Some([0, 0, 0, 0]);
                }
                let ux = frag_coord[0] * 0.002 * *pattern_count;
                let uy = frag_coord[1] * 0.002 * *pattern_count;
                let rx = (ux * *cos_a + uy * *sin_a + 0.5).rem_euclid(1.0) - 0.5;
                let ry = (-ux * *sin_a + uy * *cos_a + 0.5).rem_euclid(1.0) - 0.5;
                let val = ((ry.atan2(rx) + *holo_rad) / std::f64::consts::PI).rem_euclid(1.0);
                let val = (val * 2.0 - 1.0).abs() as f32;
                let hue = 0.5
                    + ((*time_x + (frag_coord[0] + frag_coord[1]) * 0.01) * 0.5).rem_euclid(1.0)
                        as f32;
                let rgb = hsv_to_rgb_f32([hue, 1.0, 3.7]);
                let scale = val * *alpha * (f32::from(base[3]) / 255.0);
                Some([
                    f32_to_u8(rgb[0] * scale),
                    f32_to_u8(rgb[1] * scale),
                    f32_to_u8(rgb[2] * scale),
                    f32_to_u8((f32::from(tint[3]) / 255.0) * scale),
                ])
            }
            Self::WaterReflect {
                texel,
                watercol,
                timer,
                frequency,
                amp,
            } => {
                let Some(img) = base_img else {
                    return Some(mul_rgba(base, tint));
                };
                let u = atlas_uv[0]
                    + ((*timer / 30.0 + atlas_uv[1] / (texel[1] * *frequency)).sin() * texel[0])
                        * *amp;
                let s = mul_rgba(sample_uv_u8(img, u, atlas_uv[1], linear, false), tint);
                Some([
                    f32_to_u8((f32::from(s[0]) / 255.0) * 0.3 + watercol[0] * 0.7),
                    f32_to_u8((f32::from(s[1]) / 255.0) * 0.3 + watercol[1] * 0.7),
                    f32_to_u8((f32::from(s[2]) / 255.0) * 0.3 + watercol[2] * 0.7),
                    s[3],
                ])
            }
            Self::Underwater {
                base_angle,
                radius,
                time,
            } => {
                let Some(img) = base_img else {
                    return Some(mul_rgba(base, tint));
                };
                let cy = atlas_uv[1]
                    + ((*radius / 3.0) / 240.0) * (*time + atlas_uv[0] / (6.0 / 320.0)).sin();
                let rx = *radius / 320.0;
                let ry = *radius / 240.0;
                let mut acc = sample_uv_f32(img, atlas_uv[0], cy, linear, false);
                let mut count = 1.0f32;
                for dir in 0..2 {
                    let ang = *base_angle + (dir as f64) * std::f64::consts::PI;
                    let dx = ang.cos() * rx;
                    let dy = ang.sin() * ry;
                    for step in 1..=5 {
                        let f = step as f64 * 0.2;
                        let s =
                            sample_uv_f32(img, atlas_uv[0] + dx * f, cy + dy * f, linear, false);
                        for c in 0..4 {
                            acc[c] += s[c];
                        }
                        count += 1.0;
                    }
                }
                let inv = 1.0 / count;
                Some(mul_rgba(
                    [
                        f32_to_u8(acc[0] * inv),
                        f32_to_u8(acc[1] * inv),
                        f32_to_u8(acc[2] * inv),
                        f32_to_u8(acc[3] * inv),
                    ],
                    tint,
                ))
            }
            Self::Wobble {
                texel,
                timer,
                frequency,
            } => {
                let Some(img) = base_img else {
                    return Some(mul_rgba(base, tint));
                };
                let u = atlas_uv[0]
                    + ((*timer + atlas_uv[0] * *frequency) * std::f64::consts::TAU - 1.0).sin()
                        * (2.0 / texel[0]);
                let v = atlas_uv[1]
                    + ((*timer + atlas_uv[1] * *frequency) * std::f64::consts::TAU - 1.0).cos()
                        * (2.0 / texel[1]);
                Some(mul_rgba(sample_uv_u8(img, u, v, linear, false), tint))
            }
            Self::Wind { time } => {
                let Some(img) = base_img else {
                    return Some(mul_rgba(base, tint));
                };
                #[allow(clippy::approx_constant)]
                let shift = ((world_pos[1] / 80.0 + *time) * 6.2831).cos()
                    * (8.0 / 1280.0)
                    * (1.0 - atlas_uv[1]);
                Some(mul_rgba(
                    sample_uv_u8(img, atlas_uv[0] + shift, atlas_uv[1], linear, false),
                    tint,
                ))
            }
            Self::WindWave { wave, mod_scale } => {
                let Some(img) = base_img else {
                    return Some(mul_rgba(base, tint));
                };
                let du = (wave[0] + atlas_uv[1] * wave[2]).sin() * *mod_scale;
                Some(mul_rgba(
                    sample_uv_u8(img, atlas_uv[0] + du, atlas_uv[1], linear, false),
                    tint,
                ))
            }
            Self::Ripple {
                center,
                rad,
                banding,
                fading,
            } => {
                let ax = frag_coord[0];
                let ay = center[1] + (frag_coord[1] - center[1]) * rad[3];
                let dist = (ax - center[0]).hypot(ay - center[1]);
                let edge = (dist - (rad[0] - rad[2])).max(0.0);
                let perc = dist / rad[0];
                let rim = rad[2] / 3.0;
                let mut alph = 1.0f64;
                if *banding == 1 {
                    alph = perc;
                } else if *banding == 0 {
                    if edge > 0.0 {
                        alph = 0.6;
                    }
                    if edge > rim {
                        alph = 0.8;
                    }
                    if edge > rim * 2.0 {
                        alph = 1.0;
                    }
                } else if *banding == 2 && edge > rad[2] {
                    alph = 0.0;
                }
                if perc > 1.0 {
                    alph = 0.0;
                }
                let mut a = edge.min(1.0) * alph;
                if *fading {
                    let fade_start = rad[1] / 3.0;
                    let denom = (rad[1] - fade_start).max(1e-6);
                    a *= (1.0 - (rad[0] - fade_start) / denom).clamp(0.0, 1.0);
                }
                Some([tint[0], tint[1], tint[2], float_to_u8(a)])
            }
            Self::PetalCut { bottom, top } => {
                let left_amt = (top[0] - bottom[0]) * (frag_coord[1] - bottom[1])
                    - (top[1] - bottom[1]) * (frag_coord[0] - bottom[0]);
                if left_amt > 0.0 {
                    Some([0, 0, 0, 0])
                } else {
                    Some(mul_rgba(base, tint))
                }
            }
            Self::Pinwheel {
                base_rad,
                time,
                wavyness,
            } => {
                let dx = frag_coord[0] - 160.0;
                let dy = frag_coord[1] - 120.0;
                let ang_this = (-dy).atan2(dx).rem_euclid(std::f64::consts::TAU);
                let diff = ((*base_rad - ang_this + 3.0 * std::f64::consts::PI)
                    .rem_euclid(std::f64::consts::TAU)
                    - std::f64::consts::PI)
                    .abs();
                if diff < 120.0_f64.to_radians() {
                    return Some([0, 0, 0, 0]);
                }
                let Some(img) = base_img else {
                    return Some(mul_rgba(base, tint));
                };
                let du = ((*time + frag_coord[1] * 0.125).sin()
                    - (*time + frag_coord[1] * 0.075).sin())
                    * 0.0025
                    * *wavyness;
                Some(mul_rgba(
                    sample_uv_u8(img, atlas_uv[0] + du, atlas_uv[1], linear, false),
                    tint,
                ))
            }
            Self::PlatDashBlend { time } => {
                let Some(img) = base_img else {
                    return Some(mul_rgba(base, tint));
                };
                let mut u = atlas_uv[0] - *time * 0.8;
                let mut acc = [0.0f32; 4];
                for &(step_u, mul) in &[(0.0, 0.75f32), (*time * 0.6, 0.7), (-*time * 0.2, 0.65)] {
                    u += step_u;
                    let s = sample_uv_f32(img, u, atlas_uv[1], linear, true);
                    for c in 0..4 {
                        acc[c] += s[c] * mul;
                    }
                    let r = acc[0];
                    for v in &mut acc {
                        *v *= r;
                    }
                }
                let fade = (4.0 - atlas_uv[1] * 3.0) as f32;
                let ta = f32::from(tint[3]) / 255.0;
                for v in &mut acc {
                    *v = *v * *v * 1.3 * fade;
                }
                Some([
                    f32_to_u8(acc[0] * (f32::from(tint[0]) / 255.0) * ta),
                    f32_to_u8(acc[1] * (f32::from(tint[1]) / 255.0) * ta),
                    f32_to_u8(acc[2] * (f32::from(tint[2]) / 255.0) * ta),
                    f32_to_u8(acc[3]),
                ])
            }
            Self::Prophecy {
                s1,
                s2,
                time,
                opacity,
                col,
            } => {
                let base_out = mul_rgba(base, tint);
                let a = (f32::from(base_out[3]) / 255.0) * *opacity;
                if a <= 0.0 {
                    return Some([0, 0, 0, 0]);
                }
                let u = (world_pos[0] * 0.5 + *time).rem_euclid(256.0) / 256.0;
                let v = (world_pos[1] * 0.5 + *time).rem_euclid(256.0) / 256.0;
                let mut rgb = if let Some(t1) = s1 {
                    let p = sample_uv_f32(t1.as_view(), u, v, linear, true);
                    [p[0], p[1], p[2]]
                } else {
                    [1.0, 1.0, 1.0]
                };
                if let Some(t2) = s2 {
                    let p2 = sample_uv_f32(t2.as_view(), u, v, linear, true);
                    let pulse = (0.4 * (1.0 + (*time * 0.1).sin())) as f32;
                    for c in 0..3 {
                        rgb[c] += p2[c] * pulse;
                    }
                }
                Some([
                    f32_to_u8(col[0] * rgb[0]),
                    f32_to_u8(col[1] * rgb[1]),
                    f32_to_u8(col[2] * rgb[2]),
                    f32_to_u8(a),
                ])
            }
            Self::ProphecyLegend { tex, time } => {
                let base_out = mul_rgba(base, tint);
                let a =
                    ((f32::from(base_out[0]) + f32::from(base_out[1]) + f32::from(base_out[2]))
                        / (3.0 * 255.0))
                        * 2.5;
                if a <= 0.0 {
                    return Some([0, 0, 0, 0]);
                }
                let tf = time.floor();
                let u = (world_pos[0] + tf).rem_euclid(256.0) / 256.0;
                let v = (world_pos[1] - tf).rem_euclid(256.0) / 256.0;
                let p = if let Some(t) = tex {
                    sample_uv_f32(t.as_view(), u, v, linear, true)
                } else {
                    [1.0, 1.0, 1.0, 1.0]
                };
                Some([
                    f32_to_u8(p[0] * 0.2588 + 0.2),
                    f32_to_u8(p[1] * 0.8157 + 0.2),
                    f32_to_u8(p[2] * 1.0 + 0.2),
                    f32_to_u8(a),
                ])
            }
            Self::TexScroll {
                tex,
                time,
                speed,
                period,
                uvs,
            } => {
                let base_out = mul_rgba(base, tint);
                if base_out[3] == 0 {
                    return Some([0, 0, 0, 0]);
                }
                let tm = time.floor();
                let u = ((world_pos[0] + tm * speed[0]).floor().rem_euclid(*period)) / *period;
                let v = ((world_pos[1] + tm * speed[1]).floor().rem_euclid(*period)) / *period;
                let lum =
                    (f32::from(base_out[0]) + f32::from(base_out[1]) + f32::from(base_out[2]))
                        / (3.0 * 255.0);
                let p = if let Some(t) = tex {
                    sample_uv_f32(
                        t.as_view(),
                        u * uvs[2] + uvs[0],
                        v * uvs[3] + uvs[1],
                        linear,
                        false,
                    )
                } else {
                    [1.0; 4]
                };
                Some([
                    f32_to_u8(p[0] * lum),
                    f32_to_u8(p[1] * lum),
                    f32_to_u8(p[2] * lum),
                    base_out[3],
                ])
            }
            Self::Tunnel {
                center,
                power,
                amount,
                sign,
            } => {
                let Some(img) = base_img else {
                    return Some(mul_rgba(base, tint));
                };
                let dx = *center - atlas_uv[0];
                let dy = *center - atlas_uv[1];
                let y_dist = dx.abs().powf(*power) * dy * *amount;
                Some(mul_rgba(
                    sample_uv_u8(
                        img,
                        atlas_uv[0],
                        atlas_uv[1] + *sign * y_dist,
                        linear,
                        false,
                    ),
                    tint,
                ))
            }
            Self::ChannelChange {
                noise,
                texel,
                strength,
                uvs,
                pixel_size,
                scanx,
                fog_power,
                mode,
            } => {
                let Some(img) = base_img else {
                    return Some(mul_rgba(base, tint));
                };
                let offset = if let Some(nt) = noise {
                    let nv = nt.as_view();
                    let sample_r = match mode {
                        0 => sample_uv_f32(nv, atlas_uv[0], atlas_uv[1], linear, true)[0],
                        2 => sample_uv_f32(nv, *scanx, atlas_uv[1], linear, true)[0],
                        _ => sample_uv_f32(
                            nv,
                            uvs[0] + *scanx * pixel_size[0],
                            uvs[1] + (atlas_uv[1] / texel[1]) * pixel_size[1],
                            linear,
                            true,
                        )[0],
                    };
                    if *mode == 1 {
                        f64::from(sample_r)
                    } else {
                        (f64::from(sample_r) - 0.5) * 2.0
                    }
                } else {
                    0.0
                };
                let u = (atlas_uv[0] - offset * *strength * texel[0]).rem_euclid(1.0);
                let out = mul_rgba(sample_uv_u8(img, u, atlas_uv[1], linear, false), tint);
                if *fog_power != 0.0 {
                    let add = (*fog_power * 255.0).round();
                    Some([
                        (f32::from(out[0]) + add).clamp(0.0, 255.0) as u8,
                        (f32::from(out[1]) + add).clamp(0.0, 255.0) as u8,
                        (f32::from(out[2]) + add).clamp(0.0, 255.0) as u8,
                        out[3],
                    ])
                } else {
                    Some(out)
                }
            }
            Self::Crt1 {
                texel,
                vig_scale,
                vig_int,
                chroma,
                filter_amt,
                time,
            } => {
                let Some(img) = base_img else {
                    return Some(mul_rgba(base, tint));
                };
                let mut col = [
                    f32::from(base[0]) / 255.0,
                    f32::from(base[1]) / 255.0,
                    f32::from(base[2]) / 255.0,
                    f32::from(base[3]) / 255.0,
                ];
                let rgb_idx = (frag_coord[0] + frag_coord[1] - *time)
                    .rem_euclid(3.0)
                    .floor() as f32;
                let rgb_col = [
                    (1.0 - rgb_idx).max(0.0),
                    (rgb_idx % 2.0) * 0.5,
                    (rgb_idx - 1.0).max(0.0),
                ];
                let fa = *filter_amt;
                for c in 0..3 {
                    col[c] = col[c] * (1.0 - fa) + rgb_col[c] * fa;
                }
                if *chroma != 0.0 {
                    let dist = (atlas_uv[0] - 0.5).hypot(atlas_uv[1] - 0.5) * *chroma;
                    let shift = texel[0] * (chroma.signum() + dist);
                    col[0] = sample_uv_f32(img, atlas_uv[0] + shift, atlas_uv[1], linear, false)[0];
                    col[2] = sample_uv_f32(img, atlas_uv[0] - shift, atlas_uv[1], linear, false)[2];
                }
                let vx = atlas_uv[0] as f32 * (1.0 - atlas_uv[1] as f32);
                let vy = atlas_uv[1] as f32 * (1.0 - atlas_uv[0] as f32);
                let vig = (vx * vy * *vig_int).max(0.0);
                let bri = if *vig_scale == 0.0 {
                    1.0
                } else {
                    vig.powf(*vig_scale)
                };
                Some(mul_rgba(
                    [
                        f32_to_u8(col[0] * bri),
                        f32_to_u8(col[1] * bri),
                        f32_to_u8(col[2] * bri),
                        base[3],
                    ],
                    tint,
                ))
            }
            Self::Crt2 {
                time,
                aberration,
                noise_amount,
            } => {
                let Some(img) = base_img else {
                    return Some(mul_rgba(base, tint));
                };
                // Barrel warp
                let dx = atlas_uv[0] - 0.5;
                let dy = atlas_uv[1] - 0.5;
                let d2 = dx * dx + dy * dy;
                let d_off = d2 * d2 * 0.6;
                let mut px = (atlas_uv[0] + dx * d_off - 0.5) / 1.024 + 0.5;
                let py = (atlas_uv[1] + dy * d_off - 0.5) / 1.024 + 0.5;
                if (px - 0.5).abs() > 0.5 || (py - 0.5).abs() > 0.5 {
                    return Some([0, 0, 0, div255(u32::from(base[3]) * u32::from(tint[3]))]);
                }
                // Roll line & subtle horizontal interference
                let rx = (py * 3.0 - *time * 0.5) as f32;
                let roll = smoothstep(
                    0.5,
                    0.9,
                    rx.cos() * (rx * 2.35 + 1.1).cos() * (rx * 4.45 + 2.3).cos(),
                ) * 0.4;
                let row_hash = (((py * 480.0).floor() / 480.0 + time.fract()) * 175.7669)
                    .cos()
                    .mul_add(43758.5453, 0.0)
                    .rem_euclid(1.0);
                px += (row_hash * (0.25 + f64::from(roll) * 6.0)) / 640.0;
                // Sample with chromatic aberration
                let mut clr = if *aberration > 0.0 {
                    let c = *aberration + f64::from(roll) * 2.0;
                    let cx = c / 640.0;
                    let cy = (c * 0.5) / 480.0;
                    [
                        sample_uv_f32(img, px - cx, py, linear, false)[0],
                        sample_uv_f32(img, px, py + cy, linear, false)[1],
                        sample_uv_f32(img, px + cx, py, linear, false)[2],
                    ]
                } else {
                    let s = sample_uv_f32(img, px, py, linear, false);
                    [s[0], s[1], s[2]]
                };
                // Subtle noise + scanline modulation + vignette
                let noise = (((px * 83.4827 + py * 92.2842 + time.fract()) * 1.0).cos()
                    * 43758.5453)
                    .rem_euclid(1.0) as f32
                    * *noise_amount;
                let scan_y = (py * 480.0).fract() as f32 - 0.5;
                let scan = (-8.0 * scan_y * scan_y).exp2();
                let scan_mix = 0.6 + 0.4 * scan;
                let vig = ((px * (1.0 - px) * py * (1.0 - py) * 15.0) as f32)
                    .max(0.0)
                    .powf(0.42);
                let boost = 1.0 + 0.24 + roll * 1.2;
                for ch in &mut clr {
                    *ch = (*ch + noise) * scan_mix * boost * vig;
                }
                Some([
                    f32_to_u8(clr[0]),
                    f32_to_u8(clr[1]),
                    f32_to_u8(clr[2]),
                    div255(u32::from(base[3]) * u32::from(tint[3])),
                ])
            }
            Self::Cylinder {
                rotation,
                height,
                scale,
                face,
            } => {
                let Some(img) = base_img else {
                    return Some(mul_rgba(base, tint));
                };
                let uu = ((atlas_uv[0] * 2.0 - 1.0) * *scale).clamp(-1.0, 1.0);
                let cosine = (-uu).acos() / std::f64::consts::PI;
                let cu = (cosine * 0.5 + 0.5 - *scale / 3.0 + *rotation).rem_euclid(1.0);
                let cv = (atlas_uv[1] - *height).rem_euclid(1.0);
                let mut blend = if *face == 1 {
                    1.0 - (cosine - 0.5).abs()
                } else {
                    (cosine - 0.5).abs()
                };
                blend = (blend * 20.0).floor() / 20.0;
                let b_f = blend as f32;
                let s = sample_uv_u8(img, cu, cv, linear, true);
                let tcol = [
                    f32_to_u8((f32::from(tint[0]) / 255.0) * b_f),
                    f32_to_u8((f32::from(tint[1]) / 255.0) * b_f),
                    f32_to_u8((f32::from(tint[2]) / 255.0) * b_f),
                    tint[3],
                ];
                Some(mul_rgba(s, tcol))
            }
            Self::Orb => {
                let Some(img) = base_img else {
                    return Some(mul_rgba(base, tint));
                };
                let uu = atlas_uv[0] * 2.0 - 1.0;
                let vv = atlas_uv[1] * 2.0 - 1.0;
                let dist = uu * uu + vv * vv;
                if dist > 1.0 {
                    return Some([0, 0, 0, 0]);
                }
                let cu = (-uu).acos() / std::f64::consts::PI * 0.5 + 0.25;
                let cv = (-vv).acos() / std::f64::consts::PI * 0.5 + 0.25;
                let blend = (((1.0 - dist.sqrt()) * 20.0).floor() / 20.0).max(0.0) as f32;
                let s = sample_uv_u8(img, cu, cv, linear, true);
                let tcol = [
                    f32_to_u8((f32::from(tint[0]) / 255.0) * blend),
                    f32_to_u8((f32::from(tint[1]) / 255.0) * blend),
                    f32_to_u8((f32::from(tint[2]) / 255.0) * blend),
                    tint[3],
                ];
                Some(mul_rgba(s, tcol))
            }
            Self::Tower {
                rotation,
                height,
                scale,
                texel_x,
                face,
                blend_col,
            } => {
                let Some(img) = base_img else {
                    return Some(mul_rgba(base, tint));
                };
                let uu = ((atlas_uv[0] * 2.0 - 1.0) * *scale).clamp(-1.0, 1.0);
                let cosine = (-uu).acos() / std::f64::consts::PI;
                let cu = (cosine * 0.5 - 0.5 + *rotation).rem_euclid(1.0);
                let cv = (atlas_uv[1] - *height).rem_euclid(1.0);
                let mut alb = mul_rgba(sample_uv_u8(img, cu, cv, linear, true), tint);
                if alb[3] == 0 && uu.abs() >= 0.985 {
                    let uoff = if uu > 0.0 { 0.0 } else { -0.5 };
                    let tx = if uu > 0.0 {
                        -1.0 / *texel_x
                    } else {
                        1.0 / *texel_x
                    };
                    let mut cur = sample_uv_f32(
                        img,
                        (*rotation + uoff + tx * 2.0).rem_euclid(1.0),
                        cv,
                        linear,
                        true,
                    );
                    for mult in [0.0, 1.0, 2.0, 4.0, 6.0] {
                        let nxt = sample_uv_f32(
                            img,
                            (*rotation + uoff + tx * mult).rem_euclid(1.0),
                            cv,
                            linear,
                            true,
                        );
                        let m = if *face == 1 { nxt[3] } else { cur[3] };
                        let inv = 1.0 - m;
                        for c in 0..4 {
                            cur[c] = cur[c] * inv + nxt[c] * m;
                        }
                    }
                    alb = mul_rgba(
                        [
                            f32_to_u8(cur[0]),
                            f32_to_u8(cur[1]),
                            f32_to_u8(cur[2]),
                            f32_to_u8(cur[3]),
                        ],
                        tint,
                    );
                }
                let mut cb = ((uu.abs().powi(3) * 0.5) * 10.0).floor() / 10.0;
                let cb_f = cb as f32;
                let mut rgb = [
                    (f32::from(alb[0]) / 255.0) * (1.0 - cb_f) + blend_col[0] * cb_f,
                    (f32::from(alb[1]) / 255.0) * (1.0 - cb_f) + blend_col[1] * cb_f,
                    (f32::from(alb[2]) / 255.0) * (1.0 - cb_f) + blend_col[2] * cb_f,
                ];
                if *face < 1 {
                    cb = cb * 2.0 + (1.0 - cb * 2.0) * uu.abs();
                    let bf = cb as f32;
                    for c in &mut rgb {
                        *c *= bf;
                    }
                }
                Some([
                    f32_to_u8(rgb[0]),
                    f32_to_u8(rgb[1]),
                    f32_to_u8(rgb[2]),
                    alb[3],
                ])
            }
            Self::VideoYuv { chroma } => {
                let yy = f32::from(base[0]) / 255.0 - 16.0 / 255.0;
                let (cb, cr) = if let Some(ch) = chroma {
                    let s = sample_uv_f32(ch.as_view(), atlas_uv[0], atlas_uv[1], linear, false);
                    (s[0] - 128.0 / 255.0, s[1] - 128.0 / 255.0)
                } else {
                    (0.0, 0.0)
                };
                let yv = 1.164383 * yy;
                let r = yv + 1.5748 * 1.138393 * cr;
                let g = yv - 0.18732427 * 1.138393 * cb - 0.46812427 * 1.138393 * cr;
                let b = yv + 1.8556 * 1.138393 * cb;
                Some([f32_to_u8(r), f32_to_u8(g), f32_to_u8(b), 255])
            }
        }
    }
}
