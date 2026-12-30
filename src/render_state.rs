#[cfg(target_os = "none")]
#[allow(unused_imports)]
use crate::{float_ext::FloatMath as _, std};
#[cfg(target_os = "none")]
#[allow(unused_imports)]
use alloc::{borrow::ToOwned, boxed::Box, format, string::{String, ToString}, vec, vec::Vec};
use crate::graphics::{Canvas, CanvasProjectionState, Color, SpriteDraw};
use crate::raster::RasterState;
use crate::{Error, Result};

use std::collections::BTreeMap;

pub(crate) const IDENTITY_MATRIX: [f64; 16] = [
    1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum TextureRef {
    /// A texture page item (`TPAG` pointer) on an embedded texture page.
    PageItem(usize),
    /// A whole embedded texture page index (`TXTR`).
    Page(usize),
    /// A dynamic sprite created at runtime via `sprite_create_from_surface` etc.
    DynamicSprite(i32),
    /// A render surface (`0` = application_surface, `>= 1` = user surface).
    Surface(i32),
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct PrimitiveVertex {
    pub position: [f64; 3],
    pub uv: [f64; 2],
    pub color: [u8; 4],
    pub normal: [f64; 3],
}

#[derive(Clone, Debug)]
pub(crate) struct PrimitiveBuilder {
    pub kind: i32,
    pub texture: Option<TextureRef>,
    pub vertices: Vec<PrimitiveVertex>,
}

#[derive(Clone, Debug)]
pub(crate) struct VertexBuffer {
    pub format: Option<i32>,
    pub frozen: bool,
    pub vertices: Vec<PrimitiveVertex>,
    pub pending_pos: [f64; 3],
    pub pending_uv: [f64; 2],
    pub pending_color: [u8; 4],
    pub pending_normal: [f64; 3],
    pub attr_index: usize,
}

impl Default for VertexBuffer {
    fn default() -> Self {
        Self {
            format: None,
            frozen: false,
            vertices: Vec::new(),
            pending_pos: [0.0, 0.0, 0.0],
            pending_uv: [0.0, 0.0],
            pending_color: [255, 255, 255, 255],
            pending_normal: [0.0, 0.0, 1.0],
            attr_index: 0,
        }
    }
}

#[derive(Clone)]
pub(crate) struct Camera {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub angle: f64,
    pub target: i32,
    pub border: [f64; 2],
    pub speed: [f64; 2],
    pub view_matrix: Option<[f64; 16]>,
    pub projection_matrix: Option<[f64; 16]>,
    pub update_script: Option<crate::Value>,
    pub begin_script: Option<crate::Value>,
    pub end_script: Option<crate::Value>,
}

#[derive(Clone, Copy)]
pub(crate) struct Fog {
    pub enabled: bool,
    pub color: Color,
    pub start: f64,
    pub end: f64,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
            angle: 0.0,
            target: -1,
            border: [32.0; 2],
            speed: [-1.0; 2],
            view_matrix: None,
            projection_matrix: None,
            update_script: None,
            begin_script: None,
            end_script: None,
        }
    }
}


pub(crate) use crate::video::VideoState;

#[derive(Clone, Debug)]
pub(crate) enum ParticleColorMode {
    Stops { colors: [u32; 3], count: u8 },
    Mix(u32, u32),
    Rgb([u8; 6]),
    Hsv([u8; 6]),
}

#[derive(Clone, Debug)]
pub(crate) struct ParticleType {
    pub sprite: i32,
    pub sprite_animate: bool,
    pub sprite_stretch: bool,
    pub sprite_random: bool,
    pub subimage: i32,
    pub shape: i32,
    pub color_mode: ParticleColorMode,
    pub alphas: [f64; 3],
    pub alpha_count: u8,
    pub size_x: [f64; 4], // min, max, incr, wiggle
    pub size_y: [f64; 4],
    pub scale: [f64; 2],
    pub speed: [f64; 4],  // min, max, incr, wiggle
    pub dir: [f64; 4],    // min, max, incr, wiggle
    pub orient: [f64; 4], // min, max, incr, wiggle
    pub orient_relative: bool,
    pub life: [f64; 2],
    pub gravity: f64,
    pub gravity_dir: f64,
    pub additive: bool,
    pub step_count: i32,
    pub step_type: i32,
    pub death_count: i32,
    pub death_type: i32,
}

