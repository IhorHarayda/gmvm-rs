use super::PreparedShader;
use super::math::*;
use crate::graphics::{Canvas, Graphics};
use crate::render_state::RenderState;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ShaderKind {
    Shoujo,
    ShadowBlend,
    ShadowBlendEvening,
    ForceFullAlpha,
    ForceColour,
    Lut,
    PalSwapper { grayscale: bool },
    PalHtml { sprite: bool },
    PaletteMapper { simple: bool, wave: bool },
    Alpha,
    AlphaCeil,
    Grayscale,
    GrayscaleFade,
    Recolour,
    Invert,
    Tone,
    OverlayBlend,
    ScreenBlend,
    BrightnessToAlpha,
    FadeToBlack,
    Chromakey,
    Saturation,
    ColorMask,
    PassThrough,
    TintFilter,
    AlphaFloor,
    Fade,
    LinearAlpha,
    LinearAlphaMask,
    LuminosityToTransparency,
    Desaturation,
    HueYiq { uniform: &'static str },
    HslYiq,
    HsvTransform,
    RgbReplace,
    RgbHsvShift { wrap_sv: bool },
    RgbYiqShift,
    LevelCorrection,
    Rainbow,
    DepthMap,
    DepthMapTrippy,
    GrayscaleSand { tolerance: bool },
    Outline,
    Footprint,
    BoxBlur { mode: u8 },
    BlurDirectional,
    BlurRadial,
    Gaussian { horizontal: bool },
    MotionBlur,
    MotionBlurAngle,
    Perspective,
    Dissolve,
    DistortionDonut,
    FakeDepth,
    FakeDepthTower,
    FountainEffect { alt: bool },
    Steam,
    CastleReflect,
    CastleReflectLayerBlend,
    ChromaticReflection,
    WaterReflect,
    Underwater,
    Wobble,
    Wind,
    WindWave,
    Ripple,
    PetalCut,
    Pinwheel,
    PlatDashBlend,
    Prophecy,
    ProphecyLegend,
    TexScroll { ext: bool },
    Tunnel { variant: u8 },
    ChannelChange { mode: u8 },
    Crt1,
    Crt2 { crt3: bool },
    Cylinder,
    Orb,
    Tower,
    VideoYuv,
}

impl ShaderKind {
    fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "shd_shoujo" => Self::Shoujo,
            "shd_shadowblend" => Self::ShadowBlend,
            "shd_shadowblend_evening" => Self::ShadowBlendEvening,
            "shd_forcefullalpha" => Self::ForceFullAlpha,
            "shd_forcecolour" => Self::ForceColour,
            "shd_lut" => Self::Lut,
            "shd_pal_swapper" => Self::PalSwapper { grayscale: false },
            "shd_grayscale_pal_swapper" => Self::PalSwapper { grayscale: true },
            "shd_pal_html_sprite" => Self::PalHtml { sprite: true },
            "shd_pal_html_surface" => Self::PalHtml { sprite: false },
            "shd_palettemapper" => Self::PaletteMapper {
                simple: false,
                wave: false,
            },
            "shd_palettemapper_simple" => Self::PaletteMapper {
                simple: true,
                wave: false,
            },
            "shd_palettemapper_withwave" => Self::PaletteMapper {
                simple: false,
                wave: true,
            },
            "shd_alpha" => Self::Alpha,
            "shd_alpha_ceil" => Self::AlphaCeil,
            "shd_grayscale" => Self::Grayscale,
            "shd_grayscale_fade" => Self::GrayscaleFade,
            "shd_recolour" => Self::Recolour,
            "shd_invert" => Self::Invert,
            "shd_tone" => Self::Tone,
            "shd_overlay_blend" => Self::OverlayBlend,
            "shd_screen_blend" => Self::ScreenBlend,
            "shd_brightness_to_alpha" => Self::BrightnessToAlpha,
            "shd_fadetoblack" => Self::FadeToBlack,
            "shd_chromakey" => Self::Chromakey,
            "sh_saturation" => Self::Saturation,
            "shd_colormask" => Self::ColorMask,
            "shd_default" | "shd_fountainsurface" => Self::PassThrough,
            "_filter_tintfilter_shader" => Self::TintFilter,
            "shd_alpha_floor" => Self::AlphaFloor,
            "shd_fade" => Self::Fade,
            "shd_linear_alpha" => Self::LinearAlpha,
            "shd_linear_alpha_mask" | "shd_particle_blend_alpha" => Self::LinearAlphaMask,
            "shd_luminosity_to_transparency" => Self::LuminosityToTransparency,
            "shd_saturation" => Self::Desaturation,
            "shd_hue" => Self::HueYiq {
                uniform: "u_Position",
            },
            "shd_hue_rotation" => Self::HueYiq { uniform: "shift" },
            "shd_hsl" => Self::HslYiq,
            "shd_hsv_transform" => Self::HsvTransform,
            "shd_rgb_replace" => Self::RgbReplace,
            "shd_rgb_hsv_shift" => Self::RgbHsvShift { wrap_sv: false },
            "shd_rgb_to_hsv" => Self::RgbHsvShift { wrap_sv: true },
            "shd_rgb_yiq_shift" => Self::RgbYiqShift,
            "shd_level_correction" => Self::LevelCorrection,
            "shd_rainbow" => Self::Rainbow,
            "shd_depthmap" => Self::DepthMap,
            "shd_depthmap_trippy" => Self::DepthMapTrippy,
            "shd_grayscalesand" => Self::GrayscaleSand { tolerance: false },
            "shd_grayscalesand_tolerance" => Self::GrayscaleSand { tolerance: true },
            "shd_outline" => Self::Outline,
            "shd_footprint" => Self::Footprint,
            "shd_blur_h" => Self::BoxBlur { mode: 0 },
            "shd_blur_left" => Self::BoxBlur { mode: 1 },
            "shd_blur_cardinal" => Self::BoxBlur { mode: 2 },
            "shd_blur_directional" => Self::BlurDirectional,
            "shd_blur_radial" => Self::BlurRadial,
            "shd_gaussian_horizontal" => Self::Gaussian { horizontal: true },
            "shd_gaussian_vertical" => Self::Gaussian { horizontal: false },
            "shd_motionblur" => Self::MotionBlur,
            "shader_motionBlur" => Self::MotionBlurAngle,
            "sh_perspective" => Self::Perspective,
            "shd_dissolve" => Self::Dissolve,
            "shd_distortiondonut" => Self::DistortionDonut,
            "shd_fakedepth" => Self::FakeDepth,
            "shd_fakedepth_tower" => Self::FakeDepthTower,
            "shd_fountaineffect" => Self::FountainEffect { alt: false },
            "shd_fountaineffect_alt" => Self::FountainEffect { alt: true },
            "shd_steam" => Self::Steam,
            "shd_castlereflect" => Self::CastleReflect,
            "shd_castlereflect_layerblend" => Self::CastleReflectLayerBlend,
            "shd_chromatic_reflection" => Self::ChromaticReflection,
            "shd_waterreflect" => Self::WaterReflect,
            "shd_underwater" => Self::Underwater,
            "shd_wobble" => Self::Wobble,
            "shd_wind" => Self::Wind,
            "shd_windwave" | "shd_windstream" => Self::WindWave,
            "shd_ripple" => Self::Ripple,
            "shd_petalcut" => Self::PetalCut,
            "shd_pinwheel" => Self::Pinwheel,
            "shd_plat_dashblend" => Self::PlatDashBlend,
            "shd_prophecy" => Self::Prophecy,
            "shd_prophecy_legend" => Self::ProphecyLegend,
            "shd_texscroll" => Self::TexScroll { ext: false },
            "shd_texscroll_ext" => Self::TexScroll { ext: true },
            "shd_tunnel" | "shd_tunnel_copy" => Self::Tunnel { variant: 0 },
            "shd_tunnel_inverse" => Self::Tunnel { variant: 1 },
            "shd_tunnel_inverse2" => Self::Tunnel { variant: 2 },
            "shd_tunnel_inverse7" => Self::Tunnel { variant: 3 },
            "shd_channel_change" => Self::ChannelChange { mode: 0 },
            "shd_channel_change_alt" => Self::ChannelChange { mode: 1 },
            "shd_channel_change_backup" => Self::ChannelChange { mode: 2 },
            "shd_channel_change_sprite" => Self::ChannelChange { mode: 3 },
            "shd_crt" => Self::Crt1,
            "shd_crt2" => Self::Crt2 { crt3: false },
            "shd_crt3" => Self::Crt2 { crt3: true },
            "shd_cylinder" => Self::Cylinder,
            "shd_orb" => Self::Orb,
            "shd_tower" => Self::Tower,
            "shd_video_yuv" => Self::VideoYuv,
            _ => return None,
        })
    }
}

