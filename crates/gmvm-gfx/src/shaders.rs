use crate::graphics::{Canvas, Graphics, ImageView};
use crate::raster::div255;
use crate::render_state::{RenderState, TextureRef};
use std::sync::Arc;

pub enum ShaderImage<'a> {
    Borrowed(ImageView<'a>),
    Owned {
        width: usize,
        height: usize,
        rgba: Vec<u8>,
    },
}

impl ShaderImage<'_> {
    #[inline(always)]
    pub fn as_view(&self) -> ImageView<'_> {
        match self {
            Self::Borrowed(view) => *view,
            Self::Owned {
                width,
                height,
                rgba,
            } => ImageView {
                width: *width,
                height: *height,
                rgba,
            },
        }
    }
}

#[derive(Clone, Copy)]
pub struct ShadeInput<'a> {
    pub base: [u8; 4],
    pub tint: [u8; 4],
    pub atlas_uv: [f64; 2],
    pub frag_coord: [f64; 2],
    pub world_pos: [f64; 2],
    pub normal: [f64; 3],
    pub base_img: Option<ImageView<'a>>,
    pub linear: bool,
}

pub enum PreparedShader<'a> {
    Shoujo {
        time: f64,
        app_surf_width: f64,
        grad: Option<ShaderImage<'a>>,
        bubl: Option<ShaderImage<'a>>,
        star: Option<ShaderImage<'a>>,
    },
    ShadowBlend {
        col: [u8; 4],
    },
    ShadowBlendEvening {
        col: [u8; 4],
        pixelw: [f64; 2],
    },
    ForceFullAlpha,
    ForceColour {
        rgb: [u8; 3],
    },
    Lut {
        strength: f32,
        tex: ShaderImage<'a>,
        region: [f64; 4],
    },
    PalSwapper {
        entries: Vec<([u8; 4], [u8; 4])>,
    },
    GrayscalePalSwapper {
        entries: Vec<([u8; 4], [u8; 4])>,
    },
    PaletteMapper {
        entries: Vec<([u8; 3], [u8; 3])>,
        blend: f32,
        simple: bool,
    },
    PaletteMapperWave {
        entries: Vec<([u8; 3], [u8; 3])>,
        blend: f32,
        wave: [f64; 3],
    },
    Alpha {
        max_a: u8,
    },
    AlphaCeil,
    AlphaFloor,
    Fade {
        alpha: f32,
    },
    TintFilter {
        col: [f32; 4],
    },
    LinearAlpha,
    LinearAlphaMask,
    LuminosityToTransparency,
    Grayscale,
    GrayscaleFade {
        fade: f32,
    },
    GrayscaleSand {
        sands: [[f32; 3]; 4],
        sandcol: [u8; 3],
        tol: f32,
    },
    Recolour,
    Invert,
    Tone {
        saturation: f32,
        brightness: f32,
        tone_factor: f32,
        tone_dark: [f32; 3],
        tone_light: [f32; 3],
    },
    OverlayBlend,
    ScreenBlend,
    BrightnessToAlpha,
    FadeToBlack {
        starty: f32,
        endy: f32,
        starta: f32,
        enda: f32,
        fadeamount: f32,
        col: [f32; 3],
    },
    Chromakey {
        key_u: f32,
        key_v: f32,
        similarity: f32,
    },
    Saturation {
        position: f32,
    },
    Desaturation {
        amount: f32,
    },
    HueYiq {
        shift: f32,
    },
    HslYiq {
        hsl: [f32; 3],
    },
    HsvTransform {
        mat: [[f32; 3]; 3],
    },
    RgbReplace {
        r: [f32; 3],
        g: [f32; 3],
        b: [f32; 3],
    },
    RgbHsvShift {
        shift: [f32; 3],
        wrap_sv: bool,
    },
    RgbYiqMatShift {
        cos_s: f32,
        sin_s: f32,
    },
    LevelCorrection {
        in_min: [f32; 4],
        in_max: [f32; 4],
        out_min: [f32; 4],
        out_max: [f32; 4],
    },
    Rainbow {
        u0: f32,
        inv_du: f32,
        offset: f32,
    },
    DepthMap {
        top: f32,
        modifier: f32,
    },
    DepthMapTrippy {
        top: f32,
        thickness: f32,
        modifier: f32,
    },
    ColorMask {
        uv: [f64; 2],
    },
    Outline {
        col: [u8; 4],
        step: [f64; 2],
    },
    Footprint {
        shadow_col: [u8; 4],
        texel_y: f64,
    },
    BoxBlur {
        step: [f64; 2],
        start: i32,
        end: i32,
    },
    BlurDirectional {
        delta: [f64; 2],
        quality: usize,
    },
    BlurRadial {
        texel: [f64; 2],
        radius: f64,
        samples: usize,
    },
    Gaussian9 {
        step: [f64; 2],
    },
    MotionBlur {
        vec: [f64; 2],
        samples: usize,
    },
    MotionBlurAngle {
        step: [f64; 2],
        samples: usize,
    },
    Perspective,
    Dissolve {
        tex: ShaderImage<'a>,
        dissolve: f32,
        edge: f32,
        dissolve_uv: [f64; 2],
        default_uv: [f64; 2],
        c1: [f32; 3],
        c2: [f32; 3],
    },
    DistortionDonut {
        pos: [f64; 2],
        donut: [f64; 3],
    },
    FakeDepth {
        extents: [f64; 2],
        center_x: f64,
    },
    FakeDepthTower {
        extents: [f64; 2],
        offset: f64,
    },
    FountainEffect {
        time: f64,
        fall: f64,
        pos_offset: [f64; 2],
        res: [f64; 2],
        uvs: [f64; 4],
        alt: bool,
    },
    Steam {
        time: f64,
        pos_offset: [f64; 2],
        stretch: [f64; 2],
        uvs: [f64; 4],
    },
    CastleReflect {
        shadowheight: f64,
        pos_y: f64,
    },
    CastleReflectLayerBlend {
        obj_tex: Option<ShaderImage<'a>>,
        mask_tex: Option<ShaderImage<'a>>,
        obj_uvs: [f64; 4],
        tile_uvs: [f64; 4],
        mask_uvs: [f64; 4],
        bounds: [f64; 4],
    },
    ChromaticReflection {
        cos_a: f64,
        sin_a: f64,
        pattern_count: f64,
        holo_rad: f64,
        alpha: f32,
        time_x: f64,
    },
    WaterReflect {
        texel: [f64; 2],
        watercol: [f32; 3],
        timer: f64,
        frequency: f64,
        amp: f64,
    },
    Underwater {
        base_angle: f64,
        radius: f64,
        time: f64,
    },
    Wobble {
        texel: [f64; 2],
        timer: f64,
        frequency: f64,
    },
    Wind {
        time: f64,
    },
    WindWave {
        wave: [f64; 3],
        mod_scale: f64,
    },
    Ripple {
        center: [f64; 2],
        rad: [f64; 4],
        banding: i32,
        fading: bool,
    },
    PetalCut {
        bottom: [f64; 2],
        top: [f64; 2],
    },
    Pinwheel {
        base_rad: f64,
        time: f64,
        wavyness: f64,
    },
    PlatDashBlend {
        time: f64,
    },
    Prophecy {
        s1: Option<ShaderImage<'a>>,
        s2: Option<ShaderImage<'a>>,
        time: f64,
        opacity: f32,
        col: [f32; 3],
    },
    ProphecyLegend {
        tex: Option<ShaderImage<'a>>,
        time: f64,
    },
    TexScroll {
        tex: Option<ShaderImage<'a>>,
        time: f64,
        speed: [f64; 2],
        period: f64,
        uvs: [f64; 4],
    },
    Tunnel {
        center: f64,
        power: f64,
        amount: f64,
        sign: f64,
    },
    ChannelChange {
        noise: Option<ShaderImage<'a>>,
        texel: [f64; 2],
        strength: f64,
        uvs: [f64; 4],
        pixel_size: [f64; 2],
        scanx: f64,
        fog_power: f32,
        mode: u8,
    },
    Crt1 {
        texel: [f64; 2],
        vig_scale: f32,
        vig_int: f32,
        chroma: f64,
        filter_amt: f32,
        time: f64,
    },
    Crt2 {
        time: f64,
        aberration: f64,
        noise_amount: f32,
    },
    Cylinder {
        rotation: f64,
        height: f64,
        scale: f64,
        face: i32,
    },
    Orb,
    Tower {
        rotation: f64,
        height: f64,
        scale: f64,
        texel_x: f64,
        face: i32,
        blend_col: [f32; 3],
    },
    VideoYuv {
        chroma: Option<ShaderImage<'a>>,
    },
}

