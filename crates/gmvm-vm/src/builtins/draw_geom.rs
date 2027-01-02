use super::helpers::*;
use super::*;

impl Vm {
    pub(super) fn call_draw_geom(
        &mut self,
        name: &str,
        context: &Context,
        args: &[Value],
        depth: usize,
    ) -> Result<Option<Value>> {
        #[allow(unused_imports)]
        use Value::{Array, Bool, Int, Long, Real, Text, Undefined};
        let get = |index: usize| args.get(index).cloned().unwrap_or_default();
        let num = |index: usize| args.get(index).map(Value::real).unwrap_or_default();
        let integer = |index: usize| args.get(index).map(Value::id).unwrap_or_default();
        let selector_arg =
            |index: usize| args.get(index).and_then(Value::selector_id).unwrap_or(-4);
        let yes = |index: usize| args.get(index).is_some_and(Value::truth);
        let text = |index: usize| get(index).to_string();
        let id = match context.this {
            Receiver::Instance(id) => Some(id),
            _ => None,
        };
        let _ = (&get, &num, &integer, &selector_arg, &yes, &text, id, depth);
        let ret = match name {
            "texture_get_uvs" => {
                let uvs = if let Some(tex) = self.world.render.resolve_texture(integer(0)) {
                    let surf_dims = match tex {
                        TextureRef::Surface(id) => self.world.surface(id).map(|s| s.dimensions()),
                        _ => None,
                    };
                    self.world.assets.graphics.texture_uvs(tex, surf_dims)
                } else {
                    [0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0, 1.0]
                };
                Value::array(uvs.into_iter().map(Real).collect())
            }
            "sprite_get_uvs" => {
                let frame = if args.len() > 1 { num(1) } else { 0.0 };
                let uvs = self
                    .world
                    .assets
                    .graphics
                    .sprite_uvs(integer(0), frame)
                    .unwrap_or([0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0, 1.0]);
                Value::array(uvs.into_iter().map(Real).collect())
            }
            "background_get_uvs" => {
                let uvs = self
                    .world
                    .assets
                    .graphics
                    .background_texture_ref(integer(0))
                    .map(|tex| self.world.assets.graphics.texture_uvs(tex, None))
                    .unwrap_or([0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0, 1.0]);
                Value::array(uvs.into_iter().map(Real).collect())
            }
            "font_get_uvs" => {
                let uvs = self
                    .world
                    .assets
                    .graphics
                    .font_texture_ref(integer(0))
                    .map(|tex| self.world.assets.graphics.texture_uvs(tex, None))
                    .unwrap_or([0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0, 1.0]);
                Value::array(uvs.into_iter().map(Real).collect())
            }
            "texture_get_texel_width"
            | "texture_get_texel_height"
            | "texture_get_width"
            | "texture_get_height" => {
                let (sw, sh, tw, th) = if let Some(tex) =
                    self.world.render.resolve_texture(integer(0))
                {
                    let surf_dims = match tex {
                        TextureRef::Surface(id) => self.world.surface(id).map(|s| s.dimensions()),
                        _ => None,
                    };
                    self.world
                        .assets
                        .graphics
                        .texture_dimensions(tex, surf_dims)
                } else {
                    (0.0, 0.0, 1.0, 1.0)
                };
                Real(match name {
                    "texture_get_texel_width" => 1.0 / tw.max(1.0),
                    "texture_get_texel_height" => 1.0 / th.max(1.0),
                    "texture_get_width" => sw / tw.max(1.0),
                    _ => sh / th.max(1.0),
                })
            }

            // === Primitives & Vertex Buffers ===
            "draw_primitive_begin" => {
                self.world.render.primitive = Some(PrimitiveBuilder {
                    kind: integer(0),
                    texture: None,
                    vertices: Vec::new(),
                });
                Undefined
            }
            "draw_primitive_begin_texture" => {
                let texture = self.world.render.resolve_texture(integer(1));
                self.world.render.primitive = Some(PrimitiveBuilder {
                    kind: integer(0),
                    texture,
                    vertices: Vec::new(),
                });
                Undefined
            }
            "draw_vertex" | "draw_vertex_color" | "draw_vertex_colour" => {
                let color = if name == "draw_vertex" {
                    self.world.color.rgba(self.world.alpha)
                } else {
                    Color(integer(2) as u32).rgba(num(3))
                };
                if let Some(prim) = self.world.render.primitive.as_mut() {
                    prim.vertices.push(PrimitiveVertex {
                        position: [num(0), num(1), 0.0],
                        uv: [0.0, 0.0],
                        color,
                        normal: [0.0, 0.0, 1.0],
                    });
                }
                Undefined
            }
            "draw_vertex_texture" | "draw_vertex_texture_color" | "draw_vertex_texture_colour" => {
                let color = if name == "draw_vertex_texture" {
                    self.world.color.rgba(self.world.alpha)
                } else {
                    Color(integer(4) as u32).rgba(num(5))
                };
                if let Some(prim) = self.world.render.primitive.as_mut() {
                    prim.vertices.push(PrimitiveVertex {
                        position: [num(0), num(1), 0.0],
                        uv: [num(2), num(3)],
                        color,
                        normal: [0.0, 0.0, 1.0],
                    });
                }
                Undefined
            }
            "draw_primitive_end" => {
                if let Some(prim) = self.world.render.primitive.take() {
                    self.world
                        .draw_primitives(prim.kind, &prim.vertices, prim.texture, true)?;
                }
                Undefined
            }
            "vertex_begin" => {
                let buf_id = integer(0);
                let fmt_id = integer(1);
                if let Some(buf) = self.world.render.buffers.get_mut(&buf_id) {
                    buf.format = Some(fmt_id);
                    buf.frozen = false;
                    buf.vertices.clear();
                    buf.attr_index = 0;
                    buf.pending_pos = [0.0, 0.0, 0.0];
                    buf.pending_uv = [0.0, 0.0];
                    buf.pending_color = [255, 255, 255, 255];
                    buf.pending_normal = [0.0, 0.0, 1.0];
                }
                Undefined
            }
            "vertex_end" => Undefined,
            "vertex_freeze" => {
                if let Some(buf) = self.world.render.buffers.get_mut(&integer(0)) {
                    buf.frozen = true;
                }
                Undefined
            }
            "vertex_position" | "vertex_position_3d" => {
                let buf_id = integer(0);
                let z = if name == "vertex_position_3d" {
                    num(3)
                } else {
                    0.0
                };
                if let Some(buf) = self.world.render.buffers.get_mut(&buf_id) {
                    buf.pending_pos = [num(1), num(2), z];
                }
                self.world.render.vertex_push_attr(buf_id);
                Undefined
            }
            "vertex_texcoord" => {
                let buf_id = integer(0);
                if let Some(buf) = self.world.render.buffers.get_mut(&buf_id) {
                    buf.pending_uv = [num(1), num(2)];
                }
                self.world.render.vertex_push_attr(buf_id);
                Undefined
            }
            "vertex_color" | "vertex_colour" => {
                let buf_id = integer(0);
                if let Some(buf) = self.world.render.buffers.get_mut(&buf_id) {
                    buf.pending_color = Color(integer(1) as u32).rgba(num(2));
                }
                self.world.render.vertex_push_attr(buf_id);
                Undefined
            }
            "vertex_argb" => {
                let buf_id = integer(0);
                let argb = integer(1) as u32;
                if let Some(buf) = self.world.render.buffers.get_mut(&buf_id) {
                    buf.pending_color = [
                        ((argb >> 16) & 255) as u8,
                        ((argb >> 8) & 255) as u8,
                        (argb & 255) as u8,
                        ((argb >> 24) & 255) as u8,
                    ];
                }
                self.world.render.vertex_push_attr(buf_id);
                Undefined
            }
            "vertex_normal" => {
                let buf_id = integer(0);
                if let Some(buf) = self.world.render.buffers.get_mut(&buf_id) {
                    buf.pending_normal = [num(1), num(2), num(3)];
                }
                self.world.render.vertex_push_attr(buf_id);
                Undefined
            }
            "vertex_float1" | "vertex_float2" | "vertex_float3" | "vertex_float4"
            | "vertex_ubyte4" => {
                self.world.render.vertex_push_attr(integer(0));
                Undefined
            }
            "vertex_submit" => {
                let buf_id = integer(0);
                let kind = integer(1);
                let tex = self.world.render.resolve_texture(integer(2));
                if let Some(verts) = self
                    .world
                    .render
                    .buffers
                    .get(&buf_id)
                    .map(|b| b.vertices.clone())
                {
                    let world_mat = self.world.render.matrices[2];
                    let transformed: Vec<PrimitiveVertex> = if world_mat == IDENTITY_MATRIX {
                        verts
                    } else {
                        verts
                            .into_iter()
                            .map(|mut v| {
                                let [x, y, z] = v.position;
                                v.position = [
                                    x * world_mat[0]
                                        + y * world_mat[4]
                                        + z * world_mat[8]
                                        + world_mat[12],
                                    x * world_mat[1]
                                        + y * world_mat[5]
                                        + z * world_mat[9]
                                        + world_mat[13],
                                    x * world_mat[2]
                                        + y * world_mat[6]
                                        + z * world_mat[10]
                                        + world_mat[14],
                                ];
                                v
                            })
                            .collect()
                    };
                    self.world.draw_primitives(kind, &transformed, tex, false)?;
                }
                Undefined
            }
            "vertex_get_number" => Int(self
                .world
                .render
                .buffers
                .get(&integer(0))
                .map(|b| b.vertices.len() as i32)
                .unwrap_or(0)),
            "vertex_get_buffer_size" => Int(self
                .world
                .render
                .buffers
                .get(&integer(0))
                .map(|b| (b.vertices.len() * 20) as i32)
                .unwrap_or(0)),

            // === Extended Drawing, Shapes, Sprites, Surfaces, Colors ===
            "draw_sprite_pos" => {
                let frame = if num(1) < 0.0 {
                    id.and_then(|id| self.world.instances.get(&id))
                        .map(|inst| inst.image_index)
                        .unwrap_or(0.0)
                } else {
                    num(1)
                };
                self.world.paint_sprite_pos(
                    integer(0),
                    frame,
                    [
                        [num(2), num(3)],
                        [num(4), num(5)],
                        [num(6), num(7)],
                        [num(8), num(9)],
                    ],
                    num(10),
                )?;
                Undefined
            }
            "draw_tilemap" => {
                let target = integer(0);
                let at = [num(1), num(2)];
                let map = self
                    .world
                    .layers
                    .iter()
                    .find_map(|layer| match &layer.data {
                        LayerData::TileMap(m) if layer.id == target || m.element_id == target => {
                            Some(m.clone())
                        }
                        _ => None,
                    });
                if let Some(map) = map {
                    let step = self.world.ticks;
                    let fps = self.world.fps;
                    self.world.draw_with(|graphics, canvas, shader| {
                        map.draw(graphics, canvas, at, step, fps, shader)
                    })?;
                }
                Undefined
            }
            "draw_tile" => {
                let tileset = integer(0);
                let bits = integer(1) as u32;
                let frame_arg = integer(2);
                let at = [num(3), num(4)];
                let tile_idx = bits & 0x7ffff;
                let color = self.world.color;
                let alpha = self.world.alpha;
                if tile_idx != 0 && bits != u32::MAX {
                    self.world.draw_with(|graphics, canvas, shader| {
                        let Some(bg) = graphics.background(tileset).filter(|bg| {
                            bg.columns > 0
                                && bg.frames > 0
                                && bg.tile_size[0] > 0
                                && bg.tile_size[1] > 0
                        }) else {
                            return Ok(());
                        };
                        let Some(page) = graphics.page_item(bg.page) else {
                            return Ok(());
                        };
                        let frame = (frame_arg.max(0) as usize) % bg.frames as usize;
                        let Some(&tile) =
                            bg.tiles.get(tile_idx as usize * bg.frames as usize + frame)
                        else {
                            return Ok(());
                        };
                        let w = f64::from(bg.tile_size[0]);
                        let h = f64::from(bg.tile_size[1]);
                        let xborder = f64::from(bg.border[0]);
                        let yborder = f64::from(bg.border[1]);
                        let sx = f64::from(tile % bg.columns)
                            * (w + xborder * 2.0 + f64::from(bg.separation[0]))
                            + xborder;
                        let sy = f64::from(tile / bg.columns)
                            * (h + yborder * 2.0 + f64::from(bg.separation[1]))
                            + yborder;
                        if let Some(part) = crate::graphics::page_region(page, [sx, sy, w, h]) {
                            let image = graphics.texture_image_view(part.texture)?;
                            let mut draw = default_sprite_draw([at[0] + w * 0.5, at[1] + h * 0.5]);
                            draw.id = tileset;
                            draw.blend = color;
                            draw.alpha = alpha;
                            if bits & (1 << 28) != 0 {
                                draw.scale[0] = -1.0;
                            }
                            if bits & (1 << 29) != 0 {
                                draw.scale[1] = -1.0;
                            }
                            if bits & (1 << 30) != 0 {
                                draw.angle = -90.0;
                            }
                            canvas.blit_with_shader(
                                image,
                                &part,
                                &draw,
                                [w * 0.5, h * 0.5],
                                shader,
                            );
                        }
                        Ok(())
                    })?;
                }
                Undefined
            }
            "draw_path" => {
                let path_id = integer(0);
                let (ox, oy, absolute) = (num(1), num(2), yes(3));
                let color = self.world.color;
                let alpha = self.world.alpha;
                if let Some(path) = self
                    .world
                    .assets
                    .paths
                    .get(path_id as usize)
                    .and_then(Option::as_ref)
                    .cloned()
                {
                    let pts = path.resolved_points();
                    if pts.len() >= 2 {
                        let shift = if absolute {
                            [0.0, 0.0]
                        } else {
                            [ox - pts[0][0], oy - pts[0][1]]
                        };
                        if let Some(canvas) = self.world.canvas_target() {
                            for w in pts.windows(2) {
                                canvas.line(
                                    [w[0][0] + shift[0], w[0][1] + shift[1]],
                                    [w[1][0] + shift[0], w[1][1] + shift[1]],
                                    color,
                                    alpha,
                                );
                            }
                            if path.closed {
                                let a = pts[pts.len() - 1];
                                let b = pts[0];
                                canvas.line(
                                    [a[0] + shift[0], a[1] + shift[1]],
                                    [b[0] + shift[0], b[1] + shift[1]],
                                    color,
                                    alpha,
                                );
                            }
                            if path.closed {
                                let last = path.points[path.points.len() - 1];
                                let first = path.points[0];
                                canvas.line(
                                    [last[0] + shift[0], last[1] + shift[1]],
                                    [first[0] + shift[0], first[1] + shift[1]],
                                    color,
                                    alpha,
                                );
                            }
                        }
                    }
                }
                Undefined
            }
            "draw_arrow" => {
                let (x1, y1, x2, y2, size) = (num(0), num(1), num(2), num(3), num(4));
                let color = self.world.color;
                let alpha = self.world.alpha;
                let rgba = color.rgba(alpha);
                if let Some(canvas) = self.world.canvas_target() {
                    canvas.line([x1, y1], [x2, y2], color, alpha);
                    let dx = x2 - x1;
                    let dy = y2 - y1;
                    let len = dx.hypot(dy);
                    if len > 0.0 && size > 0.0 {
                        let ux = dx / len;
                        let uy = dy / len;
                        let px = -uy;
                        let py = ux;
                        let bx = x2 - ux * size;
                        let by = y2 - uy * size;
                        let half = size / 3.0;
                        canvas.polygon(
                            [
                                [x2, y2],
                                [bx + px * half, by + py * half],
                                [bx - px * half, by - py * half],
                            ],
                            [rgba; 3],
                            false,
                        );
                    }
                }
                Undefined
            }
            "draw_button" => {
                let (x1, y1, x2, y2, up) = (num(0), num(1), num(2), num(3), yes(4));
                let color = self.world.color;
                let alpha = self.world.alpha;
                if let Some(canvas) = self.world.canvas_target() {
                    let lo = [x1.min(x2), y1.min(y2)];
                    let hi = [x1.max(x2), y1.max(y2)];
                    canvas.rectangle(lo, [hi[0] + 1.0, hi[1] + 1.0], false, color, alpha);
                    let light = Color(0x00ff_ffff);
                    let dark = Color(0x0040_4040);
                    let (tl, br) = if up { (light, dark) } else { (dark, light) };
                    canvas.line(lo, [hi[0], lo[1]], tl, alpha);
                    canvas.line(lo, [lo[0], hi[1]], tl, alpha);
                    canvas.line([hi[0], lo[1]], hi, br, alpha);
                    canvas.line([lo[0], hi[1]], hi, br, alpha);
                }
                Undefined
            }
            "draw_set_circle_precision" => {
                let p = ((integer(0) + 2) / 4 * 4).clamp(4, 64);
                self.world.circle_precision = p;
                Undefined
            }
            "draw_get_circle_precision" => Int(self.world.circle_precision),
            "draw_getpixel" | "draw_getpixel_ext" => {
                let [r, g, b, a] = self
                    .world
                    .canvas_target()
                    .map(|c| c.pixel(integer(0), integer(1)))
                    .unwrap_or_default();
                Int(i32::from_le_bytes([
                    r,
                    g,
                    b,
                    if name.ends_with("_ext") { a } else { 0 },
                ]))
            }
            "screen_save" | "screen_save_part" => {
                if let Some(path) = self.world.file_path(&text(0)) {
                    if let Some(frame) = self.frame() {
                        let mut buf = Vec::new();
                        let ok = if name == "screen_save_part" {
                            frame
                                .crop(
                                    [integer(1), integer(2), integer(3), integer(4)],
                                    false,
                                    false,
                                )
                                .and_then(|cropped| cropped.write_png(&mut buf))
                                .is_ok()
                        } else {
                            frame.write_png(&mut buf).is_ok()
                        };
                        if ok {
                            let _ = crate::vfs::write(&path, &buf);
                        }
                    }
                }
                Undefined
            }
            "draw_background"
            | "draw_background_ext"
            | "draw_background_stretched"
            | "draw_background_stretched_ext"
            | "draw_background_part"
            | "draw_background_part_ext" => {
                let bg_id = integer(0);
                if let Some([bw, bh]) = self.world.assets.graphics.background_size(bg_id) {
                    let [bw, bh] = [f64::from(bw), f64::from(bh)];
                    let mut draw = default_sprite_draw([num(1), num(2)]);
                    draw.id = bg_id;
                    draw.alpha = self.world.alpha;
                    let rect = match name {
                        "draw_background_part" | "draw_background_part_ext" => {
                            draw.position = [num(5), num(6)];
                            if name.ends_with("_ext") {
                                draw.scale = [num(7), num(8)];
                                draw.blend = Color(integer(9) as u32);
                                draw.alpha = num(10);
                            }
                            [num(1), num(2), num(3), num(4)]
                        }
                        "draw_background_stretched" | "draw_background_stretched_ext" => {
                            draw.scale = [num(3) / bw.max(1.0), num(4) / bh.max(1.0)];
                            if name.ends_with("_ext") {
                                draw.blend = Color(integer(5) as u32);
                                draw.alpha = num(6);
                            }
                            [0.0, 0.0, bw, bh]
                        }
                        "draw_background_ext" => {
                            draw.scale = [num(3), num(4)];
                            draw.angle = num(5);
                            draw.blend = Color(integer(6) as u32);
                            draw.alpha = num(7);
                            [0.0, 0.0, bw, bh]
                        }
                        _ => [0.0, 0.0, bw, bh],
                    };
                    self.world.paint_background(rect, draw)?;
                }
                Undefined
            }
            "draw_surface_general" | "draw_surface_tiled" | "draw_surface_tiled_ext" => {
                let surf_id = integer(0);
                if name == "draw_surface_general" {
                    let part = [num(1), num(2), num(3), num(4)];
                    let mut style = default_sprite_draw([num(5), num(6)]);
                    style.scale = [num(7), num(8)];
                    style.angle = num(9);
                    style.gradient = Some(Gradient {
                        colors: std::array::from_fn(|i| Color(integer(10 + i) as u32)),
                        rect: [0.0, 0.0, part[2], part[3]],
                    });
                    style.alpha = num(14);
                    self.world.surface_draw(surf_id, style, Some(part))?;
                } else {
                    let mut style = default_sprite_draw([num(1), num(2)]);
                    style.alpha = self.world.alpha;
                    if name.ends_with("_ext") {
                        style.scale = [num(3), num(4)];
                        let raw = integer(5) as u32;
                        // Match official GameMaker runner quirk where draw_surface_tiled_ext
                        // swaps the R and B channels of the blend colour (verified on
                        // DELTARUNE Ch5 obj_leafpetals: 0x327f4c renders as grey-teal
                        // RGB(50, 70, 76) instead of brownish-yellow RGB(76, 70, 50)).
                        let swapped = ((raw & 0x0000_00ff) << 16)
                            | (raw & 0x0000_ff00)
                            | ((raw & 0x00ff_0000) >> 16);
                        style.blend = Color(swapped);
                        style.alpha = num(6);
                    }
                    self.world.surface_draw_tiled(surf_id, style)?;
                }
                Undefined
            }
            "surface_copy" | "surface_copy_part" => {
                let dst = integer(0);
                let dx = num(1);
                let dy = num(2);
                let src = integer(3);
                let part = if name == "surface_copy_part" {
                    Some([num(4), num(5), num(6), num(7)])
                } else {
                    None
                };
                if self.world.render.set_target(dst) {
                    let prev_raster = self.world.render.raster;
                    let prev_shader = self.world.render.current_shader;
                    let prev_fog = self.world.render.fog;
                    self.world.render.raster = crate::raster::RasterState {
                        blend: false,
                        ..crate::raster::RasterState::default()
                    };
                    self.world.render.current_shader = -1;
                    self.world.render.fog = None;
                    let style = default_sprite_draw([dx, dy]);
                    let res = self.world.surface_draw(src, style, part);
                    self.world.render.raster = prev_raster;
                    self.world.render.current_shader = prev_shader;
                    self.world.render.fog = prev_fog;
                    self.world.render.reset_target();
                    res?;
                }
                Undefined
            }
            "surface_save" | "surface_save_part" => {
                let surf_id = integer(0);
                if let Some(path) = self.world.file_path(&text(1)) {
                    if let Some(surface) = self.world.surface(surf_id) {
                        let mut buf = Vec::new();
                        let ok = if name == "surface_save_part" {
                            surface
                                .crop(
                                    [integer(2), integer(3), integer(4), integer(5)],
                                    false,
                                    false,
                                )
                                .and_then(|cropped| cropped.write_png(&mut buf))
                                .is_ok()
                        } else {
                            surface.write_png(&mut buf).is_ok()
                        };
                        if ok {
                            let _ = crate::vfs::write(&path, &buf);
                        }
                    }
                }
                Undefined
            }
            "surface_set_target_ext" => Bool(self.world.render.set_target(integer(1))),
            "application_surface_is_enabled" => Bool(self.world.render.application_surface_enabled),
            "application_get_position" => {
                let (w, h) = self.window_size();
                Value::array(vec![Int(0), Int(0), Int(w as i32), Int(h as i32)])
            }
            "draw_point_color" | "draw_point_colour" => {
                let a = [num(0), num(1)];
                let c = Color(integer(2) as u32);
                let alpha = self.world.alpha;
                if let Some(canvas) = self.world.canvas_target() {
                    canvas.line(a, a, c, alpha);
                }
                Undefined
            }
            "draw_ellipse" | "draw_ellipse_color" | "draw_ellipse_colour" => {
                let a = [num(0), num(1)];
                let b = [num(2), num(3)];
                let alpha = self.world.alpha;
                let (colors, outline) = if name == "draw_ellipse" {
                    ([self.world.color.rgba(alpha); 2], yes(4))
                } else {
                    (
                        [
                            Color(integer(4) as u32).rgba(alpha),
                            Color(integer(5) as u32).rgba(alpha),
                        ],
                        yes(6),
                    )
                };
                if let Some(canvas) = self.world.canvas_target() {
                    canvas.ellipse_color(a, b, outline, colors);
                }
                Undefined
            }
            "draw_roundrect"
            | "draw_roundrect_ext"
            | "draw_roundrect_color"
            | "draw_roundrect_colour"
            | "draw_roundrect_color_ext"
            | "draw_roundrect_colour_ext" => {
                let a = [num(0), num(1)];
                let b = [num(2), num(3)];
                let alpha = self.world.alpha;
                let (rx, ry, colors, outline) = match name {
                    "draw_roundrect" => (10.0, 10.0, [self.world.color.rgba(alpha); 2], yes(4)),
                    "draw_roundrect_ext" => {
                        (num(4), num(5), [self.world.color.rgba(alpha); 2], yes(6))
                    }
                    "draw_roundrect_color" | "draw_roundrect_colour" => (
                        10.0,
                        10.0,
                        [
                            Color(integer(4) as u32).rgba(alpha),
                            Color(integer(5) as u32).rgba(alpha),
                        ],
                        yes(6),
                    ),
                    _ => (
                        num(4),
                        num(5),
                        [
                            Color(integer(6) as u32).rgba(alpha),
                            Color(integer(7) as u32).rgba(alpha),
                        ],
                        yes(8),
                    ),
                };
                if let Some(canvas) = self.world.canvas_target() {
                    canvas.roundrect_color(a, b, rx, ry, outline, colors);
                }
                Undefined
            }
            "draw_healthbar" => {
                let (x1, y1, x2, y2) = (num(0), num(1), num(2), num(3));
                let amount = (num(4) / 100.0).clamp(0.0, 1.0);
                let backcol = Color(integer(5) as u32);
                let mincol = integer(6);
                let maxcol = integer(7);
                let direction = integer(8);
                let showback = yes(9);
                let showborder = yes(10);
                let alpha = self.world.alpha;
                let fillcol = Color(merge_rgb(mincol, maxcol, amount) as u32);
                if let Some(canvas) = self.world.canvas_target() {
                    let lo = [x1.min(x2), y1.min(y2)];
                    let hi = [x1.max(x2) + 1.0, y1.max(y2) + 1.0];
                    if showback {
                        canvas.rectangle(lo, hi, false, backcol, alpha);
                    }
                    if amount > 0.0 {
                        let [l, t, r, b] = match direction {
                            1 => [hi[0] - (hi[0] - lo[0]) * amount, lo[1], hi[0], hi[1]],
                            2 => [lo[0], lo[1], hi[0], lo[1] + (hi[1] - lo[1]) * amount],
                            3 => [lo[0], hi[1] - (hi[1] - lo[1]) * amount, hi[0], hi[1]],
                            _ => [lo[0], lo[1], lo[0] + (hi[0] - lo[0]) * amount, hi[1]],
                        };
                        canvas.rectangle([l, t], [r, b], false, fillcol, alpha);
                    }
                    if showborder {
                        canvas.rectangle(lo, [x1.max(x2), y1.max(y2)], true, Color::BLACK, alpha);
                    }
                }
                Undefined
            }
            "make_color_hsv" | "make_colour_hsv" => {
                let h = (num(0).rem_euclid(256.0) / 256.0) * 6.0;
                let s = (num(1) / 255.0).clamp(0.0, 1.0);
                let v = (num(2) / 255.0).clamp(0.0, 1.0);
                let c = v * s;
                let x = c * (1.0 - (h % 2.0 - 1.0).abs());
                let m = v - c;
                let (r, g, b) = match h as i32 {
                    0 => (c, x, 0.0),
                    1 => (x, c, 0.0),
                    2 => (0.0, c, x),
                    3 => (0.0, x, c),
                    4 => (x, 0.0, c),
                    _ => (c, 0.0, x),
                };
                let byte = |v: f64| ((v + m) * 255.0).round().clamp(0.0, 255.0) as i32;
                Int(byte(r) | (byte(g) << 8) | (byte(b) << 16))
            }
            "color_get_hue"
            | "colour_get_hue"
            | "color_get_saturation"
            | "colour_get_saturation"
            | "color_get_value"
            | "colour_get_value" => {
                let c = integer(0);
                let r = f64::from(c & 255) / 255.0;
                let g = f64::from((c >> 8) & 255) / 255.0;
                let b = f64::from((c >> 16) & 255) / 255.0;
                let max = r.max(g).max(b);
                let min = r.min(g).min(b);
                let delta = max - min;
                if name.ends_with("_value") {
                    Int((max * 255.0).round() as i32)
                } else if name.ends_with("_saturation") {
                    Int(if max == 0.0 {
                        0
                    } else {
                        ((delta / max) * 255.0).round() as i32
                    })
                } else {
                    let h = if delta == 0.0 {
                        0.0
                    } else if max == r {
                        ((g - b) / delta).rem_euclid(6.0)
                    } else if max == g {
                        (b - r) / delta + 2.0
                    } else {
                        (r - g) / delta + 4.0
                    };
                    Int(((h / 6.0) * 255.0).round() as i32)
                }
            }
            "sprite_get_bbox_left"
            | "sprite_get_bbox_top"
            | "sprite_get_bbox_right"
            | "sprite_get_bbox_bottom"
            | "sprite_get_bbox_mode" => {
                let Some(sprite) = self.world.assets.graphics.sprite(integer(0)) else {
                    return Ok(Some(Int(0)));
                };
                Int(match name {
                    "sprite_get_bbox_left" => sprite.bounds[0],
                    "sprite_get_bbox_top" => sprite.bounds[1],
                    "sprite_get_bbox_right" => sprite.bounds[2],
                    "sprite_get_bbox_bottom" => sprite.bounds[3],
                    _ => sprite.bbox_mode as i32,
                })
            }
            "sprite_set_bbox" => {
                self.world.assets.graphics.set_sprite_bbox(
                    integer(0),
                    [integer(1), integer(2), integer(3), integer(4)],
                )?;
                Undefined
            }
            "sprite_duplicate" => Int(self.world.assets.graphics.duplicate_sprite(integer(0))?),
            "font_get_name" | "font_get_fontname" | "font_get_size" | "font_get_bold"
            | "font_get_italic" | "font_get_first" | "font_get_last" => {
                let font = self
                    .world
                    .assets
                    .graphics
                    .fonts
                    .get(integer(0) as usize)
                    .and_then(Option::as_ref);
                match (name, font) {
                    ("font_get_name", Some(crate::fonts::Font::Atlas { name, .. })) => {
                        Text(name.clone())
                    }
                    ("font_get_fontname", Some(crate::fonts::Font::Atlas { font_name, .. })) => {
                        Text(font_name.clone())
                    }
                    ("font_get_size", Some(crate::fonts::Font::Atlas { size, .. })) => Real(*size),
                    ("font_get_bold", Some(crate::fonts::Font::Atlas { bold, .. })) => Bool(*bold),
                    ("font_get_italic", Some(crate::fonts::Font::Atlas { italic, .. })) => {
                        Bool(*italic)
                    }
                    ("font_get_first", Some(crate::fonts::Font::Atlas { first, .. })) => {
                        Int(*first as i32)
                    }
                    ("font_get_last", Some(crate::fonts::Font::Atlas { last, .. })) => {
                        Int(*last as i32)
                    }
                    ("font_get_name" | "font_get_fontname", _) => Text(Arc::from("")),
                    ("font_get_bold" | "font_get_italic", _) => Bool(false),
                    _ => Int(0),
                }
            }

            // === Matrices, Shaders, GPU State ===
            "matrix_build" => {
                let m = build_matrix(
                    [num(0), num(1), num(2)],
                    [num(3), num(4), num(5)],
                    [num(6), num(7), num(8)],
                );
                Value::array(m.into_iter().map(Real).collect())
            }
            "matrix_build_lookat" => {
                let m = build_lookat(
                    [num(0), num(1), num(2)],
                    [num(3), num(4), num(5)],
                    [num(6), num(7), num(8)],
                );
                Value::array(m.into_iter().map(Real).collect())
            }
            "matrix_build_projection_ortho" => {
                let (w, h, zn, zf) = (num(0), num(1), num(2), num(3));
                let dz = (zf - zn).max(f64::EPSILON);
                let m = [
                    2.0 / w.max(f64::EPSILON),
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    2.0 / h.max(f64::EPSILON),
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    1.0 / dz,
                    0.0,
                    0.0,
                    0.0,
                    -zn / dz,
                    1.0,
                ];
                Value::array(m.into_iter().map(Real).collect())
            }
            "matrix_build_projection_perspective" => {
                let (w, h, zn, zf) = (num(0), num(1), num(2), num(3));
                let dz = (zf - zn).max(f64::EPSILON);
                let m = [
                    2.0 * zn / w.max(f64::EPSILON),
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    2.0 * zn / h.max(f64::EPSILON),
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    zf / dz,
                    1.0,
                    0.0,
                    0.0,
                    -zn * zf / dz,
                    0.0,
                ];
                Value::array(m.into_iter().map(Real).collect())
            }
            "matrix_build_projection_perspective_fov" => {
                let (fov, aspect, zn, zf) = (num(0), num(1), num(2), num(3));
                let ys = 1.0 / (fov.to_radians() * 0.5).tan().max(f64::EPSILON);
                let xs = ys / aspect.max(f64::EPSILON);
                let dz = (zf - zn).max(f64::EPSILON);
                let m = [
                    xs,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    ys,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    zf / dz,
                    1.0,
                    0.0,
                    0.0,
                    -zn * zf / dz,
                    0.0,
                ];
                Value::array(m.into_iter().map(Real).collect())
            }
            "matrix_get" => {
                let slot = (integer(0) as usize).min(2);
                Value::array(
                    self.world.render.matrices[slot]
                        .into_iter()
                        .map(Real)
                        .collect(),
                )
            }
            "matrix_set" => {
                let slot = (integer(0) as usize).min(2);
                self.world.render.matrices[slot] = array_matrix(&get(1))?;
                self.sync_active_canvas_matrices();
                Undefined
            }
            "matrix_transform_vertex" => {
                let m = array_matrix(&get(0))?;
                let (x, y, z) = (num(1), num(2), num(3));
                let w = if args.len() > 4 { num(4) } else { 1.0 };
                let ox = x * m[0] + y * m[4] + z * m[8] + w * m[12];
                let oy = x * m[1] + y * m[5] + z * m[9] + w * m[13];
                let oz = x * m[2] + y * m[6] + z * m[10] + w * m[14];
                if args.len() > 4 {
                    let ow = x * m[3] + y * m[7] + z * m[11] + w * m[15];
                    Value::array(vec![Real(ox), Real(oy), Real(oz), Real(ow)])
                } else {
                    Value::array(vec![Real(ox), Real(oy), Real(oz)])
                }
            }
            "matrix_inverse" => {
                let m = array_matrix(&get(0))?;
                Value::array(invert_matrix(m).into_iter().map(Real).collect())
            }
            "matrix_stack_push" => {
                let m = array_matrix(&get(0))?;
                let top = self
                    .world
                    .render
                    .matrix_stack
                    .last()
                    .copied()
                    .unwrap_or(IDENTITY_MATRIX);
                self.world.render.matrix_stack.push(mul_matrix(m, top));
                Undefined
            }
            "matrix_stack_pop" => {
                self.world.render.matrix_stack.pop();
                Undefined
            }
            "matrix_stack_top" => Value::array(
                self.world
                    .render
                    .matrix_stack
                    .last()
                    .copied()
                    .unwrap_or(IDENTITY_MATRIX)
                    .into_iter()
                    .map(Real)
                    .collect(),
            ),
            "matrix_stack_set" => {
                let m = array_matrix(&get(0))?;
                if let Some(top) = self.world.render.matrix_stack.last_mut() {
                    *top = m;
                } else {
                    self.world.render.matrix_stack.push(m);
                }
                Undefined
            }
            "matrix_stack_clear" => {
                self.world.render.matrix_stack.clear();
                Undefined
            }
            "matrix_stack_is_empty" => Bool(self.world.render.matrix_stack.is_empty()),
            "shader_set" => {
                self.world.render.current_shader = integer(0);
                Undefined
            }
            "shader_set_uniform_f" => {
                let handle = integer(0);
                let vals: Vec<f64> = args.iter().skip(1).map(Value::real).collect();
                self.world.render.set_uniform_f(handle, vals);
                Undefined
            }
            "shader_set_uniform_f_array" => {
                let handle = integer(0);
                if let Array(items) = get(1) {
                    let vals: Vec<f64> = items.borrow().iter().map(Value::real).collect();
                    self.world.render.set_uniform_f(handle, vals);
                }
                Undefined
            }
            "shader_set_uniform_i" => {
                let handle = integer(0);
                let vals: Vec<f64> = args.iter().skip(1).map(|v| f64::from(v.id())).collect();
                self.world.render.set_uniform_f(handle, vals);
                Undefined
            }
            "shader_set_uniform_i_array" => {
                let handle = integer(0);
                if let Array(items) = get(1) {
                    let vals: Vec<f64> = items.borrow().iter().map(|v| f64::from(v.id())).collect();
                    self.world.render.set_uniform_f(handle, vals);
                }
                Undefined
            }
            "shader_set_uniform_matrix" => {
                let handle = integer(0);
                let m = self.world.render.matrices[2];
                self.world.render.set_uniform_f(handle, m.to_vec());
                Undefined
            }
            "shader_set_uniform_matrix_array" => {
                let handle = integer(0);
                if let Array(items) = get(1) {
                    let vals: Vec<f64> = items.borrow().iter().map(Value::real).collect();
                    self.world.render.set_uniform_f(handle, vals);
                }
                Undefined
            }
            "texture_set_stage" => {
                let sampler = integer(0);
                if let Some(tex) = self.world.render.resolve_texture(integer(1)) {
                    self.world.render.set_sampler(sampler, tex);
                }
                Undefined
            }
            "gpu_set_texfilter_ext" | "gpu_set_tex_filter" | "gpu_set_tex_filter_ext" => {
                let idx = usize::from(name.ends_with("_ext"));
                self.world.render.raster.linear = yes(idx);
                Undefined
            }
            "gpu_get_texfilter_ext" | "gpu_get_tex_filter" | "gpu_get_tex_filter_ext" => {
                Bool(self.world.render.raster.linear)
            }
            "gpu_set_texrepeat"
            | "gpu_set_tex_repeat"
            | "gpu_set_texrepeat_ext"
            | "gpu_set_tex_repeat_ext"
            | "texture_set_repeat" => {
                let idx = usize::from(name.ends_with("_ext"));
                self.world.render.raster.repeat = yes(idx);
                Undefined
            }
            "gpu_get_texrepeat"
            | "gpu_get_tex_repeat"
            | "gpu_get_texrepeat_ext"
            | "gpu_get_tex_repeat_ext" => Bool(self.world.render.raster.repeat),
            "texture_set_blending" => {
                self.world.render.raster.blend = yes(0);
                Undefined
            }
            "gpu_set_ztestenable" | "d3d_set_hidden" => {
                self.world.render.raster.ztest = yes(0);
                Undefined
            }
            "gpu_get_ztestenable" => Bool(self.world.render.raster.ztest),
            "gpu_set_zwriteenable" | "d3d_set_zwriteenable" => {
                self.world.render.raster.zwrite = yes(0);
                Undefined
            }
            "gpu_get_zwriteenable" => Bool(self.world.render.raster.zwrite),
            "gpu_set_cullmode" | "d3d_set_culling" => {
                self.world.render.raster.cullmode = integer(0);
                Undefined
            }
            "gpu_get_cullmode" => Int(self.world.render.raster.cullmode),
            "d3d_set_lighting" | "draw_set_lighting" => Undefined,
            "gpu_push_state" => {
                let entry = (self.world.render.raster, self.world.render.fog);
                self.world.render.state_stack.push(entry);
                Undefined
            }
            "gpu_pop_state" => {
                if let Some((raster, fog)) = self.world.render.state_stack.pop() {
                    self.world.render.raster = raster;
                    self.world.render.fog = fog;
                }
                Undefined
            }
            "gpu_get_state" => {
                let r = self.world.render.raster;
                let fog = self.world.render.fog;
                let mut map = DsMap::default();
                let mut put = |k: &str, v: Value| {
                    map.set(Value::Text(Arc::from(k)), v);
                };
                put("blendenable", Bool(r.blend));
                put("srcblend", Int(i32::from(r.factors[0])));
                put("destblend", Int(i32::from(r.factors[1])));
                put("srcblendalpha", Int(i32::from(r.factors[2])));
                put("destblendalpha", Int(i32::from(r.factors[3])));
                put(
                    "sepalphaenable",
                    Bool(r.factors[0] != r.factors[2] || r.factors[1] != r.factors[3]),
                );
                put("blendequation", Int(i32::from(r.equations[0])));
                put("blendequationalpha", Int(i32::from(r.equations[1])));
                put(
                    "colorwriteenable",
                    Int(i32::from(r.color_mask[0])
                        | (i32::from(r.color_mask[1]) << 1)
                        | (i32::from(r.color_mask[2]) << 2)
                        | (i32::from(r.color_mask[3]) << 3)),
                );
                put("alphatestenable", Bool(r.alpha_test));
                put("alphatestref", Int(i32::from(r.alpha_ref)));
                put("texfilter", Bool(r.linear));
                put("texrepeat", Bool(r.repeat));
                put("ztestenable", Bool(r.ztest));
                put("zwriteenable", Bool(r.zwrite));
                put("cullmode", Int(r.cullmode));
                put("fogenable", Bool(fog.is_some_and(|f| f.enabled)));
                put("fogcolor", Int(fog.map(|f| f.color.0 as i32).unwrap_or(0)));
                put("fogstart", Real(fog.map(|f| f.start).unwrap_or(0.0)));
                put("fogend", Real(fog.map(|f| f.end).unwrap_or(0.0)));
                Int(self.data.create(DataStructure::Map(map))?)
            }
            "gpu_set_state" => {
                if let Some(DataStructure::Map(map)) = self.data.entries.get(&integer(0)) {
                    let find = |k: &str| map.get(&Value::Text(Arc::from(k))).cloned();
                    let r = &mut self.world.render.raster;
                    if let Some(v) = find("blendenable") {
                        r.blend = v.truth();
                    }
                    let sep = find("sepalphaenable").is_some_and(|v| v.truth());
                    if let Some(v) = find("srcblend") {
                        r.factors[0] = v.id().clamp(0, 255) as u8;
                        if !sep {
                            r.factors[2] = r.factors[0];
                        }
                    }
                    if let Some(v) = find("destblend") {
                        r.factors[1] = v.id().clamp(0, 255) as u8;
                        if !sep {
                            r.factors[3] = r.factors[1];
                        }
                    }
                    if sep {
                        if let Some(v) = find("srcblendalpha") {
                            r.factors[2] = v.id().clamp(0, 255) as u8;
                        }
                        if let Some(v) = find("destblendalpha") {
                            r.factors[3] = v.id().clamp(0, 255) as u8;
                        }
                    }
                    if let Some(v) = find("blendequation") {
                        r.equations[0] = v.id().clamp(0, 255) as u8;
                    }
                    if let Some(v) = find("blendequationalpha") {
                        r.equations[1] = v.id().clamp(0, 255) as u8;
                    }
                    if let Some(v) = find("colorwriteenable") {
                        let bits = v.id();
                        r.color_mask = [
                            (bits & 1) != 0,
                            (bits & 2) != 0,
                            (bits & 4) != 0,
                            (bits & 8) != 0,
                        ];
                    }
                    if let Some(v) = find("alphatestenable") {
                        r.alpha_test = v.truth();
                    }
                    if let Some(v) = find("alphatestref") {
                        r.alpha_ref = v.id().clamp(0, 255) as u8;
                    }
                    if let Some(v) = find("texfilter") {
                        r.linear = v.truth();
                    }
                    if let Some(v) = find("texrepeat") {
                        r.repeat = v.truth();
                    }
                    if let Some(v) = find("ztestenable") {
                        r.ztest = v.truth();
                    }
                    if let Some(v) = find("zwriteenable") {
                        r.zwrite = v.truth();
                    }
                    if let Some(v) = find("cullmode") {
                        r.cullmode = v.id();
                    }
                    if let Some(v) = find("fogenable") {
                        if v.truth() {
                            let col = find("fogcolor").map(|c| c.id() as u32).unwrap_or(0);
                            let start = find("fogstart").map(|n| n.real()).unwrap_or(0.0);
                            let end = find("fogend").map(|n| n.real()).unwrap_or(0.0);
                            self.world.render.fog = Some(Fog {
                                enabled: true,
                                color: Color(col),
                                start,
                                end,
                            });
                        } else {
                            self.world.render.fog = None;
                        }
                    }
                }
                Undefined
            }

            // === Views, Cameras, Window & Display ===
            "view_get_visible" | "view_get_xport" | "view_get_yport" | "view_get_wport"
            | "view_get_hport" => {
                let var = match name {
                    "view_get_visible" => "view_visible",
                    "view_get_xport" => "view_xport",
                    "view_get_yport" => "view_yport",
                    "view_get_wport" => "view_wport",
                    _ => "view_hport",
                };
                if let Some(Array(values)) = self.world.get_builtin_var(var) {
                    values
                        .borrow()
                        .get(integer(0) as usize)
                        .cloned()
                        .unwrap_or(Int(0))
                } else {
                    Int(0)
                }
            }
            "view_set_visible" | "view_set_xport" | "view_set_yport" | "view_set_wport"
            | "view_set_hport" => {
                let var = match name {
                    "view_set_visible" => "view_visible",
                    "view_set_xport" => "view_xport",
                    "view_set_yport" => "view_yport",
                    "view_set_wport" => "view_wport",
                    _ => "view_hport",
                };
                if let Some(arr) = self.world.get_builtin_var(var) {
                    let _ = array_set(&arr, integer(0).max(0) as usize, get(1));
                }
                Undefined
            }
            "view_get_surface_id" => Int(self.world.view_surface_id(integer(0) as usize)),
            "view_set_surface_id" => {
                self.world
                    .set_view_surface_id(integer(0) as usize, integer(1));
                Undefined
            }
            "camera_apply" => {
                let cid = integer(0);
                self.world.render.active_camera = cid;
                if let Some(cam) = self.world.render.cameras.get(&cid).cloned() {
                    if let Some(vm) = cam.view_matrix {
                        self.world.render.matrices[0] = vm;
                    }
                    if let Some(pm) = cam.projection_matrix {
                        self.world.render.matrices[1] = pm;
                    }
                    self.sync_active_canvas_matrices();
                }
                Undefined
            }
            "camera_get_active" => Int(self.world.render.active_camera),
            "camera_get_default" => Int(self.world.render.default_camera),
            "camera_set_default" => {
                self.world.render.default_camera = integer(0);
                Undefined
            }
            "camera_set_update_script" | "camera_set_begin_script" | "camera_set_end_script" => {
                let script = match get(1) {
                    Undefined => None,
                    Int(n) if n < 0 => None,
                    Real(n) if n < 0.0 => None,
                    v => Some(v),
                };
                if let Ok(cam) = self.world.render.camera_mut(integer(0)) {
                    match name {
                        "camera_set_update_script" => cam.update_script = script,
                        "camera_set_begin_script" => cam.begin_script = script,
                        _ => cam.end_script = script,
                    }
                }
                Undefined
            }
            "camera_get_update_script" | "camera_get_begin_script" | "camera_get_end_script" => {
                self.world
                    .render
                    .cameras
                    .get(&integer(0))
                    .and_then(|cam| match name {
                        "camera_get_update_script" => cam.update_script.clone(),
                        "camera_get_begin_script" => cam.begin_script.clone(),
                        _ => cam.end_script.clone(),
                    })
                    .unwrap_or(Int(-1))
            }
            "window_center" | "window_set_position" | "window_set_cursor" | "display_reset" => {
                Undefined
            }
            "window_set_rectangle" => {
                self.world.render.window_size = Some((
                    integer(2).clamp(1, 8192) as u32,
                    integer(3).clamp(1, 8192) as u32,
                ));
                Undefined
            }
            "window_get_x" | "window_get_y" | "window_get_cursor" => Int(0),
            "window_mouse_get_x"
            | "window_views_mouse_get_x"
            | "device_mouse_x"
            | "device_mouse_x_to_gui" => Real(self.world.input.mouse_pos[0]),
            "window_mouse_get_y"
            | "window_views_mouse_get_y"
            | "device_mouse_y"
            | "device_mouse_y_to_gui" => Real(self.world.input.mouse_pos[1]),
            "window_has_focus" => Bool(true),
            "display_get_frequency" => Int(60),
            "display_get_dpi_x" | "display_get_dpi_y" => Int(96),

            // === Geometry, Collisions, Motion & Instances ===
            "point_in_rectangle" => {
                let (px, py) = (num(0), num(1));
                let (x1, y1, x2, y2) = (num(2), num(3), num(4), num(5));
                Bool(px >= x1.min(x2) && px <= x1.max(x2) && py >= y1.min(y2) && py <= y1.max(y2))
            }
            "point_in_circle" => Bool((num(0) - num(2)).hypot(num(1) - num(3)) <= num(4)),
            "point_in_triangle" => {
                let (px, py) = (num(0), num(1));
                let (x1, y1, x2, y2, x3, y3) = (num(2), num(3), num(4), num(5), num(6), num(7));
                let d1 = (px - x2) * (y1 - y2) - (x1 - x2) * (py - y2);
                let d2 = (px - x3) * (y2 - y3) - (x2 - x3) * (py - y3);
                let d3 = (px - x1) * (y3 - y1) - (x3 - x1) * (py - y1);
                let has_neg = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
                let has_pos = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
                Bool(!(has_neg && has_pos))
            }
            "rectangle_in_rectangle" => {
                let (sx1, sy1, sx2, sy2) = (
                    num(0).min(num(2)),
                    num(1).min(num(3)),
                    num(0).max(num(2)),
                    num(1).max(num(3)),
                );
                let (dx1, dy1, dx2, dy2) = (
                    num(4).min(num(6)),
                    num(5).min(num(7)),
                    num(4).max(num(6)),
                    num(5).max(num(7)),
                );
                if sx2 < dx1 || sx1 > dx2 || sy2 < dy1 || sy1 > dy2 {
                    Int(0)
                } else if sx1 >= dx1 && sx2 <= dx2 && sy1 >= dy1 && sy2 <= dy2 {
                    Int(1)
                } else {
                    Int(2)
                }
            }
            "collision_circle" | "collision_ellipse" | "collision_line" => {
                let (shape, selector, prec_arg, exclude_arg) = match name {
                    "collision_circle" => (
                        CollisionShape::Circle([num(0), num(1)], num(2).abs()),
                        selector_arg(3),
                        4,
                        5,
                    ),
                    "collision_ellipse" => (
                        CollisionShape::Ellipse([
                            num(0).min(num(2)),
                            num(1).min(num(3)),
                            num(0).max(num(2)) + 1.0,
                            num(1).max(num(3)) + 1.0,
                        ]),
                        selector_arg(4),
                        5,
                        6,
                    ),
                    _ => (
                        CollisionShape::Line([num(0), num(1)], [num(2), num(3)]),
                        selector_arg(4),
                        5,
                        6,
                    ),
                };
                let precise = yes(prec_arg);
                let exclude = if yes(exclude_arg) { id } else { None };
                Int(self
                    .world
                    .collision_shape(shape, selector, exclude, precise)
                    .unwrap_or(-4))
            }
            "instance_nearest" | "instance_furthest" => {
                let (px, py, selector) = (num(0), num(1), selector_arg(2));
                let furthest = name == "instance_furthest";
                let mut best: Option<(i32, f64)> = None;
                for candidate in self.world.select(selector) {
                    if let Some(inst) = self.world.instances.get(&candidate) {
                        let d2 = (inst.x - px).powi(2) + (inst.y - py).powi(2);
                        if best.is_none_or(|(_, bd)| if furthest { d2 > bd } else { d2 < bd }) {
                            best = Some((candidate, d2));
                        }
                    }
                }
                Int(best.map(|(cid, _)| cid).unwrap_or(-4))
            }
            "distance_to_point" => {
                let dist = id
                    .and_then(|id| {
                        let inst = self.world.instances.get(&id)?;
                        Some(
                            self.world
                                .instance_bounds(inst, [inst.x, inst.y])
                                .unwrap_or([inst.x, inst.y, inst.x, inst.y]),
                        )
                    })
                    .map(|[l, t, r, b]| {
                        let dx = (l - num(0)).max(0.0).max(num(0) - r);
                        let dy = (t - num(1)).max(0.0).max(num(1) - b);
                        dx.hypot(dy)
                    })
                    .unwrap_or(0.0);
                Real(dist)
            }
            "motion_set" | "motion_add" | "move_towards_point" => {
                if let Some(id) = id {
                    if name == "motion_set" {
                        self.world
                            .set_instance_field(id, InstField::Direction, Real(num(0)))?;
                        self.world
                            .set_instance_field(id, InstField::Speed, Real(num(1)))?;
                    } else if name == "motion_add" {
                        if let Some((cur_h, cur_v)) =
                            self.world.instances.get(&id).map(|i| (i.hspeed, i.vspeed))
                        {
                            let (sin, cos) = num(0).to_radians().sin_cos();
                            self.world.set_instance_field(
                                id,
                                InstField::HSpeed,
                                Real(cur_h + cos * num(1)),
                            )?;
                            self.world.set_instance_field(
                                id,
                                InstField::VSpeed,
                                Real(cur_v - sin * num(1)),
                            )?;
                        }
                    } else if let Some((x, y)) = self.world.instances.get(&id).map(|i| (i.x, i.y)) {
                        let dir = (y - num(1))
                            .atan2(num(0) - x)
                            .to_degrees()
                            .rem_euclid(360.0);
                        self.world
                            .set_instance_field(id, InstField::Direction, Real(dir))?;
                        self.world
                            .set_instance_field(id, InstField::Speed, Real(num(2)))?;
                    }
                }
                Undefined
            }
            "place_snapped" => {
                let (h, v) = (num(0), num(1));
                let snapped = id
                    .and_then(|id| self.world.instances.get(&id))
                    .is_some_and(|inst| {
                        (h <= 0.0 || (inst.x % h).abs() < 1e-6)
                            && (v <= 0.0 || (inst.y % v).abs() < 1e-6)
                    });
                Bool(snapped)
            }
            "move_snap" => {
                let (h, v) = (num(0), num(1));
                if let Some(inst) = id.and_then(|id| self.world.instances.get_mut(&id)) {
                    if h > 0.0 {
                        inst.x = (inst.x / h).round() * h;
                    }
                    if v > 0.0 {
                        inst.y = (inst.y / v).round() * v;
                    }
                }
                Undefined
            }
            "move_random" => {
                let (h, v) = (num(0).max(1.0), num(1).max(1.0));
                if let (Some(id), Some(room)) = (id, self.world.room_asset()) {
                    let (rw, rh) = (f64::from(room.width), f64::from(room.height));
                    let cols = ((rw / h).floor() as u32).max(1);
                    let rows = ((rh / v).floor() as u32).max(1);
                    for _ in 0..100 {
                        let nx = f64::from(self.rng.next() % cols) * h;
                        let ny = f64::from(self.rng.next() % rows) * v;
                        let free = self
                            .world
                            .instance_collision(id, [nx, ny], -3, true)
                            .is_none();
                        if free {
                            if let Some(inst) = self.world.instances.get_mut(&id) {
                                inst.x = nx;
                                inst.y = ny;
                            }
                            break;
                        }
                    }
                }
                Undefined
            }
            "move_wrap" => {
                let (hor, vert, margin) = (yes(0), yes(1), num(2));
                if let (Some(id), Some(room)) = (id, self.world.room_asset()) {
                    let (rw, rh) = (f64::from(room.width), f64::from(room.height));
                    if let Some(inst) = self.world.instances.get_mut(&id) {
                        if hor {
                            if inst.x < -margin {
                                inst.x = rw + margin;
                            } else if inst.x > rw + margin {
                                inst.x = -margin;
                            }
                        }
                        if vert {
                            if inst.y < -margin {
                                inst.y = rh + margin;
                            } else if inst.y > rh + margin {
                                inst.y = -margin;
                            }
                        }
                    }
                }
                Undefined
            }
            "move_contact_solid" | "move_contact_all" => {
                let solid_only = name == "move_contact_solid";
                let dir = num(0);
                let maxdist = if num(1) < 0.0 { 1000.0 } else { num(1) };
                if let Some(id) = id {
                    let (sin, cos) = dir.to_radians().sin_cos();
                    let (dx, dy) = (cos, -sin);
                    if let Some((mut x, mut y)) = self.world.instances.get(&id).map(|i| (i.x, i.y))
                    {
                        let steps = maxdist.ceil().clamp(0.0, 4096.0) as i32;
                        for _ in 0..steps {
                            let (nx, ny) = (x + dx, y + dy);
                            let hit = self
                                .world
                                .instance_collision(id, [nx, ny], -3, solid_only)
                                .is_some();
                            if hit {
                                break;
                            }
                            x = nx;
                            y = ny;
                        }
                        if let Some(inst) = self.world.instances.get_mut(&id) {
                            inst.x = x;
                            inst.y = y;
                        }
                    }
                }
                Undefined
            }
            "move_outside_solid" | "move_outside_all" => {
                let solid_only = name == "move_outside_solid";
                let dir = num(0);
                let maxdist = if num(1) < 0.0 { 1000.0 } else { num(1) };
                if let Some(id) = id {
                    let (sin, cos) = dir.to_radians().sin_cos();
                    let (dx, dy) = (cos, -sin);
                    if let Some((mut x, mut y)) = self.world.instances.get(&id).map(|i| (i.x, i.y))
                    {
                        let steps = maxdist.ceil().clamp(0.0, 4096.0) as i32;
                        for _ in 0..steps {
                            let hit = self
                                .world
                                .instance_collision(id, [x, y], -3, solid_only)
                                .is_some();
                            if !hit {
                                break;
                            }
                            x += dx;
                            y += dy;
                        }
                        if let Some(inst) = self.world.instances.get_mut(&id) {
                            inst.x = x;
                            inst.y = y;
                        }
                    }
                }
                Undefined
            }
            "move_bounce_solid" | "move_bounce_all" => {
                let solid_only = name == "move_bounce_solid";
                if let Some(id) = id {
                    if let Some((x, y, h, v)) = self
                        .world
                        .instances
                        .get(&id)
                        .map(|i| (i.x, i.y, i.hspeed, i.vspeed))
                    {
                        let hit_h = self
                            .world
                            .instance_collision(id, [x + h, y], -3, solid_only)
                            .is_some();
                        let hit_v = self
                            .world
                            .instance_collision(id, [x, y + v], -3, solid_only)
                            .is_some();
                        if hit_h {
                            self.world
                                .set_instance_field(id, InstField::HSpeed, Real(-h))?;
                        }
                        if hit_v {
                            self.world
                                .set_instance_field(id, InstField::VSpeed, Real(-v))?;
                        }
                    }
                }
                Undefined
            }
            "mp_linear_step" | "mp_linear_step_object" => {
                let (gx, gy, step_size) = (num(0), num(1), num(2));
                let (selector, solid_only) = if name == "mp_linear_step_object" {
                    (integer(3), false)
                } else {
                    (-3, !yes(3))
                };
                let mut reached = false;
                if let Some(id) = id {
                    if let Some((x, y)) = self.world.instances.get(&id).map(|i| (i.x, i.y)) {
                        let dx = gx - x;
                        let dy = gy - y;
                        let dist = dx.hypot(dy);
                        if dist <= step_size {
                            let blocked = self
                                .world
                                .instance_collision(id, [gx, gy], selector, solid_only)
                                .is_some();
                            if !blocked {
                                if let Some(inst) = self.world.instances.get_mut(&id) {
                                    inst.x = gx;
                                    inst.y = gy;
                                }
                                reached = true;
                            }
                        } else if dist > 0.0 {
                            let nx = x + dx * (step_size / dist);
                            let ny = y + dy * (step_size / dist);
                            let blocked = self
                                .world
                                .instance_collision(id, [nx, ny], selector, solid_only)
                                .is_some();
                            if !blocked {
                                if let Some(inst) = self.world.instances.get_mut(&id) {
                                    inst.x = nx;
                                    inst.y = ny;
                                }
                            }
                        }
                    }
                }
                Bool(reached)
            }
            "event_perform_object" => {
                if let Some(id) = id {
                    let other = match context.other {
                        Receiver::Instance(other) => other,
                        _ => id,
                    };
                    let ctx = Context {
                        this: Receiver::Instance(id),
                        other: Receiver::Instance(other),
                        event: None,
                    };
                    self.dispatch_from(
                        ctx,
                        integer(0),
                        integer(1) as u32,
                        integer(2) as u32,
                        depth,
                    )?;
                }
                Undefined
            }

            // === Extended Strings, Arrays, Data Structures, Structs, Files, Audio, Misc ===
            "string_digits" => Text(Arc::from(
                text(0)
                    .chars()
                    .filter(char::is_ascii_digit)
                    .collect::<String>(),
            )),
            "string_letters" => Text(Arc::from(
                text(0)
                    .chars()
                    .filter(char::is_ascii_alphabetic)
                    .collect::<String>(),
            )),
            "string_lettersdigits" => Text(Arc::from(
                text(0)
                    .chars()
                    .filter(char::is_ascii_alphanumeric)
                    .collect::<String>(),
            )),
            "string_count" => {
                let needle = text(0);
                let hay = text(1);
                Int(if needle.is_empty() {
                    0
                } else {
                    hay.matches(&needle).count() as i32
                })
            }
            "string_pos_ext" | "string_last_pos_ext" => {
                let needle = text(0);
                let hay = text(1);
                let start = integer(2).max(1) as usize - 1;
                let byte = hay
                    .char_indices()
                    .nth(start)
                    .map(|p| p.0)
                    .unwrap_or(hay.len());
                let found = if name == "string_pos_ext" {
                    hay[byte..].find(&needle).map(|i| byte + i)
                } else {
                    hay[..byte].rfind(&needle)
                };
                Int(found
                    .map(|i| hay[..i].chars().count() as i32 + 1)
                    .unwrap_or(0))
            }
            "string_byte_at" => Int(text(0)
                .as_bytes()
                .get(integer(1).saturating_sub(1) as usize)
                .copied()
                .unwrap_or(0) as i32),
            "string_ext" => Text(Arc::from(format_string(&text(0), &get(1))?)),
            "string_join" => {
                let sep = text(0);
                let parts: Vec<String> = args.iter().skip(1).map(Value::to_string).collect();
                Text(Arc::from(parts.join(&sep)))
            }
            "string_join_ext" => {
                let sep = text(0);
                if let Array(items) = get(1) {
                    let parts: Vec<String> = items.borrow().iter().map(Value::to_string).collect();
                    Text(Arc::from(parts.join(&sep)))
                } else {
                    Text(Arc::from(""))
                }
            }
            "string_trim_start" => Text(Arc::from(text(0).trim_start())),
            "string_trim_end" => Text(Arc::from(text(0).trim_end())),
            "string_split_ext" => {
                let source = text(0);
                let delims: Vec<String> = match get(1) {
                    Array(items) => items.borrow().iter().map(Value::to_string).collect(),
                    other => vec![other.to_string()],
                };
                let remove_empty = yes(2);
                let max_splits = if args.len() > 3 {
                    integer(3).max(0) as usize
                } else {
                    usize::MAX
                };
                let mut parts: Vec<String> = Vec::new();
                let mut cur = String::new();
                let mut i = 0;
                let bytes = source.as_bytes();
                while i < bytes.len() {
                    let rest = &source[i..];
                    if parts.len() < max_splits {
                        if let Some(d) = delims
                            .iter()
                            .find(|d| !d.is_empty() && rest.starts_with(d.as_str()))
                        {
                            if !remove_empty || !cur.is_empty() {
                                parts.push(std::mem::take(&mut cur));
                            }
                            i += d.len();
                            continue;
                        }
                    }
                    if let Some(ch) = rest.chars().next() {
                        cur.push(ch);
                        i += ch.len_utf8();
                    } else {
                        break;
                    }
                }
                if !remove_empty || !cur.is_empty() {
                    parts.push(cur);
                }
                Value::array(parts.into_iter().map(|p| Text(Arc::from(p))).collect())
            }
            "string_foreach" => {
                let source = text(0);
                let func = get(1);
                let chars: Vec<char> = source.chars().collect();
                let start = if args.len() > 2 {
                    integer(2).max(1) as usize - 1
                } else {
                    0
                };
                let count = if args.len() > 3 {
                    integer(3).max(0) as usize
                } else {
                    chars.len().saturating_sub(start)
                };
                for (offset, ch) in chars.into_iter().skip(start).take(count).enumerate() {
                    self.call_value(
                        func.clone(),
                        context.this.value(),
                        context,
                        vec![
                            Text(Arc::from(ch.to_string())),
                            Int((start + offset + 1) as i32),
                        ],
                        depth + 1,
                    )?;
                }
                Undefined
            }
            "string_concat_ext" => {
                if let Array(items) = get(0) {
                    let borrowed = items.borrow();
                    let offset = if args.len() > 1 {
                        integer(1).max(0) as usize
                    } else {
                        0
                    };
                    let length = if args.len() > 2 {
                        integer(2).max(0) as usize
                    } else {
                        borrowed.len().saturating_sub(offset)
                    };
                    let out: String = borrowed
                        .iter()
                        .skip(offset)
                        .take(length)
                        .map(Value::to_string)
                        .collect();
                    Text(Arc::from(out))
                } else {
                    Text(Arc::from(""))
                }
            }
            "string_set_byte_at" => {
                let mut bytes = text(0).into_bytes();
                let idx = integer(1).saturating_sub(1) as usize;
                let byte = integer(2) as u8;
                if idx < bytes.len() {
                    bytes[idx] = byte;
                }
                Text(Arc::from(String::from_utf8_lossy(&bytes).into_owned()))
            }
            "ansi_char" => Text(Arc::from(char::from(integer(0) as u8).to_string())),
            "array_equals" => match (get(0), get(1)) {
                (Array(a), Array(b)) => {
                    let (a, b) = (a.borrow(), b.borrow());
                    Bool(
                        a.len() == b.len()
                            && a.iter()
                                .zip(b.iter())
                                .all(|(x, y)| x.equal(y, self.epsilon)),
                    )
                }
                _ => Bool(false),
            },
            _ => return Ok(None),
        };
        Ok(Some(ret))
    }
}
