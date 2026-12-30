//! Platform-independent GPU draw command list recorded during frame rendering.
//!
//! Used by `GpuPresenter` (`src/gpu.rs`, under `feature = "gpu"`) to execute
//! hardware-accelerated 2D/3D rendering, custom transpiled shaders, FBO surfaces,
//! depth testing, and blend modes on `wgpu`.

#[cfg(target_os = "none")]
#[allow(unused_imports)]
use crate::{float_ext::FloatMath as _, std};
#[cfg(target_os = "none")]
#[allow(unused_imports)]
use alloc::{borrow::ToOwned, boxed::Box, format, string::{String, ToString}, vec, vec::Vec};
use crate::raster::RasterState;
use crate::render_state::{IDENTITY_MATRIX, TextureRef};

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
#[cfg_attr(feature = "gpu", derive(bytemuck::Pod, bytemuck::Zeroable))]
pub struct GpuVertex {
    pub pos: [f32; 3],
    pub uv: [f32; 2],
    pub color: [f32; 4],
    pub normal: [f32; 3],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GpuTopology {
    TriangleList,
    TriangleStrip,
    LineList,
    LineStrip,
    PointList,
}

impl GpuTopology {
    pub fn from_gm_primitive(kind: i32) -> Self {
        match kind {
            1 => Self::PointList,
            2 => Self::LineList,
            3 => Self::LineStrip,
            4 => Self::TriangleList,
            5 => Self::TriangleStrip,
            // TriangleFan (6) is expanded to TriangleList when recorded.
            _ => Self::TriangleList,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GpuPipelineState {
    pub blend: bool,
    pub factors: [u8; 4],
    pub equations: [u8; 2],
    pub color_mask: [bool; 4],
    pub ztest: bool,
    pub zwrite: bool,
    pub cullmode: i32,
}

impl From<RasterState> for GpuPipelineState {
    fn from(r: RasterState) -> Self {
        Self {
            blend: r.blend,
            factors: r.factors,
            equations: r.equations,
            color_mask: r.color_mask,
            ztest: r.ztest,
            zwrite: r.zwrite,
            cullmode: r.cullmode,
        }
    }
}

#[derive(Clone, Debug)]
pub struct GpuDrawBatch {
    pub target_surface: i32,
    pub target_size: (u32, u32),
    pub viewport: [f32; 4],
    pub scissor: Option<[u32; 4]>,
    pub world: [f32; 16],
    pub view: [f32; 16],
    pub proj: [f32; 16],
    pub shader_id: i32,
    pub uniforms: Vec<(String, Vec<f32>)>,
    #[cfg_attr(not(feature = "gpu"), allow(dead_code))]
    pub(crate) extra_samplers: Vec<(String, TextureRef)>,
    pub(crate) texture: Option<TextureRef>,
    pub linear: bool,
    pub repeat: bool,
    pub fog_enabled: bool,
    pub fog_color: [f32; 4],
    pub fog_start: f32,
    pub fog_rcp_range: f32,
    pub alpha_test: bool,
    pub alpha_ref: f32,
    pub state: GpuPipelineState,
    pub topology: GpuTopology,
    pub vertices: Vec<GpuVertex>,
    pub indices: Vec<u32>,
}

#[derive(Clone, Debug)]
pub enum GpuCommand {
    Clear {
        target_surface: i32,
        target_size: (u32, u32),
        color: [f32; 4],
        clear_depth: bool,
    },
    Draw(GpuDrawBatch),
}

/// All GPU commands recorded during a single frame.
#[derive(Clone, Debug, Default)]
pub struct GpuFrame {
    pub width: u32,
    pub height: u32,
    pub commands: Vec<GpuCommand>,
}

impl GpuFrame {
    pub fn reset(&mut self, width: u32, height: u32) {
        self.width = width;
        self.height = height;
        self.commands.clear();
    }

    pub fn push_clear(
        &mut self,
        target_surface: i32,
        target_size: (u32, u32),
        color: [f32; 4],
        clear_depth: bool,
    ) {
        self.commands.push(GpuCommand::Clear {
            target_surface,
            target_size,
            color,
            clear_depth,
        });
    }

    pub fn push_draw(&mut self, batch: GpuDrawBatch) {
        if batch.vertices.is_empty() {
            return;
        }
        // Coalesce consecutive compatible TriangleList batches to minimize draw calls.
        if batch.topology == GpuTopology::TriangleList {
            if let Some(GpuCommand::Draw(prev)) = self.commands.last_mut() {
                if prev.topology == GpuTopology::TriangleList
                    && prev.target_surface == batch.target_surface
                    && prev.target_size == batch.target_size
                    && prev.viewport == batch.viewport
                    && prev.scissor == batch.scissor
                    && prev.world == batch.world
                    && prev.view == batch.view
                    && prev.proj == batch.proj
                    && prev.shader_id == batch.shader_id
                    && prev.texture == batch.texture
                    && prev.linear == batch.linear
                    && prev.repeat == batch.repeat
                    && prev.state == batch.state
                    && prev.fog_enabled == batch.fog_enabled
                    && prev.fog_color == batch.fog_color
                    && prev.fog_start == batch.fog_start
                    && prev.fog_rcp_range == batch.fog_rcp_range
                    && prev.alpha_test == batch.alpha_test
                    && prev.alpha_ref == batch.alpha_ref
                    && prev.shader_id < 0
                    && prev.vertices.len() + batch.vertices.len() <= 65_536
                {
                    let base = prev.vertices.len() as u32;
                    // If the previous batch was non-indexed and the new batch is indexed (or vice versa),
                    // materialize explicit indices so indexed drawing stays valid.
                    if !prev.indices.is_empty() || !batch.indices.is_empty() {
                        if prev.indices.is_empty() {
                            prev.indices.extend(0..base);
                        }
                        if !batch.indices.is_empty() {
                            prev.indices.extend(batch.indices.iter().map(|&i| base + i));
                        } else {
                            prev.indices
                                .extend((0..batch.vertices.len() as u32).map(|i| base + i));
                        }
                    }
                    prev.vertices.extend_from_slice(&batch.vertices);
                    return;
                }
            }
        }
        self.commands.push(GpuCommand::Draw(batch));
    }
}

pub fn f64_mat_to_f32(m: &[f64; 16]) -> [f32; 16] {
    let mut out = [0.0f32; 16];
    for i in 0..16 {
        out[i] = m[i] as f32;
    }
    out
}

pub fn identity_f32() -> [f32; 16] {
    f64_mat_to_f32(&IDENTITY_MATRIX)
}

/// Builds a standard 2D orthographic projection matrix mapping `(x, y) .. (x+w, y+h)` to NDC `(-1..1, 1..-1)`.
pub fn ortho_2d_f32(x: f32, y: f32, w: f32, h: f32) -> [f32; 16] {
    let w = if w.abs() < 1e-6 { 1.0 } else { w };
    let h = if h.abs() < 1e-6 { 1.0 } else { h };
    // Column-major 4x4 matrix for WGSL `mat4x4<f32>`:
    // ndc_x = 2*(px - x)/w - 1 = (2/w)*px + (-1 - 2*x/w)
    // ndc_y = 1 - 2*(py - y)/h = (-2/h)*py + (1 + 2*y/h)
    [
        2.0 / w,
        0.0,
        0.0,
        0.0,
        0.0,
        -2.0 / h,
        0.0,
        0.0,
        0.0,
        0.0,
        1.0 / 32000.0,
        0.0,
        -1.0 - 2.0 * x / w,
        1.0 + 2.0 * y / h,
        0.5,
        1.0,
    ]
}

/// Builds a 4x4 column-major projection matrix composing a 2D affine `Projection::forward`
/// (`[a, b, c, d, tx, ty]` mapping world `(x, y)` to device pixel `(dx, dy)`) with NDC
/// mapping for a `(target_w, target_h)` render target.
pub fn projection_2d_to_mat4(forward: [f64; 6], target_w: u32, target_h: u32) -> [f32; 16] {
    let w = target_w.max(1) as f64;
    let h = target_h.max(1) as f64;
    let [a, b, c, d, tx, ty] = forward;
    let sx = 2.0 / w;
    let sy = 2.0 / h;
    [
        (a * sx) as f32,
        (-c * sy) as f32,
        0.0,
        0.0,
        (b * sx) as f32,
        (-d * sy) as f32,
        0.0,
        0.0,
        0.0,
        0.0,
        1.0 / 32000.0,
        0.0,
        (tx * sx - 1.0) as f32,
        (1.0 - ty * sy) as f32,
        0.5,
        1.0,
    ]
}

/// Multiplies two 4x4 column-major matrices (`a * b`).
pub fn mul_mat4_f32(a: [f32; 16], b: [f32; 16]) -> [f32; 16] {
    let mut out = [0.0f32; 16];
    for col in 0..4 {
        for row in 0..4 {
            let mut sum = 0.0f32;
            for k in 0..4 {
                sum += a[k * 4 + row] * b[col * 4 + k];
            }
            out[col * 4 + row] = sum;
        }
    }
    out
}