#[inline(always)]
fn sample_uv_f32(img: ImageView<'_>, u: f64, v: f64, linear: bool, wrap: bool) -> [f32; 4] {
    let p = sample_uv_u8(img, u, v, linear, wrap);
    [
        f32::from(p[0]) / 255.0,
        f32::from(p[1]) / 255.0,
        f32::from(p[2]) / 255.0,
        f32::from(p[3]) / 255.0,
    ]
}

#[inline(always)]
fn sample_uv_u8(img: ImageView<'_>, u: f64, v: f64, linear: bool, wrap: bool) -> [u8; 4] {
    if img.width == 0 || img.height == 0 {
        return [0; 4];
    }
    let u = if wrap {
        u.rem_euclid(1.0)
    } else {
        u.clamp(0.0, 1.0 - 1e-7)
    };
    let v = if wrap {
        v.rem_euclid(1.0)
    } else {
        v.clamp(0.0, 1.0 - 1e-7)
    };
    if !linear {
        let x = ((u * img.width as f64) as usize).min(img.width - 1);
        let y = ((v * img.height as f64) as usize).min(img.height - 1);
        return img.pixel(x, y);
    }
    img.sample(
        [u * img.width as f64, v * img.height as f64],
        [0.0, 0.0, img.width as f64, img.height as f64],
        true,
    )
    .unwrap_or([0, 0, 0, 0])
}