impl Default for ParticleType {
    fn default() -> Self {
        Self {
            sprite: -1,
            sprite_animate: false,
            sprite_stretch: false,
            sprite_random: false,
            subimage: 0,
            shape: 0,
            color_mode: ParticleColorMode::Stops {
                colors: [0x00ff_ffff; 3],
                count: 1,
            },
            alphas: [1.0; 3],
            alpha_count: 1,
            size_x: [1.0, 1.0, 0.0, 0.0],
            size_y: [1.0, 1.0, 0.0, 0.0],
            scale: [1.0, 1.0],
            speed: [0.0, 0.0, 0.0, 0.0],
            dir: [0.0, 360.0, 0.0, 0.0],
            orient: [0.0, 0.0, 0.0, 0.0],
            orient_relative: false,
            life: [100.0, 100.0],
            gravity: 0.0,
            gravity_dir: 270.0,
            additive: false,
            step_count: 0,
            step_type: -1,
            death_count: 0,
            death_type: -1,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Particle {
    pub kind: i32,
    pub x: f64,
    pub y: f64,
    pub vx: f64,
    pub vy: f64,
    pub speed: f64,
    pub dir: f64,
    pub size_x: f64,
    pub size_y: f64,
    pub angle: f64,
    pub color_override: Option<u32>,
    pub frame: f64,
    pub life: f64,
    pub max_life: f64,
}

#[derive(Clone, Debug)]
pub(crate) struct ParticleEmitter {
    pub rect: [f64; 4], // xmin, xmax, ymin, ymax
    pub shape: i32,     // 0=rect, 1=ellipse, 2=diamond, 3=line
    pub distr: i32,     // 0=linear, 1=gaussian, 2=invgaussian
    pub enabled: bool,
    pub stream_type: i32,
    pub stream_count: i32,
    pub delay_min: f64,
    pub delay_max: f64,
    pub delay_left: f64,
    pub interval_min: f64,
    pub interval_max: f64,
    pub interval_left: f64,
}

impl Default for ParticleEmitter {
    fn default() -> Self {
        Self {
            rect: [0.0; 4],
            shape: 0,
            distr: 0,
            enabled: true,
            stream_type: -1,
            stream_count: 0,
            delay_min: 0.0,
            delay_max: 0.0,
            delay_left: 0.0,
            interval_min: 0.0,
            interval_max: 0.0,
            interval_left: 0.0,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ParticleSystem {
    pub depth: i32,
    pub layer: i32,
    pub position: [f64; 2],
    pub persistent: bool,
    pub auto_update: bool,
    pub auto_draw: bool,
    pub old_to_new: bool,
    pub particles: Vec<Particle>,
    pub emitters: BTreeMap<i32, ParticleEmitter>,
    pub next_emitter: i32,
}

impl Default for ParticleSystem {
    fn default() -> Self {
        Self {
            depth: 0,
            layer: -1,
            position: [0.0, 0.0],
            persistent: true,
            auto_update: true,
            auto_draw: true,
            old_to_new: true,
            particles: Vec::new(),
            emitters: BTreeMap::new(),
            next_emitter: 1,
        }
    }
}

#[derive(Default)]
pub(crate) struct RenderState {
    surfaces: BTreeMap<i32, Canvas>,
    targets: Vec<i32>,
    saved_projections: Vec<Option<CanvasProjectionState>>,
    next_surface: i32,
    pub cameras: BTreeMap<i32, Camera>,
    pub room_cameras: Vec<i32>,
    pub view_surfaces: [i32; 8],
    pub default_camera: i32,
    pub active_camera: i32,
    next_camera: i32,
    pub window_size: Option<(u32, u32)>,
    pub display_size: Option<(u32, u32)>,
    pub window_caption: Option<String>,
    pub fullscreen: bool,
    pub borderless_fullscreen: bool,
    pub application_surface_draw: bool,
    pub application_surface_enabled: bool,
    pub application_size: Option<(u32, u32)>,
    pub raster: RasterState,
    pub state_stack: Vec<(RasterState, Option<Fog>)>,
    pub fog: Option<Fog>,
    pub draw_depth: f64,
    pub forced_depth: Option<i32>,
    pub current_shader: i32,
    shader_uniforms:
        crate::value::FxHashMap<i32, crate::value::FxHashMap<std::sync::Arc<str>, i32>>,
    next_shader_uniform: i32,
    uniform_floats: crate::value::FxHashMap<i32, Vec<f64>>,
    uniform_samplers: crate::value::FxHashMap<i32, TextureRef>,
    pub vertex_formats: BTreeMap<i32, Vec<(i32, i32)>>,
    pub current_format: Option<Vec<(i32, i32)>>,
    next_vertex_format: i32,
    pub buffers: BTreeMap<i32, VertexBuffer>,
    next_vertex_buffer: i32,
    pub primitive: Option<PrimitiveBuilder>,
    pub texture_handles: crate::value::FxHashMap<i32, TextureRef>,
    texture_reverse: crate::value::FxHashMap<TextureRef, i32>,
    next_texture_handle: i32,
    pub matrices: [[f64; 16]; 3],
    pub matrix_stack: Vec<[f64; 16]>,
    pub surface_depth_disabled: bool,
    pub video: VideoState,
    pub part_types: BTreeMap<i32, ParticleType>,
    pub next_part_type: i32,
    pub part_systems: BTreeMap<i32, ParticleSystem>,
    pub next_part_system: i32,
    pub d3d_enabled: bool,
    pub zfunc: i32,
    pub d3d_models: BTreeMap<i32, Vec<(i32, Vec<PrimitiveVertex>)>>,
    pub next_d3d_model: i32,
    pub gpu_frame: crate::gpu_cmd::GpuFrame,
    pub gpu_recording: bool,
}

impl RenderState {
    pub fn new() -> Self {
        let mut cameras = BTreeMap::new();
        cameras.insert(0, Camera::default());
        Self {
            next_surface: 1,
            cameras,
            next_camera: 9,
            view_surfaces: [-1; 8],
            default_camera: 0,
            active_camera: -1,
            application_surface_draw: true,
            application_surface_enabled: true,
            current_shader: -1,
            next_texture_handle: 1,
            matrices: [IDENTITY_MATRIX; 3],
            next_part_type: 1,
            next_part_system: 1,
            zfunc: 4, // cmpfunc_lessequal
            next_d3d_model: 1,
            ..Self::default()
        }
    }

    pub fn register_texture(&mut self, tex: TextureRef) -> Result<i32> {
        if let Some(&id) = self.texture_reverse.get(&tex) {
            return Ok(id);
        }
        let id = self.next_texture_handle;
        self.next_texture_handle = next_id(id)?;
        self.texture_handles.insert(id, tex);
        self.texture_reverse.insert(tex, id);
        Ok(id)
    }

    pub fn resolve_texture(&self, id: i32) -> Option<TextureRef> {
        if id < 0 {
            return None;
        }
        self.texture_handles
            .get(&id)
            .copied()
            .or_else(|| Some(TextureRef::Page(id as usize)))
    }

    pub fn get_or_create_uniform(&mut self, shader: i32, name: &str) -> i32 {
        let entry = self.shader_uniforms.entry(shader).or_default();
        if let Some(&handle) = entry.get(name) {
            return handle;
        }
        let handle = self.next_shader_uniform;
        self.next_shader_uniform = self.next_shader_uniform.saturating_add(1);
        entry.insert(std::sync::Arc::<str>::from(name), handle);
        handle
    }

    pub fn set_uniform_f(&mut self, handle: i32, values: Vec<f64>) {
        if handle >= 0 {
            self.uniform_floats.insert(handle, values);
        }
    }

    pub fn set_sampler(&mut self, handle: i32, tex: TextureRef) {
        if handle >= 0 {
            self.uniform_samplers.insert(handle, tex);
        }
    }

    pub fn uniform_f(&self, shader: i32, name: &str) -> Option<&[f64]> {
        let handle = self.shader_uniforms.get(&shader)?.get(name)?;
        self.uniform_floats.get(handle).map(Vec::as_slice)
    }

    pub fn sampler(&self, shader: i32, name: &str) -> Option<TextureRef> {
        let handle = self.shader_uniforms.get(&shader)?.get(name)?;
        self.uniform_samplers.get(handle).copied()
    }

    pub fn shader_uniforms_for(&self, shader: i32) -> Vec<(String, Vec<f32>)> {
        let Some(map) = self.shader_uniforms.get(&shader) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (name, handle) in map {
            if let Some(vals) = self.uniform_floats.get(handle) {
                out.push((name.to_string(), vals.iter().map(|&v| v as f32).collect()));
            }
        }
        out
    }

    pub fn shader_samplers_for(&self, shader: i32) -> Vec<(String, TextureRef)> {
        let Some(map) = self.shader_uniforms.get(&shader) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (name, handle) in map {
            if let Some(&tex) = self.uniform_samplers.get(handle) {
                out.push((name.to_string(), tex));
            }
        }
        out
    }

    pub fn surface(&self, id: i32) -> Option<&Canvas> {
        self.surfaces.get(&id)
    }

    pub fn surface_mut(&mut self, id: i32) -> Option<&mut Canvas> {
        self.surfaces.get_mut(&id)
    }

    #[cfg(feature = "gpu")]
    pub fn take_surface(&mut self, id: i32) -> Option<Canvas> {
        self.surfaces.remove(&id)
    }

    #[cfg(feature = "gpu")]
    pub fn restore_surface(&mut self, id: i32, canvas: Canvas) {
        self.surfaces.insert(id, canvas);
    }

    pub fn target(&mut self) -> Option<&mut Canvas> {
        self.targets.last().and_then(|id| self.surfaces.get_mut(id))
    }

    pub fn draw_target<'a>(&'a mut self, screen: Option<&'a mut Canvas>) -> Option<&'a mut Canvas> {
        let raster = self.raster_for_draw();
        let target = if self.has_target() {
            if self.target_id() == 0 {
                screen
            } else {
                self.target()
            }
        } else {
            screen
        }?;
        target.raster = raster;
        Some(target)
    }

    pub(crate) fn raster_for_draw(&self) -> RasterState {
        let mut raster = self.raster;
        if let Some(fog) = self.fog.filter(|fog| fog.enabled) {
            let depth = self.forced_depth.map(f64::from).unwrap_or(self.draw_depth);
            let distance = 16_000.0 - depth.clamp(-16_000.0, 16_000.0);
            let amount = if fog.start == fog.end {
                // Zero fog range is used as a solid tint for outlines and damage flashes.
                1.0
            } else {
                ((distance - fog.start) / (fog.end - fog.start)).clamp(0.0, 1.0)
            };
            raster.fog = Some((fog.color.rgba(1.0), (amount * 255.0).round() as u8));
        }
        raster
    }

    pub fn reset_targets(&mut self) {
        while self.reset_target() {}
    }

    pub fn has_target(&self) -> bool {
        !self.targets.is_empty()
    }

    pub fn target_id(&self) -> i32 {
        self.targets.last().copied().unwrap_or(-1)
    }

    pub fn set_target(&mut self, id: i32) -> bool {
        if self.targets.len() >= 64 {
            return false;
        }
        if id == 0 && self.application_surface_enabled {
            self.targets.push(0);
            self.saved_projections.push(None);
            return true;
        }
        if let Some(surface) = self.surfaces.get_mut(&id) {
            let prev = surface.save_projection_state();
            surface.reset_projection();
            self.targets.push(id);
            self.saved_projections.push(Some(prev));
            true
        } else {
            false
        }
    }

    pub fn reset_target(&mut self) -> bool {
        let Some(id) = self.targets.pop() else {
            return false;
        };
        if let Some(Some(prev)) = self.saved_projections.pop() {
            if let Some(surface) = self.surfaces.get_mut(&id) {
                surface.restore_projection_state(prev);
            }
        }
        true
    }

    pub fn create_surface(&mut self, width: i32, height: i32) -> Result<i32> {
        let id = self.next_surface;
        self.resize_surface(id, width, height)?;
        self.next_surface = next_id(id)?;
        Ok(id)
    }

    pub fn resize_surface(&mut self, id: i32, width: i32, height: i32) -> Result<()> {
        let width = width.max(1);
        let height = height.max(1);
        let used: u64 = self
            .surfaces
            .iter()
            .filter(|(key, _)| **key != id)
            .map(|(_, canvas)| {
                let (width, height) = canvas.dimensions();
                u64::from(width) * u64::from(height)
            })
            .sum();
        if used + width as u64 * height as u64 > 64 * 1024 * 1024 {
            return Err(Error::new(format!(
                "surface dimensions ({width}x{height}, used={used}) exceed runtime limits"
            )));
        }
        self.surfaces
            .insert(id, Canvas::new(width as u32, height as u32)?);
        Ok(())
    }

    pub fn free_surface(&mut self, id: i32) {
        self.targets.retain(|target| *target != id);
        self.surfaces.remove(&id);
    }

    pub fn ensure_video_surface(&mut self, current_id: i32, width: u32, height: u32) -> Option<(i32, *mut Canvas)> {
        if current_id >= 0 {
            if let Some(surf) = self.surfaces.get(&current_id) {
                if surf.dimensions() == (width, height) {
                    return self
                        .surfaces
                        .get_mut(&current_id)
                        .map(|c| (current_id, c as *mut Canvas));
                }
            }
            let _ = self.resize_surface(current_id, width as i32, height as i32).ok()?;
            return self
                .surfaces
                .get_mut(&current_id)
                .map(|c| (current_id, c as *mut Canvas));
        }
        let id = self.create_surface(width as i32, height as i32).ok()?;
        self.surfaces
            .get_mut(&id)
            .map(|c| (id, c as *mut Canvas))
    }

    pub fn surface_draw(
        &mut self,
        screen: Option<&mut Canvas>,
        id: i32,
        style: SpriteDraw,
        part: Option<[f64; 4]>,
        shader: Option<&crate::shaders::PreparedShader<'_>>,
    ) -> Result<()> {
        if self.target_id() == id {
            return Err(Error::new("cannot draw a surface onto itself"));
        }
        let raster = self.raster_for_draw();
        let draw = |source: &Canvas, target: &mut Canvas| {
            target.raster = raster;
            if let Some(part) = part {
                target.draw_canvas_part_shaded(source, part, &style, shader);
            } else {
                target.draw_canvas_shaded(source, &style, shader);
            }
        };
        if self.has_target() && self.target_id() != 0 {
            // Move the destination out while reading the source, then restore its identity.
            let target_id = self.target_id();
            let mut target = self.surfaces.remove(&target_id).unwrap();
            if let Some(source) = self.surface(id) {
                draw(source, &mut target);
            }
            self.surfaces.insert(target_id, target);
        } else if let (Some(source), Some(target)) = (self.surface(id), screen) {
            draw(source, target);
        }
        Ok(())
    }

    pub fn create_camera(&mut self, camera: Camera) -> Result<i32> {
        let id = self.next_camera.max(9);
        self.next_camera = next_id(id)?;
        self.cameras.insert(id, camera);
        Ok(id)
    }

    /// Updates camera ID `0` (GMS2's persistent `camera_get_default()` camera),
    /// sized to the current room so scripts passing literal `0` (e.g.
    /// `obj_church_night_vfx` calling `camera_get_view_width(0)`) read the
    /// default room camera instead of `view_camera[0]`.
    pub fn set_default_camera(&mut self, camera: Camera) {
        self.cameras.insert(0, camera);
    }

    pub fn set_room_camera(&mut self, slot: usize, camera: Camera) -> i32 {
        let id = (slot as i32) + 1;
        self.cameras.insert(id, camera);
        self.room_cameras.push(id);
        id
    }

    pub fn camera(&self, id: i32) -> Result<&Camera> {
        self.cameras
            .get(&id)
            .ok_or_else(|| Error::new(format!("unknown camera {id}")))
    }

    pub fn camera_mut(&mut self, id: i32) -> Result<&mut Camera> {
        self.cameras
            .get_mut(&id)
            .ok_or_else(|| Error::new(format!("unknown camera {id}")))
    }

    pub fn vertex_create(&mut self) -> Result<i32> {
        let id = self.next_vertex_buffer;
        self.next_vertex_buffer = next_id(id)?;
        self.buffers.insert(id, VertexBuffer::default());
        Ok(id)
    }

    pub fn vertex_format_finish(&mut self) -> Result<i32> {
        let id = self.next_vertex_format;
        let format = self
            .current_format
            .take()
            .ok_or_else(|| Error::new("vertex_format_end without vertex_format_begin"))?;
        self.next_vertex_format = next_id(id)?;
        self.vertex_formats.insert(id, format);
        Ok(id)
    }

    pub fn vertex_push_attr(&mut self, id: i32) {
        let Some(buffer) = self.buffers.get_mut(&id) else {
            return;
        };
        let format_len = buffer
            .format
            .and_then(|fmt| self.vertex_formats.get(&fmt))
            .map(Vec::len)
            .unwrap_or(0);
        buffer.attr_index += 1;
        if format_len > 0 && buffer.attr_index >= format_len {
            buffer.vertices.push(PrimitiveVertex {
                position: buffer.pending_pos,
                uv: buffer.pending_uv,
                color: buffer.pending_color,
                normal: buffer.pending_normal,
            });
            buffer.attr_index = 0;
            buffer.pending_pos = [0.0, 0.0, 0.0];
            buffer.pending_uv = [0.0, 0.0];
            buffer.pending_color = [255, 255, 255, 255];
            buffer.pending_normal = [0.0, 0.0, 1.0];
        }
    }
}

fn next_id(id: i32) -> Result<i32> {
    id.checked_add(1)
        .ok_or_else(|| Error::new("render resource id limit exceeded"))
}

pub(crate) fn default_sprite_draw(position: [f64; 2]) -> SpriteDraw {
    SpriteDraw {
        id: -1,
        frame: 0.0,
        position,
        scale: [1.0, 1.0],
        angle: 0.0,
        blend: Color::WHITE,
        alpha: 1.0,
        gradient: None,
    }
}
