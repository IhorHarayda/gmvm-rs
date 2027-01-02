//! Hardware-accelerated `wgpu` 2D/3D renderer and presenter for `gmvm`.
//!
//! Supports:
//! - Direct GPU rendering of `GpuFrame` draw batches (2D sprites, primitives, 3D vertex buffers,
//!   arbitrary camera/projection matrices, depth buffer, backface culling, and all GM blend modes).
//! - Automatic compilation of GameMaker `SHDR` GLSL ES shaders via `shader_transpiler` into WGSL
//!   with reflected user uniforms and custom `sampler2D` bindings.
//! - Offscreen GPU render targets (surfaces / FBOs) with `Depth32Float` attachments.
//! - Seamless CPU framebuffer presentation fallback (`GpuPresenter::present`).

use crate::gpu_cmd::{
    GpuCommand, GpuDrawBatch, GpuFrame, GpuPipelineState, GpuTopology, GpuVertex, mul_mat4_f32,
};
use crate::graphics::{Canvas, Graphics};
use crate::render_state::TextureRef;
use crate::shader_transpiler::{
    RawShaderSource, TranspiledShader, UniformType, transpile_gm_shader,
};
use crate::{Error, Result};
use bytemuck::{Pod, Zeroable};
use std::collections::{HashMap, HashSet};
use wgpu::util::DeviceExt;

const PRESENT_WGSL: &str = r#"
struct Uniforms {
    scale: vec2<f32>,
    _pad: vec2<f32>,
};

@group(0) @binding(0) var frame_tex: texture_2d<f32>;
@group(0) @binding(1) var frame_sampler: sampler;
@group(0) @binding(2) var<uniform> uniforms: Uniforms;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VsOut {
    var positions = array<vec2<f32>, 6>(
        vec2<f32>(-1.0,  1.0),
        vec2<f32>( 1.0,  1.0),
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 1.0,  1.0),
        vec2<f32>( 1.0, -1.0),
    );
    var uvs = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(1.0, 1.0),
    );
    var out: VsOut;
    out.pos = vec4<f32>(positions[idx] * uniforms.scale, 0.0, 1.0);
    out.uv = uvs[idx];
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    return textureSample(frame_tex, frame_sampler, in.uv);
}
"#;

const DEFAULT_GM_WGSL: &str = r#"
const MATRIX_VIEW: i32 = 0;
const MATRIX_PROJECTION: i32 = 1;
const MATRIX_WORLD: i32 = 2;
const MATRIX_WORLD_VIEW: i32 = 3;
const MATRIX_WORLD_VIEW_PROJECTION: i32 = 4;

struct GmBuiltins {
    gm_Matrices: array<mat4x4<f32>, 5>,
    gm_FogColour: vec4<f32>,
    gm_FogParams: vec4<f32>, // x=enabled, y=start, z=rcp_range, w=0
    gm_AlphaTest: vec4<f32>, // x=enabled, y=alpha_ref, z=0, w=0
};
@group(0) @binding(0) var<uniform> gm_builtin: GmBuiltins;

struct GmUserUniforms {
    _gm_dummy: vec4<f32>,
};
@group(0) @binding(1) var<uniform> gm_user: GmUserUniforms;

@group(1) @binding(0) var gm_BaseTexture: texture_2d<f32>;
@group(1) @binding(1) var gm_BaseSampler: sampler;

struct VsIn {
    @location(0) in_Position: vec3<f32>,
    @location(1) in_TextureCoord: vec2<f32>,
    @location(2) in_Colour: vec4<f32>,
    @location(3) in_Normal: vec3<f32>,
};

struct VsOut {
    @builtin(position) position: vec4<f32>,
    @location(0) v_vTexcoord: vec2<f32>,
    @location(1) v_vColour: vec4<f32>,
    @location(2) v_fog_dist: f32,
};

@vertex
fn vs_main(in: VsIn) -> VsOut {
    var out: VsOut;
    let world_pos = gm_builtin.gm_Matrices[MATRIX_WORLD] * vec4<f32>(in.in_Position, 1.0);
    let view_pos = gm_builtin.gm_Matrices[MATRIX_VIEW] * world_pos;
    out.position = gm_builtin.gm_Matrices[MATRIX_PROJECTION] * view_pos;
    out.v_vTexcoord = in.in_TextureCoord;
    out.v_vColour = in.in_Colour;
    out.v_fog_dist = abs(view_pos.z);
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    var col = in.v_vColour * textureSample(gm_BaseTexture, gm_BaseSampler, in.v_vTexcoord);
    if (gm_builtin.gm_AlphaTest.x > 0.5 && col.a <= gm_builtin.gm_AlphaTest.y) {
        discard;
    }
    if (gm_builtin.gm_FogParams.x > 0.5) {
        let f = clamp((in.v_fog_dist - gm_builtin.gm_FogParams.y) * gm_builtin.gm_FogParams.z, 0.0, 1.0);
        col = vec4<f32>(mix(col.rgb, gm_builtin.gm_FogColour.rgb, f), col.a);
    }
    return col;
}
"#;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct PresentUniforms {
    scale: [f32; 2],
    _pad: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GmBuiltinsUniform {
    matrices: [[f32; 16]; 5],
    fog_colour: [f32; 4],
    fog_params: [f32; 4],
    alpha_test: [f32; 4],
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct PipelineKey {
    shader_id: i32,
    topology: GpuTopology,
    state: GpuPipelineState,
    has_depth: bool,
    extra_sampler_count: usize,
}

struct CompiledGpuShader {
    module: wgpu::ShaderModule,
    transpiled: TranspiledShader,
    extra_bgl: Option<wgpu::BindGroupLayout>,
}

struct GpuSurfaceTarget {
    _color: wgpu::Texture,
    color_view: wgpu::TextureView,
    _depth: wgpu::Texture,
    depth_view: wgpu::TextureView,
    size: (u32, u32),
}

struct GpuCachedTexture {
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
}

pub struct GpuPresenter {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    tex_format: wgpu::TextureFormat,
    present_bgl: wgpu::BindGroupLayout,
    present_pipeline: wgpu::RenderPipeline,
    present_sampler: wgpu::Sampler,
    present_uniform_buf: wgpu::Buffer,
    frame_texture: Option<wgpu::Texture>,
    frame_bind_group: Option<wgpu::BindGroup>,
    frame_size: (u32, u32),
    last_scale: [f32; 2],
    adapter_name: String,

    // Hardware 2D/3D rendering pipeline resources
    draw_format: wgpu::TextureFormat,
    builtin_bgl: wgpu::BindGroupLayout,
    base_tex_bgl: wgpu::BindGroupLayout,
    default_shader: wgpu::ShaderModule,
    samplers: [wgpu::Sampler; 4], // [nearest_clamp, linear_clamp, nearest_repeat, linear_repeat]
    white_tex: GpuCachedTexture,
    surfaces: HashMap<i32, GpuSurfaceTarget>,
    textures: HashMap<TextureRef, GpuCachedTexture>,
    compiled_shaders: HashMap<i32, CompiledGpuShader>,
    failed_shaders: HashSet<i32>,
    pipelines: HashMap<PipelineKey, wgpu::RenderPipeline>,
}

struct RawDisplayHolder(wgpu::rwh::RawDisplayHandle);

// SAFETY: `GpuPresenter` is always dropped before the SDL2 `Window` that owns the display handle.
unsafe impl Send for RawDisplayHolder {}
unsafe impl Sync for RawDisplayHolder {}

impl std::fmt::Debug for RawDisplayHolder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("RawDisplayHolder").field(&self.0).finish()
    }
}

