//! Native in-window `F1` overlay renderer directly on `wgpu 30`.
//!
//! Renders `OverlayApp` straight into the game's own swapchain texture (`LoadOp::Load`)
//! with zero separate OS window, zero launch latency, and perfect right-edge docking
//! in both windowed and fullscreen modes.

use std::collections::HashMap;
use std::time::Instant;

use bytemuck::{Pod, Zeroable};
use egui::{
    ClippedPrimitive, Context, Event, ImageData, Key, Modifiers, MouseWheelUnit, PointerButton,
    Pos2, RawInput, Rect, TextureFilter, TextureId, Vec2, ViewportCommand, ViewportId, epaint,
};
use wgpu::util::DeviceExt;

use crate::overlay::{OverlayApp, OverlayLaunchInfo};

const EGUI_WGSL: &str = r#"
struct Uniforms {
    screen_size: vec2<f32>,
    is_srgb: f32,
    _pad: f32,
};

@group(0) @binding(0) var<uniform> u: Uniforms;
@group(1) @binding(0) var t_tex: texture_2d<f32>;
@group(1) @binding(1) var s_tex: sampler;

struct VsIn {
    @location(0) pos: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: u32,
};

struct VsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
};

fn srgb_to_linear_channel(c: f32) -> f32 {
    if (c <= 0.04045) {
        return c / 12.92;
    }
    return pow((c + 0.055) / 1.055, 2.4);
}

fn unpack_srgba_premul(c: u32) -> vec4<f32> {
    let r = f32(c & 255u) / 255.0;
    let g = f32((c >> 8u) & 255u) / 255.0;
    let b = f32((c >> 16u) & 255u) / 255.0;
    let a = f32((c >> 24u) & 255u) / 255.0;
    if (u.is_srgb > 0.5) {
        return vec4<f32>(
            srgb_to_linear_channel(r),
            srgb_to_linear_channel(g),
            srgb_to_linear_channel(b),
            a,
        );
    }
    return vec4<f32>(r, g, b, a);
}

@vertex
fn vs_main(in: VsIn) -> VsOut {
    var out: VsOut;
    let x = 2.0 * in.pos.x / u.screen_size.x - 1.0;
    let y = 1.0 - 2.0 * in.pos.y / u.screen_size.y;
    out.clip_pos = vec4<f32>(x, y, 0.0, 1.0);
    out.uv = in.uv;
    out.color = unpack_srgba_premul(in.color);
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let tex = textureSample(t_tex, s_tex, in.uv);
    return in.color * tex;
}
"#;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ScreenUniforms {
    screen_size: [f32; 2],
    is_srgb: f32,
    _pad: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GpuVertex {
    pos: [f32; 2],
    uv: [f32; 2],
    color: u32,
}

struct GpuTexture {
    texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
}

/// Per-field settings delta emitted only for fields the user explicitly changed in the F1 overlay.
#[derive(Clone, Copy, Debug, Default)]
pub struct LiveSettingsDelta {
    pub volume: Option<f32>,
    pub fullscreen: Option<bool>,
    pub scale: Option<u32>,
}

impl LiveSettingsDelta {
    pub fn is_empty(&self) -> bool {
        self.volume.is_none() && self.fullscreen.is_none() && self.scale.is_none()
    }
}

/// Self-contained in-game `egui` overlay rendered directly onto the game's `wgpu` swapchain.
pub struct InGameOverlay {
    ctx: Context,
    app: Option<OverlayApp>,
    raw_input: RawInput,
    modifiers: Modifiers,
    start: Instant,
    pending_copy: Option<String>,
    last_live_settings: Option<(u32, bool, u32)>,
    pending_live_settings: LiveSettingsDelta,

    pipeline: wgpu::RenderPipeline,
    uniform_buf: wgpu::Buffer,
    uniform_bg: wgpu::BindGroup,
    tex_bgl: wgpu::BindGroupLayout,
    sampler_linear: wgpu::Sampler,
    sampler_nearest: wgpu::Sampler,
    target_is_srgb: bool,
    textures: HashMap<TextureId, GpuTexture>,
}

