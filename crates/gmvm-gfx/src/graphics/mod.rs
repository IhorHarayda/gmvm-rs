use crate::archive::Archive;
use crate::program::GameInfo;
use crate::raster::{
    Projection, RasterState, blend_dest_alpha_swar, blend_over_2x2, blend_over_swar,
    blend_over_u32, div255, rgba_to_lanes,
};
use crate::render_state::{PrimitiveVertex, TextureRef};
use crate::shaders::{PreparedShader, ShadeInput};
use crate::value::FxHashMap;
use crate::{Error, Result};
use std::sync::OnceLock;
use std::io::{BufWriter, Read, Write};
use std::sync::Arc;


mod canvas_blit;
mod canvas_draw;
mod canvas_shaded;
mod lut;
mod sprites;
mod textures;
#[cfg(test)]
mod tests;

use lut::{LUT512_CACHE, Lut512Cache, SendMutPixels, lookup_lut_u32, parallel_pool};
use canvas_draw::{fill_rgba, weighted_color};
use textures::decode_texture;
pub use sprites::{Background, Graphics, NineSlice, PageItem, Sprite, SpriteDraw, page_region};
pub use textures::{ImageView, decode_pe_icon};

const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

#[derive(Clone, Copy, Debug)]
pub struct Color(pub u32);

impl Color {
    pub const WHITE: Self = Self(0xff_ff_ff);
    pub const BLACK: Self = Self(0);

    #[inline(always)]
    pub fn rgba(self, alpha: f64) -> [u8; 4] {
        [
            self.0 as u8,
            (self.0 >> 8) as u8,
            (self.0 >> 16) as u8,
            (255.0 * alpha.clamp(0.0, 1.0)).round() as u8,
        ]
    }
}

#[derive(Clone, Copy)]
pub struct Gradient {
    pub colors: [Color; 4],
    pub rect: [f64; 4],
}

impl Gradient {
    #[inline]
    fn rgba(self, point: [f64; 2], alpha: u8) -> [u8; 4] {
        let [x, y, w, h] = self.rect;
        let u = ((point[0] - x) / w.max(f64::EPSILON)).clamp(0.0, 1.0);
        let v = ((point[1] - y) / h.max(f64::EPSILON)).clamp(0.0, 1.0);
        let weights = [
            (1.0 - u) * (1.0 - v),
            u * (1.0 - v),
            u * v,
            (1.0 - u) * v,
        ];
        let mut result = weighted_color(&self.colors.map(|c| c.rgba(1.0)), weights);
        result[3] = alpha;
        result
    }
}

#[derive(Clone, Copy)]
pub struct CanvasProjectionState {
    projection: Projection,
    matrix_mvp: Option<[f64; 16]>,
    viewport_rect: [f64; 4],
    clip: [i32; 4],
}

pub struct Canvas {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    depth_buffer: Vec<f32>,
    projection: Projection,
    matrix_mvp: Option<[f64; 16]>,
    viewport_rect: [f64; 4],
    clip: [i32; 4],
    pub raster: RasterState,
}