impl wgpu::rwh::HasDisplayHandle for RawDisplayHolder {
    fn display_handle(
        &self,
    ) -> std::result::Result<wgpu::rwh::DisplayHandle<'_>, wgpu::rwh::HandleError> {
        Ok(unsafe { wgpu::rwh::DisplayHandle::borrow_raw(self.0) })
    }
}

impl GpuPresenter {
    pub fn new<W>(window: &W, width: u32, height: u32) -> Result<Self>
    where
        W: wgpu::rwh::HasWindowHandle + wgpu::rwh::HasDisplayHandle,
    {
        let raw_display = window
            .display_handle()
            .map_err(|err| Error::new(format!("wgpu display handle error: {err}")))?
            .as_raw();
        let mut desc = wgpu::InstanceDescriptor::new_with_display_handle(Box::new(
            RawDisplayHolder(raw_display),
        ));
        desc.backends = wgpu::Backends::all();
        let instance = wgpu::Instance::new(desc);
        let target = unsafe { wgpu::SurfaceTargetUnsafe::from_window(window) }
            .map_err(|err| Error::new(format!("wgpu window handle error: {err}")))?;
        let surface = unsafe { instance.create_surface_unsafe(target) }
            .map_err(|err| Error::new(format!("wgpu create_surface error: {err}")))?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
            ..Default::default()
        }))
        .map_err(|err| Error::new(format!("wgpu request_adapter error: {err}")))?;
        let adapter_name = format!(
            "{} ({:?})",
            adapter.get_info().name,
            adapter.get_info().backend
        );
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("gmvm-wgpu-device"),
            required_features: wgpu::Features::empty(),
            required_limits:
                wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits()),
            ..Default::default()
        }))
        .map_err(|err| Error::new(format!("wgpu request_device error: {err}")))?;

        let mut config = surface
            .get_default_config(&adapter, width.max(1), height.max(1))
            .ok_or_else(|| Error::new("wgpu surface is not supported by adapter"))?;
        let caps = surface.get_capabilities(&adapter);
        config.present_mode = if caps.present_modes.contains(&wgpu::PresentMode::Mailbox) {
            wgpu::PresentMode::Mailbox
        } else {
            wgpu::PresentMode::AutoVsync
        };
        surface.configure(&device, &config);

        let tex_format = if config.format.is_srgb() {
            wgpu::TextureFormat::Rgba8UnormSrgb
        } else {
            wgpu::TextureFormat::Rgba8Unorm
        };
        let draw_format = wgpu::TextureFormat::Rgba8Unorm;

        let present_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("gmvm-present-shader"),
            source: wgpu::ShaderSource::Wgsl(PRESENT_WGSL.into()),
        });

        let present_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("gmvm-present-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });

        let present_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("gmvm-present-layout"),
            bind_group_layouts: &[Some(&present_bgl)],
            immediate_size: 0,
        });

        let present_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("gmvm-present-pipeline"),
            layout: Some(&present_layout),
            vertex: wgpu::VertexState {
                module: &present_shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &present_shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: config.format,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let present_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("gmvm-present-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        let present_uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("gmvm-present-uniforms"),
            contents: bytemuck::bytes_of(&PresentUniforms {
                scale: [1.0, 1.0],
                _pad: [0.0, 0.0],
            }),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        // Hardware 2D/3D draw bind group layouts
        let builtin_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("gmvm-builtin-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });

        let base_tex_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("gmvm-base-tex-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let default_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("gmvm-default-shader"),
            source: wgpu::ShaderSource::Wgsl(DEFAULT_GM_WGSL.into()),
        });

        let make_sampler = |linear: bool, repeat: bool| {
            let filter = if linear {
                wgpu::FilterMode::Linear
            } else {
                wgpu::FilterMode::Nearest
            };
            let addr = if repeat {
                wgpu::AddressMode::Repeat
            } else {
                wgpu::AddressMode::ClampToEdge
            };
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("gmvm-draw-sampler"),
                address_mode_u: addr,
                address_mode_v: addr,
                mag_filter: filter,
                min_filter: filter,
                mipmap_filter: wgpu::MipmapFilterMode::Nearest,
                ..Default::default()
            })
        };
        let samplers = [
            make_sampler(false, false),
            make_sampler(true, false),
            make_sampler(false, true),
            make_sampler(true, true),
        ];

        // 1x1 white fallback texture for untextured primitives.
        let white_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("gmvm-white-1x1"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: draw_format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &white_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &[255u8, 255, 255, 255],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        let white_view = white_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let white_tex = GpuCachedTexture {
            _texture: white_texture,
            view: white_view,
        };

        Ok(Self {
            surface,
            device,
            queue,
            config,
            tex_format,
            present_bgl,
            present_pipeline,
            present_sampler,
            present_uniform_buf,
            frame_texture: None,
            frame_bind_group: None,
            frame_size: (0, 0),
            last_scale: [1.0, 1.0],
            adapter_name,
            draw_format,
            builtin_bgl,
            base_tex_bgl,
            default_shader,
            samplers,
            white_tex,
            surfaces: HashMap::new(),
            textures: HashMap::new(),
            compiled_shaders: HashMap::new(),
            failed_shaders: HashSet::new(),
            pipelines: HashMap::new(),
        })
    }

    pub fn adapter_name(&self) -> &str {
        &self.adapter_name
    }

    /// Creates a `GpuShaderExecutor` sharing this presenter's `wgpu::Device` and `wgpu::Queue`,
    /// used to run auto-transpiled GLSL ES -> WGSL custom shaders directly into `Canvas` targets.
    pub fn shader_executor(&self) -> GpuShaderExecutor {
        GpuShaderExecutor::from_device(self.device.clone(), self.queue.clone())
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    pub fn surface_format(&self) -> wgpu::TextureFormat {
        self.config.format
    }

    pub fn reset_asset_caches(&mut self) {
        self.textures.clear();
        self.compiled_shaders.clear();
        self.failed_shaders.clear();
        self.pipelines.clear();
        self.surfaces.clear();
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        let w = width.max(1);
        let h = height.max(1);
        if self.config.width != w || self.config.height != h {
            self.config.width = w;
            self.config.height = h;
            self.surface.configure(&self.device, &self.config);
        }
    }

    /// Executes a recorded `GpuFrame` on the GPU (custom shaders, 3D/2D primitives, FBOs)
    /// and presents the resulting surface (`target_id = 0`) to the window swapchain.
    pub fn present_gpu(
        &mut self,
        frame: &GpuFrame,
        graphics: &Graphics,
        shader_sources: &[RawShaderSource],
    ) -> Result<()> {
        self.present_gpu_with_overlay(frame, graphics, shader_sources, |_, _, _, _, _, _| {})
    }

    pub fn present_gpu_with_overlay<F>(
        &mut self,
        frame: &GpuFrame,
        graphics: &Graphics,
        shader_sources: &[RawShaderSource],
        mut draw_overlay: F,
    ) -> Result<()>
    where
        F: FnMut(
            &wgpu::Device,
            &wgpu::Queue,
            &mut wgpu::CommandEncoder,
            &wgpu::TextureView,
            u32,
            u32,
        ),
    {
        let width = frame.width.max(1);
        let height = frame.height.max(1);
        self.ensure_surface(0, width, height);

        // Pre-compile any referenced custom shaders and upload any referenced textures.
        for cmd in &frame.commands {
            if let GpuCommand::Draw(batch) = cmd {
                self.ensure_surface(
                    batch.target_surface.max(0),
                    batch.target_size.0.max(1),
                    batch.target_size.1.max(1),
                );
                if batch.shader_id >= 0 {
                    self.ensure_shader(batch.shader_id, shader_sources);
                }
                if let Some(tex_ref) = batch.texture {
                    self.ensure_texture(tex_ref, graphics);
                }
                for (_, tex_ref) in &batch.extra_samplers {
                    self.ensure_texture(*tex_ref, graphics);
                }
            } else if let GpuCommand::Clear {
                target_surface,
                target_size,
                ..
            } = cmd
            {
                self.ensure_surface(
                    (*target_surface).max(0),
                    target_size.0.max(1),
                    target_size.1.max(1),
                );
            }
        }

        // Pre-create pipelines for all batches.
        for cmd in &frame.commands {
            if let GpuCommand::Draw(batch) = cmd {
                let effective_shader = if batch.shader_id >= 0
                    && self.compiled_shaders.contains_key(&batch.shader_id)
                {
                    batch.shader_id
                } else {
                    -1
                };
                let extra_count = if effective_shader >= 0 {
                    self.compiled_shaders
                        .get(&effective_shader)
                        .map(|s| s.transpiled.samplers.len())
                        .unwrap_or(0)
                } else {
                    0
                };
                let key = PipelineKey {
                    shader_id: effective_shader,
                    topology: batch.topology,
                    state: batch.state,
                    has_depth: true,
                    extra_sampler_count: extra_count,
                };
                self.ensure_pipeline(key);
            }
        }

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("gmvm-gpu-frame-encoder"),
            });

        // Execute commands, coalescing consecutive Draw commands on the same target surface
        // into a single wgpu RenderPass to avoid per-sprite render pass overhead.
        let mut cmd_idx = 0usize;
        while cmd_idx < frame.commands.len() {
            match &frame.commands[cmd_idx] {
                GpuCommand::Clear {
                    target_surface,
                    color,
                    clear_depth,
                    ..
                } => {
                    let surf_id = (*target_surface).max(0);
                    if let Some(surf) = self.surfaces.get(&surf_id) {
                        let depth_att = if *clear_depth {
                            Some(wgpu::RenderPassDepthStencilAttachment {
                                view: &surf.depth_view,
                                depth_ops: Some(wgpu::Operations {
                                    load: wgpu::LoadOp::Clear(1.0),
                                    store: wgpu::StoreOp::Store,
                                }),
                                stencil_ops: None,
                            })
                        } else {
                            None
                        };
                        let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("gmvm-gpu-clear"),
                            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                view: &surf.color_view,
                                resolve_target: None,
                                depth_slice: None,
                                ops: wgpu::Operations {
                                    load: wgpu::LoadOp::Clear(wgpu::Color {
                                        r: f64::from(color[0]),
                                        g: f64::from(color[1]),
                                        b: f64::from(color[2]),
                                        a: f64::from(color[3]),
                                    }),
                                    store: wgpu::StoreOp::Store,
                                },
                            })],
                            depth_stencil_attachment: depth_att,
                            occlusion_query_set: None,
                            timestamp_writes: None,
                            multiview_mask: None,
                        });
                    }
                    cmd_idx += 1;
                }
                GpuCommand::Draw(first_batch) => {
                    let surf_id = first_batch.target_surface.max(0);
                    let run_start = cmd_idx;
                    while cmd_idx < frame.commands.len() {
                        if let GpuCommand::Draw(b) = &frame.commands[cmd_idx] {
                            if b.target_surface.max(0) == surf_id {
                                cmd_idx += 1;
                                continue;
                            }
                        }
                        break;
                    }
                    self.record_draw_run(
                        &mut encoder,
                        surf_id,
                        &frame.commands[run_start..cmd_idx],
                    );
                }
            }
        }

        // Present target surface 0 to the swapchain with aspect-preserving scaling.
        let win_aspect = self.config.width as f32 / self.config.height.max(1) as f32;
        let tex_aspect = width as f32 / height as f32;
        let scale = if win_aspect > tex_aspect {
            [tex_aspect / win_aspect, 1.0]
        } else {
            [1.0, win_aspect / tex_aspect]
        };
        if scale != self.last_scale {
            self.last_scale = scale;
            self.queue.write_buffer(
                &self.present_uniform_buf,
                0,
                bytemuck::bytes_of(&PresentUniforms {
                    scale,
                    _pad: [0.0, 0.0],
                }),
            );
        }

        let output = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame)
            | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => frame,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.surface.configure(&self.device, &self.config);
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                return Err(Error::new("wgpu surface validation error"));
            }
        };

        let surf0 = self.surfaces.get(&0).unwrap();
        let present_bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("gmvm-gpu-present-bg"),
            layout: &self.present_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&surf0.color_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.present_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.present_uniform_buf.as_entire_binding(),
                },
            ],
        });

        let swap_view = output
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("gmvm-gpu-present-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &swap_view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                occlusion_query_set: None,
                timestamp_writes: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.present_pipeline);
            pass.set_bind_group(0, &present_bg, &[]);
            pass.draw(0..6, 0..1);
        }

        draw_overlay(
            &self.device,
            &self.queue,
            &mut encoder,
            &swap_view,
            self.config.width,
            self.config.height,
        );

        self.queue.submit(std::iter::once(encoder.finish()));
        self.queue.present(output);
        Ok(())
    }

    fn record_draw_run(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        surf_id: i32,
        run: &[GpuCommand],
    ) {
        let Some(surf) = self.surfaces.get(&surf_id) else {
            return;
        };

        struct PreparedDraw {
            pipeline_key: PipelineKey,
            bg0: wgpu::BindGroup,
            bg1: wgpu::BindGroup,
            bg2: Option<wgpu::BindGroup>,
            vbuf: wgpu::Buffer,
            ibuf: Option<wgpu::Buffer>,
            vert_count: u32,
            idx_count: u32,
            viewport: [f32; 4],
            scissor: Option<[u32; 4]>,
        }

        let mut prepared = Vec::with_capacity(run.len());
        for cmd in run {
            let GpuCommand::Draw(batch) = cmd else {
                continue;
            };
            let effective_shader =
                if batch.shader_id >= 0 && self.compiled_shaders.contains_key(&batch.shader_id) {
                    batch.shader_id
                } else {
                    -1
                };
            let compiled = if effective_shader >= 0 {
                self.compiled_shaders.get(&effective_shader)
            } else {
                None
            };
            let extra_count = compiled.map(|s| s.transpiled.samplers.len()).unwrap_or(0);
            let key = PipelineKey {
                shader_id: effective_shader,
                topology: batch.topology,
                state: batch.state,
                has_depth: true,
                extra_sampler_count: extra_count,
            };
            if !self.pipelines.contains_key(&key) {
                continue;
            }
            let (bg0, bg1, bg2, vbuf, ibuf) = prepare_batch_gpu_resources(
                &self.device,
                &self.builtin_bgl,
                &self.base_tex_bgl,
                &self.samplers,
                &self.white_tex.view,
                compiled,
                batch,
                &|tr| match tr {
                    TextureRef::Surface(sid) => {
                        self.surfaces.get(&sid.max(0)).map(|s| &s.color_view)
                    }
                    other => self.textures.get(&other).map(|t| &t.view),
                },
            );
            prepared.push(PreparedDraw {
                pipeline_key: key,
                bg0,
                bg1,
                bg2,
                vbuf,
                ibuf,
                vert_count: batch.vertices.len() as u32,
                idx_count: batch.indices.len() as u32,
                viewport: batch.viewport,
                scissor: batch.scissor,
            });
        }
        if prepared.is_empty() {
            return;
        }

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("gmvm-gpu-draw-run"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &surf.color_view,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &surf.depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            occlusion_query_set: None,
            timestamp_writes: None,
            multiview_mask: None,
        });

        let (sw, sh) = (surf.size.0 as f32, surf.size.1 as f32);
        for d in &prepared {
            let Some(pipeline) = self.pipelines.get(&d.pipeline_key) else {
                continue;
            };
            let vx = d.viewport[0].clamp(0.0, sw);
            let vy = d.viewport[1].clamp(0.0, sh);
            let vw = d.viewport[2].clamp(1.0, (sw - vx).max(1.0));
            let vh = d.viewport[3].clamp(1.0, (sh - vy).max(1.0));
            pass.set_viewport(vx, vy, vw, vh, 0.0, 1.0);
            if let Some([sx, sy, scw, sch]) = d.scissor {
                let x = sx.min(surf.size.0.saturating_sub(1));
                let y = sy.min(surf.size.1.saturating_sub(1));
                let w = scw.min(surf.size.0 - x).max(1);
                let h = sch.min(surf.size.1 - y).max(1);
                pass.set_scissor_rect(x, y, w, h);
            } else {
                pass.set_scissor_rect(0, 0, surf.size.0.max(1), surf.size.1.max(1));
            }
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &d.bg0, &[]);
            pass.set_bind_group(1, &d.bg1, &[]);
            if let Some(bg2) = d.bg2.as_ref() {
                pass.set_bind_group(2, bg2, &[]);
            }
            pass.set_vertex_buffer(0, d.vbuf.slice(..));
            if let Some(ibuf) = d.ibuf.as_ref() {
                pass.set_index_buffer(ibuf.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..d.idx_count, 0, 0..1);
            } else {
                pass.draw(0..d.vert_count, 0..1);
            }
        }
    }

    fn ensure_surface(&mut self, id: i32, width: u32, height: u32) {
        if let Some(s) = self.surfaces.get(&id) {
            if s.size == (width, height) {
                return;
            }
        }
        let color = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("gmvm-gpu-surface-color"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.draw_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let color_view = color.create_view(&wgpu::TextureViewDescriptor::default());
        let depth = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("gmvm-gpu-surface-depth"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let depth_view = depth.create_view(&wgpu::TextureViewDescriptor::default());
        self.surfaces.insert(
            id,
            GpuSurfaceTarget {
                _color: color,
                color_view,
                _depth: depth,
                depth_view,
                size: (width, height),
            },
        );
    }

    fn ensure_texture(&mut self, tex_ref: TextureRef, graphics: &Graphics) {
        if matches!(tex_ref, TextureRef::Surface(_)) {
            return;
        }
        if !matches!(tex_ref, TextureRef::DynamicSprite(_)) && self.textures.contains_key(&tex_ref)
        {
            return;
        }
        let img = match tex_ref {
            TextureRef::Page(page) => graphics.page_image(page),
            TextureRef::PageItem(ptr) => graphics.page_item_image(ptr),
            TextureRef::DynamicSprite(id) => graphics.dynamic_sprite_image(id),
            TextureRef::Surface(_) => None,
        };
        let Some(img) = img else {
            return;
        };
        if img.width == 0 || img.height == 0 {
            return;
        }
        let w = img.width as u32;
        let h = img.height as u32;
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("gmvm-gpu-tex"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.draw_format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            img.rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(w * 4),
                rows_per_image: Some(h),
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.textures.insert(
            tex_ref,
            GpuCachedTexture {
                _texture: texture,
                view,
            },
        );
    }

    fn ensure_shader(&mut self, shader_id: i32, sources: &[RawShaderSource]) {
        if shader_id < 0
            || self.compiled_shaders.contains_key(&shader_id)
            || self.failed_shaders.contains(&shader_id)
        {
            return;
        }
        let Some(raw) = sources.get(shader_id as usize) else {
            self.failed_shaders.insert(shader_id);
            return;
        };
        let (Some(vs), Some(fs)) = (raw.best_vertex(), raw.best_fragment()) else {
            self.failed_shaders.insert(shader_id);
            return;
        };
        let transpiled = match transpile_gm_shader(&raw.name, vs, fs) {
            Ok(t) => t,
            Err(err) => {
                eprintln!("gmvm: shader `{}` transpile failed: {err}", raw.name);
                self.failed_shaders.insert(shader_id);
                return;
            }
        };

        // Compile WGSL inside a validation error scope so an exotic shader never panics wgpu.
        let error_scope = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let module = self
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(&raw.name),
                source: wgpu::ShaderSource::Wgsl(transpiled.wgsl.as_str().into()),
            });
        let err = pollster::block_on(error_scope.pop());
        if let Some(err) = err {
            eprintln!(
                "gmvm: auto-transpiled shader `{}` WGSL validation fallback: {err}",
                raw.name
            );
            self.failed_shaders.insert(shader_id);
            return;
        }

        let extra_bgl = if !transpiled.samplers.is_empty() {
            let mut entries = Vec::with_capacity(transpiled.samplers.len() * 2);
            for sb in &transpiled.samplers {
                entries.push(wgpu::BindGroupLayoutEntry {
                    binding: sb.tex_binding,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                });
                entries.push(wgpu::BindGroupLayoutEntry {
                    binding: sb.sampler_binding,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                });
            }
            Some(
                self.device
                    .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                        label: Some("gmvm-extra-samplers-bgl"),
                        entries: &entries,
                    }),
            )
        } else {
            None
        };

        self.compiled_shaders.insert(
            shader_id,
            CompiledGpuShader {
                module,
                transpiled,
                extra_bgl,
            },
        );
    }

    fn ensure_pipeline(&mut self, key: PipelineKey) {
        if self.pipelines.contains_key(&key) {
            return;
        }
        let (module, extra_bgl) = if key.shader_id >= 0 {
            if let Some(cs) = self.compiled_shaders.get(&key.shader_id) {
                (&cs.module, cs.extra_bgl.as_ref())
            } else {
                (&self.default_shader, None)
            }
        } else {
            (&self.default_shader, None)
        };

        let mut layouts: Vec<Option<&wgpu::BindGroupLayout>> =
            vec![Some(&self.builtin_bgl), Some(&self.base_tex_bgl)];
        if let Some(bgl2) = extra_bgl {
            layouts.push(Some(bgl2));
        }
        let layout = self
            .device
            .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("gmvm-draw-pipeline-layout"),
                bind_group_layouts: &layouts,
                immediate_size: 0,
            });

        let vlayout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<GpuVertex>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[
                wgpu::VertexAttribute {
                    offset: 0,
                    shader_location: 0,
                    format: wgpu::VertexFormat::Float32x3,
                },
                wgpu::VertexAttribute {
                    offset: 12,
                    shader_location: 1,
                    format: wgpu::VertexFormat::Float32x2,
                },
                wgpu::VertexAttribute {
                    offset: 20,
                    shader_location: 2,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 36,
                    shader_location: 3,
                    format: wgpu::VertexFormat::Float32x3,
                },
            ],
        };

        let blend = if key.state.blend {
            Some(wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: gm_blend_factor(key.state.factors[0]),
                    dst_factor: gm_blend_factor(key.state.factors[1]),
                    operation: gm_blend_op(key.state.equations[0]),
                },
                alpha: wgpu::BlendComponent {
                    src_factor: gm_blend_factor(key.state.factors[2]),
                    dst_factor: gm_blend_factor(key.state.factors[3]),
                    operation: gm_blend_op(key.state.equations[1]),
                },
            })
        } else {
            Some(wgpu::BlendState::REPLACE)
        };

        let mut write_mask = wgpu::ColorWrites::empty();
        if key.state.color_mask[0] {
            write_mask |= wgpu::ColorWrites::RED;
        }
        if key.state.color_mask[1] {
            write_mask |= wgpu::ColorWrites::GREEN;
        }
        if key.state.color_mask[2] {
            write_mask |= wgpu::ColorWrites::BLUE;
        }
        if key.state.color_mask[3] {
            write_mask |= wgpu::ColorWrites::ALPHA;
        }

        let topology = match key.topology {
            GpuTopology::TriangleList => wgpu::PrimitiveTopology::TriangleList,
            GpuTopology::TriangleStrip => wgpu::PrimitiveTopology::TriangleStrip,
            GpuTopology::LineList => wgpu::PrimitiveTopology::LineList,
            GpuTopology::LineStrip => wgpu::PrimitiveTopology::LineStrip,
            GpuTopology::PointList => wgpu::PrimitiveTopology::PointList,
        };
        let cull_mode = match key.state.cullmode {
            1 => Some(wgpu::Face::Front),
            2 => Some(wgpu::Face::Back),
            _ => None,
        };

        let depth_stencil = if key.has_depth {
            Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(key.state.zwrite),
                depth_compare: Some(if key.state.ztest {
                    wgpu::CompareFunction::LessEqual
                } else {
                    wgpu::CompareFunction::Always
                }),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            })
        } else {
            None
        };

        let pipeline = self
            .device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("gmvm-draw-pipeline"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module,
                    entry_point: Some("vs_main"),
                    buffers: &[Some(vlayout)],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module,
                    entry_point: Some("fs_main"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: self.draw_format,
                        blend,
                        write_mask,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology,
                    cull_mode,
                    front_face: wgpu::FrontFace::Ccw,
                    ..Default::default()
                },
                depth_stencil,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            });
        self.pipelines.insert(key, pipeline);
    }

    /// Presents a CPU-rendered RGBA framebuffer to the window swapchain.
    pub fn present(&mut self, pixels: &[u8], width: u32, height: u32) -> Result<()> {
        self.present_with_overlay(pixels, width, height, |_, _, _, _, _, _| {})
    }

    pub fn present_with_overlay<F>(
        &mut self,
        pixels: &[u8],
        width: u32,
        height: u32,
        mut draw_overlay: F,
    ) -> Result<()>
    where
        F: FnMut(
            &wgpu::Device,
            &wgpu::Queue,
            &mut wgpu::CommandEncoder,
            &wgpu::TextureView,
            u32,
            u32,
        ),
    {
        if width == 0 || height == 0 {
            return Ok(());
        }
        if self.frame_size != (width, height) || self.frame_texture.is_none() {
            let texture = self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("gmvm-frame-texture"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.tex_format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("gmvm-frame-bg"),
                layout: &self.present_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.present_sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: self.present_uniform_buf.as_entire_binding(),
                    },
                ],
            });
            self.frame_texture = Some(texture);
            self.frame_bind_group = Some(bind_group);
            self.frame_size = (width, height);
        }

        let texture = self.frame_texture.as_ref().unwrap();
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );

        let win_aspect = self.config.width as f32 / self.config.height.max(1) as f32;
        let tex_aspect = width as f32 / height as f32;
        let scale = if win_aspect > tex_aspect {
            [tex_aspect / win_aspect, 1.0]
        } else {
            [1.0, win_aspect / tex_aspect]
        };
        if scale != self.last_scale {
            self.last_scale = scale;
            self.queue.write_buffer(
                &self.present_uniform_buf,
                0,
                bytemuck::bytes_of(&PresentUniforms {
                    scale,
                    _pad: [0.0, 0.0],
                }),
            );
        }

        let output = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame)
            | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => frame,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.surface.configure(&self.device, &self.config);
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                return Err(Error::new("wgpu surface validation error"));
            }
        };
        let view = output
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("gmvm-present-encoder"),
            });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("gmvm-present-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                occlusion_query_set: None,
                timestamp_writes: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.present_pipeline);
            pass.set_bind_group(0, self.frame_bind_group.as_ref().unwrap(), &[]);
            pass.draw(0..6, 0..1);
        }
        draw_overlay(
            &self.device,
            &self.queue,
            &mut encoder,
            &view,
            self.config.width,
            self.config.height,
        );
        self.queue.submit(std::iter::once(encoder.finish()));
        self.queue.present(output);
        Ok(())
    }
}