impl InGameOverlay {
    pub fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("gmvm-egui-overlay-shader"),
            source: wgpu::ShaderSource::Wgsl(EGUI_WGSL.into()),
        });

        let uniform_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("gmvm-egui-uniform-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });

        let tex_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("gmvm-egui-tex-bgl"),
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

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("gmvm-egui-pipeline-layout"),
            bind_group_layouts: &[Some(&uniform_bgl), Some(&tex_bgl)],
            immediate_size: 0,
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("gmvm-egui-overlay-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<GpuVertex>() as wgpu::BufferAddress,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &[
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Float32x2,
                            offset: 0,
                            shader_location: 0,
                        },
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Float32x2,
                            offset: 8,
                            shader_location: 1,
                        },
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Uint32,
                            offset: 16,
                            shader_location: 2,
                        },
                    ],
                })],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
                            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::OneMinusDstAlpha,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                polygon_mode: wgpu::PolygonMode::Fill,
                unclipped_depth: false,
                conservative: false,
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("gmvm-egui-uniform-buf"),
            contents: bytemuck::bytes_of(&ScreenUniforms {
                screen_size: [1280.0, 720.0],
                is_srgb: if target_format.is_srgb() { 1.0 } else { 0.0 },
                _pad: 0.0,
            }),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let uniform_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("gmvm-egui-uniform-bg"),
            layout: &uniform_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buf.as_entire_binding(),
            }],
        });

        let sampler_linear = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("gmvm-egui-sampler-linear"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        let sampler_nearest = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("gmvm-egui-sampler-nearest"),
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        Self {
            ctx: Context::default(),
            app: None,
            raw_input: RawInput::default(),
            modifiers: Modifiers::NONE,
            start: Instant::now(),
            pending_copy: None,
            last_live_settings: None,
            pending_live_settings: LiveSettingsDelta::default(),
            pipeline,
            uniform_buf,
            uniform_bg,
            tex_bgl,
            sampler_linear,
            sampler_nearest,
            target_is_srgb: target_format.is_srgb(),
            textures: HashMap::new(),
        }
    }

    pub fn is_open(&self) -> bool {
        self.app.is_some()
    }

    pub fn toggle(&mut self, game_title: &str, room_name: &str) {
        if let Some(app) = self.app.as_mut() {
            app.request_close();
        } else {
            self.raw_input.events.clear();
            let app = OverlayApp::new(OverlayLaunchInfo {
                game_title: game_title.to_string(),
                room_name: room_name.to_string(),
            });
            self.last_live_settings = Some((
                app.settings.volume.to_bits(),
                app.settings.fullscreen,
                app.settings.scale,
            ));
            self.app = Some(app);
        }
    }

    pub fn update_session_info(&mut self, game_title: &str, room_name: &str) {
        if let Some(app) = self.app.as_mut() {
            app.info.game_title = game_title.to_string();
            app.info.room_name = room_name.to_string();
        }
    }

    pub fn take_clipboard_copy(&mut self) -> Option<String> {
        self.pending_copy.take()
    }

    /// Returns only the fields explicitly changed live inside the F1 overlay.
    pub fn take_live_settings(&mut self) -> Option<LiveSettingsDelta> {
        if self.pending_live_settings.is_empty() {
            None
        } else {
            Some(std::mem::take(&mut self.pending_live_settings))
        }
    }

    pub fn push_mouse_move(&mut self, x: f32, y: f32) {
        self.raw_input
            .events
            .push(Event::PointerMoved(Pos2::new(x, y)));
    }

    pub fn push_mouse_button(&mut self, button: PointerButton, pressed: bool, x: f32, y: f32) {
        self.raw_input.events.push(Event::PointerButton {
            pos: Pos2::new(x, y),
            button,
            pressed,
            modifiers: self.modifiers,
        });
    }

    pub fn push_mouse_wheel(&mut self, dx: f32, dy: f32) {
        self.raw_input.events.push(Event::MouseWheel {
            unit: MouseWheelUnit::Line,
            delta: Vec2::new(dx, dy),
            modifiers: self.modifiers,
        });
    }

    pub fn push_text(&mut self, text: String) {
        self.raw_input.events.push(Event::Text(text));
    }

    pub fn push_paste(&mut self, text: String) {
        self.raw_input.events.push(Event::Paste(text));
    }

    pub fn push_copy(&mut self) {
        self.raw_input.events.push(Event::Copy);
    }

    pub fn push_cut(&mut self) {
        self.raw_input.events.push(Event::Cut);
    }

    pub fn set_modifiers(&mut self, modifiers: Modifiers) {
        self.modifiers = modifiers;
    }

    pub fn push_key(&mut self, key: Key, pressed: bool, repeat: bool) {
        self.raw_input.events.push(Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat,
            modifiers: self.modifiers,
        });
    }

    /// Run one `egui` frame and paint the overlay directly on top of `target_view`.
    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target_view: &wgpu::TextureView,
        width_px: u32,
        height_px: u32,
        pixels_per_point: f32,
    ) {
        if self.app.is_none() || width_px == 0 || height_px == 0 {
            return;
        }
        let ppp = pixels_per_point.max(1.0);
        let logical_w = width_px as f32 / ppp;
        let logical_h = height_px as f32 / ppp;

        self.raw_input.time = Some(self.start.elapsed().as_secs_f64());
        self.raw_input.modifiers = self.modifiers;
        self.raw_input.screen_rect = Some(Rect::from_min_size(
            Pos2::ZERO,
            Vec2::new(logical_w, logical_h),
        ));

        let mut should_close = false;
        let full_output = self.ctx.run(self.raw_input.take(), |ctx| {
            if let Some(app) = self.app.as_mut() {
                app.update_ui(ctx);
            }
        });
        if let Some(app) = self.app.as_ref() {
            let cur = (
                app.settings.volume.to_bits(),
                app.settings.fullscreen,
                app.settings.scale,
            );
            if let Some(prev) = self.last_live_settings {
                if cur.0 != prev.0 {
                    self.pending_live_settings.volume = Some(app.settings.volume);
                }
                if cur.1 != prev.1 {
                    self.pending_live_settings.fullscreen = Some(app.settings.fullscreen);
                }
                if cur.2 != prev.2 {
                    self.pending_live_settings.scale = Some(app.settings.scale);
                }
            }
            self.last_live_settings = Some(cur);
        }

        for cmd in &full_output.platform_output.commands {
            if let egui::OutputCommand::CopyText(text) = cmd {
                self.pending_copy = Some(text.clone());
            }
        }
        if let Some(vp) = full_output.viewport_output.get(&ViewportId::ROOT) {
            for cmd in &vp.commands {
                if matches!(cmd, ViewportCommand::Close) {
                    should_close = true;
                }
            }
        }

        // Update GPU textures
        for (id, delta) in &full_output.textures_delta.set {
            self.update_texture(device, queue, *id, delta);
        }

        // Upload screen size uniform
        queue.write_buffer(
            &self.uniform_buf,
            0,
            bytemuck::bytes_of(&ScreenUniforms {
                screen_size: [logical_w, logical_h],
                is_srgb: if self.target_is_srgb { 1.0 } else { 0.0 },
                _pad: 0.0,
            }),
        );

        let primitives: Vec<ClippedPrimitive> = self.ctx.tessellate(full_output.shapes, ppp);

        // Prepare draw buffers for all meshes
        struct DrawCall {
            clip: [u32; 4],
            tex_id: TextureId,
            vb: wgpu::Buffer,
            ib: wgpu::Buffer,
            index_count: u32,
        }

        let mut calls = Vec::with_capacity(primitives.len());
        for ClippedPrimitive {
            clip_rect,
            primitive,
        } in primitives
        {
            let epaint::Primitive::Mesh(mesh) = primitive else {
                continue;
            };
            if mesh.vertices.is_empty() || mesh.indices.is_empty() {
                continue;
            }
            if !self.textures.contains_key(&mesh.texture_id) {
                continue;
            }

            let min_x = (clip_rect.min.x * ppp).round().clamp(0.0, width_px as f32) as u32;
            let min_y = (clip_rect.min.y * ppp).round().clamp(0.0, height_px as f32) as u32;
            let max_x = (clip_rect.max.x * ppp).round().clamp(0.0, width_px as f32) as u32;
            let max_y = (clip_rect.max.y * ppp).round().clamp(0.0, height_px as f32) as u32;
            let cw = max_x.saturating_sub(min_x);
            let ch = max_y.saturating_sub(min_y);
            if cw == 0 || ch == 0 {
                continue;
            }

            let verts: Vec<GpuVertex> = mesh
                .vertices
                .iter()
                .map(|v| {
                    let [r, g, b, a] = v.color.to_array();
                    GpuVertex {
                        pos: [v.pos.x, v.pos.y],
                        uv: [v.uv.x, v.uv.y],
                        color: u32::from_le_bytes([r, g, b, a]),
                    }
                })
                .collect();

            let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("gmvm-egui-vb"),
                contents: bytemuck::cast_slice(&verts),
                usage: wgpu::BufferUsages::VERTEX,
            });
            let ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("gmvm-egui-ib"),
                contents: bytemuck::cast_slice(&mesh.indices),
                usage: wgpu::BufferUsages::INDEX,
            });

            calls.push(DrawCall {
                clip: [min_x, min_y, cw, ch],
                tex_id: mesh.texture_id,
                vb,
                ib,
                index_count: mesh.indices.len() as u32,
            });
        }

        if !calls.is_empty() {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("gmvm-egui-overlay-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target_view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                occlusion_query_set: None,
                timestamp_writes: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.uniform_bg, &[]);
            for call in &calls {
                if let Some(tex) = self.textures.get(&call.tex_id) {
                    pass.set_scissor_rect(call.clip[0], call.clip[1], call.clip[2], call.clip[3]);
                    pass.set_bind_group(1, &tex.bind_group, &[]);
                    pass.set_vertex_buffer(0, call.vb.slice(..));
                    pass.set_index_buffer(call.ib.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..call.index_count, 0, 0..1);
                }
            }
        }

        for id in &full_output.textures_delta.free {
            self.textures.remove(id);
        }

        if should_close {
            self.app = None;
        }
    }

    fn update_texture(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        id: TextureId,
        delta: &epaint::ImageDelta,
    ) {
        let (width, height, rgba): (u32, u32, Vec<u8>) = match &delta.image {
            ImageData::Color(img) => {
                let bytes = img
                    .pixels
                    .iter()
                    .flat_map(|c| c.to_array())
                    .collect::<Vec<u8>>();
                (img.width() as u32, img.height() as u32, bytes)
            }
        };

        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };

        if let Some([x, y]) = delta.pos
            && let Some(existing) = self.textures.get(&id)
        {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &existing.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: x as u32,
                        y: y as u32,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                &rgba,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(4 * width),
                    rows_per_image: Some(height),
                },
                size,
            );
            return;
        }

        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("gmvm-egui-tex"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: if self.target_is_srgb {
                wgpu::TextureFormat::Rgba8UnormSrgb
            } else {
                wgpu::TextureFormat::Rgba8Unorm
            },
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
            &rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4 * width),
                rows_per_image: Some(height),
            },
            size,
        );

        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let sampler = match delta.options.magnification {
            TextureFilter::Nearest => &self.sampler_nearest,
            TextureFilter::Linear => &self.sampler_linear,
        };
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("gmvm-egui-tex-bg"),
            layout: &self.tex_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        });

        self.textures.insert(
            id,
            GpuTexture {
                texture,
                bind_group,
            },
        );
    }
}
