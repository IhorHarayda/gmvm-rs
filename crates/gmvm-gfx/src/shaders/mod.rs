use crate::graphics::ImageView;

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

mod eval;
mod lut;
mod math;
mod prepare;

#[cfg(test)]
mod tests;

pub use lut::{LUT512_TABLES, Lut512Tables, sample_lut_general};
pub use prepare::{is_shader_supported, prepare_shader};