fn gm_blend_factor(kind: u8) -> wgpu::BlendFactor {
    match kind {
        1 => wgpu::BlendFactor::Zero,
        2 => wgpu::BlendFactor::One,
        3 => wgpu::BlendFactor::Src,
        4 => wgpu::BlendFactor::OneMinusSrc,
        5 => wgpu::BlendFactor::SrcAlpha,
        6 => wgpu::BlendFactor::OneMinusSrcAlpha,
        7 => wgpu::BlendFactor::DstAlpha,
        8 => wgpu::BlendFactor::OneMinusDstAlpha,
        9 => wgpu::BlendFactor::Dst,
        10 => wgpu::BlendFactor::OneMinusDst,
        11 => wgpu::BlendFactor::SrcAlphaSaturated,
        _ => wgpu::BlendFactor::One,
    }
}

fn gm_blend_op(eq: u8) -> wgpu::BlendOperation {
    match eq {
        2 => wgpu::BlendOperation::Subtract,
        3 => wgpu::BlendOperation::ReverseSubtract,
        4 => wgpu::BlendOperation::Min,
        5 => wgpu::BlendOperation::Max,
        _ => wgpu::BlendOperation::Add,
    }
}

fn pack_user_uniforms(transpiled: &TranspiledShader, values: &[(String, Vec<f32>)]) -> Vec<u8> {
    let mut buf = vec![0u8; transpiled.uniform_buffer_size.max(16)];
    for field in &transpiled.uniforms {
        let Some((_, vals)) = values.iter().find(|(n, _)| n == &field.name) else {
            continue;
        };
        if let Some(len) = field.array_len {
            let stride = match field.ty {
                UniformType::Mat4 => 64,
                UniformType::Mat3 => 48,
                _ => 16,
            };
            let elems = field.ty.float_count();
            for i in 0..len {
                let dst_off = field.offset + i * stride;
                let src_start = i * elems;
                for j in 0..elems {
                    if let Some(&v) = vals.get(src_start + j) {
                        let b = match field.ty {
                            UniformType::Int
                            | UniformType::IVec2
                            | UniformType::IVec3
                            | UniformType::IVec4 => (v as i32).to_ne_bytes(),
                            _ => v.to_ne_bytes(),
                        };
                        let p = dst_off + j * 4;
                        if p + 4 <= buf.len() {
                            buf[p..p + 4].copy_from_slice(&b);
                        }
                    }
                }
            }
        } else {
            let elems = field.ty.float_count();
            for j in 0..elems {
                if let Some(&v) = vals.get(j) {
                    let b = match field.ty {
                        UniformType::Int
                        | UniformType::IVec2
                        | UniformType::IVec3
                        | UniformType::IVec4 => (v as i32).to_ne_bytes(),
                        _ => v.to_ne_bytes(),
                    };
                    let p = field.offset + j * 4;
                    if p + 4 <= buf.len() {
                        buf[p..p + 4].copy_from_slice(&b);
                    }
                }
            }
        }
    }
    buf
}