/// Returns whether a shader asset name has a runtime implementation in `prepare_shader`.
#[inline]
pub fn is_shader_supported(name: &str) -> bool {
    ShaderKind::from_name(name).is_some()
}

pub fn prepare_shader<'a>(
    graphics: &'a Graphics,
    shader_names: &[Arc<str>],
    render: &RenderState,
    app_canvas: Option<&Canvas>,
) -> Option<PreparedShader<'a>> {
    let shader = render.current_shader;
    if shader < 0 {
        return None;
    }
    let t_prep = crate::profile::start();
    let res = prepare_shader_inner(graphics, shader_names, render, app_canvas, shader);
    crate::profile::record(t_prep, "shader.prepare", 0);
    res
}

fn prepare_shader_inner<'a>(
    graphics: &'a Graphics,
    shader_names: &[Arc<str>],
    render: &RenderState,
    app_canvas: Option<&Canvas>,
    shader: i32,
) -> Option<PreparedShader<'a>> {
    let name = shader_names.get(shader as usize)?.as_ref();
    let kind = ShaderKind::from_name(name)?;
    let uf = |uname: &str| render.uniform_f(shader, uname);
    let uf1 = |uname: &str, default: f64| {
        uf(uname)
            .and_then(|v| v.first().copied())
            .unwrap_or(default)
    };
    match kind {
        ShaderKind::Shoujo => {
            let time = uf1("time", 0.0);
            let app_surf_width = uf1(
                "appSurfWidth",
                app_canvas
                    .map(|c| f64::from(c.dimensions().0))
                    .unwrap_or(640.0),
            )
            .max(1.0);
            let grad = render
                .sampler(shader, "texGradient")
                .and_then(|t| resolve_shader_image(graphics, render, app_canvas, t, false))
                .map(|(img, _)| img);
            let bubl = render
                .sampler(shader, "texBubble")
                .and_then(|t| resolve_shader_image(graphics, render, app_canvas, t, false))
                .map(|(img, _)| img);
            let star = render
                .sampler(shader, "texStars")
                .and_then(|t| resolve_shader_image(graphics, render, app_canvas, t, false))
                .map(|(img, _)| img);
            Some(PreparedShader::Shoujo {
                time,
                app_surf_width,
                grad,
                bubl,
                star,
            })
        }
        ShaderKind::ShadowBlend => {
            let v = uf("shadowCol").unwrap_or(&[]);
            let col = [
                float_to_u8(v.first().copied().unwrap_or(0.0)),
                float_to_u8(v.get(1).copied().unwrap_or(0.0)),
                float_to_u8(v.get(2).copied().unwrap_or(0.0)),
                float_to_u8(v.get(3).copied().unwrap_or(1.0)),
            ];
            Some(PreparedShader::ShadowBlend { col })
        }
        ShaderKind::ShadowBlendEvening => {
            let v = uf("shadowCol").unwrap_or(&[]);
            let col = [
                float_to_u8(v.first().copied().unwrap_or(0.0)),
                float_to_u8(v.get(1).copied().unwrap_or(0.0)),
                float_to_u8(v.get(2).copied().unwrap_or(0.0)),
                float_to_u8(v.get(3).copied().unwrap_or(1.0)),
            ];
            let pw = uf("pixelw").unwrap_or(&[]);
            let pixelw = [
                pw.first().copied().unwrap_or(0.0),
                pw.get(1).copied().unwrap_or(0.0),
            ];
            Some(PreparedShader::ShadowBlendEvening { col, pixelw })
        }
        ShaderKind::ForceFullAlpha => Some(PreparedShader::ForceFullAlpha),
        ShaderKind::ForceColour => {
            let v = uf("forceColour").unwrap_or(&[]);
            let rgb = [
                float_to_u8(v.first().copied().unwrap_or(1.0)),
                float_to_u8(v.get(1).copied().unwrap_or(1.0)),
                float_to_u8(v.get(2).copied().unwrap_or(1.0)),
            ];
            Some(PreparedShader::ForceColour { rgb })
        }
        ShaderKind::Lut => {
            let strength = uf1("strength", 1.0) as f32;
            let tex_ref = render.sampler(shader, "lut_tex")?;
            let (tex, region) = resolve_shader_image(graphics, render, app_canvas, tex_ref, true)?;
            Some(PreparedShader::Lut {
                strength,
                tex,
                region,
            })
        }
        ShaderKind::PalSwapper { grayscale } => {
            let tex_ref = render.sampler(shader, "u_palTexture")?;
            let (pal_img, _) = resolve_shader_image(graphics, render, app_canvas, tex_ref, false)?;
            let pal = pal_img.as_view();
            let uvs = uf("u_Uvs").unwrap_or(&[]);
            let u0 = uvs.first().copied().unwrap_or(0.0);
            let v0 = uvs.get(1).copied().unwrap_or(0.0);
            let v1 = uvs.get(3).copied().unwrap_or(1.0);
            let psize = uf("u_pixelSize").unwrap_or(&[]);
            let px_w = psize
                .first()
                .copied()
                .unwrap_or(1.0 / (pal.width.max(1) as f64));
            let px_h = psize
                .get(1)
                .copied()
                .unwrap_or(1.0 / (pal.height.max(1) as f64));
            let pal_id = uf1("u_paletteId", 0.0);
            let entries = build_pal_swapper_entries(pal, u0, v0, v1, px_w, px_h, pal_id, 2048);
            if grayscale {
                Some(PreparedShader::GrayscalePalSwapper { entries })
            } else {
                Some(PreparedShader::PalSwapper { entries })
            }
        }
        ShaderKind::PalHtml { sprite } => {
            let tex_ref = render.sampler(shader, "u_palTexture")?;
            let (pal_img, _) = resolve_shader_image(graphics, render, app_canvas, tex_ref, false)?;
            let pal = pal_img.as_view();
            let uvs = uf("u_Uvs").unwrap_or(&[]);
            let u0 = uvs.first().copied().unwrap_or(0.0);
            let v0 = uvs.get(1).copied().unwrap_or(0.0);
            let page_sz = if sprite { 2048.0 } else { 64.0 };
            let px_h = 1.0 / page_sz;
            let v1 = v0 + 64.0 * px_h;
            let psize = uf("u_pixelSize").unwrap_or(&[]);
            let px_w = psize
                .first()
                .copied()
                .unwrap_or(1.0 / (pal.width.max(1) as f64));
            let pal_id = uf1("u_paletteId", 0.0);
            let entries = build_pal_swapper_entries(pal, u0, v0, v1, px_w, px_h, pal_id, 64);
            Some(PreparedShader::PalSwapper { entries })
        }
        ShaderKind::PaletteMapper { simple, wave } => {
            let tex_ref = render.sampler(shader, "iPalette")?;
            let (pal_img, _) = resolve_shader_image(graphics, render, app_canvas, tex_ref, false)?;
            let pal = pal_img.as_view();
            let pal_idx = uf1("paletteIdx", 0.0);
            let pal_w = uf1("paletteWidth", 1.0).max(1.0);
            let pal_h = uf1("paletteHeight", 0.0);
            let uvs = uf("iUVs").unwrap_or(&[]);
            let u0 = uvs.first().copied().unwrap_or(0.0);
            let v0 = uvs.get(1).copied().unwrap_or(0.0);
            let u1 = uvs.get(2).copied().unwrap_or(1.0);
            let v1 = uvs.get(3).copied().unwrap_or(1.0);
            let range_u = u1 - u0;
            let range_v = v1 - v0;
            let blend = uf1("iBlend", 1.0) as f32;
            let rows = (pal_h.max(0.0) as usize).min(2048);
            let mut entries = Vec::with_capacity(rows);
            for i in 0..rows {
                let v = v0 + ((i as f64 + 0.5) / pal_h) * range_v;
                let c2 = sample_nearest_uv(pal, u0, v);
                if simple {
                    let u_b = u0 + (pal_idx / pal_w) * range_u;
                    let c_dark = sample_nearest_uv(pal, u_b, v);
                    entries.push(([c2[0], c2[1], c2[2]], [c_dark[0], c_dark[1], c_dark[2]]));
                } else {
                    let u_a = u0 + (pal_idx / pal_w) * range_u;
                    let u_b = u0 + (1.5 / pal_w) * range_u;
                    let c_target = sample_nearest_uv(pal, u_a, v);
                    let c_dark = sample_nearest_uv(pal, u_b, v);
                    let mixed = lerp_rgb_f32(
                        [c_dark[0], c_dark[1], c_dark[2]],
                        [c_target[0], c_target[1], c_target[2]],
                        blend,
                    );
                    entries.push(([c2[0], c2[1], c2[2]], mixed));
                }
            }
            if wave {
                let w = uf("iWave").unwrap_or(&[]);
                Some(PreparedShader::PaletteMapperWave {
                    entries,
                    blend,
                    wave: [
                        w.first().copied().unwrap_or(0.0),
                        w.get(1).copied().unwrap_or(0.0),
                        w.get(2).copied().unwrap_or(0.0),
                    ],
                })
            } else {
                Some(PreparedShader::PaletteMapper {
                    entries,
                    blend,
                    simple,
                })
            }
        }
        ShaderKind::Alpha => Some(PreparedShader::Alpha {
            max_a: float_to_u8(uf1("alpha", 1.0)),
        }),
        ShaderKind::AlphaCeil => Some(PreparedShader::AlphaCeil),
        ShaderKind::Grayscale => Some(PreparedShader::Grayscale),
        ShaderKind::GrayscaleFade => Some(PreparedShader::GrayscaleFade {
            fade: uf1("fade", 1.0) as f32,
        }),
        ShaderKind::Recolour => Some(PreparedShader::Recolour),
        ShaderKind::Invert => Some(PreparedShader::Invert),
        ShaderKind::Tone => {
            let td = uf("tone_dark").unwrap_or(&[]);
            let tl = uf("tone_light").unwrap_or(&[]);
            Some(PreparedShader::Tone {
                saturation: uf1("saturation", 1.0) as f32,
                brightness: uf1("brightness", 1.0) as f32,
                tone_factor: uf1("tone_factor", 0.0) as f32,
                tone_dark: [
                    td.first().copied().unwrap_or(1.0) as f32,
                    td.get(1).copied().unwrap_or(1.0) as f32,
                    td.get(2).copied().unwrap_or(1.0) as f32,
                ],
                tone_light: [
                    tl.first().copied().unwrap_or(1.0) as f32,
                    tl.get(1).copied().unwrap_or(1.0) as f32,
                    tl.get(2).copied().unwrap_or(1.0) as f32,
                ],
            })
        }
        ShaderKind::OverlayBlend => Some(PreparedShader::OverlayBlend),
        ShaderKind::ScreenBlend => Some(PreparedShader::ScreenBlend),
        ShaderKind::BrightnessToAlpha => Some(PreparedShader::BrightnessToAlpha),
        ShaderKind::FadeToBlack => {
            let c = uf("col").unwrap_or(&[]);
            Some(PreparedShader::FadeToBlack {
                starty: uf1("starty", 0.0) as f32,
                endy: uf1("endy", 1.0) as f32,
                starta: uf1("starta", 1.0) as f32,
                enda: uf1("enda", 1.0) as f32,
                fadeamount: uf1("fadeamount", 0.0) as f32,
                col: [
                    c.first().copied().unwrap_or(0.0) as f32,
                    c.get(1).copied().unwrap_or(0.0) as f32,
                    c.get(2).copied().unwrap_or(0.0) as f32,
                ],
            })
        }
        ShaderKind::Chromakey => {
            let kc = uf("key_color").unwrap_or(&[]);
            let (key_u, key_v) = rgb_to_yuv_uv(
                kc.first().copied().unwrap_or(0.0) as f32,
                kc.get(1).copied().unwrap_or(0.0) as f32,
                kc.get(2).copied().unwrap_or(0.0) as f32,
            );
            Some(PreparedShader::Chromakey {
                key_u,
                key_v,
                similarity: uf1("similarity", 0.0) as f32,
            })
        }
        ShaderKind::Saturation => Some(PreparedShader::Saturation {
            position: uf1("Position", 0.0) as f32,
        }),
        ShaderKind::ColorMask => {
            let uv = uf("color_uv").unwrap_or(&[]);
            Some(PreparedShader::ColorMask {
                uv: [
                    uv.first().copied().unwrap_or(0.0),
                    uv.get(1).copied().unwrap_or(0.0),
                ],
            })
        }
        ShaderKind::PassThrough => None,
        ShaderKind::TintFilter => {
            let v = uf("g_TintCol").unwrap_or(&[]);
            Some(PreparedShader::TintFilter {
                col: [
                    v.first().copied().unwrap_or(1.0) as f32,
                    v.get(1).copied().unwrap_or(1.0) as f32,
                    v.get(2).copied().unwrap_or(1.0) as f32,
                    v.get(3).copied().unwrap_or(1.0) as f32,
                ],
            })
        }
        ShaderKind::AlphaFloor => Some(PreparedShader::AlphaFloor),
        ShaderKind::Fade => Some(PreparedShader::Fade {
            alpha: uf1("iAlpha", 1.0) as f32,
        }),
        ShaderKind::LinearAlpha => Some(PreparedShader::LinearAlpha),
        ShaderKind::LinearAlphaMask => Some(PreparedShader::LinearAlphaMask),
        ShaderKind::LuminosityToTransparency => Some(PreparedShader::LuminosityToTransparency),
        ShaderKind::Desaturation => Some(PreparedShader::Desaturation {
            amount: uf1("u_desaturation", 0.0) as f32,
        }),
        ShaderKind::HueYiq { uniform } => Some(PreparedShader::HueYiq {
            shift: uf1(uniform, 0.0) as f32,
        }),
        ShaderKind::HslYiq => {
            let v = uf("_hsl").unwrap_or(&[]);
            Some(PreparedShader::HslYiq {
                hsl: [
                    v.first().copied().unwrap_or(0.0) as f32,
                    v.get(1).copied().unwrap_or(0.0) as f32,
                    v.get(2).copied().unwrap_or(0.0) as f32,
                ],
            })
        }
        ShaderKind::HsvTransform => {
            let a = uf("_hsv").unwrap_or(&[]);
            let h = a.first().copied().unwrap_or(0.0) as f32;
            let s = a.get(1).copied().unwrap_or(1.0) as f32;
            let v = a.get(2).copied().unwrap_or(1.0) as f32;
            let rad = h * std::f32::consts::PI / 180.0;
            let vsu = v * s * rad.cos();
            let vsw = v * s * rad.sin();
            Some(PreparedShader::HsvTransform {
                mat: [
                    [
                        0.299 * v + 0.701 * vsu + 0.168 * vsw,
                        0.587 * v - 0.587 * vsu + 0.330 * vsw,
                        0.114 * v - 0.114 * vsu - 0.497 * vsw,
                    ],
                    [
                        0.299 * v - 0.299 * vsu - 0.328 * vsw,
                        0.587 * v + 0.413 * vsu + 0.035 * vsw,
                        0.114 * v - 0.114 * vsu + 0.292 * vsw,
                    ],
                    [
                        0.299 * v - 0.300 * vsu + 1.250 * vsw,
                        0.587 * v - 0.588 * vsu - 1.050 * vsw,
                        0.114 * v + 0.886 * vsu - 0.203 * vsw,
                    ],
                ],
            })
        }
        ShaderKind::RgbReplace => {
            let vec3 = |uname: &str, def: [f32; 3]| -> [f32; 3] {
                let v = uf(uname).unwrap_or(&[]);
                [
                    v.first().copied().unwrap_or(f64::from(def[0])) as f32,
                    v.get(1).copied().unwrap_or(f64::from(def[1])) as f32,
                    v.get(2).copied().unwrap_or(f64::from(def[2])) as f32,
                ]
            };
            Some(PreparedShader::RgbReplace {
                r: vec3("in_red", [1.0, 0.0, 0.0]),
                g: vec3("in_green", [0.0, 1.0, 0.0]),
                b: vec3("in_blue", [0.0, 0.0, 1.0]),
            })
        }
        ShaderKind::RgbHsvShift { wrap_sv: false } => Some(PreparedShader::RgbHsvShift {
            shift: [uf1("shift", 0.0) as f32, 0.0, 0.0],
            wrap_sv: false,
        }),
        ShaderKind::RgbHsvShift { wrap_sv: true } => Some(PreparedShader::RgbHsvShift {
            shift: [
                uf1("hue", 0.0) as f32,
                uf1("saturation", 0.0) as f32,
                uf1("value", 0.0) as f32,
            ],
            wrap_sv: true,
        }),
        ShaderKind::RgbYiqShift => {
            let s = uf1("shift", 0.0) as f32;
            Some(PreparedShader::RgbYiqMatShift {
                cos_s: s.cos(),
                sin_s: s.sin(),
            })
        }
        ShaderKind::LevelCorrection => {
            let v4 = |uname: &str, def: f32| -> [f32; 4] {
                let v = uf(uname).unwrap_or(&[]);
                [
                    v.first().copied().unwrap_or(f64::from(def)) as f32,
                    v.get(1).copied().unwrap_or(f64::from(def)) as f32,
                    v.get(2).copied().unwrap_or(f64::from(def)) as f32,
                    v.get(3).copied().unwrap_or(f64::from(def)) as f32,
                ]
            };
            Some(PreparedShader::LevelCorrection {
                in_min: v4("in_min", 0.0),
                in_max: v4("in_max", 1.0),
                out_min: v4("out_min", 0.0),
                out_max: v4("out_max", 1.0),
            })
        }
        ShaderKind::Rainbow => {
            let uv = uf("u_uv").unwrap_or(&[]);
            let u0 = uv.first().copied().unwrap_or(0.0) as f32;
            let u1 = uv.get(1).copied().unwrap_or(1.0) as f32;
            let du = (u1 - u0).abs().max(1e-6);
            Some(PreparedShader::Rainbow {
                u0,
                inv_du: if u1 >= u0 { 1.0 / du } else { -1.0 / du },
                offset: (uf1("u_time", 0.0) * uf1("u_speed", 1.0)) as f32,
            })
        }
        ShaderKind::DepthMap => Some(PreparedShader::DepthMap {
            top: uf1("top", 0.0) as f32,
            modifier: uf1("modifier", 1.0) as f32,
        }),
        ShaderKind::DepthMapTrippy => Some(PreparedShader::DepthMapTrippy {
            top: uf1("top", 1.0) as f32,
            thickness: uf1("thickness", 1.0) as f32,
            modifier: uf1("modifier", 1.0) as f32,
        }),
        ShaderKind::GrayscaleSand { tolerance } => {
            let v3 = |uname: &str| -> [f32; 3] {
                let v = uf(uname).unwrap_or(&[]);
                [
                    v.first().copied().unwrap_or(-1.0) as f32,
                    v.get(1).copied().unwrap_or(-1.0) as f32,
                    v.get(2).copied().unwrap_or(-1.0) as f32,
                ]
            };
            let sc = uf("sandcol").unwrap_or(&[]);
            Some(PreparedShader::GrayscaleSand {
                sands: [v3("sand1"), v3("sand2"), v3("sand3"), v3("sand4")],
                sandcol: [
                    float_to_u8(sc.first().copied().unwrap_or(0.0)),
                    float_to_u8(sc.get(1).copied().unwrap_or(0.0)),
                    float_to_u8(sc.get(2).copied().unwrap_or(0.0)),
                ],
                tol: if tolerance { 0.5 } else { 0.01 },
            })
        }
        ShaderKind::Outline => {
            let c = uf("outlineColor").unwrap_or(&[]);
            let s = uf("sprite_size").unwrap_or(&[]);
            Some(PreparedShader::Outline {
                col: [
                    float_to_u8(c.first().copied().unwrap_or(1.0)),
                    float_to_u8(c.get(1).copied().unwrap_or(1.0)),
                    float_to_u8(c.get(2).copied().unwrap_or(1.0)),
                    float_to_u8(c.get(3).copied().unwrap_or(1.0)),
                ],
                step: [
                    s.first().copied().unwrap_or(0.0),
                    s.get(1).copied().unwrap_or(0.0),
                ],
            })
        }
        ShaderKind::Footprint => {
            let c = uf("shadowColor").unwrap_or(&[]);
            let ts = uf("texelSize").unwrap_or(&[]);
            Some(PreparedShader::Footprint {
                shadow_col: [
                    float_to_u8(c.first().copied().unwrap_or(0.0)),
                    float_to_u8(c.get(1).copied().unwrap_or(0.0)),
                    float_to_u8(c.get(2).copied().unwrap_or(0.0)),
                    float_to_u8(c.get(3).copied().unwrap_or(1.0)),
                ],
                texel_y: ts.get(1).copied().unwrap_or(0.0),
            })
        }
        ShaderKind::BoxBlur { mode } => {
            let ts = uf("texture_size").unwrap_or(&[]);
            let tw = ts.first().copied().unwrap_or(640.0).max(1.0);
            let th = ts.get(1).copied().unwrap_or(480.0).max(1.0);
            let r = (uf1("blur_radius", 0.0).round() as i32).clamp(0, 32);
            let (step, start) = if mode == 2 {
                let h = uf1("horizontal", 1.0);
                ([h / tw, (1.0 - h) / th], -r)
            } else if mode == 1 {
                ([1.0 / tw, 0.0], 0)
            } else {
                ([1.0 / tw, 0.0], -r)
            };
            Some(PreparedShader::BoxBlur {
                step,
                start,
                end: r,
            })
        }
        ShaderKind::BlurDirectional => {
            let pos = uf("pos").unwrap_or(&[]);
            let px = pos.first().copied().unwrap_or(0.5);
            let py = pos.get(1).copied().unwrap_or(0.5);
            let strength = uf1("strength", 0.0);
            let quality = (uf1("quality", 1.0).round() as usize).clamp(1, 32);
            Some(PreparedShader::BlurDirectional {
                delta: [(0.5 - px) * strength, (0.5 - py) * strength],
                quality,
            })
        }
        ShaderKind::BlurRadial => {
            let ts = uf("texture_size").unwrap_or(&[]);
            let tw = ts.first().copied().unwrap_or(640.0).max(1.0);
            let th = ts.get(1).copied().unwrap_or(480.0).max(1.0);
            Some(PreparedShader::BlurRadial {
                texel: [1.0 / tw, 1.0 / th],
                radius: uf1("blur_radius", 0.0).max(0.0),
                samples: (uf1("sample_count", 8.0).round() as usize).clamp(1, 32),
            })
        }
        ShaderKind::Gaussian { horizontal } => {
            let res = uf("resolution").unwrap_or(&[]);
            let amt = uf1("blur_amount", 1.0);
            let step = if horizontal {
                [amt / res.first().copied().unwrap_or(640.0).max(1.0), 0.0]
            } else {
                [0.0, amt / res.get(1).copied().unwrap_or(480.0).max(1.0)]
            };
            Some(PreparedShader::Gaussian9 { step })
        }
        ShaderKind::MotionBlur => {
            let v = uf("u_blur_vector").unwrap_or(&[]);
            Some(PreparedShader::MotionBlur {
                vec: [
                    v.first().copied().unwrap_or(0.0),
                    v.get(1).copied().unwrap_or(0.0),
                ],
                samples: (uf1("u_samples", 1.0).round() as usize).clamp(1, 32),
            })
        }
        ShaderKind::MotionBlurAngle => {
            let amp = uf1("u_amplitude", 0.0);
            let ang = uf1("u_angle", 0.0);
            let samples = 16usize;
            Some(PreparedShader::MotionBlurAngle {
                step: [
                    ang.cos() * amp / samples as f64,
                    ang.sin() * amp / samples as f64,
                ],
                samples,
            })
        }
        ShaderKind::Perspective => Some(PreparedShader::Perspective),
        ShaderKind::Dissolve => {
            let tex_ref = render.sampler(shader, "DissolveTex")?;
            let (tex, _) = resolve_shader_image(graphics, render, app_canvas, tex_ref, false)?;
            let duv = uf("DissolveUV").unwrap_or(&[]);
            let defuv = uf("DefaultUV").unwrap_or(&[]);
            let c1 = uf("C1").unwrap_or(&[]);
            let c2 = uf("C2").unwrap_or(&[]);
            Some(PreparedShader::Dissolve {
                tex,
                dissolve: uf1("Dissolve", 1.0) as f32,
                edge: uf1("Edge", 0.05).max(1e-5) as f32,
                dissolve_uv: [
                    duv.first().copied().unwrap_or(0.0),
                    duv.get(1).copied().unwrap_or(0.0),
                ],
                default_uv: [
                    defuv.first().copied().unwrap_or(0.0),
                    defuv.get(1).copied().unwrap_or(0.0),
                ],
                c1: [
                    c1.first().copied().unwrap_or(1.0) as f32,
                    c1.get(1).copied().unwrap_or(1.0) as f32,
                    c1.get(2).copied().unwrap_or(1.0) as f32,
                ],
                c2: [
                    c2.first().copied().unwrap_or(1.0) as f32,
                    c2.get(1).copied().unwrap_or(1.0) as f32,
                    c2.get(2).copied().unwrap_or(1.0) as f32,
                ],
            })
        }
        ShaderKind::DistortionDonut => {
            let p = uf("distort_pos").unwrap_or(&[]);
            let d = uf("donut").unwrap_or(&[]);
            Some(PreparedShader::DistortionDonut {
                pos: [
                    p.first().copied().unwrap_or(0.0),
                    p.get(1).copied().unwrap_or(0.0),
                ],
                donut: [
                    d.first().copied().unwrap_or(0.0),
                    d.get(1).copied().unwrap_or(1.0),
                    d.get(2).copied().unwrap_or(0.0),
                ],
            })
        }
        ShaderKind::FakeDepth => {
            let e = uf("iExtents").unwrap_or(&[]);
            let e0 = e.first().copied().unwrap_or(0.5);
            Some(PreparedShader::FakeDepth {
                extents: [e0, e.get(1).copied().unwrap_or(e0)],
                center_x: uf1("iCenterX", 0.5),
            })
        }
        ShaderKind::FakeDepthTower => {
            let e = uf("iExtents").unwrap_or(&[]);
            let e0 = e.first().copied().unwrap_or(0.5);
            Some(PreparedShader::FakeDepthTower {
                extents: [e0, e.get(1).copied().unwrap_or(e0)],
                offset: uf1("offset", 1.05),
            })
        }
        ShaderKind::FountainEffect { alt } => {
            let po = uf("iPosOffset").unwrap_or(&[]);
            let res = uf("iResolution").unwrap_or(&[]);
            let uvs = uf("uvs").unwrap_or(&[]);
            Some(PreparedShader::FountainEffect {
                time: uf1("iTime", 0.0),
                fall: uf1("iFall", 0.0),
                pos_offset: [
                    po.first().copied().unwrap_or(0.0),
                    po.get(1).copied().unwrap_or(0.0),
                ],
                res: [
                    res.first().copied().unwrap_or(1.0),
                    res.get(1).copied().unwrap_or(1.0),
                ],
                uvs: [
                    uvs.first().copied().unwrap_or(0.0),
                    uvs.get(1).copied().unwrap_or(0.0),
                    uvs.get(2).copied().unwrap_or(1.0).max(1e-6),
                    uvs.get(3).copied().unwrap_or(1.0).max(1e-6),
                ],
                alt,
            })
        }
        ShaderKind::Steam => {
            let po = uf("iPosOffset").unwrap_or(&[]);
            let st = uf("iTexCoordStretch").unwrap_or(&[]);
            let uvs = uf("uvs").unwrap_or(&[]);
            Some(PreparedShader::Steam {
                time: uf1("iTime", 0.0),
                pos_offset: [
                    po.first().copied().unwrap_or(0.0),
                    po.get(1).copied().unwrap_or(0.0),
                ],
                stretch: [
                    st.first().copied().unwrap_or(1.0),
                    st.get(1).copied().unwrap_or(1.0),
                ],
                uvs: [
                    uvs.first().copied().unwrap_or(0.0),
                    uvs.get(1).copied().unwrap_or(0.0),
                    uvs.get(2).copied().unwrap_or(1.0).max(1e-6),
                    uvs.get(3).copied().unwrap_or(1.0).max(1e-6),
                ],
            })
        }
        ShaderKind::CastleReflect => Some(PreparedShader::CastleReflect {
            shadowheight: uf1("shadowheight", 1.0).max(1e-6),
            pos_y: uf1("pos_y", 0.0),
        }),
        ShaderKind::CastleReflectLayerBlend => {
            let v4 = |uname: &str, def: [f64; 4]| -> [f64; 4] {
                let v = uf(uname).unwrap_or(&[]);
                [
                    v.first().copied().unwrap_or(def[0]),
                    v.get(1).copied().unwrap_or(def[1]),
                    v.get(2).copied().unwrap_or(def[2]),
                    v.get(3).copied().unwrap_or(def[3]),
                ]
            };
            let obj_tex = render
                .sampler(shader, "u_object_surface")
                .and_then(|t| resolve_shader_image(graphics, render, app_canvas, t, false))
                .map(|(img, _)| img);
            let mask_tex = render
                .sampler(shader, "u_mask_surface")
                .and_then(|t| resolve_shader_image(graphics, render, app_canvas, t, false))
                .map(|(img, _)| img);
            Some(PreparedShader::CastleReflectLayerBlend {
                obj_tex,
                mask_tex,
                obj_uvs: v4("u_object_surface_uvs", [0.0, 0.0, 1.0, 1.0]),
                tile_uvs: v4("u_tile_surface_uvs", [0.0, 0.0, 1.0, 1.0]),
                mask_uvs: v4("u_mask_surface_uvs", [0.0, 0.0, 1.0, 1.0]),
                bounds: v4("u_bounds", [0.0, 0.0, 1.0, 1.0]),
            })
        }
        ShaderKind::ChromaticReflection => {
            let ang = uf1("iPatternAngle", 0.0).to_radians();
            let it = uf("iTime").unwrap_or(&[]);
            Some(PreparedShader::ChromaticReflection {
                cos_a: ang.cos(),
                sin_a: ang.sin(),
                pattern_count: uf1("iPatternCount", 1.0),
                holo_rad: uf1("iHoloAngle", 0.0).to_radians(),
                alpha: uf1("iAlpha", 1.0) as f32,
                time_x: it.first().copied().unwrap_or(0.0),
            })
        }
        ShaderKind::WaterReflect => {
            let tx = uf("texel").unwrap_or(&[]);
            let wc = uf("watercol").unwrap_or(&[]);
            Some(PreparedShader::WaterReflect {
                texel: [
                    tx.first().copied().unwrap_or(1.0 / 640.0),
                    tx.get(1).copied().unwrap_or(1.0 / 480.0).max(1e-6),
                ],
                watercol: [
                    wc.first().copied().unwrap_or(0.0) as f32,
                    wc.get(1).copied().unwrap_or(0.0) as f32,
                    wc.get(2).copied().unwrap_or(0.0) as f32,
                ],
                timer: uf1("timer", 0.0),
                frequency: uf1("frequency", 1.0).max(1e-6),
                amp: uf1("amp", 0.0),
            })
        }
        ShaderKind::Underwater => Some(PreparedShader::Underwater {
            base_angle: uf1("baseAngle", 0.0),
            radius: uf1("Radius", 0.0),
            time: uf1("Time", 0.0),
        }),
        ShaderKind::Wobble => {
            let tx = uf("texel").unwrap_or(&[]);
            Some(PreparedShader::Wobble {
                texel: [
                    tx.first().copied().unwrap_or(640.0).max(1e-6),
                    tx.get(1).copied().unwrap_or(480.0).max(1e-6),
                ],
                timer: uf1("timer", 0.0),
                frequency: uf1("frequency", 1.0),
            })
        }
        ShaderKind::Wind => Some(PreparedShader::Wind {
            time: uf1("Time", 0.0),
        }),
        ShaderKind::WindWave => {
            let w = uf("iWave").unwrap_or(&[]);
            let wm = uf("iWaveModifier").unwrap_or(&[]);
            let wx = w.first().copied().unwrap_or(0.0);
            let wy = w.get(1).copied().unwrap_or(0.0);
            let wz = w.get(2).copied().unwrap_or(0.0);
            let mx = wm.first().copied().unwrap_or(0.0);
            let my = wm.get(1).copied().unwrap_or(1.0);
            let mz = wm.get(2).copied().unwrap_or(0.0);
            Some(PreparedShader::WindWave {
                wave: [wx, wy, wz],
                mod_scale: wy * (mx.sin() + my + mz * wx),
            })
        }
        ShaderKind::Ripple => {
            let c = uf("rippleCenter").unwrap_or(&[]);
            let r = uf("rippleRad").unwrap_or(&[]);
            Some(PreparedShader::Ripple {
                center: [
                    c.first().copied().unwrap_or(0.0),
                    c.get(1).copied().unwrap_or(0.0),
                ],
                rad: [
                    r.first().copied().unwrap_or(1.0).max(1e-6),
                    r.get(1).copied().unwrap_or(100.0).max(1e-6),
                    r.get(2).copied().unwrap_or(10.0),
                    r.get(3).copied().unwrap_or(1.0),
                ],
                banding: uf1("rippleBanding", 0.0).round() as i32,
                fading: uf1("rippleFading", 1.0) != 0.0,
            })
        }
        ShaderKind::PetalCut => {
            let b = uf("lineBottom").unwrap_or(&[]);
            let t = uf("lineTop").unwrap_or(&[]);
            Some(PreparedShader::PetalCut {
                bottom: [
                    b.first().copied().unwrap_or(0.0),
                    b.get(1).copied().unwrap_or(0.0),
                ],
                top: [
                    t.first().copied().unwrap_or(0.0),
                    t.get(1).copied().unwrap_or(0.0),
                ],
            })
        }
        ShaderKind::Pinwheel => Some(PreparedShader::Pinwheel {
            base_rad: uf1("BaseAngle", 0.0).to_radians(),
            time: uf1("Time", 0.0),
            wavyness: uf1("Wavyness", 0.0),
        }),
        ShaderKind::PlatDashBlend => Some(PreparedShader::PlatDashBlend {
            time: uf1("iTime", 0.0),
        }),
        ShaderKind::Prophecy => {
            let s1 = render
                .sampler(shader, "sampler_1")
                .and_then(|t| resolve_shader_image(graphics, render, app_canvas, t, false))
                .map(|(img, _)| img);
            let s2 = render
                .sampler(shader, "sampler_2")
                .and_then(|t| resolve_shader_image(graphics, render, app_canvas, t, false))
                .map(|(img, _)| img);
            let c = uf("col").unwrap_or(&[]);
            Some(PreparedShader::Prophecy {
                s1,
                s2,
                time: uf1("time", 0.0),
                opacity: uf1("opacity", 1.0) as f32,
                col: [
                    c.first().copied().unwrap_or(1.0) as f32,
                    c.get(1).copied().unwrap_or(1.0) as f32,
                    c.get(2).copied().unwrap_or(1.0) as f32,
                ],
            })
        }
        ShaderKind::ProphecyLegend => {
            let tex = render
                .sampler(shader, "prophecy_tex")
                .and_then(|t| resolve_shader_image(graphics, render, app_canvas, t, false))
                .map(|(img, _)| img);
            Some(PreparedShader::ProphecyLegend {
                tex,
                time: uf1("time", 0.0),
            })
        }
        ShaderKind::TexScroll { ext: is_ext } => {
            let tex = render
                .sampler(shader, "scroll_tex")
                .and_then(|t| resolve_shader_image(graphics, render, app_canvas, t, false))
                .map(|(img, _)| img);
            let sp = uf("speed").unwrap_or(&[]);
            let uvs = uf("uvs").unwrap_or(&[]);
            Some(PreparedShader::TexScroll {
                tex,
                time: uf1("time", 0.0),
                speed: if is_ext {
                    [
                        sp.first().copied().unwrap_or(1.0),
                        sp.get(1).copied().unwrap_or(1.0),
                    ]
                } else {
                    [1.0, 1.0]
                },
                period: if is_ext { 32.0 } else { 64.0 },
                uvs: if is_ext {
                    [
                        uvs.first().copied().unwrap_or(0.0),
                        uvs.get(1).copied().unwrap_or(0.0),
                        uvs.get(2).copied().unwrap_or(1.0),
                        uvs.get(3).copied().unwrap_or(1.0),
                    ]
                } else {
                    [0.0, 0.0, 1.0, 1.0]
                },
            })
        }
        ShaderKind::Tunnel { variant } => {
            let (center, power, sign) = match variant {
                1 => (0.25, 2.0, -1.0),
                2 => (0.25, 3.0, -1.0),
                3 => (0.5, 2.8, -1.0),
                _ => (0.5, 2.0, 1.0),
            };
            Some(PreparedShader::Tunnel {
                center,
                power,
                amount: uf1("distort_amount", 0.0),
                sign,
            })
        }
        ShaderKind::ChannelChange { mode } => {
            let sampler_name = if mode == 2 {
                "noiseTexture"
            } else {
                "perlin_texture_page"
            };
            let noise = render
                .sampler(shader, sampler_name)
                .and_then(|t| resolve_shader_image(graphics, render, app_canvas, t, false))
                .map(|(img, _)| img);
            let tx = uf("texel").unwrap_or(&[]);
            let uvs = uf("u_UVs").unwrap_or(&[]);
            let ps = uf("u_pixelSize").unwrap_or(&[]);
            Some(PreparedShader::ChannelChange {
                noise,
                texel: [
                    tx.first().copied().unwrap_or(1.0 / 640.0),
                    tx.get(1).copied().unwrap_or(1.0 / 480.0).max(1e-6),
                ],
                strength: uf1("strength", 0.0),
                uvs: [
                    uvs.first().copied().unwrap_or(0.0),
                    uvs.get(1).copied().unwrap_or(0.0),
                    uvs.get(2).copied().unwrap_or(1.0),
                    uvs.get(3).copied().unwrap_or(1.0),
                ],
                pixel_size: [
                    ps.first().copied().unwrap_or(1.0 / 256.0),
                    ps.get(1).copied().unwrap_or(1.0 / 256.0),
                ],
                scanx: if mode == 2 {
                    uf1("noiseX", 0.0)
                } else {
                    uf1("scanx", 0.0)
                },
                fog_power: if mode == 1 {
                    uf1("fog_power", 0.0) as f32
                } else {
                    0.0
                },
                mode,
            })
        }
        ShaderKind::Crt1 => {
            let tx = uf("texel").unwrap_or(&[]);
            Some(PreparedShader::Crt1 {
                texel: [
                    tx.first().copied().unwrap_or(1.0 / 640.0),
                    tx.get(1).copied().unwrap_or(1.0 / 480.0),
                ],
                vig_scale: uf1("vignette_scale", 0.0) as f32,
                vig_int: uf1("vignette_intensity", 15.0) as f32,
                chroma: uf1("chromatic_scale", 0.0),
                filter_amt: uf1("filter_amount", 0.0) as f32,
                time: uf1("time", 0.0),
            })
        }
        ShaderKind::Crt2 { crt3 } => Some(PreparedShader::Crt2 {
            time: uf1("TIME", 0.0),
            aberration: if crt3 {
                0.34
            } else {
                uf1("aberation_amount", 0.45)
            },
            noise_amount: if crt3 { 0.09 } else { 0.04 },
        }),
        ShaderKind::Cylinder => Some(PreparedShader::Cylinder {
            rotation: uf1("rotation", 0.0),
            height: uf1("height", 0.0),
            scale: uf1("scale", 1.0),
            face: uf1("face", 1.0).round() as i32,
        }),
        ShaderKind::Orb => Some(PreparedShader::Orb),
        ShaderKind::Tower => {
            let tx = uf("texel").unwrap_or(&[]);
            let bc = uf("blendCol").unwrap_or(&[]);
            Some(PreparedShader::Tower {
                rotation: uf1("rotation", 0.0),
                height: uf1("height", 0.0),
                scale: uf1("scale", 1.0),
                texel_x: tx.first().copied().unwrap_or(256.0).max(1.0),
                face: uf1("face", 1.0).round() as i32,
                blend_col: [
                    bc.first().copied().unwrap_or(0.0) as f32,
                    bc.get(1).copied().unwrap_or(0.0) as f32,
                    bc.get(2).copied().unwrap_or(0.0) as f32,
                ],
            })
        }
        ShaderKind::VideoYuv => {
            let chroma = render
                .sampler(shader, "v_chroma")
                .and_then(|t| resolve_shader_image(graphics, render, app_canvas, t, false))
                .map(|(img, _)| img);
            Some(PreparedShader::VideoYuv { chroma })
        }
    }
}
