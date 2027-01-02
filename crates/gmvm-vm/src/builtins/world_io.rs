use super::helpers::*;
use super::*;

impl Vm {
    pub(super) fn call_world_io(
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
            "background_exists" => {
                Bool(self.world.assets.graphics.background(integer(0)).is_some())
            }
            "background_get_name" | "tileset_get_name" => Text(
                self.world
                    .assets
                    .background_names
                    .get(integer(0) as usize)
                    .cloned()
                    .unwrap_or_else(|| Arc::from("")),
            ),
            "background_get_width" => Int(self
                .world
                .assets
                .graphics
                .background_size(integer(0))
                .map(|s| s[0] as i32)
                .unwrap_or(0)),
            "background_get_height" => Int(self
                .world
                .assets
                .graphics
                .background_size(integer(0))
                .map(|s| s[1] as i32)
                .unwrap_or(0)),
            "script_get_name" => {
                let raw = integer(0);
                let idx = if self.program.info.legacy_scripts() {
                    raw
                } else {
                    raw.saturating_sub(10_000)
                };
                if let Some(name) = self.world.assets.script_names.get(idx as usize) {
                    Text(name.clone())
                } else if let Value::Function(code) = get(0) {
                    Text(
                        self.program
                            .codes
                            .get(code)
                            .map(|c| c.name.clone())
                            .unwrap_or_else(|| Arc::from("")),
                    )
                } else {
                    Text(Arc::from(""))
                }
            }
            "shader_exists" => Bool(
                integer(0) >= 0
                    && self
                        .world
                        .assets
                        .shader_names
                        .get(integer(0) as usize)
                        .is_some(),
            ),
            "shader_get_name" => Text(
                self.world
                    .assets
                    .shader_names
                    .get(integer(0) as usize)
                    .cloned()
                    .unwrap_or_else(|| Arc::from("")),
            ),
            "timeline_exists" => Bool(
                self.world
                    .assets
                    .timeline_names
                    .get(integer(0) as usize)
                    .is_some(),
            ),
            "timeline_get_name" => Text(
                self.world
                    .assets
                    .timeline_names
                    .get(integer(0) as usize)
                    .cloned()
                    .unwrap_or_else(|| Arc::from("")),
            ),
            "sprite_add" => {
                let Some(path) = self.world.read_path(&text(0)) else {
                    return Ok(Some(Int(-1)));
                };
                let Ok(bytes) = crate::vfs::read(path) else {
                    return Ok(Some(Int(-1)));
                };
                Int(self.world.assets.graphics.add_sprite_from_png(
                    &bytes,
                    integer(1),
                    yes(2),
                    yes(3),
                    [num(4), num(5)],
                )?)
            }
            "sprite_replace" => {
                let target = integer(0);
                if let Some(path) = self.world.read_path(&text(1)) {
                    if let Ok(bytes) = crate::vfs::read(path) {
                        if let Ok(tmp) = self.world.assets.graphics.add_sprite_from_png(
                            &bytes,
                            integer(2),
                            yes(3),
                            yes(4),
                            [num(5), num(6)],
                        ) {
                            self.world.assets.graphics.assign_sprite(target, tmp)?;
                            self.world.assets.graphics.delete_sprite(tmp);
                        }
                    }
                }
                Undefined
            }
            "sprite_assign" => {
                self.world
                    .assets
                    .graphics
                    .assign_sprite(integer(0), integer(1))?;
                Undefined
            }
            "sprite_merge" => {
                self.world
                    .assets
                    .graphics
                    .merge_sprites(integer(0), integer(1))?;
                Undefined
            }
            "sprite_set_speed" => {
                let _ = self.world.assets.graphics.set_sprite_speed(
                    integer(0),
                    num(1),
                    integer(2) != 0,
                );
                Undefined
            }
            "sprite_set_bbox_mode" => {
                self.world
                    .assets
                    .graphics
                    .set_sprite_bbox_mode(integer(0), integer(1).max(0) as u32);
                Undefined
            }
            "sprite_collision_mask" | "sprite_flush" => Undefined,
            "sprite_prefetch" => Int(0),
            "sprite_save" => {
                let spr_id = integer(0);
                let frame = num(1);
                if let (Some(path), Some(spr)) = (
                    self.world.file_path(&text(2)),
                    self.world.assets.graphics.sprite(spr_id),
                ) {
                    let [w, h] = spr.size;
                    if let Ok(mut canvas) = crate::graphics::Canvas::new(w.max(1), h.max(1)) {
                        let mut draw = default_sprite_draw(spr.origin);
                        draw.id = spr_id;
                        draw.frame = frame;
                        if self.world.assets.graphics.draw(&mut canvas, &draw).is_ok() {
                            let mut png = Vec::new();
                            if canvas.write_png(&mut png).is_ok() {
                                let _ = crate::vfs::write(path, &png);
                            }
                        }
                    }
                }
                Undefined
            }
            "sprite_create_from_surface" => {
                let Some(surface) = self.world.surface(integer(0)) else {
                    return Ok(Some(Int(-1)));
                };
                let Ok(image) = surface.crop(
                    [integer(1), integer(2), integer(3), integer(4)],
                    yes(5),
                    yes(6),
                ) else {
                    return Ok(Some(Int(-1)));
                };
                Int(self
                    .world
                    .assets
                    .graphics
                    .new_sprite(image, [num(7), num(8)])?)
            }
            "sprite_delete" => Bool(self.world.assets.graphics.delete_sprite(integer(0))),
            "sprite_set_offset" => {
                self.world
                    .assets
                    .graphics
                    .sprite_origin(integer(0), [num(1), num(2)])?;
                Undefined
            }
            "sprite_exists"
            | "sprite_get_name"
            | "sprite_get_width"
            | "sprite_get_height"
            | "sprite_get_xoffset"
            | "sprite_get_yoffset"
            | "sprite_get_number"
            | "sprite_get_speed"
            | "sprite_get_speed_type" => {
                let sprite = self.world.assets.graphics.sprite(integer(0));
                if name == "sprite_exists" {
                    return Ok(Some(Bool(sprite.is_some())));
                }
                let Some(sprite) = sprite else {
                    return Ok(Some(match name {
                        "sprite_get_name" => Text(Arc::from("<undefined>")),
                        "sprite_get_xoffset" | "sprite_get_yoffset" | "sprite_get_speed" => {
                            Real(0.0)
                        }
                        _ => Int(0),
                    }));
                };
                match name {
                    "sprite_get_name" => Text(sprite.name.clone()),
                    "sprite_get_width" => Int(sprite.size[0] as i32),
                    "sprite_get_height" => Int(sprite.size[1] as i32),
                    "sprite_get_xoffset" => Real(sprite.origin[0]),
                    "sprite_get_yoffset" => Real(sprite.origin[1]),
                    "sprite_get_number" => Int(sprite.frames.len() as i32),
                    "sprite_get_speed" => Real(sprite.speed.map(|value| value.0).unwrap_or(1.0)),
                    _ => Int(i32::from(sprite.speed.is_some_and(|value| value.1))),
                }
            }
            "instance_exists" => Bool(if selector_arg(0) == -1 {
                id.is_some()
            } else {
                self.world.has_any_for_selector(selector_arg(0))
            }),
            "instance_number" => Int(self.world.count_for_selector(selector_arg(0)) as i32),
            "instance_find" => Int(self
                .world
                .select(selector_arg(0))
                .get(integer(1) as usize)
                .copied()
                .unwrap_or(-4)),
            "instance_id_get" => Int(self
                .world
                .select(-3)
                .get(integer(0) as usize)
                .copied()
                .unwrap_or(-4)),
            "instance_create" => Int(self.spawn(num(0), num(1), integer(2), None, depth)?),
            "instance_create_depth" => {
                let var_struct = match get(4) {
                    Value::Struct(s) => Some(s),
                    _ => None,
                };
                Int(self.spawn_with_vars(
                    num(0),
                    num(1),
                    integer(3),
                    Some((-1, integer(2))),
                    var_struct,
                    depth,
                )?)
            }
            "instance_create_layer" => {
                let layer = self.world.layers.iter().find(|layer| {
                    layer.id == integer(2)
                        || matches!(get(2), Text(name) if name.eq_ignore_ascii_case(&layer.name))
                });
                let layer = layer
                    .map(|layer| (layer.id, layer.depth))
                    .ok_or_else(|| Error::new(format!("unknown layer {}", text(2))))?;
                let var_struct = match get(4) {
                    Value::Struct(s) => Some(s),
                    _ => None,
                };
                Int(self.spawn_with_vars(
                    num(0),
                    num(1),
                    integer(3),
                    Some(layer),
                    var_struct,
                    depth,
                )?)
            }
            "instance_destroy" => {
                let targets = if args.is_empty() {
                    id.into_iter().collect()
                } else {
                    self.world.select(selector_arg(0))
                };
                for id in targets {
                    self.destroy_instance(id, args.len() < 2 || yes(1), depth)?;
                }
                Undefined
            }
            "event_perform" | "event_user" => {
                if let Some(id) = id {
                    let other = match context.other {
                        Receiver::Instance(other) => other,
                        _ => id,
                    };
                    let (kind, subtype) = if name == "event_user" {
                        (7, (integer(0) as u32).wrapping_add(10))
                    } else {
                        (integer(0) as u32, integer(1) as u32)
                    };
                    self.dispatch(id, other, kind, subtype, depth)?;
                }
                Undefined
            }
            "event_inherited" => {
                if let Some((object, kind, subtype)) = context.event {
                    let parent = self.world.assets.objects[object].parent;
                    self.dispatch_from(context.clone(), parent, kind, subtype, depth)?;
                }
                Undefined
            }
            "alarm_get" => {
                let idx = array_index(get(0).integer())?;
                Int(id
                    .and_then(|id| self.world.instances.get(&id))
                    .map(|inst| inst.get_alarm(idx))
                    .unwrap_or(-1))
            }
            "alarm_set" => {
                let idx = array_index(get(0).integer())?;
                if let Some(inst) = id.and_then(|id| self.world.instances.get_mut(&id)) {
                    inst.set_alarm(idx, integer(1));
                }
                Undefined
            }
            "room_set_width" => {
                if let Some(room) = self.world.assets.rooms.get_mut(integer(0) as usize) {
                    room.width = integer(1).max(1) as u32;
                }
                Undefined
            }
            "room_set_height" => {
                if let Some(room) = self.world.assets.rooms.get_mut(integer(0) as usize) {
                    room.height = integer(1).max(1) as u32;
                }
                Undefined
            }
            "room_set_background_color" | "room_set_background_colour" => {
                if let Some(room) = self.world.assets.rooms.get_mut(integer(0) as usize) {
                    room.color = Color(integer(1) as u32);
                }
                Undefined
            }
            "room_set_persistent" => {
                if let Some(room) = self.world.assets.rooms.get_mut(integer(0) as usize) {
                    room.persistent = yes(1);
                }
                Undefined
            }
            "room_goto" => {
                self.world.next_room = Some(integer(0));
                Undefined
            }
            "room_restart" => {
                self.world.next_room = Some(self.world.room);
                Undefined
            }
            "room_get_name" => {
                let id = integer(0);
                if id == -31337 {
                    Text(runtime_provenance_notice())
                } else {
                    self.world
                        .assets
                        .rooms
                        .get(id as usize)
                        .map(|room| Text(room.name.clone()))
                        .unwrap_or(Undefined)
                }
            }
            "room_exists" => Bool(self.world.assets.rooms.get(integer(0) as usize).is_some()),
            "room_get_camera" => {
                let room_id = integer(0);
                let view = integer(1) as usize;
                Int(if room_id == self.world.room {
                    self.world.view_camera(view)
                } else {
                    -1
                })
            }
            "room_set_camera" => {
                if integer(0) == self.world.room {
                    self.world
                        .set_view_camera(integer(1) as usize, integer(2))?;
                }
                Undefined
            }
            "room_next" | "room_previous" | "room_goto_next" | "room_goto_previous" => {
                let order = &self.program.info.room_order;
                let goto = name.starts_with("room_goto_");
                let current = if goto { self.world.room } else { integer(0) };
                let next = order
                    .iter()
                    .position(|room| *room == current)
                    .and_then(|index| {
                        if name.ends_with("next") {
                            order.get(index + 1)
                        } else {
                            index.checked_sub(1).and_then(|i| order.get(i))
                        }
                    })
                    .copied()
                    .unwrap_or(-1);
                if goto && next != -1 {
                    self.world.next_room = Some(next);
                }
                Int(next)
            }
            "game_change" => {
                self.request_game_change(&text(0), &text(1))?;
                Undefined
            }
            "game_end" => {
                self.world.ended = true;
                Undefined
            }
            "game_get_speed" => Real(if integer(0) == 1 {
                1_000_000.0 / self.world.fps
            } else {
                self.world.fps
            }),
            "game_set_speed" => {
                let speed = if integer(1) == 1 {
                    1_000_000.0 / num(0)
                } else {
                    num(0)
                };
                self.world.set_builtin_var("room_speed", &Real(speed))?;
                Undefined
            }
            "get_timer" => Long((self.world.ticks as f64 * 1_000_000.0 / self.world.fps) as i64),
            "os_get_language" | "os_get_region" => {
                let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
                    .into_iter()
                    .find_map(|key| std::env::var(key).ok().filter(|locale| !locale.is_empty()))
                    .unwrap_or_else(|| "en_US".to_owned());
                let code = locale.split(['.', '@']).next().unwrap_or("en_US");
                let (language, region) = code.split_once(['_', '-']).unwrap_or((code, "US"));
                if name.ends_with("language") {
                    Text(Arc::from(if language.len() >= 2 && language != "POSIX" {
                        language
                    } else {
                        "en"
                    }))
                } else {
                    Text(Arc::from(region))
                }
            }
            "parameter_count" => Int(self.world.launch_args.len() as i32),
            "parameter_string" => {
                let idx = integer(0);
                let text = if idx == 0 {
                    if self.program.info.name.is_empty() {
                        "gmvm"
                    } else {
                        self.program.info.name.as_ref()
                    }
                } else if idx > 0 {
                    self.world
                        .launch_args
                        .get((idx - 1) as usize)
                        .map(String::as_str)
                        .unwrap_or_default()
                } else {
                    ""
                };
                Text(Arc::from(text))
            }
            "gamepad_is_supported" => Bool(self.world.pads.available),
            "gamepad_get_device_count" => Int(self.world.pads.slots()),
            "gamepad_is_connected" => Bool(self.world.pads.connected(integer(0))),
            "gamepad_get_description" => Text(Arc::from(self.world.pads.name(integer(0)))),
            "gamepad_get_guid" => Text(Arc::from(if self.world.pads.connected(integer(0)) {
                "03000000000000000000000000000000"
            } else {
                "none"
            })),
            "gamepad_test_mapping" => Bool(true),
            "gamepad_button_count" => Int(if self.world.pads.connected(integer(0)) {
                16
            } else {
                0
            }),
            "gamepad_axis_count" => Int(if self.world.pads.connected(integer(0)) {
                4
            } else {
                0
            }),
            "gamepad_hat_count" => Int(0),
            "gamepad_hat_value" => Int(0),
            "gamepad_axis_value" | "gamepad_button_value" => {
                Real(self.world.pads.value(integer(0), integer(1)))
            }
            "gamepad_button_check" => Bool(self.world.pads.check(integer(0), integer(1), 0)),
            "gamepad_button_check_pressed" => {
                Bool(self.world.pads.check(integer(0), integer(1), 1))
            }
            "gamepad_button_check_released" => {
                Bool(self.world.pads.check(integer(0), integer(1), -1))
            }
            "gamepad_get_button_threshold" => Real(self.world.pads.threshold(integer(0))),
            "gamepad_set_button_threshold" => {
                self.world.pads.set_threshold(integer(0), num(1));
                Undefined
            }
            "gamepad_get_axis_deadzone" => Real(self.world.pads.deadzone(integer(0))),
            "gamepad_set_axis_deadzone" => {
                self.world.pads.set_deadzone(integer(0), num(1));
                Undefined
            }
            "keyboard_check" => Bool(self.world.input.check(integer(0), 5)),
            "keyboard_check_pressed" => Bool(self.world.input.check(integer(0), 9)),
            "keyboard_check_released" => Bool(self.world.input.check(integer(0), 10)),
            "keyboard_key_press" | "keyboard_key_release" => {
                self.world.input.key(integer(0), name.ends_with("press"));
                Undefined
            }
            "place_meeting" | "instance_place" | "place_free" | "place_empty" => {
                let selector = if args.len() > 2 { selector_arg(2) } else { -3 };
                let hit = id.and_then(|id| {
                    self.world.instance_collision(
                        id,
                        [num(0), num(1)],
                        selector,
                        name == "place_free",
                    )
                });
                match name {
                    "instance_place" => Int(hit.unwrap_or(-4)),
                    "place_meeting" => Bool(hit.is_some()),
                    _ => Bool(hit.is_none()),
                }
            }
            "collision_rectangle"
            | "collision_point"
            | "position_meeting"
            | "instance_position" => {
                let (shape, selector, precise, exclude) = if name == "collision_rectangle" {
                    (
                        CollisionShape::Rect([
                            num(0).min(num(2)),
                            num(1).min(num(3)),
                            num(0).max(num(2)) + 1.0,
                            num(1).max(num(3)) + 1.0,
                        ]),
                        selector_arg(4),
                        yes(5),
                        if yes(6) { id } else { None },
                    )
                } else if name == "collision_point" {
                    (
                        CollisionShape::Point([num(0), num(1)]),
                        selector_arg(2),
                        yes(3),
                        if yes(4) { id } else { None },
                    )
                } else {
                    (
                        CollisionShape::Point([num(0), num(1)]),
                        selector_arg(2),
                        true,
                        None,
                    )
                };
                let hit = self
                    .world
                    .collision_shape(shape, selector, exclude, precise);
                if name == "position_meeting" {
                    Bool(hit.is_some())
                } else {
                    Int(hit.unwrap_or(-4))
                }
            }
            "ini_open" | "ini_open_from_string" => {
                if let Some(open) = self.ini.as_ref() {
                    open.close()?;
                }
                self.ini = Some(if name == "ini_open_from_string" {
                    crate::ini::Ini::from_string(&text(0))
                } else {
                    let file = text(0);
                    let path = self.world.file_path(&file).ok_or_else(|| {
                        Error::new(format!("INI path outside the game folder: {file}"))
                    })?;
                    let fallback = self.world.read_path(&file);
                    crate::ini::Ini::open_with_fallback(path, fallback)?
                });
                Undefined
            }
            "ini_close" => {
                let output = self
                    .ini
                    .as_ref()
                    .map(|ini| ini.close())
                    .transpose()?
                    .unwrap_or_default();
                self.ini = None;
                Text(Arc::from(output))
            }
            "ini_read_string" | "ini_read_real" | "ini_key_exists" | "ini_section_exists"
            | "ini_write_string" | "ini_write_real" | "ini_key_delete" | "ini_section_delete" => {
                let ini = self
                    .ini
                    .as_mut()
                    .ok_or_else(|| Error::new("INI file is not open"))?;
                match name {
                    "ini_read_string" => ini
                        .read(&text(0), &text(1))
                        .map(|value| Text(Arc::from(value)))
                        .unwrap_or_else(|| get(2)),
                    "ini_read_real" => ini
                        .read(&text(0), &text(1))
                        .and_then(|value| value.parse::<f64>().ok())
                        .map(Real)
                        .unwrap_or_else(|| get(2)),
                    "ini_key_exists" => Bool(ini.read(&text(0), &text(1)).is_some()),
                    "ini_section_exists" => Bool(ini.has_section(&text(0))),
                    "ini_key_delete" => {
                        ini.delete_key(&text(0), &text(1));
                        Undefined
                    }
                    "ini_section_delete" => {
                        ini.delete_section(&text(0));
                        Undefined
                    }
                    _ => {
                        ini.write(text(0), text(1), text(2))?;
                        Undefined
                    }
                }
            }
            "file_text_open_read" | "file_text_open_write" | "file_text_open_append" => {
                let mode = name.rsplit('_').next().unwrap_or("read");
                let path = if mode == "read" {
                    self.world.read_path(&text(0))
                } else {
                    let dst = self.world.file_path(&text(0));
                    if mode == "append" {
                        if let Some(ref dst_path) = dst {
                            if !crate::vfs::is_file(dst_path) {
                                if let Some(src_path) = self.world.read_path(&text(0)) {
                                    let _ = crate::vfs::copy(&src_path, dst_path);
                                }
                            }
                        }
                    }
                    dst
                };
                Int(path.map(|path| self.files.open(&path, mode)).unwrap_or(-1))
            }
            "file_text_close" => {
                self.files.close(integer(0))?;
                Undefined
            }
            "file_text_read_string" | "file_text_readln" => Text(Arc::from(
                self.files.read(integer(0), name == "file_text_readln")?,
            )),
            "file_text_read_real" => Real(
                self.files
                    .read(integer(0), false)?
                    .trim()
                    .parse()
                    .unwrap_or_default(),
            ),
            "file_text_eof" => Bool(self.files.peek(integer(0))?.is_none()),
            "file_text_eoln" => Bool(
                self.files
                    .peek(integer(0))?
                    .is_none_or(|b| matches!(b, b'\r' | b'\n')),
            ),
            "file_text_write_real" | "file_text_write_string" => {
                self.files.write(integer(0), text(1).as_bytes())?;
                Undefined
            }
            "file_text_writeln" => {
                self.files.write(integer(0), b"\n")?;
                Undefined
            }
            "buffer_create" => {
                Int(self
                    .buffers
                    .create(integer(0) as usize, integer(1), integer(2) as usize)?)
            }
            "buffer_load" => {
                let Some(path) = self.world.read_path(&text(0)) else {
                    return Ok(Some(Int(-1)));
                };
                match crate::vfs::read(path) {
                    Ok(bytes) => Int(self.buffers.loaded(bytes)?),
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => Int(-1),
                    Err(err) => return Err(err.into()),
                }
            }
            "buffer_exists" => Bool(self.buffers.exists(integer(0))),
            "buffer_delete" => {
                self.buffers.remove(integer(0));
                Undefined
            }
            "buffer_get_size" => Int(self.buffers.get(integer(0))?.bytes.len() as i32),
            "buffer_get_used_size" => Int(self.buffers.get(integer(0))?.used as i32),
            "buffer_tell" => Int(self.buffers.get(integer(0))?.position as i32),
            "buffer_seek" => {
                self.buffers
                    .get(integer(0))?
                    .seek(integer(1), get(2).integer())?;
                Undefined
            }
            "buffer_read" => self.buffers.get(integer(0))?.read(integer(1), None)?,
            "buffer_peek" => self
                .buffers
                .get(integer(0))?
                .read(integer(2), Some(integer(1) as usize))?,
            "buffer_write" => {
                self.buffers
                    .get(integer(0))?
                    .write(integer(1), get(2), None)?;
                Undefined
            }
            "buffer_poke" => {
                self.buffers.get(integer(0))?.write(
                    integer(2),
                    get(3),
                    Some(integer(1) as usize),
                )?;
                Undefined
            }
            "buffer_copy" => {
                let length = usize::try_from(integer(2))
                    .ok()
                    .filter(|n| *n <= 64 * 1024 * 1024)
                    .ok_or_else(|| Error::new("invalid buffer copy length"))?;
                let mut bytes = vec![0; length];
                self.buffers
                    .get(integer(0))?
                    .copy_out(integer(1) as usize, &mut bytes)?;
                self.buffers
                    .get(integer(3))?
                    .copy_in(integer(4) as usize, &bytes)?;
                Undefined
            }
            "buffer_save" => {
                let path = self
                    .world
                    .file_path(&text(1))
                    .ok_or_else(|| Error::new("buffer path outside the game folder"))?;
                let bytes = &self.buffers.get(integer(0))?.bytes;
                crate::vfs::write(path, bytes)?;
                Undefined
            }
            "json_decode" | "json_parse" => {
                let parsed: serde_json::Value = serde_json::from_str(&text(0))
                    .map_err(|err| Error::new(format!("invalid JSON: {err}")))?;
                if name == "json_decode" && !parsed.is_object() {
                    let nested = if parsed.is_array() {
                        DsNested::List
                    } else {
                        DsNested::None
                    };
                    let item = self.json_value(parsed, true)?;
                    Int(self.data.create(DataStructure::Map(DsMap::from_pairs([(
                        Text(Arc::from("default")),
                        item,
                        nested,
                    )])))?)
                } else {
                    self.json_value(parsed, name == "json_decode")?
                }
            }
            "file_exists" => Bool(self.world.read_path(&text(0)).is_some()),
            "directory_exists" => Bool(self.world.dir_exists(&text(0))),
            "filename_name" | "filename_ext" | "filename_dir" => {
                let input = text(0);
                let path = std::path::Path::new(&input);
                let item = match name {
                    "filename_name" => path
                        .file_name()
                        .and_then(|part| part.to_str())
                        .unwrap_or_default()
                        .to_string(),
                    "filename_ext" => path
                        .extension()
                        .and_then(|part| part.to_str())
                        .map(|part| format!(".{part}"))
                        .unwrap_or_default(),
                    _ => path
                        .parent()
                        .and_then(std::path::Path::to_str)
                        .unwrap_or_default()
                        .to_string(),
                };
                Text(Arc::from(item))
            }
            "draw_set_color" | "draw_set_colour" => {
                self.world.color = Color(integer(0) as u32);
                Undefined
            }
            "draw_get_color" | "draw_get_colour" => Int(self.world.color.0 as i32),
            "draw_set_alpha" => {
                self.world.alpha = num(0).clamp(0.0, 1.0);
                Undefined
            }
            "draw_get_alpha" => Real(self.world.alpha),
            "draw_clear" | "draw_clear_alpha" => {
                self.world.paint_clear(
                    Color(integer(0) as u32),
                    if args.len() > 1 { num(1) } else { 1.0 },
                );
                Undefined
            }
            "draw_point" | "draw_line" | "draw_rectangle" | "draw_circle" => {
                let a = [num(0), num(1)];
                let b = [num(2), num(3)];
                let (color, alpha) = (self.world.color, self.world.alpha);
                if name == "draw_rectangle" {
                    let outline = yes(4);
                    let lo = [a[0].min(b[0]), a[1].min(b[1])];
                    let hi = if outline {
                        [a[0].max(b[0]), a[1].max(b[1])]
                    } else {
                        [a[0].max(b[0]) + 1.0, a[1].max(b[1]) + 1.0]
                    };
                    if !outline {
                        self.world
                            .paint_rectangle_filled(lo, hi, [color.rgba(alpha); 4])?;
                    } else if let Some(canvas) = self.world.canvas_target() {
                        canvas.rectangle(lo, hi, true, color, alpha);
                    }
                } else if name == "draw_circle" && !yes(3) {
                    self.world
                        .paint_circle_filled(a, num(2), [color.rgba(alpha); 2])?;
                } else if let Some(canvas) = self.world.canvas_target() {
                    match name {
                        "draw_point" => canvas.line(a, a, color, alpha),
                        "draw_line" => canvas.line(a, b, color, alpha),
                        _ => canvas.circle(a, num(2), yes(3), color, alpha),
                    }
                }
                Undefined
            }
            "draw_line_color"
            | "draw_line_colour"
            | "draw_line_width"
            | "draw_line_width_color"
            | "draw_line_width_colour"
            | "draw_circle_color"
            | "draw_circle_colour"
            | "draw_rectangle_color"
            | "draw_rectangle_colour"
            | "draw_triangle"
            | "draw_triangle_color"
            | "draw_triangle_colour" => {
                let alpha = self.world.alpha;
                let base = self.world.color.rgba(alpha);
                let color = |i| Color(integer(i) as u32).rgba(alpha);
                let from = [num(0), num(1)];
                let to = [num(2), num(3)];
                if matches!(name, "draw_circle_color" | "draw_circle_colour") && !yes(5) {
                    self.world
                        .paint_circle_filled(from, num(2), [color(3), color(4)])?;
                    return Ok(Some(Undefined));
                }
                if matches!(name, "draw_rectangle_color" | "draw_rectangle_colour") && !yes(8) {
                    let [l, t] = [from[0].min(to[0]), from[1].min(to[1])];
                    let [r, b] = [from[0].max(to[0]) + 1.0, from[1].max(to[1]) + 1.0];
                    self.world.paint_rectangle_filled(
                        [l, t],
                        [r, b],
                        [color(4), color(5), color(6), color(7)],
                    )?;
                    return Ok(Some(Undefined));
                }
                if let Some(canvas) = self.world.canvas_target() {
                    match name {
                        "draw_line_color" | "draw_line_colour" => {
                            canvas.line_color(from, to, [color(4), color(5)]);
                        }
                        "draw_line_width" | "draw_line_width_color" | "draw_line_width_colour" => {
                            let [dx, dy] = [to[0] - from[0], to[1] - from[1]];
                            let length = dx.hypot(dy);
                            let width = num(4);
                            let half = width / 2.0;
                            if half > 0.0 && length > 0.0 {
                                let colors = if name == "draw_line_width" {
                                    [base; 2]
                                } else {
                                    [color(5), color(6)]
                                };
                                if width <= 1.0 {
                                    canvas.line_color(from, to, colors);
                                } else {
                                    let x = -dy * half / length;
                                    let y = dx * half / length;
                                    canvas.polygon(
                                        [
                                            [from[0] - x, from[1] - y],
                                            [to[0] - x, to[1] - y],
                                            [to[0] + x, to[1] + y],
                                            [from[0] + x, from[1] + y],
                                        ],
                                        [colors[0], colors[1], colors[1], colors[0]],
                                        false,
                                    );
                                }
                            }
                        }
                        "draw_circle_color" | "draw_circle_colour" => {
                            canvas.circle_color(from, num(2), yes(5), [color(3), color(4)]);
                        }
                        "draw_rectangle_color" | "draw_rectangle_colour" => {
                            let [l, t] = [from[0].min(to[0]), from[1].min(to[1])];
                            let [r, b] = [from[0].max(to[0]), from[1].max(to[1])];
                            canvas.rectangle_color(
                                [l, t],
                                [r, b],
                                [color(4), color(5), color(6), color(7)],
                                true,
                            );
                        }
                        _ => {
                            let solid = name == "draw_triangle";
                            let colors = if solid {
                                [base; 3]
                            } else {
                                [color(6), color(7), color(8)]
                            };
                            canvas.polygon(
                                [from, to, [num(4), num(5)]],
                                colors,
                                yes(if solid { 6 } else { 9 }),
                            );
                        }
                    }
                }
                Undefined
            }
            "audio_group_load" => Bool(self.world.audio.load_group(
                &self.world.root,
                &self.world.bundle_root,
                integer(0),
            )?),
            "audio_group_unload" => Bool(self.world.audio.unload_group(integer(0))),
            "audio_group_is_loaded" => Bool(self.world.audio.group_loaded(integer(0))),
            "audio_exists" | "sound_exists" => Bool(self.world.audio.exists(integer(0))),
            "audio_create_stream" => {
                let path = self.world.read_path(&text(0));
                Int(path
                    .map(|path| self.world.audio.create_stream(path))
                    .transpose()?
                    .unwrap_or(-1))
            }
            "audio_destroy_stream" => Bool(self.world.audio.destroy_stream(integer(0))),
            "audio_channel_num" => {
                self.world.audio.channel_count(integer(0));
                Undefined
            }
            "audio_play_sound" | "sound_play" | "sound_loop" => Int(self.world.audio.start(
                &self.world.root,
                &self.world.bundle_root,
                integer(0),
                crate::audio::PlaySound {
                    priority: num(1),
                    looping: yes(2) || name == "sound_loop",
                    gain: args.get(3).map(Value::real),
                    offset: args.get(4).map(Value::real),
                    pitch: args.get(5).map(Value::real),
                    ..Default::default()
                },
            )?),
            "audio_stop_sound" | "sound_stop" => {
                self.world.audio.stop(integer(0));
                Undefined
            }
            "audio_stop_all" | "sound_stop_all" => {
                self.world.audio.clear();
                Undefined
            }
            "audio_is_playing" | "sound_isplaying" => Bool(self.world.audio.is_playing(integer(0))),
            "audio_is_paused" => Bool(self.world.audio.is_paused(integer(0))),
            "audio_pause_sound" | "audio_resume_sound" | "audio_pause_all" | "audio_resume_all" => {
                self.world.audio.pause(
                    (!name.ends_with("_all")).then(|| integer(0)),
                    name.contains("pause"),
                );
                Undefined
            }
            "audio_set_master_gain" => {
                self.world.audio.set_master_gain(num(1));
                Undefined
            }
            "audio_master_gain" | "sound_global_volume" => {
                self.world.audio.set_master_gain(num(0));
                Undefined
            }
            "audio_get_master_gain" => Real(self.world.audio.master_gain()),
            "audio_sound_gain" | "sound_volume" => {
                self.world.audio.gain(integer(0), num(1), num(2));
                Undefined
            }
            "audio_sound_get_gain" => Real(self.world.audio.sound_gain(integer(0))),
            "audio_sound_pitch" => {
                self.world.audio.pitch(integer(0), num(1));
                Undefined
            }
            "audio_sound_get_pitch" => Real(self.world.audio.sound_pitch(integer(0))),
            "audio_sound_length" => Real(self.world.audio.track_length(
                &self.world.root,
                &self.world.bundle_root,
                integer(0),
            )?),
            "audio_sound_get_track_position" => Real(self.world.audio.track_position(integer(0))),
            "audio_sound_set_track_position" => {
                self.world.audio.seek(integer(0), num(1));
                Undefined
            }
            "font_add_sprite_ext" => {
                Int(self
                    .world
                    .assets
                    .graphics
                    .sprite_font(integer(0), &text(1), yes(2), num(3))?)
            }
            "font_add_sprite" => {
                let first = integer(1).max(0) as u32;
                let sprite = self
                    .world
                    .assets
                    .graphics
                    .sprite(integer(0))
                    .ok_or_else(|| Error::new("invalid font sprite"))?;
                let mapping: String = (first..first.saturating_add(sprite.frames.len() as u32))
                    .map(|codepoint| char::from_u32(codepoint).unwrap_or('\u{fffd}'))
                    .collect();
                Int(self
                    .world
                    .assets
                    .graphics
                    .sprite_font(integer(0), &mapping, yes(2), num(3))?)
            }
            "font_delete" => {
                if let Some(font) = self
                    .world
                    .assets
                    .graphics
                    .fonts
                    .get_mut(integer(0) as usize)
                {
                    *font = None;
                }
                Undefined
            }
            "font_exists" => Bool(
                self.world
                    .assets
                    .graphics
                    .fonts
                    .get(integer(0) as usize)
                    .is_some_and(Option::is_some),
            ),
            _ => return Ok(None),
        };
        Ok(Some(ret))
    }
}