#[allow(clippy::too_many_arguments)]
fn prepare_batch_gpu_resources<'a>(
    device: &wgpu::Device,
    builtin_bgl: &wgpu::BindGroupLayout,
    base_tex_bgl: &wgpu::BindGroupLayout,
    samplers: &[wgpu::Sampler; 4],
    white_view: &'a wgpu::TextureView,
    compiled: Option<&CompiledGpuShader>,
    batch: &GpuDrawBatch,
    resolve_tex: &dyn Fn(TextureRef) -> Option<&'a wgpu::TextureView>,
) -> (
    wgpu::BindGroup,
    wgpu::BindGroup,
    Option<wgpu::BindGroup>,
    wgpu::Buffer,
    Option<wgpu::Buffer>,
) {
    let wv = mul_mat4_f32(batch.view, batch.world);
    let wvp = mul_mat4_f32(batch.proj, wv);
    let builtins = GmBuiltinsUniform {
        matrices: [batch.view, batch.proj, batch.world, wv, wvp],
        fog_colour: batch.fog_color,
        fog_params: [
            if batch.fog_enabled { 1.0 } else { 0.0 },
            batch.fog_start,
            batch.fog_rcp_range,
            0.0,
        ],
        alpha_test: [
            if batch.alpha_test { 1.0 } else { 0.0 },
            batch.alpha_ref,
            0.0,
            0.0,
        ],
    };
    let builtin_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("gmvm-builtin-ubo"),
        contents: bytemuck::bytes_of(&builtins),
        usage: wgpu::BufferUsages::UNIFORM,
    });
    let user_bytes = if let Some(cs) = compiled {
        pack_user_uniforms(&cs.transpiled, &batch.uniforms)
    } else {
        vec![0u8; 16]
    };
    let user_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("gmvm-user-ubo"),
        contents: &user_bytes,
        usage: wgpu::BufferUsages::UNIFORM,
    });
    let bg0 = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("gmvm-bg0"),
        layout: builtin_bgl,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: builtin_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: user_buf.as_entire_binding(),
            },
        ],
    });
    let sampler_idx = usize::from(batch.linear) + usize::from(batch.repeat) * 2;
    let sampler = &samplers[sampler_idx];
    let base_view = batch.texture.and_then(resolve_tex).unwrap_or(white_view);
    let bg1 = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("gmvm-bg1"),
        layout: base_tex_bgl,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(base_view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    });
    let bg2 = compiled.and_then(|cs| {
        let layout = cs.extra_bgl.as_ref()?;
        let mut entries = Vec::with_capacity(cs.transpiled.samplers.len() * 2);
        for sb in &cs.transpiled.samplers {
            let view = batch
                .extra_samplers
                .iter()
                .find(|(n, _)| n == &sb.name)
                .and_then(|(_, tr)| resolve_tex(*tr))
                .unwrap_or(white_view);
            entries.push(wgpu::BindGroupEntry {
                binding: sb.tex_binding,
                resource: wgpu::BindingResource::TextureView(view),
            });
            entries.push(wgpu::BindGroupEntry {
                binding: sb.sampler_binding,
                resource: wgpu::BindingResource::Sampler(sampler),
            });
        }
        Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("gmvm-bg2"),
            layout,
            entries: &entries,
        }))
    });
    let vbuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("gmvm-vbuf"),
        contents: bytemuck::cast_slice(&batch.vertices),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let ibuf = if !batch.indices.is_empty() {
        Some(
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("gmvm-ibuf"),
                contents: bytemuck::cast_slice(&batch.indices),
                usage: wgpu::BufferUsages::INDEX,
            }),
        )
    } else {
        None
    };
    (bg0, bg1, bg2, vbuf, ibuf)
}