#[inline(always)]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline(always)]
fn rgb_to_hsv_f32(c: [f32; 3]) -> [f32; 3] {
    let [r, g, b] = c;
    let max_c = r.max(g).max(b);
    let min_c = r.min(g).min(b);
    let d = max_c - min_c;
    let e = 1e-5f32;
    let h = if d < e {
        0.0
    } else if max_c == r {
        ((g - b) / d).rem_euclid(6.0) / 6.0
    } else if max_c == g {
        ((b - r) / d + 2.0) / 6.0
    } else {
        ((r - g) / d + 4.0) / 6.0
    };
    [h, d / (max_c + e), max_c]
}

#[inline(always)]
fn hsv_to_rgb_f32(c: [f32; 3]) -> [f32; 3] {
    let [h, s, v] = c;
    let k = [1.0f32, 2.0 / 3.0, 1.0 / 3.0];
    [
        v * (1.0
            + s * ((((h + k[0]).rem_euclid(1.0) * 6.0 - 3.0).abs() - 1.0).clamp(0.0, 1.0) - 1.0)),
        v * (1.0
            + s * ((((h + k[1]).rem_euclid(1.0) * 6.0 - 3.0).abs() - 1.0).clamp(0.0, 1.0) - 1.0)),
        v * (1.0
            + s * ((((h + k[2]).rem_euclid(1.0) * 6.0 - 3.0).abs() - 1.0).clamp(0.0, 1.0) - 1.0)),
    ]
}

