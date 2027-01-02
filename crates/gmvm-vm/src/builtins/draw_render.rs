use super::helpers::*;
use super::*;

impl Vm {
    pub(super) fn call_draw_render(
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
            "draw_set_font" => {
                self.world.text_style.font = integer(0);
                Undefined
            }
            "draw_get_font" => Int(self.world.text_style.font),
            "draw_set_halign" => {
                self.world.text_style.horizontal = integer(0);
                Undefined
            }
            "draw_get_halign" => Int(self.world.text_style.horizontal),
            "draw_set_valign" => {
                self.world.text_style.vertical = integer(0);
                Undefined
            }
            "draw_get_valign" => Int(self.world.text_style.vertical),
            "draw_text_transformed"
            | "draw_text_ext_transformed"
            | "draw_text_color"
            | "draw_text_colour"
            | "draw_text_transformed_color"
            | "draw_text_transformed_colour"
            | "draw_text_ext_color"
            | "draw_text_ext_colour"
            | "draw_text_ext_transformed_color"
            | "draw_text_ext_transformed_colour" => {
                let mut text = text(2);
                if self.program.info.version[0] < 2 {
                    text = text.replace('#', "\n");
                }
                let (layout, mut i) = if name.contains("_ext") {
                    ([num(3), num(4)], 5)
                } else {
                    ([-1.0, -1.0], 3)
                };
                let mut draw = default_sprite_draw([num(0), num(1)]);
                if name.contains("transformed") {
                    draw.scale = [num(i), num(i + 1)];
                    draw.angle = num(i + 2);
                    i += 3;
                }
                if name.ends_with("color") || name.ends_with("colour") {
                    draw.gradient = Some(Gradient {
                        colors: std::array::from_fn(|c| Color(integer(i + c) as u32)),
                        rect: [0.0; 4],
                    });
                    draw.alpha = num(i + 4);
                }
                self.world.paint_text_at(&text, layout, draw)?;
                Undefined
            }
            "draw_text" | "draw_text_ext" | "string_width" | "string_height"
            | "string_width_ext" | "string_height_ext" => {
                let draw = name.starts_with("draw_");
                let index = if draw { 2 } else { 0 };
                let mut text = text(index);
                if self.program.info.version[0] < 2 {
                    text = text.replace('#', "\n");
                }
                let layout = if name.ends_with("_ext") {
                    [num(index + 1), num(index + 2)]
                } else {
                    [-1.0, -1.0]
                };
                if draw {
                    self.world.paint_text(&text, [num(0), num(1)], layout)?;
                    Undefined
                } else {
                    let size = self.world.assets.graphics.text_size(
                        &text,
                        self.world.text_style.font,
                        layout[0],
                        layout[1],
                    );
                    Real(size[usize::from(name.contains("height"))])
                }
            }
            "draw_self" => {
                if let Some(id) = id {
                    self.world.paint_instance(id)?;
                }
                Undefined
            }
            "draw_sprite_part" | "draw_sprite_part_ext" | "draw_sprite_general" => {
                let mut draw = default_sprite_draw([num(6), num(7)]);
                draw.id = integer(0);
                draw.frame = if num(1) < 0.0 {
                    id.and_then(|id| self.world.instances.get(&id))
                        .map(|inst| inst.image_index)
                        .unwrap_or(0.0)
                } else {
                    num(1)
                };
                let rect = [num(2), num(3), num(4), num(5)];
                match name {
                    "draw_sprite_general" => {
                        draw.scale = [num(8), num(9)];
                        draw.angle = num(10);
                        draw.gradient = Some(Gradient {
                            colors: std::array::from_fn(|i| Color(integer(11 + i) as u32)),
                            rect: [0.0, 0.0, rect[2], rect[3]],
                        });
                        draw.alpha = num(15);
                    }
                    "draw_sprite_part_ext" => {
                        draw.scale = [num(8), num(9)];
                        draw.blend = Color(integer(10) as u32);
                        draw.alpha = num(11);
                    }
                    _ => draw.alpha = self.world.alpha,
                }
                self.world.paint_part(rect, draw)?;
                Undefined
            }
            "draw_sprite"
            | "draw_sprite_ext"
            | "draw_sprite_stretched"
            | "draw_sprite_stretched_ext" => {
                let mut draw = default_sprite_draw([num(2), num(3)]);
                draw.id = integer(0);
                draw.frame = if num(1) < 0.0 {
                    id.and_then(|id| self.world.instances.get(&id))
                        .map(|inst| inst.image_index)
                        .unwrap_or(0.0)
                } else {
                    num(1)
                };
                draw.alpha = self.world.alpha;
                if name.starts_with("draw_sprite_stretched") {
                    if name.ends_with("_ext") {
                        draw.blend = Color(integer(6) as u32);
                        draw.alpha = num(7);
                    }
                    self.world.paint_stretched(draw, [num(4), num(5)])?;
                } else {
                    if name == "draw_sprite_ext" {
                        draw.scale = [num(4), num(5)];
                        draw.angle = num(6);
                        draw.blend = Color(integer(7) as u32);
                        draw.alpha = num(8);
                    }
                    self.world.paint_sprite(draw)?;
                }
                Undefined
            }
            "draw_sprite_tiled"
            | "draw_sprite_tiled_ext"
            | "draw_background_tiled"
            | "draw_background_tiled_ext" => {
                let background = name.starts_with("draw_background");
                let x = if background { 1 } else { 2 };
                let mut draw = default_sprite_draw([num(x), num(x + 1)]);
                draw.id = integer(0);
                if !background {
                    draw.frame = if num(1) < 0.0 {
                        id.and_then(|id| self.world.instances.get(&id))
                            .map(|inst| inst.image_index)
                            .unwrap_or(0.0)
                    } else {
                        num(1)
                    };
                }
                if name.ends_with("_ext") {
                    draw.scale = [num(x + 2), num(x + 3)];
                    draw.blend = Color(integer(x + 4) as u32);
                    draw.alpha = num(x + 5);
                } else {
                    draw.alpha = self.world.alpha;
                }
                self.world.paint_tiled(draw, background)?;
                Undefined
            }
            "merge_color" | "merge_colour" => {
                let (a, b) = (integer(0), integer(1));
                let amount = num(2).clamp(0.0, 1.0);
                let color = [0, 8, 16]
                    .into_iter()
                    .map(|shift| {
                        let from = f64::from((a >> shift) & 255);
                        let to = f64::from((b >> shift) & 255);
                        ((from + (to - from) * amount).round() as i32) << shift
                    })
                    .fold(0, |a, b| a | b);
                Int(color)
            }
            "make_color_rgb" | "make_colour_rgb" => Int(integer(0).clamp(0, 255)
                | integer(1).clamp(0, 255) << 8
                | integer(2).clamp(0, 255) << 16),
            "color_get_red" | "colour_get_red" => Int(integer(0) & 255),
            "color_get_green" | "colour_get_green" => Int((integer(0) >> 8) & 255),
            "color_get_blue" | "colour_get_blue" => Int((integer(0) >> 16) & 255),
            "display_set_gui_size" => {
                self.world.gui_size = Some([integer(0), integer(1)]);
                self.world.gui_transform = [1.0, 1.0, 0.0, 0.0];
                Undefined
            }
            "display_set_gui_maximise" | "display_set_gui_maximize" => {
                let scale = |i| {
                    args.get(i)
                        .map(Value::real)
                        .filter(|n| n.is_finite() && *n > 0.0)
                        .unwrap_or(1.0)
                };
                self.world.gui_size = Some([-1, -1]);
                self.world.gui_transform = [scale(0), scale(1), num(2), num(3)];
                Undefined
            }
            "display_get_gui_width" | "display_get_gui_height" => {
                let size = self.world.gui_dimensions(self.window_size());
                Real(size[usize::from(name.ends_with("height"))])
            }
            "camera_create" | "camera_create_view" => {
                let camera = if name == "camera_create_view" {
                    Camera {
                        x: num(0),
                        y: num(1),
                        width: num(2),
                        height: num(3),
                        angle: num(4),
                        target: args.get(5).map(Value::id).unwrap_or(-1),
                        speed: [6, 7].map(|i| args.get(i).map(Value::real).unwrap_or(-1.0)),
                        border: [8, 9].map(|i| args.get(i).map(Value::real).unwrap_or(32.0)),
                        ..Camera::default()
                    }
                } else {
                    Camera::default()
                };
                Int(self.world.render.create_camera(camera)?)
            }
            "camera_destroy" => {
                self.world.render.cameras.remove(&integer(0));
                Undefined
            }
            "camera_get_view_x"
            | "camera_get_view_y"
            | "camera_get_view_width"
            | "camera_get_view_height"
            | "camera_get_view_angle"
            | "camera_get_view_border_x"
            | "camera_get_view_border_y"
            | "camera_get_view_speed_x"
            | "camera_get_view_speed_y"
            | "camera_get_view_target" => {
                let camera = self.world.render.camera(integer(0))?;
                match name {
                    "camera_get_view_x" => Real(camera.x),
                    "camera_get_view_y" => Real(camera.y),
                    "camera_get_view_width" => Real(camera.width),
                    "camera_get_view_height" => Real(camera.height),
                    "camera_get_view_angle" => Real(camera.angle),
                    "camera_get_view_border_x" => Real(camera.border[0]),
                    "camera_get_view_border_y" => Real(camera.border[1]),
                    "camera_get_view_speed_x" => Real(camera.speed[0]),
                    "camera_get_view_speed_y" => Real(camera.speed[1]),
                    _ => Int(camera.target),
                }
            }
            "camera_set_view_pos"
            | "camera_set_view_size"
            | "camera_set_view_angle"
            | "camera_set_view_border"
            | "camera_set_view_speed"
            | "camera_set_view_target" => {
                let cam_id = integer(0);
                let camera = self.world.render.camera_mut(cam_id)?;
                match name {
                    "camera_set_view_pos" => {
                        camera.x = num(1);
                        camera.y = num(2);
                        self.world.sync_camera_to_views(cam_id);
                    }
                    "camera_set_view_size" => {
                        camera.width = num(1);
                        camera.height = num(2);
                        self.world.sync_camera_to_views(cam_id);
                    }
                    "camera_set_view_angle" => camera.angle = num(1),
                    "camera_set_view_border" => camera.border = [num(1), num(2)],
                    "camera_set_view_speed" => camera.speed = [num(1), num(2)],
                    _ => camera.target = integer(1),
                }
                Undefined
            }
            "camera_set_view_mat" | "camera_set_proj_mat" => {
                let camera = self.world.render.camera_mut(integer(0))?;
                let matrix = array_matrix(&get(1))?;
                if name == "camera_set_view_mat" {
                    camera.view_matrix = Some(matrix);
                } else {
                    camera.projection_matrix = Some(matrix);
                }
                Undefined
            }
            "camera_get_view_mat" | "camera_get_proj_mat" => {
                let camera = self.world.render.camera(integer(0))?;
                let matrix = if name == "camera_get_view_mat" {
                    camera.view_matrix
                } else {
                    camera.projection_matrix
                };
                Value::array(matrix.unwrap_or(IDENTITY).into_iter().map(Real).collect())
            }
            "matrix_build_identity" => Value::array(IDENTITY.into_iter().map(Real).collect()),
            "matrix_multiply" => {
                let left = array_matrix(&get(0))?;
                let right = array_matrix(&get(1))?;
                Value::array(
                    (0..16)
                        .map(|i| {
                            Real(
                                (0..4)
                                    .map(|j| left[(i / 4) * 4 + j] * right[j * 4 + i % 4])
                                    .sum(),
                            )
                        })
                        .collect(),
                )
            }
            "view_get_camera" => Int(self.world.view_camera(integer(0) as usize)),
            "view_set_camera" => {
                self.world
                    .set_view_camera(integer(0) as usize, integer(1))?;
                Undefined
            }
            "vertex_create_buffer" | "vertex_create_buffer_ext" => {
                Int(self.world.render.vertex_create()?)
            }
            "vertex_delete_buffer" => {
                self.world.render.buffers.remove(&integer(0));
                Undefined
            }
            "vertex_format_begin" => {
                self.world.render.current_format = Some(Vec::new());
                Undefined
            }
            "vertex_format_add_position"
            | "vertex_format_add_position_3d"
            | "vertex_format_add_normal"
            | "vertex_format_add_colour"
            | "vertex_format_add_color"
            | "vertex_format_add_textcoord"
            | "vertex_format_add_texcoord"
            | "vertex_format_add_custom" => {
                let entry = match name {
                    "vertex_format_add_position" => (1, 1),
                    "vertex_format_add_position_3d" => (2, 1),
                    "vertex_format_add_normal" => (2, 3),
                    "vertex_format_add_textcoord" | "vertex_format_add_texcoord" => (1, 5),
                    "vertex_format_add_custom" => (integer(0), integer(1)),
                    _ => (4, 2),
                };
                self.world
                    .render
                    .current_format
                    .as_mut()
                    .ok_or_else(|| Error::new("vertex format was not started"))?
                    .push(entry);
                Undefined
            }
            "vertex_format_end" => Int(self.world.render.vertex_format_finish()?),
            "vertex_format_delete" => {
                self.world.render.vertex_formats.remove(&integer(0));
                Undefined
            }
            "surface_create" => Int(self.world.render.create_surface(integer(0), integer(1))?),
            "surface_exists" => Bool(
                (integer(0) == 0 && self.world.render.application_surface_enabled)
                    || self.world.render.surface(integer(0)).is_some(),
            ),
            "surface_free" => {
                self.world.render.free_surface(integer(0));
                Undefined
            }
            "surface_resize" => {
                let (w, h) = (integer(1), integer(2));
                if integer(0) == 0 {
                    self.world.render.application_size = Some((w.max(1) as u32, h.max(1) as u32));
                } else if self.world.render.surface(integer(0)).is_some() {
                    self.world.render.resize_surface(integer(0), w, h)?;
                }
                Undefined
            }
            "surface_set_target" => Bool(self.world.render.set_target(integer(0))),
            "surface_reset_target" => Bool(self.world.render.reset_target()),
            "surface_get_target" => Int(self.world.render.target_id()),
            "surface_get_width" | "surface_get_height" => {
                let size = if integer(0) == 0 {
                    self.world
                        .canvas
                        .as_ref()
                        .map(|canvas| canvas.dimensions())
                        .or(self.world.render.application_size)
                        .unwrap_or(self.window_size())
                } else {
                    self.world
                        .render
                        .surface(integer(0))
                        .map(|canvas| canvas.dimensions())
                        .unwrap_or((0, 0))
                };
                Int(if name.ends_with("width") {
                    size.0 as i32
                } else {
                    size.1 as i32
                })
            }
            "surface_getpixel" | "surface_getpixel_ext" => {
                let [r, g, b, a] = self
                    .world
                    .surface(integer(0))
                    .map(|surface| surface.pixel(integer(1), integer(2)))
                    .unwrap_or_default();
                Int(i32::from_le_bytes([
                    r,
                    g,
                    b,
                    if name.ends_with("_ext") { a } else { 0 },
                ]))
            }
            "draw_surface"
            | "draw_surface_ext"
            | "draw_surface_stretched"
            | "draw_surface_stretched_ext"
            | "draw_surface_part"
            | "draw_surface_part_ext" => {
                let id = integer(0);
                let mut style = default_sprite_draw([num(1), num(2)]);
                style.alpha = self.world.alpha;
                let mut part = None;
                match name {
                    "draw_surface_ext" => {
                        style.scale = [num(3), num(4)];
                        style.angle = num(5);
                        style.blend = Color(integer(6) as u32);
                        style.alpha = num(7);
                    }
                    "draw_surface_stretched" | "draw_surface_stretched_ext" => {
                        if let Some(surface) = self.world.surface(id) {
                            let (w, h) = surface.dimensions();
                            style.scale = [num(3) / f64::from(w), num(4) / f64::from(h)];
                        }
                        if name.ends_with("_ext") {
                            style.blend = Color(integer(5) as u32);
                            style.alpha = num(6);
                        }
                    }
                    "draw_surface_part" | "draw_surface_part_ext" => {
                        part = Some([num(1), num(2), num(3), num(4)]);
                        style.position = [num(5), num(6)];
                        if name.ends_with("_ext") {
                            style.scale = [num(7), num(8)];
                            style.blend = Color(integer(9) as u32);
                            style.alpha = num(10);
                        }
                    }
                    _ => {}
                }
                self.world.surface_draw(id, style, part)?;
                Undefined
            }
            "layer_force_draw_depth" => {
                self.world.render.forced_depth = yes(0).then(|| integer(1));
                Undefined
            }
            "layer_is_draw_depth_forced" => Bool(self.world.render.forced_depth.is_some()),
            "layer_get_forced_depth" => Int(self.world.render.forced_depth.unwrap_or(0)),
            "layer_create" => {
                let id = self
                    .world
                    .layers
                    .iter()
                    .map(|layer| layer.id)
                    .max()
                    .unwrap_or(0)
                    .max(0)
                    .checked_add(1)
                    .ok_or_else(|| Error::new("layer id limit exceeded"))?;
                let title = args
                    .get(1)
                    .map(Value::to_string)
                    .unwrap_or_else(|| format!("layer{id}"));
                self.world
                    .layers
                    .push(Layer::empty(id, Arc::from(title), integer(0)));
                Int(id)
            }
            "layer_get_all" => Value::array(
                self.world
                    .layers
                    .iter()
                    .map(|layer| Int(layer.id))
                    .collect(),
            ),
            "layer_get_id_at_depth" => {
                let target_depth = integer(0);
                let mut ids: Vec<Value> = self
                    .world
                    .layers
                    .iter()
                    .filter(|layer| layer.depth == target_depth)
                    .map(|layer| Int(layer.id))
                    .collect();
                if ids.is_empty() {
                    ids.push(Int(-1));
                }
                Value::array(ids)
            }
            "layer_get_id"
            | "layer_exists"
            | "layer_get_name"
            | "layer_get_depth"
            | "layer_depth"
            | "layer_get_visible"
            | "layer_set_visible"
            | "layer_get_x"
            | "layer_get_y"
            | "layer_x"
            | "layer_y"
            | "layer_get_hspeed"
            | "layer_get_vspeed"
            | "layer_hspeed"
            | "layer_vspeed"
            | "layer_tilemap_get_id"
            | "layer_background_get_id"
            | "layer_background_visible"
            | "layer_background_get_visible"
            | "layer_get_all_elements" => {
                let selector = get(0);
                let layer = self.world.layers.iter_mut().find(|layer| match &selector {
                    Text(name) => name.eq_ignore_ascii_case(&layer.name),
                    other => {
                        let target = other.id();
                        target == layer.id
                            || matches!(&layer.data, LayerData::Background(bg) if bg.element_id == target)
                            || matches!(&layer.data, LayerData::TileMap(map) if map.element_id == target)
                    }
                });
                let Some(layer) = layer else {
                    return Ok(Some(match name {
                        "layer_exists" => Bool(false),
                        name if name.ends_with("_id") => Int(-1),
                        "layer_get_all_elements" => Value::array(Vec::new()),
                        _ => Undefined,
                    }));
                };
                match name {
                    "layer_get_id" => Int(layer.id),
                    "layer_exists" => Bool(true),
                    "layer_get_name" => Text(layer.name.clone()),
                    "layer_get_depth" => Int(layer.depth),
                    "layer_depth" => {
                        let new_depth = integer(1);
                        let layer_id = layer.id;
                        layer.depth = new_depth;
                        for instance in self.world.instances.values_mut() {
                            if instance.layer == layer_id {
                                instance.depth = f64::from(new_depth);
                            }
                        }
                        Undefined
                    }
                    "layer_get_visible" => Bool(layer.visible),
                    "layer_set_visible" => {
                        layer.visible = yes(1);
                        Undefined
                    }
                    "layer_get_x" => Real(layer.position[0]),
                    "layer_get_y" => Real(layer.position[1]),
                    "layer_x" => {
                        layer.position[0] = num(1);
                        Undefined
                    }
                    "layer_y" => {
                        layer.position[1] = num(1);
                        Undefined
                    }
                    "layer_get_hspeed" => Real(layer.speed[0]),
                    "layer_get_vspeed" => Real(layer.speed[1]),
                    "layer_hspeed" => {
                        layer.speed[0] = num(1);
                        Undefined
                    }
                    "layer_vspeed" => {
                        layer.speed[1] = num(1);
                        Undefined
                    }
                    "layer_get_all_elements" => {
                        let mut elems: Vec<Value> = match &layer.data {
                            LayerData::Instances(instances) => {
                                instances.iter().copied().map(Int).collect()
                            }
                            LayerData::TileMap(map) => vec![Int(map.element_id)],
                            LayerData::Background(bg) => vec![Int(bg.element_id)],
                            LayerData::Assets { tiles, sprites } => sprites
                                .iter()
                                .map(|s| Int(s.element_id))
                                .chain(tiles.iter().map(|t| Int(t.element_id)))
                                .collect(),
                            LayerData::Empty => Vec::new(),
                        };
                        elems.extend(layer.extra_sprites.iter().map(|s| Int(s.element_id)));
                        elems.extend(layer.extra_tiles.iter().map(|t| Int(t.element_id)));
                        Value::array(elems)
                    }
                    "layer_tilemap_get_id" => Int(match &layer.data {
                        LayerData::TileMap(map) => map.element_id,
                        _ => -1,
                    }),
                    "layer_background_get_id" => Int(match &layer.data {
                        LayerData::Background(bg) => bg.element_id,
                        _ => -1,
                    }),
                    "layer_background_get_visible" => {
                        Bool(matches!(&layer.data, LayerData::Background(bg) if bg.visible))
                    }
                    _ => {
                        if let LayerData::Background(bg) = &mut layer.data {
                            bg.visible = yes(1);
                        }
                        Undefined
                    }
                }
            }
            "tilemap_get"
            | "tilemap_set"
            | "tilemap_get_width"
            | "tilemap_get_height"
            | "tilemap_get_tileset" => {
                let target = integer(0);
                let layer = self.world.layers.iter_mut().find(|layer| {
                    layer.id == target
                        || matches!(&layer.data, LayerData::TileMap(map) if map.element_id == target)
                });
                let Some(LayerData::TileMap(map)) = layer.map(|layer| &mut layer.data) else {
                    return Ok(Some(Int(-1)));
                };
                match name {
                    "tilemap_get_width" => Int(map.width as i32),
                    "tilemap_get_height" => Int(map.height as i32),
                    "tilemap_get_tileset" => Int(map.tileset),
                    "tilemap_get" => Int(map
                        .index(integer(1), integer(2))
                        .map(|offset| map.cells[offset] as i32)
                        .unwrap_or(-1)),
                    _ => {
                        if let Some(offset) = map.index(integer(2), integer(3)) {
                            map.cells[offset] = integer(1) as u32;
                            Bool(true)
                        } else {
                            Bool(false)
                        }
                    }
                }
            }
            "application_surface_draw_enable" => {
                self.world.render.application_surface_draw = yes(0);
                Undefined
            }
            "application_surface_enable" => {
                self.world.render.application_surface_enabled = yes(0);
                Undefined
            }
            "shaders_are_supported" => Bool(true),
            "shader_is_compiled" => {
                let shader_id = integer(0);
                let supported = shader_id >= 0
                    && (self
                        .world
                        .assets
                        .shader_names
                        .get(shader_id as usize)
                        .is_some_and(|name| crate::shaders::is_shader_supported(name))
                        || self.world.can_compile_gpu_shader(shader_id));
                Bool(supported)
            }
            "texturegroup_get_textures" => Value::array(
                self.world
                    .assets
                    .graphics
                    .texture_groups
                    .get(text(0).as_str())
                    .into_iter()
                    .flatten()
                    .copied()
                    .map(Int)
                    .collect(),
            ),
            "texturegroup_get_names" => Value::array(
                self.world
                    .assets
                    .graphics
                    .texture_groups
                    .keys()
                    .cloned()
                    .map(Text)
                    .collect(),
            ),
            "texture_prefetch" => Bool(self.world.assets.graphics.prefetch_texture(integer(0))?),
            "texture_is_ready" => Bool(self.world.assets.graphics.texture_ready(integer(0))),
            "texture_flush" => {
                self.world.assets.graphics.flush_texture(integer(0));
                Undefined
            }
            "shader_current" => Int(self.world.render.current_shader),
            "shader_get_uniform" | "shader_get_sampler_index" => Int(self
                .world
                .render
                .get_or_create_uniform(integer(0), &text(1))),
            "shader_reset" => {
                self.world.render.current_shader = -1;
                Undefined
            }
            "gpu_set_texfilter" | "texture_set_interpolation" => {
                self.world.render.raster.linear = yes(0);
                Undefined
            }
            "gpu_get_texfilter" => Bool(self.world.render.raster.linear),
            "gpu_set_blendenable" => {
                self.world.render.raster.blend = yes(0);
                Undefined
            }
            "gpu_get_blendenable" => Bool(self.world.render.raster.blend),
            "gpu_set_blendmode" | "draw_set_blend_mode" => {
                self.world.render.raster.set_blend_mode(integer(0));
                Undefined
            }
            "gpu_get_blendmode" => Int(self.world.render.raster.blend_mode()),
            "gpu_set_blendmode_ext"
            | "gpu_set_blendmode_ext_sepalpha"
            | "draw_set_blend_mode_ext" => {
                let factors = raster_arguments::<4>(&args).map(|v| v.id().clamp(1, 11) as u8);
                self.world.render.raster.factors = if name.ends_with("sepalpha") {
                    factors
                } else {
                    [factors[0], factors[1], factors[0], factors[1]]
                };
                Undefined
            }
            "gpu_get_blendmode_ext" | "gpu_get_blendmode_ext_sepalpha" => {
                let count = if name.ends_with("sepalpha") { 4 } else { 2 };
                Value::array(
                    self.world
                        .render
                        .raster
                        .factors
                        .into_iter()
                        .take(count)
                        .map(|v| Int(i32::from(v)))
                        .collect(),
                )
            }
            "gpu_set_blendequation" | "gpu_set_blendequation_sepalpha" => {
                let values = raster_arguments::<2>(&args).map(|v| v.id().clamp(1, 5) as u8);
                let first = values[0];
                let second = if name.ends_with("sepalpha") {
                    values[1]
                } else {
                    first
                };
                self.world.render.raster.equations = [first, second];
                Undefined
            }
            "gpu_get_blendequation" => Int(i32::from(self.world.render.raster.equations[0])),
            "gpu_get_blendequation_sepalpha" => Value::array(
                self.world
                    .render
                    .raster
                    .equations
                    .into_iter()
                    .map(|v| Int(i32::from(v)))
                    .collect(),
            ),
            "gpu_set_colorwriteenable" | "gpu_set_colourwriteenable" => {
                self.world.render.raster.color_mask =
                    raster_arguments::<4>(&args).map(|v| v.truth());
                Undefined
            }
            "gpu_get_colorwriteenable" | "gpu_get_colourwriteenable" => Value::array(
                self.world
                    .render
                    .raster
                    .color_mask
                    .into_iter()
                    .map(Bool)
                    .collect(),
            ),
            "gpu_set_alphatestenable" => {
                self.world.render.raster.alpha_test = yes(0);
                Undefined
            }
            "gpu_get_alphatestenable" => Bool(self.world.render.raster.alpha_test),
            "gpu_set_alphatestref" => {
                self.world.render.raster.alpha_ref = integer(0).clamp(0, 255) as u8;
                Undefined
            }
            "gpu_get_alphatestref" => Int(i32::from(self.world.render.raster.alpha_ref)),
            "gpu_set_fog" | "d3d_set_fog" => {
                let [enabled, color, start, end] = raster_arguments::<4>(&args);
                self.world.render.fog = Some(Fog {
                    enabled: enabled.truth(),
                    color: Color(color.id() as u32),
                    start: start.real(),
                    end: end.real(),
                });
                Undefined
            }
            "gpu_get_fog" => {
                let values = self
                    .world
                    .render
                    .fog
                    .map(|fog| {
                        vec![
                            Bool(fog.enabled),
                            Int(fog.color.0 as i32),
                            Real(fog.start),
                            Real(fog.end),
                        ]
                    })
                    .unwrap_or_else(|| vec![Bool(false), Int(0), Real(0.0), Real(0.0)]);
                Value::array(values)
            }
            "window_set_size" => {
                self.world.render.window_size = Some((
                    integer(0).clamp(1, 8192) as u32,
                    integer(1).clamp(1, 8192) as u32,
                ));
                Undefined
            }
            "window_set_caption" => {
                self.world.render.window_caption = Some(text(0));
                Undefined
            }
            "window_get_caption" => Text(Arc::from(self.window_caption())),
            "window_set_fullscreen" => {
                self.world.render.fullscreen = yes(0);
                Undefined
            }
            "window_get_fullscreen" => Bool(self.fullscreen()),
            "window_enable_borderless_fullscreen" => {
                self.world.render.borderless_fullscreen = yes(0);
                Undefined
            }
            "display_get_width" => Int(self.display_size().0 as i32),
            "display_get_height" => Int(self.display_size().1 as i32),
            "window_get_width" => Int(self.window_size().0 as i32),
            "window_get_height" => Int(self.window_size().1 as i32),
            // === Layer & Layer Element Built-ins ===
            "layer_get_element_type" => {
                let elem = integer(0);
                let mut kind = 0; // layerelementtype_undefined
                for layer in &self.world.layers {
                    if layer.find_sprite(elem).is_some() {
                        kind = 4; // layerelementtype_sprite
                        break;
                    }
                    if layer.find_tile(elem).is_some() {
                        kind = 7; // layerelementtype_tile
                        break;
                    }
                    match &layer.data {
                        LayerData::Background(bg) if bg.element_id == elem || layer.id == elem => {
                            kind = 1; // layerelementtype_background
                            break;
                        }
                        LayerData::Instances(instances) if instances.contains(&elem) => {
                            kind = 2; // layerelementtype_instance
                            break;
                        }
                        LayerData::TileMap(map) if map.element_id == elem || layer.id == elem => {
                            kind = 5; // layerelementtype_tilemap
                            break;
                        }
                        _ => {}
                    }
                }
                if kind == 0 && self.world.instances.contains_key(&elem) {
                    kind = 2;
                }
                Int(kind)
            }
            "layer_get_element_layer" => {
                let elem = integer(0);
                let found = self
                    .world
                    .layers
                    .iter()
                    .find(|layer| {
                        layer.find_sprite(elem).is_some()
                            || layer.find_tile(elem).is_some()
                            || match &layer.data {
                                LayerData::Background(bg) => {
                                    bg.element_id == elem || layer.id == elem
                                }
                                LayerData::Instances(instances) => instances.contains(&elem),
                                LayerData::TileMap(map) => {
                                    map.element_id == elem || layer.id == elem
                                }
                                LayerData::Assets { .. } | LayerData::Empty => false,
                            }
                    })
                    .map(|layer| layer.id)
                    .unwrap_or(-1);
                Int(found)
            }
            "layer_instance_get_instance" => {
                let elem = integer(0);
                if self.world.instances.contains_key(&elem) {
                    Int(elem)
                } else {
                    Int(-4)
                }
            }
            "layer_destroy" => {
                let selector = get(0);
                let mut doomed_layers: Vec<i32> = Vec::new();
                let mut target_ids: Vec<i32> = Vec::new();
                for layer in &self.world.layers {
                    let matches = match &selector {
                        Text(name) => name.eq_ignore_ascii_case(&layer.name),
                        other => other.id() == layer.id,
                    };
                    if matches {
                        doomed_layers.push(layer.id);
                        if let LayerData::Instances(instances) = &layer.data {
                            for &inst_id in instances {
                                if !target_ids.contains(&inst_id) {
                                    target_ids.push(inst_id);
                                }
                            }
                        }
                    }
                }
                if !doomed_layers.is_empty() {
                    for &inst_id in &self.world.order {
                        if let Some(inst) = self.world.instances.get(&inst_id) {
                            if doomed_layers.contains(&inst.layer) && !target_ids.contains(&inst_id)
                            {
                                target_ids.push(inst_id);
                            }
                        }
                    }
                    for inst_id in target_ids {
                        self.destroy_instance(inst_id, true, depth)?;
                    }
                    self.world
                        .layers
                        .retain(|layer| !doomed_layers.contains(&layer.id));
                }
                Undefined
            }
            "layer_destroy_instances" => {
                let selector = get(0);
                let mut target_layer_id = None;
                let mut target_ids: Vec<i32> = Vec::new();
                for layer in &mut self.world.layers {
                    let matches = match &selector {
                        Text(name) => name.eq_ignore_ascii_case(&layer.name),
                        other => other.id() == layer.id,
                    };
                    if matches {
                        target_layer_id = Some(layer.id);
                        if let LayerData::Instances(instances) = &mut layer.data {
                            target_ids.extend(instances.drain(..));
                        }
                        break;
                    }
                }
                if let Some(layer_id) = target_layer_id {
                    for &inst_id in &self.world.order {
                        if let Some(inst) = self.world.instances.get(&inst_id) {
                            if inst.layer == layer_id && !target_ids.contains(&inst_id) {
                                target_ids.push(inst_id);
                            }
                        }
                    }
                }
                for inst_id in target_ids {
                    self.destroy_instance(inst_id, true, depth)?;
                }
                Undefined
            }
            "layer_add_instance" => {
                let selector = get(0);
                let inst_id = integer(1);
                if let Some(layer) = self.world.layers.iter_mut().find(|layer| match &selector {
                    Text(name) => name.eq_ignore_ascii_case(&layer.name),
                    other => other.id() == layer.id,
                }) {
                    let layer_id = layer.id;
                    let layer_depth = layer.depth;
                    match &mut layer.data {
                        LayerData::Instances(instances) => {
                            if !instances.contains(&inst_id) {
                                instances.push(inst_id);
                            }
                        }
                        LayerData::Empty => {
                            layer.data = LayerData::Instances(vec![inst_id]);
                        }
                        _ => {}
                    }
                    let changed = self
                        .world
                        .instances
                        .get(&inst_id)
                        .is_some_and(|inst| inst.layer != layer_id);
                    let new_order = changed.then(|| self.world.alloc_depth_order());
                    if let Some(inst) = self.world.instances.get_mut(&inst_id) {
                        inst.layer = layer_id;
                        inst.depth = f64::from(layer_depth);
                        if let Some(order) = new_order {
                            inst.depth_order = order;
                        }
                    }
                }
                Undefined
            }
            "layer_has_instance" => {
                let selector = get(0);
                let inst_id = integer(1);
                let has = self
                    .world
                    .layers
                    .iter()
                    .find(|layer| match &selector {
                        Text(name) => name.eq_ignore_ascii_case(&layer.name),
                        other => other.id() == layer.id,
                    })
                    .is_some_and(|layer| {
                        matches!(&layer.data, LayerData::Instances(instances) if instances.contains(&inst_id))
                    });
                Bool(has)
            }
            "layer_element_move" => {
                let elem = integer(0);
                let dst_selector = get(1);
                if let Some(dst_idx) =
                    self.world
                        .layers
                        .iter()
                        .position(|layer| match &dst_selector {
                            Text(name) => name.eq_ignore_ascii_case(&layer.name),
                            other => other.id() == layer.id,
                        })
                {
                    let dst_layer_id = self.world.layers[dst_idx].id;
                    let dst_layer_depth = self.world.layers[dst_idx].depth;
                    if let Some(src_idx) = self
                        .world
                        .layers
                        .iter()
                        .position(|l| l.find_sprite(elem).is_some())
                    {
                        if src_idx != dst_idx {
                            if let Some(sprite) = self.world.layers[src_idx].remove_sprite(elem) {
                                self.world.layers[dst_idx].push_sprite(sprite);
                            }
                        }
                    } else if let Some(src_idx) = self
                        .world
                        .layers
                        .iter()
                        .position(|l| l.find_tile(elem).is_some())
                    {
                        if src_idx != dst_idx {
                            if let Some(tile) = self.world.layers[src_idx].remove_tile(elem) {
                                self.world.layers[dst_idx].push_tile(tile);
                            }
                        }
                    } else if self.world.instances.contains_key(&elem) {
                        for layer in &mut self.world.layers {
                            if let LayerData::Instances(instances) = &mut layer.data {
                                instances.retain(|&id| id != elem);
                            }
                        }
                        match &mut self.world.layers[dst_idx].data {
                            LayerData::Instances(instances) => {
                                if !instances.contains(&elem) {
                                    instances.push(elem);
                                }
                            }
                            LayerData::Empty => {
                                self.world.layers[dst_idx].data = LayerData::Instances(vec![elem]);
                            }
                            _ => {}
                        }
                        let changed = self
                            .world
                            .instances
                            .get(&elem)
                            .is_some_and(|inst| inst.layer != dst_layer_id);
                        let new_order = changed.then(|| self.world.alloc_depth_order());
                        if let Some(inst) = self.world.instances.get_mut(&elem) {
                            inst.layer = dst_layer_id;
                            inst.depth = f64::from(dst_layer_depth);
                            if let Some(order) = new_order {
                                inst.depth_order = order;
                            }
                        }
                    } else if let Some(src_idx) = self.world.layers.iter().position(
                        |l| matches!(&l.data, LayerData::Background(bg) if bg.element_id == elem),
                    ) {
                        if src_idx != dst_idx {
                            let moved = std::mem::replace(
                                &mut self.world.layers[src_idx].data,
                                LayerData::Empty,
                            );
                            if matches!(
                                self.world.layers[dst_idx].data,
                                LayerData::Empty | LayerData::Background(_)
                            ) {
                                self.world.layers[dst_idx].data = moved;
                            } else {
                                self.world.layers[src_idx].data = moved;
                            }
                        }
                    } else if let Some(src_idx) = self.world.layers.iter().position(
                        |l| matches!(&l.data, LayerData::TileMap(map) if map.element_id == elem),
                    ) {
                        if src_idx != dst_idx {
                            let moved = std::mem::replace(
                                &mut self.world.layers[src_idx].data,
                                LayerData::Empty,
                            );
                            if matches!(
                                self.world.layers[dst_idx].data,
                                LayerData::Empty | LayerData::TileMap(_)
                            ) {
                                self.world.layers[dst_idx].data = moved;
                            } else {
                                self.world.layers[src_idx].data = moved;
                            }
                        }
                    }
                }
                Undefined
            }
            "layer_set_target_room" => {
                self.world.target_room = integer(0);
                Undefined
            }
            "layer_get_target_room" => Int(if self.world.target_room >= 0 {
                self.world.target_room
            } else {
                self.world.room
            }),
            "layer_reset_target_room" => {
                self.world.target_room = -1;
                Undefined
            }
            "layer_shader" => {
                let selector = get(0);
                if let Some(layer) = self.world.layers.iter_mut().find(|layer| match &selector {
                    Text(name) => name.eq_ignore_ascii_case(&layer.name),
                    other => other.id() == layer.id,
                }) {
                    layer.shader = integer(1);
                }
                Undefined
            }
            "layer_get_shader" => {
                let selector = get(0);
                Int(self
                    .world
                    .layers
                    .iter()
                    .find(|layer| match &selector {
                        Text(name) => name.eq_ignore_ascii_case(&layer.name),
                        other => other.id() == layer.id,
                    })
                    .map(|layer| layer.shader)
                    .unwrap_or(-1))
            }
            "layer_script_begin" | "layer_script_end" => {
                let selector = get(0);
                let script_val = get(1);
                let script = if matches!(script_val, Undefined)
                    || (script_val.is_number() && script_val.id() < 0)
                {
                    None
                } else {
                    Some(script_val)
                };
                if let Some(layer) = self.world.layers.iter_mut().find(|layer| match &selector {
                    Text(name) => name.eq_ignore_ascii_case(&layer.name),
                    other => other.id() == layer.id,
                }) {
                    if name == "layer_script_begin" {
                        layer.begin_script = script;
                    } else {
                        layer.end_script = script;
                    }
                }
                Undefined
            }
            "layer_get_script_begin" | "layer_get_script_end" => {
                let selector = get(0);
                self.world
                    .layers
                    .iter()
                    .find(|layer| match &selector {
                        Text(name) => name.eq_ignore_ascii_case(&layer.name),
                        other => other.id() == layer.id,
                    })
                    .and_then(|layer| {
                        if name == "layer_get_script_begin" {
                            layer.begin_script.clone()
                        } else {
                            layer.end_script.clone()
                        }
                    })
                    .unwrap_or(Int(-1))
            }

            // === Layer Sprite Elements ===
            "layer_sprite_create" => {
                let selector = get(0);
                let elem_id = self.world.alloc_element_id();
                if let Some(layer) = self.world.layers.iter_mut().find(|layer| match &selector {
                    Text(name) => name.eq_ignore_ascii_case(&layer.name),
                    other => other.id() == layer.id,
                }) {
                    let sprite_elem = LayerSprite {
                        element_id: elem_id,
                        name: Arc::from(format!("sprite_{elem_id}")),
                        sprite: integer(3),
                        position: [num(1), num(2)],
                        scale: [1.0, 1.0],
                        tint: u32::MAX,
                        speed: 1.0,
                        per_step: true,
                        frame: 0.0,
                        angle: 0.0,
                    };
                    layer.push_sprite(sprite_elem);
                    Int(elem_id)
                } else {
                    Int(-1)
                }
            }
            "layer_sprite_get_id" => {
                let selector = get(0);
                let elem_name = text(1);
                let found = self
                    .world
                    .layers
                    .iter()
                    .find(|layer| match &selector {
                        Text(name) => name.eq_ignore_ascii_case(&layer.name),
                        other => other.id() == layer.id,
                    })
                    .and_then(|layer| {
                        if let LayerData::Assets { sprites, .. } = &layer.data {
                            if let Some(s) = sprites.iter().find(|s| s.name.as_ref() == elem_name) {
                                return Some(s.element_id);
                            }
                        }
                        layer
                            .extra_sprites
                            .iter()
                            .find(|s| s.name.as_ref() == elem_name)
                            .map(|s| s.element_id)
                    })
                    .unwrap_or(-1);
                Int(found)
            }
            "layer_sprite_destroy" => {
                let elem = integer(0);
                for layer in &mut self.world.layers {
                    layer.remove_sprite(elem);
                }
                Undefined
            }
            "layer_sprite_exists" => {
                let selector = get(0);
                let elem = integer(1);
                let exists = self
                    .world
                    .layers
                    .iter()
                    .find(|layer| match &selector {
                        Text(name) => name.eq_ignore_ascii_case(&layer.name),
                        other => other.id() == layer.id,
                    })
                    .is_some_and(|layer| layer.find_sprite(elem).is_some());
                Bool(exists)
            }
            "layer_sprite_change"
            | "layer_sprite_get_sprite"
            | "layer_sprite_index"
            | "layer_sprite_get_index"
            | "layer_sprite_speed"
            | "layer_sprite_get_speed"
            | "layer_sprite_xscale"
            | "layer_sprite_get_xscale"
            | "layer_sprite_yscale"
            | "layer_sprite_get_yscale"
            | "layer_sprite_angle"
            | "layer_sprite_get_angle"
            | "layer_sprite_blend"
            | "layer_sprite_get_blend"
            | "layer_sprite_alpha"
            | "layer_sprite_get_alpha"
            | "layer_sprite_x"
            | "layer_sprite_get_x"
            | "layer_sprite_y"
            | "layer_sprite_get_y" => {
                let elem = integer(0);
                let found = self
                    .world
                    .layers
                    .iter_mut()
                    .find_map(|layer| layer.find_sprite_mut(elem));
                let Some(sprite) = found else {
                    return Ok(Some(if name.contains("_get_") {
                        Int(-1)
                    } else {
                        Undefined
                    }));
                };
                match name {
                    "layer_sprite_change" => {
                        sprite.sprite = integer(1);
                        Undefined
                    }
                    "layer_sprite_get_sprite" => Int(sprite.sprite),
                    "layer_sprite_index" => {
                        sprite.frame = num(1);
                        Undefined
                    }
                    "layer_sprite_get_index" => Real(sprite.frame),
                    "layer_sprite_speed" => {
                        sprite.speed = num(1);
                        Undefined
                    }
                    "layer_sprite_get_speed" => Real(sprite.speed),
                    "layer_sprite_xscale" => {
                        sprite.scale[0] = num(1);
                        Undefined
                    }
                    "layer_sprite_get_xscale" => Real(sprite.scale[0]),
                    "layer_sprite_yscale" => {
                        sprite.scale[1] = num(1);
                        Undefined
                    }
                    "layer_sprite_get_yscale" => Real(sprite.scale[1]),
                    "layer_sprite_angle" => {
                        sprite.angle = num(1);
                        Undefined
                    }
                    "layer_sprite_get_angle" => Real(sprite.angle),
                    "layer_sprite_blend" => {
                        sprite.tint =
                            (sprite.tint & 0xff00_0000) | (integer(1) as u32 & 0x00ff_ffff);
                        Undefined
                    }
                    "layer_sprite_get_blend" => Int((sprite.tint & 0x00ff_ffff) as i32),
                    "layer_sprite_alpha" => {
                        let a = (num(1).clamp(0.0, 1.0) * 255.0).round() as u32;
                        sprite.tint = (sprite.tint & 0x00ff_ffff) | (a << 24);
                        Undefined
                    }
                    "layer_sprite_get_alpha" => Real(f64::from(sprite.tint >> 24) / 255.0),
                    "layer_sprite_x" => {
                        sprite.position[0] = num(1);
                        Undefined
                    }
                    "layer_sprite_get_x" => Real(sprite.position[0]),
                    "layer_sprite_y" => {
                        sprite.position[1] = num(1);
                        Undefined
                    }
                    _ => Real(sprite.position[1]),
                }
            }

            // === Layer Background Elements ===
            "layer_background_create" => {
                let selector = get(0);
                let elem_id = self.world.alloc_element_id();
                if let Some(layer) = self.world.layers.iter_mut().find(|layer| match &selector {
                    Text(name) => name.eq_ignore_ascii_case(&layer.name),
                    other => other.id() == layer.id,
                }) {
                    layer.data = LayerData::Background(Backdrop {
                        element_id: elem_id,
                        asset: integer(1),
                        legacy: false,
                        visible: true,
                        tiled: [false, false],
                        stretch: false,
                        scale: [1.0, 1.0],
                        tint: u32::MAX,
                        frame: 0.0,
                        speed: 0.0,
                        per_step: true,
                    });
                    Int(elem_id)
                } else {
                    Int(-1)
                }
            }
            "layer_background_destroy" => {
                let elem = integer(0);
                for layer in &mut self.world.layers {
                    if matches!(&layer.data, LayerData::Background(bg) if bg.element_id == elem || layer.id == elem)
                    {
                        layer.data = LayerData::Empty;
                    }
                }
                Undefined
            }
            "layer_background_exists" => {
                let selector = get(0);
                let elem = integer(1);
                let exists = self
                    .world
                    .layers
                    .iter()
                    .find(|layer| match &selector {
                        Text(name) => name.eq_ignore_ascii_case(&layer.name),
                        other => other.id() == layer.id,
                    })
                    .is_some_and(|layer| {
                        matches!(&layer.data, LayerData::Background(bg) if bg.element_id == elem || layer.id == elem)
                    });
                Bool(exists)
            }
            "layer_background_change"
            | "layer_background_sprite"
            | "layer_background_get_sprite"
            | "layer_background_htiled"
            | "layer_background_get_htiled"
            | "layer_background_vtiled"
            | "layer_background_get_vtiled"
            | "layer_background_stretch"
            | "layer_background_get_stretch"
            | "layer_background_blend"
            | "layer_background_get_blend"
            | "layer_background_alpha"
            | "layer_background_get_alpha"
            | "layer_background_index"
            | "layer_background_get_index"
            | "layer_background_speed"
            | "layer_background_get_speed"
            | "layer_background_xscale"
            | "layer_background_get_xscale"
            | "layer_background_yscale"
            | "layer_background_get_yscale" => {
                let elem = integer(0);
                let found = self
                    .world
                    .layers
                    .iter_mut()
                    .find_map(|layer| match &mut layer.data {
                        LayerData::Background(bg) if bg.element_id == elem || layer.id == elem => {
                            Some(bg)
                        }
                        _ => None,
                    });
                let Some(bg) = found else {
                    return Ok(Some(if name.contains("_get_") {
                        Int(-1)
                    } else {
                        Undefined
                    }));
                };
                match name {
                    "layer_background_change" | "layer_background_sprite" => {
                        bg.asset = integer(1);
                        Undefined
                    }
                    "layer_background_get_sprite" => Int(bg.asset),
                    "layer_background_htiled" => {
                        bg.tiled[0] = yes(1);
                        Undefined
                    }
                    "layer_background_get_htiled" => Bool(bg.tiled[0]),
                    "layer_background_vtiled" => {
                        bg.tiled[1] = yes(1);
                        Undefined
                    }
                    "layer_background_get_vtiled" => Bool(bg.tiled[1]),
                    "layer_background_stretch" => {
                        bg.stretch = yes(1);
                        Undefined
                    }
                    "layer_background_get_stretch" => Bool(bg.stretch),
                    "layer_background_blend" => {
                        bg.tint = (bg.tint & 0xff00_0000) | (integer(1) as u32 & 0x00ff_ffff);
                        Undefined
                    }
                    "layer_background_get_blend" => Int((bg.tint & 0x00ff_ffff) as i32),
                    "layer_background_alpha" => {
                        let a = (num(1).clamp(0.0, 1.0) * 255.0).round() as u32;
                        bg.tint = (bg.tint & 0x00ff_ffff) | (a << 24);
                        Undefined
                    }
                    "layer_background_get_alpha" => Real(f64::from(bg.tint >> 24) / 255.0),
                    "layer_background_index" => {
                        bg.frame = num(1);
                        Undefined
                    }
                    "layer_background_get_index" => Real(bg.frame),
                    "layer_background_speed" => {
                        bg.speed = num(1);
                        Undefined
                    }
                    "layer_background_get_speed" => Real(bg.speed),
                    "layer_background_xscale" => {
                        bg.scale[0] = num(1);
                        Undefined
                    }
                    "layer_background_get_xscale" => Real(bg.scale[0]),
                    "layer_background_yscale" => {
                        bg.scale[1] = num(1);
                        Undefined
                    }
                    _ => Real(bg.scale[1]),
                }
            }

            // === Layer Tile Elements ===
            "layer_tile_exists" => {
                let selector = get(0);
                let elem = integer(1);
                let exists = self
                    .world
                    .layers
                    .iter()
                    .find(|layer| match &selector {
                        Text(name) => name.eq_ignore_ascii_case(&layer.name),
                        other => other.id() == layer.id,
                    })
                    .is_some_and(|layer| layer.find_tile(elem).is_some());
                Bool(exists)
            }
            "layer_tile_destroy" => {
                let elem = integer(0);
                for layer in &mut self.world.layers {
                    layer.remove_tile(elem);
                }
                Undefined
            }
            "layer_tile_visible"
            | "layer_tile_get_visible"
            | "layer_tile_alpha"
            | "layer_tile_get_alpha"
            | "layer_tile_blend"
            | "layer_tile_get_blend"
            | "layer_tile_x"
            | "layer_tile_get_x"
            | "layer_tile_y"
            | "layer_tile_get_y"
            | "layer_tile_xscale"
            | "layer_tile_get_xscale"
            | "layer_tile_yscale"
            | "layer_tile_get_yscale"
            | "layer_tile_region"
            | "layer_tile_get_region"
            | "layer_tile_change"
            | "layer_tile_get_sprite" => {
                let elem = integer(0);
                let found = self
                    .world
                    .layers
                    .iter_mut()
                    .find_map(|layer| layer.find_tile_mut(elem));
                let Some(tile) = found else {
                    return Ok(Some(if name.contains("_get_") {
                        Int(-1)
                    } else {
                        Undefined
                    }));
                };
                match name {
                    "layer_tile_visible" => {
                        tile.visible = yes(1);
                        Undefined
                    }
                    "layer_tile_get_visible" => Bool(tile.visible),
                    "layer_tile_alpha" => {
                        let a = (num(1).clamp(0.0, 1.0) * 255.0).round() as u32;
                        tile.tint = (tile.tint & 0x00ff_ffff) | (a << 24);
                        Undefined
                    }
                    "layer_tile_get_alpha" => Real(f64::from(tile.tint >> 24) / 255.0),
                    "layer_tile_blend" => {
                        tile.tint = (tile.tint & 0xff00_0000) | (integer(1) as u32 & 0x00ff_ffff);
                        Undefined
                    }
                    "layer_tile_get_blend" => Int((tile.tint & 0x00ff_ffff) as i32),
                    "layer_tile_x" => {
                        tile.position[0] = num(1);
                        Undefined
                    }
                    "layer_tile_get_x" => Real(tile.position[0]),
                    "layer_tile_y" => {
                        tile.position[1] = num(1);
                        Undefined
                    }
                    "layer_tile_get_y" => Real(tile.position[1]),
                    "layer_tile_xscale" => {
                        tile.scale[0] = num(1);
                        Undefined
                    }
                    "layer_tile_get_xscale" => Real(tile.scale[0]),
                    "layer_tile_yscale" => {
                        tile.scale[1] = num(1);
                        Undefined
                    }
                    "layer_tile_get_yscale" => Real(tile.scale[1]),
                    "layer_tile_region" => {
                        tile.region = [num(1), num(2), num(3), num(4)];
                        Undefined
                    }
                    "layer_tile_get_region" => {
                        Value::array(tile.region.into_iter().map(Real).collect())
                    }
                    "layer_tile_change" => {
                        tile.asset = integer(1);
                        Undefined
                    }
                    _ => Int(tile.asset),
                }
            }

            // === Extended Tilemap & Tile Data Built-ins ===
            "layer_tilemap_create" => {
                let selector = get(0);
                let elem_id = self.world.alloc_element_id();
                let w = integer(4).max(0) as usize;
                let h = integer(5).max(0) as usize;
                if w.saturating_mul(h) > 16 * 1024 * 1024 {
                    return Err(Error::new("tilemap dimensions exceed runtime limits"));
                }
                if let Some(layer) = self.world.layers.iter_mut().find(|layer| match &selector {
                    Text(name) => name.eq_ignore_ascii_case(&layer.name),
                    other => other.id() == layer.id,
                }) {
                    layer.data = LayerData::TileMap(TileMap {
                        element_id: elem_id,
                        tileset: integer(3),
                        width: w,
                        height: h,
                        position: [num(1), num(2)],
                        cells: vec![0; w * h],
                        frame: None,
                    });
                    Int(elem_id)
                } else {
                    Int(-1)
                }
            }
            "layer_tilemap_destroy" => {
                let elem = integer(0);
                for layer in &mut self.world.layers {
                    if matches!(&layer.data, LayerData::TileMap(map) if map.element_id == elem || layer.id == elem)
                    {
                        layer.data = LayerData::Empty;
                    }
                }
                Undefined
            }
            "layer_tilemap_exists" => {
                let selector = get(0);
                let elem = integer(1);
                let exists = self
                    .world
                    .layers
                    .iter()
                    .find(|layer| match &selector {
                        Text(name) => name.eq_ignore_ascii_case(&layer.name),
                        other => other.id() == layer.id,
                    })
                    .is_some_and(|layer| {
                        matches!(&layer.data, LayerData::TileMap(map) if map.element_id == elem || layer.id == elem)
                    });
                Bool(exists)
            }
            "tilemap_tileset"
            | "tilemap_get_tile_width"
            | "tilemap_get_tile_height"
            | "tilemap_get_x"
            | "tilemap_get_y"
            | "tilemap_x"
            | "tilemap_y"
            | "tilemap_clear"
            | "tilemap_get_frame"
            | "tilemap_frame"
            | "tilemap_set_frame"
            | "tilemap_get_at_pixel"
            | "tilemap_set_at_pixel"
            | "tilemap_get_cell_x_at_pixel"
            | "tilemap_get_cell_y_at_pixel" => {
                let target = integer(0);
                let layer_pos = self
                    .world
                    .layers
                    .iter()
                    .find(|l| {
                        l.id == target
                            || matches!(&l.data, LayerData::TileMap(m) if m.element_id == target)
                    })
                    .map(|l| l.position)
                    .unwrap_or([0.0, 0.0]);
                let tileset_id = self.world.layers.iter().find_map(|l| match &l.data {
                    LayerData::TileMap(m) if l.id == target || m.element_id == target => {
                        Some(m.tileset)
                    }
                    _ => None,
                });
                let bg_info = tileset_id
                    .and_then(|ts| self.world.assets.graphics.background(ts))
                    .map(|bg| (bg.tile_size, bg.frames, bg.frame_us));
                let tile_size = bg_info.map(|(sz, _, _)| sz).unwrap_or([1, 1]);
                let ticks = self.world.ticks;
                let fps = self.world.fps.max(1.0);
                let map = self
                    .world
                    .layers
                    .iter_mut()
                    .find_map(|l| match &mut l.data {
                        LayerData::TileMap(m) if l.id == target || m.element_id == target => {
                            Some(m)
                        }
                        _ => None,
                    });
                let Some(map) = map else {
                    return Ok(Some(Int(-1)));
                };
                match name {
                    "tilemap_tileset" => {
                        map.tileset = integer(1);
                        Undefined
                    }
                    "tilemap_get_tile_width" => Int(tile_size[0] as i32),
                    "tilemap_get_tile_height" => Int(tile_size[1] as i32),
                    "tilemap_get_x" => Real(map.position[0]),
                    "tilemap_get_y" => Real(map.position[1]),
                    "tilemap_x" => {
                        map.position[0] = num(1);
                        Undefined
                    }
                    "tilemap_y" => {
                        map.position[1] = num(1);
                        Undefined
                    }
                    "tilemap_clear" => {
                        map.cells.fill(integer(1) as u32);
                        Undefined
                    }
                    "tilemap_get_frame" => {
                        let frame = if let Some(forced) = map.frame {
                            forced
                        } else if let Some((_, frames, frame_us)) = bg_info {
                            if frames == 0 || frame_us == 0 {
                                0
                            } else {
                                ((ticks as f64 * 1_000_000.0 / fps / frame_us as f64) as usize
                                    % frames as usize) as i32
                            }
                        } else {
                            0
                        };
                        Int(frame)
                    }
                    "tilemap_frame" | "tilemap_set_frame" => {
                        map.frame = Some(integer(1));
                        Undefined
                    }
                    "tilemap_get_cell_x_at_pixel" => {
                        let tw = f64::from(tile_size[0].max(1));
                        let cx = ((num(1) - layer_pos[0] - map.position[0]) / tw).floor() as i32;
                        Int(if cx >= 0 && (cx as usize) < map.width {
                            cx
                        } else {
                            -1
                        })
                    }
                    "tilemap_get_cell_y_at_pixel" => {
                        let th = f64::from(tile_size[1].max(1));
                        let cy = ((num(2) - layer_pos[1] - map.position[1]) / th).floor() as i32;
                        Int(if cy >= 0 && (cy as usize) < map.height {
                            cy
                        } else {
                            -1
                        })
                    }
                    "tilemap_get_at_pixel" => {
                        let tw = f64::from(tile_size[0].max(1));
                        let th = f64::from(tile_size[1].max(1));
                        let cx = ((num(1) - layer_pos[0] - map.position[0]) / tw).floor() as i32;
                        let cy = ((num(2) - layer_pos[1] - map.position[1]) / th).floor() as i32;
                        Int(map
                            .index(cx, cy)
                            .map(|off| map.cells[off] as i32)
                            .unwrap_or(-1))
                    }
                    _ => {
                        let tw = f64::from(tile_size[0].max(1));
                        let th = f64::from(tile_size[1].max(1));
                        let cx = ((num(2) - layer_pos[0] - map.position[0]) / tw).floor() as i32;
                        let cy = ((num(3) - layer_pos[1] - map.position[1]) / th).floor() as i32;
                        if let Some(off) = map.index(cx, cy) {
                            map.cells[off] = integer(1) as u32;
                            Bool(true)
                        } else {
                            Bool(false)
                        }
                    }
                }
            }
            "tile_get_empty" => Bool((integer(0) as u32 & 0x7ffff) == 0),
            "tile_get_index" => Int((integer(0) as u32 & 0x7ffff) as i32),
            "tile_get_mirror" => Bool((integer(0) as u32 & (1 << 28)) != 0),
            "tile_get_flip" => Bool((integer(0) as u32 & (1 << 29)) != 0),
            "tile_get_rotate" => Bool((integer(0) as u32 & (1 << 30)) != 0),
            "tile_set_empty" => Int((integer(0) as u32 & !0x7ffff) as i32),
            "tile_set_index" => {
                Int(((integer(0) as u32 & !0x7ffff) | (integer(1) as u32 & 0x7ffff)) as i32)
            }
            "tile_set_mirror" => {
                let bits = integer(0) as u32;
                Int(if yes(1) {
                    bits | (1 << 28)
                } else {
                    bits & !(1 << 28)
                } as i32)
            }
            "tile_set_flip" => {
                let bits = integer(0) as u32;
                Int(if yes(1) {
                    bits | (1 << 29)
                } else {
                    bits & !(1 << 29)
                } as i32)
            }
            "tile_set_rotate" => {
                let bits = integer(0) as u32;
                Int(if yes(1) {
                    bits | (1 << 30)
                } else {
                    bits & !(1 << 30)
                } as i32)
            }

            // === Texture & UV Built-ins ===
            "sprite_get_texture" => {
                let frame = if args.len() > 1 { num(1) } else { 0.0 };
                match self
                    .world
                    .assets
                    .graphics
                    .sprite_texture_ref(integer(0), frame)
                {
                    Some(tex) => Int(self.world.render.register_texture(tex)?),
                    None => Int(-1),
                }
            }
            "surface_get_texture" => {
                let surf_id = integer(0);
                if self.world.surface(surf_id).is_some()
                    || (surf_id == 0 && self.world.render.application_surface_enabled)
                {
                    Int(self
                        .world
                        .render
                        .register_texture(TextureRef::Surface(surf_id))?)
                } else {
                    Int(-1)
                }
            }
            "background_get_texture" | "tileset_get_texture" => {
                match self
                    .world
                    .assets
                    .graphics
                    .background_texture_ref(integer(0))
                {
                    Some(tex) => Int(self.world.render.register_texture(tex)?),
                    None => Int(-1),
                }
            }
            "font_get_texture" => match self.world.assets.graphics.font_texture_ref(integer(0)) {
                Some(tex) => Int(self.world.render.register_texture(tex)?),
                None => Int(-1),
            },
            _ => return Ok(None),
        };
        Ok(Some(ret))
    }
}