/// Offscreen GPU executor for auto-transpiled GLSL ES -> WGSL custom shaders.
///
/// Shares the `wgpu::Device` & `wgpu::Queue` with `GpuPresenter` in windowed mode (or lazily
/// initializes a headless `wgpu` device in CLI/test mode), allowing ANY custom GameMaker shader
/// (including future Chapter 6/7 or mod shaders without a manual Rust port in `src/shaders.rs`)
/// to render directly onto `Canvas` targets with full uniform, multi-sampler, and blend parity.
pub struct GpuShaderExecutor {
    device: wgpu::Device,
    queue: wgpu::Queue,
    draw_format: wgpu::TextureFormat,
    builtin_bgl: wgpu::BindGroupLayout,
    base_tex_bgl: wgpu::BindGroupLayout,
    default_shader: wgpu::ShaderModule,
    samplers: [wgpu::Sampler; 4],
    white_tex: GpuCachedTexture,
    textures: HashMap<TextureRef, GpuCachedTexture>,
    compiled_shaders: HashMap<i32, CompiledGpuShader>,
    failed_shaders: HashSet<i32>,
    pipelines: HashMap<PipelineKey, wgpu::RenderPipeline>,
    scratch_target: Option<OffscreenScratch>,
}

struct OffscreenScratch {
    size: (u32, u32),
    color: wgpu::Texture,
    color_view: wgpu::TextureView,
    depth_view: wgpu::TextureView,
    readback: wgpu::Buffer,
    padded_row: u32,
}