fn build_pal_swapper_entries(
    pal: ImageView<'_>,
    u0: f64,
    v0: f64,
    v1: f64,
    px_w: f64,
    px_h: f64,
    pal_id: f64,
    max_cap: usize,
) -> Vec<([u8; 4], [u8; 4])> {
    if px_h <= 0.0 || v1 <= v0 {
        return Vec::new();
    }
    let step_idx = (pal_id + 1.0).floor();
    let frac = pal_id.rem_euclid(1.0) as f32;
    let u_hi = u0 + px_w * step_idx;
    let u_lo = u_hi - px_w;
    let mut entries = Vec::new();
    let max_rows = (((v1 - v0) / px_h).round() as usize).min(max_cap);
    for row in 0..max_rows {
        let y = v0 + (row as f64) * px_h;
        if y >= v1 - px_h * 0.25 {
            break;
        }
        let src_c = sample_nearest_uv(pal, u0, y);
        let dst_lo = sample_nearest_uv(pal, u_lo, y);
        let dst_c = if frac <= 1e-6 {
            dst_lo
        } else {
            let dst_hi = sample_nearest_uv(pal, u_hi, y);
            let inv = 1.0 - frac;
            [
                (f32::from(dst_lo[0]) * inv + f32::from(dst_hi[0]) * frac).round() as u8,
                (f32::from(dst_lo[1]) * inv + f32::from(dst_hi[1]) * frac).round() as u8,
                (f32::from(dst_lo[2]) * inv + f32::from(dst_hi[2]) * frac).round() as u8,
                (f32::from(dst_lo[3]) * inv + f32::from(dst_hi[3]) * frac).round() as u8,
            ]
        };
        entries.push((src_c, dst_c));
    }
    entries
}

#[inline(always)]
fn float_to_u8(v: f64) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

#[inline(always)]
fn f32_to_u8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

#[inline(always)]
fn mul_rgba(a: [u8; 4], b: [u8; 4]) -> [u8; 4] {
    [
        div255(u32::from(a[0]) * u32::from(b[0])),
        div255(u32::from(a[1]) * u32::from(b[1])),
        div255(u32::from(a[2]) * u32::from(b[2])),
        div255(u32::from(a[3]) * u32::from(b[3])),
    ]
}

#[inline(always)]
fn lerp_rgb_f32(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    let inv = 1.0 - t;
    [
        (f32::from(a[0]) * inv + f32::from(b[0]) * t)
            .round()
            .clamp(0.0, 255.0) as u8,
        (f32::from(a[1]) * inv + f32::from(b[1]) * t)
            .round()
            .clamp(0.0, 255.0) as u8,
        (f32::from(a[2]) * inv + f32::from(b[2]) * t)
            .round()
            .clamp(0.0, 255.0) as u8,
    ]
}

fn resolve_shader_image<'a>(
    graphics: &'a Graphics,
    render: &RenderState,
    app_canvas: Option<&Canvas>,
    tex: TextureRef,
    use_subregion: bool,
) -> Option<(ShaderImage<'a>, [f64; 4])> {
    match tex {
        TextureRef::Surface(id) => {
            let canvas = if id == 0 {
                app_canvas
            } else {
                render.surface(id)
            }?;
            let (w, h) = canvas.dimensions();
            Some((
                ShaderImage::Owned {
                    width: w as usize,
                    height: h as usize,
                    rgba: canvas.pixels().to_vec(),
                },
                [0.0, 0.0, f64::from(w), f64::from(h)],
            ))
        }
        other => {
            let (view, rect) = graphics
                .resolve_texture_image(other, None, use_subregion)
                .ok()??;
            Some((ShaderImage::Borrowed(view), rect))
        }
    }
}