impl GpuShaderExecutor {
    pub fn from_device(device: wgpu::Device, queue: wgpu::Queue) -> Self {
        let draw_format = wgpu::TextureFormat::Rgba8Unorm;
        let builtin_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("gmvm-exec-builtin-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let base_tex_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("gmvm-exec-base-tex-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let default_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("gmvm-exec-default-shader"),
            source: wgpu::ShaderSource::Wgsl(DEFAULT_GM_WGSL.into()),
        });
        let make_sampler = |linear: bool, repeat: bool| {
            let filter = if linear {
                wgpu::FilterMode::Linear
            } else {
                wgpu::FilterMode::Nearest
            };
            let addr = if repeat {
                wgpu::AddressMode::Repeat
            } else {
                wgpu::AddressMode::ClampToEdge
            };
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("gmvm-exec-sampler"),
                address_mode_u: addr,
                address_mode_v: addr,
                mag_filter: filter,
                min_filter: filter,
                mipmap_filter: wgpu::MipmapFilterMode::Nearest,
                ..Default::default()
            })
        };
        let samplers = [
            make_sampler(false, false),
            make_sampler(true, false),
            make_sampler(false, true),
            make_sampler(true, true),
        ];
        let white_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("gmvm-exec-white-1x1"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: draw_format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &white_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &[255u8, 255, 255, 255],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        let white_view = white_texture.create_view(&wgpu::TextureViewDescriptor::default());
        Self {
            device,
            queue,
            draw_format,
            builtin_bgl,
            base_tex_bgl,
            default_shader,
            samplers,
            white_tex: GpuCachedTexture {
                _texture: white_texture,
                view: white_view,
            },
            textures: HashMap::new(),
            compiled_shaders: HashMap::new(),
            failed_shaders: HashSet::new(),
            pipelines: HashMap::new(),
            scratch_target: None,
        }
    }

    /// Creates a headless `wgpu` executor (preferring hardware GPU, falling back to software Vulkan/CPU).
    pub fn new_headless() -> Option<Self> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        for fallback in [false, true] {
            let Ok(adapter) =
                pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::LowPower,
                    compatible_surface: None,
                    force_fallback_adapter: fallback,
                    ..Default::default()
                }))
            else {
                continue;
            };
            if let Ok((device, queue)) =
                pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                    label: Some("gmvm-headless-shader-exec"),
                    required_features: wgpu::Features::empty(),
                    required_limits: wgpu::Limits::downlevel_webgl2_defaults(),
                    ..Default::default()
                }))
            {
                return Some(Self::from_device(device, queue));
            }
        }
        None
    }

    pub fn can_compile_shader(&mut self, shader_id: i32, sources: &[RawShaderSource]) -> bool {
        self.ensure_shader(shader_id, sources);
        self.compiled_shaders.contains_key(&shader_id)
    }

    /// Clears per-archive texture, shader, and pipeline caches (called on `game_change`).
    pub fn reset_asset_caches(&mut self) {
        self.textures.clear();
        self.compiled_shaders.clear();
        self.failed_shaders.clear();
        self.pipelines.clear();
    }

    /// Executes `batch` with its auto-transpiled WGSL shader directly onto `dest` and reads the
    /// rendered RGBA pixels back into `dest`. Returns `false` if the shader failed to compile.
    pub fn draw_batch_into_canvas<'a>(
        &mut self,
        batch: &GpuDrawBatch,
        dest: &mut Canvas,
        graphics: &Graphics,
        surface_lookup: &dyn Fn(i32) -> Option<&'a Canvas>,
        shader_sources: &[RawShaderSource],
    ) -> bool {
        if batch.vertices.is_empty() {
            return true;
        }
        let (w, h) = dest.dimensions();
        if w == 0 || h == 0 {
            return true;
        }
        if batch.shader_id >= 0 {
            self.ensure_shader(batch.shader_id, shader_sources);
            if !self.compiled_shaders.contains_key(&batch.shader_id) {
                return false;
            }
        }

        // Upload static textures once; upload transient surface/dynamic textures per call.
        let mut transient_tex: HashMap<TextureRef, GpuCachedTexture> = HashMap::new();
        let prepare_tex =
            |tr: TextureRef,
             static_cache: &mut HashMap<TextureRef, GpuCachedTexture>,
             transient: &mut HashMap<TextureRef, GpuCachedTexture>| {
                match tr {
                    TextureRef::Surface(sid) => {
                        if let Some(surf) = surface_lookup(sid) {
                            let (sw, sh) = surf.dimensions();
                            if sw > 0 && sh > 0 {
                                transient.insert(
                                    tr,
                                    upload_rgba_texture(
                                        &self.device,
                                        &self.queue,
                                        self.draw_format,
                                        sw,
                                        sh,
                                        surf.pixels(),
                                    ),
                                );
                            }
                        }
                    }
                    TextureRef::DynamicSprite(did) => {
                        if let Some(img) = graphics.dynamic_sprite_image(did) {
                            if img.width > 0 && img.height > 0 {
                                transient.insert(
                                    tr,
                                    upload_rgba_texture(
                                        &self.device,
                                        &self.queue,
                                        self.draw_format,
                                        img.width as u32,
                                        img.height as u32,
                                        img.rgba,
                                    ),
                                );
                            }
                        }
                    }
                    TextureRef::Page(p) => {
                        if !static_cache.contains_key(&tr) {
                            if let Some(img) = graphics.page_image(p) {
                                if img.width > 0 && img.height > 0 {
                                    static_cache.insert(
                                        tr,
                                        upload_rgba_texture(
                                            &self.device,
                                            &self.queue,
                                            self.draw_format,
                                            img.width as u32,
                                            img.height as u32,
                                            img.rgba,
                                        ),
                                    );
                                }
                            }
                        }
                    }
                    TextureRef::PageItem(ptr) => {
                        if !static_cache.contains_key(&tr) {
                            if let Some(img) = graphics.page_item_image(ptr) {
                                if img.width > 0 && img.height > 0 {
                                    static_cache.insert(
                                        tr,
                                        upload_rgba_texture(
                                            &self.device,
                                            &self.queue,
                                            self.draw_format,
                                            img.width as u32,
                                            img.height as u32,
                                            img.rgba,
                                        ),
                                    );
                                }
                            }
                        }
                    }
                }
            };

        if let Some(tr) = batch.texture {
            prepare_tex(tr, &mut self.textures, &mut transient_tex);
        }
        for (_, tr) in &batch.extra_samplers {
            prepare_tex(*tr, &mut self.textures, &mut transient_tex);
        }

        let effective_shader = if batch.shader_id >= 0 {
            batch.shader_id
        } else {
            -1
        };
        let extra_count = if effective_shader >= 0 {
            self.compiled_shaders
                .get(&effective_shader)
                .map(|s| s.transpiled.samplers.len())
                .unwrap_or(0)
        } else {
            0
        };
        let key = PipelineKey {
            shader_id: effective_shader,
            topology: batch.topology,
            state: batch.state,
            has_depth: true,
            extra_sampler_count: extra_count,
        };
        self.ensure_pipeline(key);
        self.ensure_scratch(w, h);

        let scratch = self.scratch_target.as_ref().unwrap();
        // Upload existing destination pixels so alpha blending & color masks preserve background.
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &scratch.color,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            dest.pixels(),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(w * 4),
                rows_per_image: Some(h),
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );

        let compiled = if effective_shader >= 0 {
            self.compiled_shaders.get(&effective_shader)
        } else {
            None
        };
        let Some(pipeline) = self.pipelines.get(&key) else {
            return false;
        };
        let (bg0, bg1, bg2, vbuf, ibuf) = prepare_batch_gpu_resources(
            &self.device,
            &self.builtin_bgl,
            &self.base_tex_bgl,
            &self.samplers,
            &self.white_tex.view,
            compiled,
            batch,
            &|tr| {
                transient_tex
                    .get(&tr)
                    .or_else(|| self.textures.get(&tr))
                    .map(|t| &t.view)
            },
        );

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("gmvm-exec-encoder"),
            });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("gmvm-exec-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &scratch.color_view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &scratch.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                occlusion_query_set: None,
                timestamp_writes: None,
                multiview_mask: None,
            });
            let (sw, sh) = (w as f32, h as f32);
            let vx = batch.viewport[0].clamp(0.0, sw);
            let vy = batch.viewport[1].clamp(0.0, sh);
            let vw = batch.viewport[2].clamp(1.0, (sw - vx).max(1.0));
            let vh = batch.viewport[3].clamp(1.0, (sh - vy).max(1.0));
            pass.set_viewport(vx, vy, vw, vh, 0.0, 1.0);
            if let Some([sx, sy, scw, sch]) = batch.scissor {
                let x = sx.min(w.saturating_sub(1));
                let y = sy.min(h.saturating_sub(1));
                let cw = scw.min(w - x).max(1);
                let ch = sch.min(h - y).max(1);
                pass.set_scissor_rect(x, y, cw, ch);
            }
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &bg0, &[]);
            pass.set_bind_group(1, &bg1, &[]);
            if let Some(bg2) = bg2.as_ref() {
                pass.set_bind_group(2, bg2, &[]);
            }
            pass.set_vertex_buffer(0, vbuf.slice(..));
            if let Some(ibuf) = ibuf.as_ref() {
                pass.set_index_buffer(ibuf.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..batch.indices.len() as u32, 0, 0..1);
            } else {
                pass.draw(0..batch.vertices.len() as u32, 0..1);
            }
        }

        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &scratch.color,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &scratch.readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(scratch.padded_row),
                    rows_per_image: Some(h),
                },
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit(std::iter::once(encoder.finish()));

        let slice = scratch.readback.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
        if rx.recv().ok().and_then(|r| r.ok()).is_none() {
            return false;
        }
        {
            let Ok(data) = slice.get_mapped_range() else {
                scratch.readback.unmap();
                return false;
            };
            let dst_pixels = dest.pixels_mut();
            let unpadded = (w * 4) as usize;
            let padded = scratch.padded_row as usize;
            for row in 0..h as usize {
                let src_off = row * padded;
                let dst_off = row * unpadded;
                dst_pixels[dst_off..dst_off + unpadded]
                    .copy_from_slice(&data[src_off..src_off + unpadded]);
            }
        }
        scratch.readback.unmap();
        true
    }

    fn ensure_scratch(&mut self, width: u32, height: u32) {
        if self
            .scratch_target
            .as_ref()
            .is_some_and(|s| s.size == (width, height))
        {
            return;
        }
        let color = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("gmvm-exec-color"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.draw_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let color_view = color.create_view(&wgpu::TextureViewDescriptor::default());
        let depth = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("gmvm-exec-depth"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let depth_view = depth.create_view(&wgpu::TextureViewDescriptor::default());
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded_row = (width * 4).div_ceil(align) * align;
        let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("gmvm-exec-readback"),
            size: u64::from(padded_row) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        self.scratch_target = Some(OffscreenScratch {
            size: (width, height),
            color,
            color_view,
            depth_view,
            readback,
            padded_row,
        });
    }

    fn ensure_shader(&mut self, shader_id: i32, sources: &[RawShaderSource]) {
        if shader_id < 0
            || self.compiled_shaders.contains_key(&shader_id)
            || self.failed_shaders.contains(&shader_id)
        {
            return;
        }
        let Some(raw) = sources.get(shader_id as usize) else {
            self.failed_shaders.insert(shader_id);
            return;
        };
        let (Some(vs), Some(fs)) = (raw.best_vertex(), raw.best_fragment()) else {
            self.failed_shaders.insert(shader_id);
            return;
        };
        let transpiled = match transpile_gm_shader(&raw.name, vs, fs) {
            Ok(t) => t,
            Err(err) => {
                eprintln!("gmvm: shader `{}` transpile failed: {err}", raw.name);
                self.failed_shaders.insert(shader_id);
                return;
            }
        };
        let error_scope = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let module = self
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(&raw.name),
                source: wgpu::ShaderSource::Wgsl(transpiled.wgsl.as_str().into()),
            });
        if let Some(err) = pollster::block_on(error_scope.pop()) {
            eprintln!(
                "gmvm: auto-transpiled shader `{}` WGSL validation fallback: {err}",
                raw.name
            );
            self.failed_shaders.insert(shader_id);
            return;
        }
        let extra_bgl = if !transpiled.samplers.is_empty() {
            let mut entries = Vec::with_capacity(transpiled.samplers.len() * 2);
            for sb in &transpiled.samplers {
                entries.push(wgpu::BindGroupLayoutEntry {
                    binding: sb.tex_binding,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                });
                entries.push(wgpu::BindGroupLayoutEntry {
                    binding: sb.sampler_binding,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                });
            }
            Some(
                self.device
                    .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                        label: Some("gmvm-exec-extra-samplers-bgl"),
                        entries: &entries,
                    }),
            )
        } else {
            None
        };
        self.compiled_shaders.insert(
            shader_id,
            CompiledGpuShader {
                module,
                transpiled,
                extra_bgl,
            },
        );
    }

    fn ensure_pipeline(&mut self, key: PipelineKey) {
        if self.pipelines.contains_key(&key) {
            return;
        }
        let (module, extra_bgl) = if key.shader_id >= 0 {
            if let Some(cs) = self.compiled_shaders.get(&key.shader_id) {
                (&cs.module, cs.extra_bgl.as_ref())
            } else {
                (&self.default_shader, None)
            }
        } else {
            (&self.default_shader, None)
        };
        let mut layouts: Vec<Option<&wgpu::BindGroupLayout>> =
            vec![Some(&self.builtin_bgl), Some(&self.base_tex_bgl)];
        if let Some(bgl2) = extra_bgl {
            layouts.push(Some(bgl2));
        }
        let layout = self
            .device
            .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("gmvm-exec-pipeline-layout"),
                bind_group_layouts: &layouts,
                immediate_size: 0,
            });
        let vlayout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<GpuVertex>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[
                wgpu::VertexAttribute {
                    offset: 0,
                    shader_location: 0,
                    format: wgpu::VertexFormat::Float32x3,
                },
                wgpu::VertexAttribute {
                    offset: 12,
                    shader_location: 1,
                    format: wgpu::VertexFormat::Float32x2,
                },
                wgpu::VertexAttribute {
                    offset: 20,
                    shader_location: 2,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 36,
                    shader_location: 3,
                    format: wgpu::VertexFormat::Float32x3,
                },
            ],
        };
        let blend = if key.state.blend {
            Some(wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: gm_blend_factor(key.state.factors[0]),
                    dst_factor: gm_blend_factor(key.state.factors[1]),
                    operation: gm_blend_op(key.state.equations[0]),
                },
                alpha: wgpu::BlendComponent {
                    src_factor: gm_blend_factor(key.state.factors[2]),
                    dst_factor: gm_blend_factor(key.state.factors[3]),
                    operation: gm_blend_op(key.state.equations[1]),
                },
            })
        } else {
            Some(wgpu::BlendState::REPLACE)
        };
        let mut write_mask = wgpu::ColorWrites::empty();
        if key.state.color_mask[0] {
            write_mask |= wgpu::ColorWrites::RED;
        }
        if key.state.color_mask[1] {
            write_mask |= wgpu::ColorWrites::GREEN;
        }
        if key.state.color_mask[2] {
            write_mask |= wgpu::ColorWrites::BLUE;
        }
        if key.state.color_mask[3] {
            write_mask |= wgpu::ColorWrites::ALPHA;
        }
        let topology = match key.topology {
            GpuTopology::TriangleList => wgpu::PrimitiveTopology::TriangleList,
            GpuTopology::TriangleStrip => wgpu::PrimitiveTopology::TriangleStrip,
            GpuTopology::LineList => wgpu::PrimitiveTopology::LineList,
            GpuTopology::LineStrip => wgpu::PrimitiveTopology::LineStrip,
            GpuTopology::PointList => wgpu::PrimitiveTopology::PointList,
        };
        let cull_mode = match key.state.cullmode {
            1 => Some(wgpu::Face::Front),
            2 => Some(wgpu::Face::Back),
            _ => None,
        };
        let depth_stencil = if key.has_depth {
            Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(key.state.zwrite),
                depth_compare: Some(if key.state.ztest {
                    wgpu::CompareFunction::LessEqual
                } else {
                    wgpu::CompareFunction::Always
                }),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            })
        } else {
            None
        };
        let pipeline = self
            .device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("gmvm-exec-pipeline"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module,
                    entry_point: Some("vs_main"),
                    buffers: &[Some(vlayout)],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module,
                    entry_point: Some("fs_main"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: self.draw_format,
                        blend,
                        write_mask,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology,
                    cull_mode,
                    front_face: wgpu::FrontFace::Ccw,
                    ..Default::default()
                },
                depth_stencil,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            });
        self.pipelines.insert(key, pipeline);
    }
}

fn upload_rgba_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    format: wgpu::TextureFormat,
    width: u32,
    height: u32,
    rgba: &[u8],
) -> GpuCachedTexture {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("gmvm-exec-tex"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        rgba,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width * 4),
            rows_per_image: Some(height),
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    GpuCachedTexture {
        _texture: texture,
        view,
    }
}