#[inline]
fn sample_nearest_uv(img: ImageView<'_>, u: f64, v: f64) -> [u8; 4] {
    if img.width == 0 || img.height == 0 {
        return [0, 0, 0, 0];
    }
    let ix =
        ((u * img.width as f64 + 1e-4).floor() as isize).clamp(0, img.width as isize - 1) as usize;
    let iy = ((v * img.height as f64 + 1e-4).floor() as isize).clamp(0, img.height as isize - 1)
        as usize;
    img.pixel(ix, iy)
}

#[inline]
fn sample_wrap_rgb(img: ImageView<'_>, u: f64, v: f64) -> [f64; 3] {
    if img.width == 0 || img.height == 0 {
        return [0.0; 3];
    }
    let ix = ((u.rem_euclid(1.0) * img.width as f64).floor() as usize).min(img.width - 1);
    let iy = ((v.rem_euclid(1.0) * img.height as f64).floor() as usize).min(img.height - 1);
    let p = img.pixel(ix, iy);
    [
        f64::from(p[0]) / 255.0,
        f64::from(p[1]) / 255.0,
        f64::from(p[2]) / 255.0,
    ]
}

#[inline]
fn rgb_to_yuv_uv(r: f32, g: f32, b: f32) -> (f32, f32) {
    (
        r * -0.169 + g * -0.331 + b * 0.5 + 0.5,
        r * 0.5 + g * -0.419 + b * -0.081 + 0.5,
    )
}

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
                    a *= (1.0 - (rad[0] - fade_start) / denom).min(1.0).max(0.0);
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
                    for c in 0..4 {
                        acc[c] *= r;
                    }
                }
                let fade = (4.0 - atlas_uv[1] * 3.0) as f32;
                let ta = f32::from(tint[3]) / 255.0;
                for c in 0..4 {
                    acc[c] = acc[c] * acc[c] * 1.3 * fade;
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
                    for (idx, mult) in [0.0, 1.0, 2.0, 4.0, 6.0].into_iter().enumerate() {
                        let nxt = sample_uv_f32(
                            img,
                            (*rotation + uoff + tx * mult).rem_euclid(1.0),
                            cv,
                            linear,
                            true,
                        );
                        let m = if *face == 1 {
                            nxt[3]
                        } else if idx == 0 {
                            cur[3]
                        } else {
                            cur[3]
                        };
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graphics::{Canvas, SpriteDraw};
    use crate::render_state::default_sprite_draw;

    #[test]
    fn shadowblend_forcefullalpha_forcecolour_and_palswapper() {
        let si = |base: [u8; 4]| ShadeInput {
            base,
            tint: [255; 4],
            atlas_uv: [0.0, 0.0],
            frag_coord: [0.0; 2],
            world_pos: [0.0; 2],
            normal: [0.0, 0.0, 1.0],
            base_img: None,
            linear: false,
        };
        let shadow = PreparedShader::ShadowBlend {
            col: [80, 40, 120, 200],
        };
        assert_eq!(
            shadow.shade_pixel(si([10, 20, 30, 0])),
            Some([80, 40, 120, 0])
        );
        assert_eq!(
            shadow.shade_pixel(si([10, 20, 30, 128])),
            Some([80, 40, 120, 128])
        );
        assert_eq!(
            shadow.shade_pixel(si([10, 20, 30, 255])),
            Some([80, 40, 120, 200])
        );

        let full_a = PreparedShader::ForceFullAlpha;
        assert_eq!(
            full_a.shade_pixel(si([50, 60, 70, 0])),
            Some([50, 60, 70, 0])
        );
        assert_eq!(
            full_a.shade_pixel(si([50, 60, 70, 12])),
            Some([50, 60, 70, 255])
        );

        let force_col = PreparedShader::ForceColour {
            rgb: [200, 100, 50],
        };
        assert_eq!(
            force_col.shade_pixel(si([10, 20, 30, 255])),
            Some([200, 100, 50, 255])
        );

        let pal = PreparedShader::PalSwapper {
            entries: vec![([10, 20, 30, 255], [200, 210, 220, 255])],
        };
        assert_eq!(
            pal.shade_pixel(si([10, 20, 30, 255])),
            Some([200, 210, 220, 255])
        );
        assert_eq!(
            pal.shade_pixel(si([50, 20, 30, 255])),
            Some([50, 20, 30, 255])
        );
    }

    #[test]
    fn lut_512_fast_path_blits_identity_and_tinted_luts() {
        // Build a 512x512 8x8-slice LUT where red is halved, green/blue preserved.
        let mut lut_rgba = vec![0u8; 512 * 512 * 4];
        for b_slice in 0..64usize {
            let bx = (b_slice % 8) * 64;
            let by = (b_slice / 8) * 64;
            let b_val = ((b_slice * 255 + 31) / 63) as u8;
            for g_i in 0..64usize {
                let g_val = ((g_i * 255 + 31) / 63) as u8;
                for r_i in 0..64usize {
                    let r_val = ((r_i * 255 + 31) / 63) as u8;
                    let idx = ((by + g_i) * 512 + (bx + r_i)) * 4;
                    lut_rgba[idx] = r_val / 2;
                    lut_rgba[idx + 1] = g_val;
                    lut_rgba[idx + 2] = b_val;
                    lut_rgba[idx + 3] = 255;
                }
            }
        }
        let lut_view = ImageView {
            width: 512,
            height: 512,
            rgba: &lut_rgba,
        };
        let shader = PreparedShader::Lut {
            strength: 1.0,
            tex: ShaderImage::Borrowed(lut_view),
            region: [0.0, 0.0, 512.0, 512.0],
        };
        let mut src = Canvas::new(2, 1).unwrap();
        src.pixels_mut()[0..8].copy_from_slice(&[200, 120, 60, 255, 100, 50, 240, 255]);

        let mut dst = Canvas::new(2, 1).unwrap();
        let draw: SpriteDraw = default_sprite_draw([0.0, 0.0]);
        dst.draw_canvas_shaded(&src, &draw, Some(&shader));

        let p0 = dst.pixel(0, 0);
        assert!((i32::from(p0[0]) - 100).abs() <= 2, "p0={p0:?}");
        assert!((i32::from(p0[1]) - 120).abs() <= 2, "p0={p0:?}");
        assert!((i32::from(p0[2]) - 60).abs() <= 2, "p0={p0:?}");
        assert_eq!(p0[3], 255);

        let p1 = dst.pixel(1, 0);
        assert!((i32::from(p1[0]) - 50).abs() <= 2, "p1={p1:?}");
        assert!((i32::from(p1[1]) - 50).abs() <= 2, "p1={p1:?}");
        assert!((i32::from(p1[2]) - 240).abs() <= 2, "p1={p1:?}");
        assert_eq!(p1[3], 255);
    }

    #[test]
    fn ported_ch2_to_ch5_shaders_render_expected_pixels() {
        // 1. shd_outline paints transparent pixels adjacent to opaque ones
        let mut src = Canvas::new(3, 3).unwrap();
        src.plot(1, 1, [200, 100, 50, 255]);
        let outline = PreparedShader::Outline {
            col: [255, 255, 0, 255],
            step: [1.0 / 3.0, 1.0 / 3.0],
        };
        let mut dst = Canvas::new(3, 3).unwrap();
        dst.draw_canvas_shaded(&src, &default_sprite_draw([0.0, 0.0]), Some(&outline));
        assert_eq!(dst.pixel(1, 1), [200, 100, 50, 255]);
        assert_eq!(dst.pixel(0, 1), [255, 255, 0, 255]);
        assert_eq!(dst.pixel(2, 2), [255, 255, 0, 255]);

        // 2. shd_blur_h averages horizontal neighbors
        let mut line = Canvas::new(3, 1).unwrap();
        line.plot(0, 0, [0, 0, 0, 255]);
        line.plot(1, 0, [255, 0, 0, 255]);
        line.plot(2, 0, [0, 0, 0, 255]);
        let blur = PreparedShader::BoxBlur {
            step: [1.0 / 3.0, 0.0],
            start: -1,
            end: 1,
        };
        let mut blurred = Canvas::new(3, 1).unwrap();
        blurred.draw_canvas_shaded(&line, &default_sprite_draw([0.0, 0.0]), Some(&blur));
        assert!((i32::from(blurred.pixel(1, 0)[0]) - 85).abs() <= 2);

        // 3. _filter_tintfilter_shader, shd_alpha_floor, shd_rgb_replace, shd_petalcut, shd_ripple
        let si = |base: [u8; 4], frag: [f64; 2]| ShadeInput {
            base,
            tint: [255; 4],
            atlas_uv: [0.5, 0.5],
            frag_coord: frag,
            world_pos: frag,
            normal: [0.25, 0.5, 0.5],
            base_img: None,
            linear: false,
        };
        let tint_sh = PreparedShader::TintFilter {
            col: [0.5, 1.0, 0.0, 1.0],
        };
        assert_eq!(
            tint_sh.shade_pixel(si([200, 100, 255, 255], [0.0, 0.0])),
            Some([100, 100, 0, 255])
        );
        assert_eq!(
            PreparedShader::AlphaFloor.shade_pixel(si([10, 20, 30, 200], [0.0, 0.0])),
            Some([10, 20, 30, 0])
        );
        assert_eq!(
            PreparedShader::AlphaFloor.shade_pixel(si([10, 20, 30, 255], [0.0, 0.0])),
            Some([10, 20, 30, 255])
        );
        let rep = PreparedShader::RgbReplace {
            r: [0.0, 1.0, 0.0],
            g: [0.0, 0.0, 1.0],
            b: [1.0, 0.0, 0.0],
        };
        assert_eq!(
            rep.shade_pixel(si([255, 0, 0, 255], [0.0, 0.0])),
            Some([0, 255, 0, 255])
        );
        let cut = PreparedShader::PetalCut {
            bottom: [10.0, 0.0],
            top: [10.0, 20.0],
        };
        assert_eq!(
            cut.shade_pixel(si([255, 255, 255, 255], [5.0, 10.0])),
            Some([0, 0, 0, 0])
        );
        assert_eq!(
            cut.shade_pixel(si([255, 255, 255, 255], [15.0, 10.0])),
            Some([255, 255, 255, 255])
        );

        // 4. sh_perspective uses normal.xy / normal.z as UV coordinates
        let mut tex = Canvas::new(2, 1).unwrap();
        tex.plot(0, 0, [255, 0, 0, 255]);
        tex.plot(1, 0, [0, 0, 255, 255]);
        let persp_px = PreparedShader::Perspective.shade_pixel(ShadeInput {
            base: [0; 4],
            tint: [255; 4],
            atlas_uv: [0.0, 0.0],
            frag_coord: [0.0, 0.0],
            world_pos: [0.0, 0.0],
            normal: [1.5, 1.0, 2.0], // u = 0.75 (blue half), v = 0.5
            base_img: Some(ImageView {
                width: 2,
                height: 1,
                rgba: tex.pixels(),
            }),
            linear: false,
        });
        assert_eq!(persp_px, Some([0, 0, 255, 255]));
    }

    #[test]
    fn shd_ripple_fades_by_default_without_fading_uniform() {
        let graphics = Graphics::default();
        let shader_names = vec![Arc::from("shd_ripple")];
        let mut render = RenderState::default();
        render.current_shader = 0;
        let u_center = render.get_or_create_uniform(0, "rippleCenter");
        let u_rad = render.get_or_create_uniform(0, "rippleRad");
        render.set_uniform_f(u_center, vec![50.0, 50.0]);
        // rad_cur == rad_max -> fully faded out when fading is enabled by default
        render.set_uniform_f(u_rad, vec![100.0, 100.0, 15.0]);
        let prepared = prepare_shader(&graphics, &shader_names, &render, None)
            .expect("shd_ripple should prepare");
        match prepared {
            PreparedShader::Ripple { fading, .. } => {
                assert!(fading, "shd_ripple must default to fading=true");
            }
            _ => panic!("expected PreparedShader::Ripple"),
        }
        let px = prepared.shade_pixel(ShadeInput {
            base: [255; 4],
            tint: [255, 255, 0, 255],
            atlas_uv: [0.5, 0.5],
            frag_coord: [148.0, 50.0],
            world_pos: [148.0, 50.0],
            normal: [0.0; 3],
            base_img: None,
            linear: false,
        });
        assert_eq!(
            px,
            Some([255, 255, 0, 0]),
            "ripple at rad_max must fade to alpha 0"
        );

        // Explicit rippleFading=0.0 still disables fading
        let u_fade = render.get_or_create_uniform(0, "rippleFading");
        render.set_uniform_f(u_fade, vec![0.0]);
        let prepared_nofade = prepare_shader(&graphics, &shader_names, &render, None)
            .expect("shd_ripple should prepare");
        let px_nofade = prepared_nofade.shade_pixel(ShadeInput {
            base: [255; 4],
            tint: [255, 255, 0, 255],
            atlas_uv: [0.5, 0.5],
            frag_coord: [148.0, 50.0],
            world_pos: [148.0, 50.0],
            normal: [0.0; 3],
            base_img: None,
            linear: false,
        });
        assert_eq!(px_nofade, Some([255, 255, 0, 255]));
    }

    #[test]
    fn shd_fakedepth_single_extent_splats_to_both_sides() {
        let graphics = Graphics::default();
        let shader_names = vec![Arc::from("shd_fakedepth")];
        let mut render = RenderState::default();
        render.current_shader = 0;
        let u_extents = render.get_or_create_uniform(0, "iExtents");
        let u_centerx = render.get_or_create_uniform(0, "iCenterX");
        // DELTARUNE Ch4 Titan climb backface pass sends a single float to vec2 iExtents.
        render.set_uniform_f(u_extents, vec![0.21812]);
        render.set_uniform_f(u_centerx, vec![0.5]);
        let prepared = prepare_shader(&graphics, &shader_names, &render, None)
            .expect("shd_fakedepth should prepare");
        match prepared {
            PreparedShader::FakeDepth { extents, center_x } => {
                assert!((extents[0] - 0.21812).abs() < 1e-6);
                assert!((extents[1] - 0.21812).abs() < 1e-6);
                assert!((center_x - 0.5).abs() < 1e-6);
            }
            _ => panic!("expected PreparedShader::FakeDepth"),
        }

        // Opaque tower wall at x in [0.28..0.72], transparent outside (left/right windows).
        let mut rgba = vec![0u8; 64 * 4];
        for x in 18..46 {
            let i = x * 4;
            rgba[i..i + 4].copy_from_slice(&[80, 80, 80, 255]);
        }
        let img = crate::graphics::ImageView {
            width: 64,
            height: 1,
            rgba: &rgba,
        };
        // Pixel on the left side outside the tower (u = 0.20, |u - 0.5| = 0.30 > 0.21812)
        // must remain transparent instead of smearing a solid black cutout over the left window.
        let px = prepared.shade_pixel(ShadeInput {
            base: [0, 0, 0, 0],
            tint: [255, 255, 255, 255],
            atlas_uv: [0.20, 0.5],
            frag_coord: [128.0, 240.0],
            world_pos: [128.0, 240.0],
            normal: [0.0; 3],
            base_img: Some(img),
            linear: false,
        });
        assert_eq!(
            px,
            Some([0, 0, 0, 0]),
            "left side outside iExtents must stay transparent"
        );
    }
}
