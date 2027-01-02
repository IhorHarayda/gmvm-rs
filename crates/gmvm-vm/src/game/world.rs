use super::collision::*;
use super::vm_runtime::resolve_path_ci;
use super::*;

impl World {
    #[inline]
    pub(crate) fn alloc_depth_order(&mut self) -> u64 {
        self.next_depth_order = self.next_depth_order.saturating_add(1);
        self.next_depth_order
    }

    pub(super) fn ensure_count_tables(&mut self) {
        let len = self.assets.objects.len();
        if self.object_counts.len() < len {
            self.object_counts.resize(len, 0);
            self.ancestor_counts.resize(len, 0);
        }
        if self.object_instances.len() < len {
            self.object_instances.resize_with(len, Vec::new);
        }
    }

    pub(crate) fn push_object_instance(&mut self, object: i32, id: i32) {
        if let Ok(obj_usize) = usize::try_from(object) {
            if obj_usize >= self.object_instances.len() {
                self.object_instances.resize_with(obj_usize + 1, Vec::new);
            }
            self.object_instances[obj_usize].push(id);
        }
    }

    pub(crate) fn remove_object_instance(&mut self, object: i32, id: i32) {
        if let Ok(obj_usize) = usize::try_from(object) {
            if let Some(bucket) = self.object_instances.get_mut(obj_usize) {
                if let Some(pos) = bucket.iter().position(|&x| x == id) {
                    bucket.remove(pos);
                }
            }
        }
    }

    pub(crate) fn add_active_counts(&mut self, object: i32) {
        self.active_count += 1;
        if let Some(obj_usize) = usize::try_from(object).ok() {
            if obj_usize < self.object_counts.len() {
                self.object_counts[obj_usize] = self.object_counts[obj_usize].saturating_add(1);
                if let Some(obj) = self.assets.objects.get(obj_usize) {
                    for &anc in &obj.ancestors {
                        if let Some(slot) = self.ancestor_counts.get_mut(anc as usize) {
                            *slot = slot.saturating_add(1);
                        }
                    }
                }
            }
        }
    }

    pub(crate) fn sub_active_counts(&mut self, object: i32) {
        self.active_count = self.active_count.saturating_sub(1);
        if let Some(obj_usize) = usize::try_from(object).ok() {
            if obj_usize < self.object_counts.len() {
                self.object_counts[obj_usize] = self.object_counts[obj_usize].saturating_sub(1);
                if let Some(obj) = self.assets.objects.get(obj_usize) {
                    for &anc in &obj.ancestors {
                        if let Some(slot) = self.ancestor_counts.get_mut(anc as usize) {
                            *slot = slot.saturating_sub(1);
                        }
                    }
                }
            }
        }
    }

    pub fn deactivate_instance(&mut self, id: i32) {
        if self.pending_destroy.contains(&id) {
            return;
        }
        if let Some(obj) = self.instances.get(&id).map(|i| i.object) {
            if self.deactivated.insert(id) {
                self.sub_active_counts(obj);
            }
        }
    }

    pub fn activate_instance(&mut self, id: i32) {
        if self.deactivated.remove(&id) && !self.pending_destroy.contains(&id) {
            if let Some(obj) = self.instances.get(&id).map(|i| i.object) {
                self.add_active_counts(obj);
            }
        }
    }

    pub fn activate_all(&mut self) {
        let ids: Vec<i32> = self.deactivated.drain().collect();
        for id in ids {
            if !self.pending_destroy.contains(&id) {
                if let Some(obj) = self.instances.get(&id).map(|i| i.object) {
                    self.add_active_counts(obj);
                }
            }
        }
    }

    pub fn change_instance_object(&mut self, id: i32, new_obj: i32) {
        let active = !self.deactivated.contains(&id) && !self.pending_destroy.contains(&id);
        let old_obj = match self.instances.get_mut(&id) {
            Some(inst) => {
                let old = inst.object;
                inst.object = new_obj;
                old
            }
            None => return,
        };
        if old_obj != new_obj {
            self.remove_object_instance(old_obj, id);
            self.push_object_instance(new_obj, id);
            if active {
                self.sub_active_counts(old_obj);
                self.add_active_counts(new_obj);
            }
        }
    }

    #[inline]
    pub fn is_destroyed_instance(&self, id: i32) -> bool {
        self.pending_destroy.contains(&id)
            || (self.destroyed_instances.contains(&id) && !self.instances.contains_key(&id))
    }

    pub fn remove_destroyed(&mut self) {
        if self.pending_destroy.is_empty() {
            return;
        }
        for id in self.pending_destroy.drain() {
            self.deactivated.remove(&id);
            if let Some(inst) = self.instances.remove(&id) {
                self.destroyed_instances.insert(id);
                if let Ok(obj_usize) = usize::try_from(inst.object) {
                    if let Some(bucket) = self.object_instances.get_mut(obj_usize) {
                        if let Some(pos) = bucket.iter().position(|&x| x == id) {
                            bucket.remove(pos);
                        }
                    }
                }
                if self.method_bound_instances.remove(&id) {
                    let mut data = crate::value::StructData {
                        fields: inst.vars,
                        ..Default::default()
                    };
                    data.fields.entry(Arc::from("id")).or_insert(Value::Int(id));
                    data.fields
                        .entry(Arc::from("object_index"))
                        .or_insert(Value::Int(inst.object));
                    data.fields
                        .entry(Arc::from("x"))
                        .or_insert(Value::Real(inst.x));
                    data.fields
                        .entry(Arc::from("y"))
                        .or_insert(Value::Real(inst.y));
                    data.fields
                        .entry(Arc::from("depth"))
                        .or_insert(Value::Real(inst.depth));
                    data.fields
                        .entry(Arc::from("layer"))
                        .or_insert(Value::Int(inst.layer));
                    data.fields
                        .entry(Arc::from("sprite_index"))
                        .or_insert(Value::Int(inst.sprite_index));
                    data.fields
                        .entry(Arc::from("image_index"))
                        .or_insert(Value::Real(inst.image_index));
                    data.fields
                        .entry(Arc::from("image_xscale"))
                        .or_insert(Value::Real(inst.image_xscale));
                    data.fields
                        .entry(Arc::from("image_yscale"))
                        .or_insert(Value::Real(inst.image_yscale));
                    data.fields
                        .entry(Arc::from("image_angle"))
                        .or_insert(Value::Real(inst.image_angle));
                    data.fields
                        .entry(Arc::from("image_blend"))
                        .or_insert(Value::Int(inst.image_blend as i32));
                    data.fields
                        .entry(Arc::from("image_alpha"))
                        .or_insert(Value::Real(inst.image_alpha));
                    data.fields
                        .entry(Arc::from("visible"))
                        .or_insert(Value::Bool(inst.visible));
                    self.detached_instances
                        .insert(id, std::rc::Rc::new(std::cell::RefCell::new(data)));
                }
            }
        }
        self.order.retain(|id| self.instances.contains_key(id));
        for layer in &mut self.layers {
            if let LayerData::Instances(instances) = &mut layer.data {
                instances.retain(|id| self.instances.contains_key(id));
            }
        }
    }

    #[inline]
    pub fn has_any_for_selector(&self, selector: i32) -> bool {
        match selector {
            -3 => self.active_count > 0,
            id if id >= INSTANCE_BASE => {
                !self.pending_destroy.contains(&id)
                    && !self.deactivated.contains(&id)
                    && self.instances.contains_key(&id)
            }
            obj if obj >= 0 => self
                .ancestor_counts
                .get(obj as usize)
                .is_some_and(|&c| c > 0),
            _ => false,
        }
    }

    #[inline]
    pub fn count_for_selector(&self, selector: i32) -> usize {
        match selector {
            -3 => self.active_count,
            id if id >= INSTANCE_BASE => usize::from(
                !self.pending_destroy.contains(&id)
                    && !self.deactivated.contains(&id)
                    && self.instances.contains_key(&id),
            ),
            obj if obj >= 0 => {
                self.ancestor_counts.get(obj as usize).copied().unwrap_or(0) as usize
            }
            _ => 0,
        }
    }

    pub fn first(&self, selector: i32) -> Option<i32> {
        if !self.has_any_for_selector(selector) {
            return None;
        }
        if selector >= INSTANCE_BASE {
            return Some(selector);
        }
        self.order
            .iter()
            .copied()
            .find(|id| self.matches(*id, selector))
    }

    pub fn select(&self, selector: i32) -> Vec<i32> {
        if !self.has_any_for_selector(selector) {
            return Vec::new();
        }
        if selector >= INSTANCE_BASE {
            return vec![selector];
        }
        self.order
            .iter()
            .copied()
            .filter(|id| self.matches(*id, selector))
            .collect()
    }

    #[inline]
    pub(crate) fn matches(&self, id: i32, selector: i32) -> bool {
        !self.pending_destroy.contains(&id)
            && !self.deactivated.contains(&id)
            && self.instances.get(&id).is_some_and(|instance| {
                selector == -3
                    || id == selector
                    || ((0..INSTANCE_BASE).contains(&selector)
                        && self.is_a(instance.object, selector))
            })
    }

    #[inline]
    pub fn is_a(&self, object: i32, ancestor: i32) -> bool {
        if object == ancestor {
            return true;
        }
        self.assets
            .objects
            .get(object as usize)
            .is_some_and(|obj| obj.ancestors.contains(&ancestor))
    }

    #[inline]
    pub fn room_asset(&self) -> Option<&Room> {
        self.assets.rooms.get(self.room as usize)
    }

    #[inline]
    pub(crate) fn get_instance_field(&self, id: i32, field: InstField) -> Option<Value> {
        let instance = self.instances.get(&id)?;
        use InstField::*;
        Some(match field {
            Id => Value::Int(id),
            ObjectIndex => Value::Int(instance.object),
            InstanceCount => Value::Int(self.active_count as i32),
            X => Value::Real(instance.x),
            Y => Value::Real(instance.y),
            XStart => Value::Real(instance.xstart),
            YStart => Value::Real(instance.ystart),
            XPrevious => Value::Real(instance.xprevious),
            YPrevious => Value::Real(instance.yprevious),
            HSpeed => Value::Real(instance.hspeed),
            VSpeed => Value::Real(instance.vspeed),
            Speed => Value::Real(instance.speed),
            Direction => Value::Real(instance.direction),
            Friction => Value::Real(instance.friction),
            Gravity => Value::Real(instance.gravity),
            GravityDirection => Value::Real(instance.gravity_direction),
            SpriteIndex => Value::Int(instance.sprite_index),
            MaskIndex => Value::Int(instance.mask_index),
            ImageIndex => Value::Real(instance.image_index),
            ImageSpeed => Value::Real(instance.image_speed),
            ImageXScale => Value::Real(instance.image_xscale),
            ImageYScale => Value::Real(instance.image_yscale),
            ImageAngle => Value::Real(instance.image_angle),
            ImageAlpha => Value::Real(instance.image_alpha),
            ImageBlend => Value::Int(instance.image_blend as i32),
            Depth => Value::Real(instance.depth),
            Layer => Value::Int(instance.layer),
            Visible => Value::Bool(instance.visible),
            Solid => Value::Bool(instance.solid),
            Persistent => Value::Bool(instance.persistent),
            PathIndex => Value::Int(instance.path_index),
            PathPosition => Value::Real(instance.path_position),
            PathPositionPrevious => Value::Real(instance.path_positionprevious),
            PathSpeed => Value::Real(instance.path_speed),
            PathScale => Value::Real(instance.path_scale),
            PathOrientation => Value::Real(instance.path_orientation),
            PathEndAction => Value::Int(instance.path_endaction),
            TimelineIndex => Value::Int(instance.timeline_index),
            TimelinePosition => Value::Real(instance.timeline_position),
            TimelineSpeed => Value::Real(instance.timeline_speed),
            TimelineRunning => Value::Bool(instance.timeline_running),
            TimelineLoop => Value::Bool(instance.timeline_loop),
            InSequence | DrawnBySequence => Value::Bool(false),
            SequenceInstance => Value::Int(-1),
            Alarm => {
                if let Some(arr) = &instance.alarm_array {
                    Value::Array(arr.clone())
                } else {
                    Value::array(instance.alarm.iter().map(|&v| Value::Int(v)).collect())
                }
            }
            SpriteWidth | SpriteHeight | SpriteXOffset | SpriteYOffset | ImageNumber => {
                let sprite = self.assets.graphics.sprite(instance.sprite_index);
                let value = sprite
                    .map(|sprite| match field {
                        SpriteWidth => f64::from(sprite.size[0]) * instance.image_xscale,
                        SpriteHeight => f64::from(sprite.size[1]) * instance.image_yscale,
                        SpriteXOffset => sprite.origin[0] * instance.image_xscale,
                        SpriteYOffset => sprite.origin[1] * instance.image_yscale,
                        _ => sprite.frames.len() as f64,
                    })
                    .unwrap_or_default();
                Value::Real(value)
            }
            BBoxLeft | BBoxTop | BBoxRight | BBoxBottom => Value::Real(
                self.bounds(id, [instance.x, instance.y])
                    .map(|rect| match field {
                        BBoxLeft => rect[0],
                        BBoxTop => rect[1],
                        BBoxRight => {
                            if rect[2] > rect[0] {
                                rect[2] - 1.0
                            } else {
                                rect[0]
                            }
                        }
                        _ => {
                            if rect[3] > rect[1] {
                                rect[3] - 1.0
                            } else {
                                rect[1]
                            }
                        }
                    })
                    .unwrap_or_default(),
            ),
        })
    }

    pub fn get_instance_var(&self, id: i32, name: &str) -> Option<Value> {
        if let Some(field) = InstField::from_name(name) {
            return self.get_instance_field(id, field);
        }
        self.instances.get(&id)?.vars.get(name).cloned()
    }

    pub fn alloc_element_id(&mut self) -> i32 {
        let id = self.next_element_id;
        self.next_element_id = self.next_element_id.saturating_add(1);
        id
    }

    #[inline]
    pub(crate) fn set_instance_field(
        &mut self,
        id: i32,
        field: InstField,
        value: Value,
    ) -> Result<()> {
        let layer_depth = if field == InstField::Layer {
            let target_layer = value.id();
            self.layers
                .iter()
                .find(|layer| layer.id == target_layer)
                .map(|layer| f64::from(layer.depth))
        } else {
            None
        };
        let depth_order_changed = match field {
            InstField::Depth => {
                let new_depth = value.real();
                self.instances
                    .get(&id)
                    .is_some_and(|inst| inst.depth != new_depth || inst.layer != -1)
            }
            InstField::Layer => {
                let target_layer = value.id();
                self.instances
                    .get(&id)
                    .is_some_and(|inst| inst.layer != target_layer)
            }
            _ => false,
        };
        let new_depth_order = depth_order_changed.then(|| self.alloc_depth_order());
        let instance = self
            .instances
            .get_mut(&id)
            .ok_or_else(|| Error::new(format!("unknown instance {id}")))?;
        use InstField::*;
        match field {
            X => instance.x = value.real(),
            Y => instance.y = value.real(),
            XStart => instance.xstart = value.real(),
            YStart => instance.ystart = value.real(),
            XPrevious => instance.xprevious = value.real(),
            YPrevious => instance.yprevious = value.real(),
            Depth => {
                instance.depth = value.real();
                instance.layer = -1;
                if let Some(order) = new_depth_order {
                    instance.depth_order = order;
                }
            }
            Layer => {
                instance.layer = value.id();
                if let Some(depth) = layer_depth {
                    instance.depth = depth;
                }
                if let Some(order) = new_depth_order {
                    instance.depth_order = order;
                }
            }
            Direction => {
                instance.direction = value.real();
                let (sin, cos) = instance.direction.to_radians().sin_cos();
                instance.hspeed = cos * instance.speed;
                instance.vspeed = -sin * instance.speed;
            }
            Speed => {
                instance.speed = value.real();
                let (sin, cos) = instance.direction.to_radians().sin_cos();
                instance.hspeed = cos * instance.speed;
                instance.vspeed = -sin * instance.speed;
            }
            HSpeed => {
                instance.hspeed = value.real();
                let (h, v) = (instance.hspeed, instance.vspeed);
                if h != 0.0 || v != 0.0 {
                    instance.direction = (-v).atan2(h).to_degrees().rem_euclid(360.0);
                }
                instance.speed = h.hypot(v);
            }
            VSpeed => {
                instance.vspeed = value.real();
                let (h, v) = (instance.hspeed, instance.vspeed);
                if h != 0.0 || v != 0.0 {
                    instance.direction = (-v).atan2(h).to_degrees().rem_euclid(360.0);
                }
                instance.speed = h.hypot(v);
            }
            Friction => instance.friction = value.real(),
            Gravity => instance.gravity = value.real(),
            GravityDirection => instance.gravity_direction = value.real(),
            SpriteIndex => instance.sprite_index = value.id(),
            MaskIndex => instance.mask_index = value.id(),
            ImageIndex => instance.image_index = value.real(),
            ImageSpeed => instance.image_speed = value.real(),
            ImageXScale => instance.image_xscale = value.real(),
            ImageYScale => instance.image_yscale = value.real(),
            ImageAngle => instance.image_angle = value.real(),
            ImageAlpha => instance.image_alpha = value.real(),
            ImageBlend => instance.image_blend = value.id() as u32 & 0x00ff_ffff,
            Visible => instance.visible = value.truth(),
            Solid => instance.solid = value.truth(),
            Persistent => instance.persistent = value.truth(),
            PathIndex => instance.path_index = value.id(),
            PathPosition => instance.path_position = value.real(),
            PathPositionPrevious => instance.path_positionprevious = value.real(),
            PathSpeed => instance.path_speed = value.real(),
            PathScale => instance.path_scale = value.real(),
            PathOrientation => instance.path_orientation = value.real(),
            PathEndAction => instance.path_endaction = value.id(),
            TimelineIndex => instance.timeline_index = value.id(),
            TimelinePosition => instance.timeline_position = value.real(),
            TimelineSpeed => instance.timeline_speed = value.real(),
            TimelineRunning => instance.timeline_running = value.truth(),
            TimelineLoop => instance.timeline_loop = value.truth(),
            Alarm => {
                if let Value::Array(arr) = value {
                    instance.alarm_array = Some(arr);
                } else {
                    instance.set_alarm(0, value.id());
                }
            }
            Id | ObjectIndex => {
                return Err(Error::new(format!("read-only instance property {field:?}")));
            }
            SpriteWidth | SpriteHeight | SpriteXOffset | SpriteYOffset | ImageNumber | BBoxLeft
            | BBoxTop | BBoxRight | BBoxBottom | InstanceCount | InSequence | SequenceInstance
            | DrawnBySequence => {}
        }
        Ok(())
    }

    pub fn set_instance_var(&mut self, id: i32, name: Arc<str>, value: Value) -> Result<()> {
        if let Some(field) = InstField::from_name(&name) {
            return self.set_instance_field(id, field, value);
        }
        let instance = self
            .instances
            .get_mut(&id)
            .ok_or_else(|| Error::new(format!("unknown instance {id}")))?;
        instance.vars.insert(name, value);
        Ok(())
    }

    pub(crate) fn get_builtin_field(
        &self,
        var: BuiltinVar,
        context: &Context,
        info: &GameInfo,
    ) -> Option<Value> {
        use BuiltinVar::*;
        Some(match var {
            Room => Value::Int(self.room),
            RoomFirst => self
                .variables
                .get("room_first")
                .cloned()
                .unwrap_or(Value::Int(0)),
            RoomLast => self
                .variables
                .get("room_last")
                .cloned()
                .unwrap_or(Value::Int(self.assets.rooms.len() as i32 - 1)),
            RoomWidth => Value::Int(self.room_asset().map(|room| room.width).unwrap_or(0) as i32),
            RoomHeight => Value::Int(self.room_asset().map(|room| room.height).unwrap_or(0) as i32),
            RoomCaption => Value::Text(Arc::from(
                self.render
                    .window_caption
                    .as_deref()
                    .unwrap_or(&info.display_name),
            )),
            RoomPersistent => Value::Bool(self.room_asset().is_some_and(|r| r.persistent)),
            RoomSpeed | Fps | FpsReal => Value::Real(self.fps),
            DeltaTime => Value::Real(
                self.delta_time_us
                    .unwrap_or_else(|| 1_000_000.0 / self.fps.max(1.0)),
            ),
            CurrentTime => Value::Real(self.ticks as f64 * (1000.0 / self.fps)),
            CurrentYear | CurrentMonth | CurrentDay | CurrentWeekday | CurrentHour
            | CurrentMinute | CurrentSecond => {
                let (y, m, d, hh, mm, ss, wday, _) = crate::builtins::now_datetime_parts();
                Value::Int(match var {
                    CurrentYear => y,
                    CurrentMonth => m,
                    CurrentDay => d,
                    CurrentWeekday => wday,
                    CurrentHour => hh,
                    CurrentMinute => mm,
                    _ => ss,
                })
            }
            InstanceCount => Value::Int(self.active_count as i32),
            InstanceId => Value::array(
                self.order
                    .iter()
                    .copied()
                    .filter(|id| {
                        !self.deactivated.contains(id) && !self.pending_destroy.contains(id)
                    })
                    .map(Value::Int)
                    .collect(),
            ),
            KeyboardLastKey => Value::Int(self.input.last),
            KeyboardKey => Value::Int(self.input.down.iter().next_back().copied().unwrap_or(0)),
            KeyboardLastChar => Value::Text(Arc::from(self.input.last_char.as_str())),
            KeyboardString => Value::Text(Arc::from(self.input.keyboard_string.as_str())),
            MouseX => Value::Real(self.mouse_world_pos()[0]),
            MouseY => Value::Real(self.mouse_world_pos()[1]),
            MouseButton => Value::Int(
                self.input
                    .mouse_down
                    .iter()
                    .next_back()
                    .copied()
                    .unwrap_or(0),
            ),
            MouseLastButton => Value::Int(self.input.mouse_last_button),
            OsType => Value::Int(self.target_os),
            OsBrowser | BrowserNotABrowser => Value::Int(-1),
            OsDevice => Value::Int(-1),
            OsVersion => Value::Int(0),
            PointerNull | PointerInvalid | Undefined => Value::Undefined,
            ApplicationSurface => Value::Int(if self.render.application_surface_enabled {
                0
            } else {
                -1
            }),
            AudioBusMain => self
                .audio_buses
                .get(&0)
                .cloned()
                .unwrap_or_else(|| make_audio_bus_struct(0)),
            WorkingDirectory | ProgramDirectory | TempDirectory | GameSaveId => {
                let directory = match var {
                    ProgramDirectory => &self.bundle_root,
                    GameSaveId => &self.save_root,
                    _ => &self.root,
                };
                Value::Text(Arc::from(format!(
                    "{}{sep}",
                    directory.display(),
                    sep = std::path::MAIN_SEPARATOR
                )))
            }
            GameDisplayName => Value::Text(info.display_name.clone()),
            GameProjectName => Value::Text(info.name.clone()),
            GameId => Value::Int(info.game_id as i32),
            EventType => Value::Int(context.event.map(|(_, k, _)| k as i32).unwrap_or(0)),
            EventNumber => Value::Int(context.event.map(|(_, _, s)| s as i32).unwrap_or(0)),
            EventObject => Value::Int(context.event.map(|(o, _, _)| o as i32).unwrap_or(-1)),
            EventAction => Value::Int(0),
            Score => Value::Real(self.score),
            Lives => Value::Real(self.lives),
            Health => Value::Real(self.health),
            DebugMode => Value::Bool(false),
            DisplayAA => Value::Int(0),
            AsyncLoad => Value::Int(self.async_load),
            ViewEnabled => return self.variables.get("view_enabled").cloned(),
            ViewVisible => return self.variables.get("view_visible").cloned(),
            ViewXView => return self.variables.get("view_xview").cloned(),
            ViewYView => return self.variables.get("view_yview").cloned(),
            ViewWView => return self.variables.get("view_wview").cloned(),
            ViewHView => return self.variables.get("view_hview").cloned(),
            ViewXPort => return self.variables.get("view_xport").cloned(),
            ViewYPort => return self.variables.get("view_yport").cloned(),
            ViewWPort => return self.variables.get("view_wport").cloned(),
            ViewHPort => return self.variables.get("view_hport").cloned(),
            ViewCamera => return self.variables.get("view_camera").cloned(),
            ViewCurrent => return self.variables.get("view_current").cloned(),
            ViewSurfaceId => return self.variables.get("view_surface_id").cloned(),
            BackgroundColor => return self.variables.get("background_color").cloned(),
            BackgroundShowColor => return self.variables.get("background_showcolor").cloned(),
        })
    }

    pub fn get_builtin_var(&self, name: &str) -> Option<Value> {
        if name == "audio_bus_main" {
            return self.audio_buses.get(&0).cloned();
        }
        self.variables.get(name).cloned()
    }

    pub(crate) fn set_builtin_field(&mut self, var: BuiltinVar, value: &Value) -> Result<bool> {
        use BuiltinVar::*;
        match var {
            Room => self.next_room = Some(value.id()),
            RoomSpeed => {
                if !value.real().is_finite() || !(1.0..=1000.0).contains(&value.real()) {
                    return Err(Error::new("room_speed must be between 1 and 1000"));
                }
                self.fps = value.real();
            }
            RoomCaption => self.render.window_caption = Some(value.to_string()),
            RoomPersistent => {
                if let Some(room) = self.assets.rooms.get_mut(self.room as usize) {
                    room.persistent = value.truth();
                }
            }
            KeyboardLastKey => self.input.last = value.id(),
            KeyboardLastChar => self.input.last_char = value.to_string(),
            KeyboardString => self.input.keyboard_string = value.to_string(),
            MouseButton => {
                self.input.mouse_down.clear();
                let b = value.id();
                if b > 0 {
                    self.input.mouse_down.insert(b);
                }
            }
            MouseLastButton => self.input.mouse_last_button = value.id(),
            Score => self.score = value.real(),
            Lives => self.lives = value.real(),
            Health => self.health = value.real(),
            ViewEnabled => {
                self.variables
                    .insert(Arc::from("view_enabled"), value.clone());
            }
            ViewVisible => {
                self.variables
                    .insert(Arc::from("view_visible"), value.clone());
            }
            ViewXView => {
                self.variables
                    .insert(Arc::from("view_xview"), value.clone());
            }
            ViewYView => {
                self.variables
                    .insert(Arc::from("view_yview"), value.clone());
            }
            ViewWView => {
                self.variables
                    .insert(Arc::from("view_wview"), value.clone());
            }
            ViewHView => {
                self.variables
                    .insert(Arc::from("view_hview"), value.clone());
            }
            ViewXPort => {
                self.variables
                    .insert(Arc::from("view_xport"), value.clone());
            }
            ViewYPort => {
                self.variables
                    .insert(Arc::from("view_yport"), value.clone());
            }
            ViewWPort => {
                self.variables
                    .insert(Arc::from("view_wport"), value.clone());
            }
            ViewHPort => {
                self.variables
                    .insert(Arc::from("view_hport"), value.clone());
            }
            ViewCamera => {
                self.variables
                    .insert(Arc::from("view_camera"), value.clone());
            }
            ViewCurrent => {
                self.variables
                    .insert(Arc::from("view_current"), value.clone());
            }
            ViewSurfaceId => {
                self.variables
                    .insert(Arc::from("view_surface_id"), value.clone());
            }
            BackgroundColor => {
                self.variables
                    .insert(Arc::from("background_color"), value.clone());
            }
            BackgroundShowColor => {
                self.variables
                    .insert(Arc::from("background_showcolor"), value.clone());
            }
            ApplicationSurface => {
                self.variables
                    .insert(Arc::from("application_surface"), value.clone());
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub fn set_builtin_var(&mut self, name: &str, value: &Value) -> Result<bool> {
        match BuiltinVar::from_name(name) {
            Some(var) => self.set_builtin_field(var, value),
            None => Ok(false),
        }
    }

    pub fn mouse_world_pos(&self) -> [f64; 2] {
        let [mx, my] = self.input.mouse_pos;
        let views = self.visible_viewports();
        if let Some(view) = views.first() {
            let [vx, vy, vw, vh] = view.rect;
            let [px, py, pw, ph] = view.port;
            if pw > 0.0 && ph > 0.0 {
                return [vx + (mx - px) * (vw / pw), vy + (my - py) * (vh / ph)];
            }
        }
        [mx, my]
    }

    pub fn sync_camera_to_views(&mut self, camera_id: i32) {
        let Some(cam) = self.render.cameras.get(&camera_id) else {
            return;
        };
        let (cx, cy, cw, ch) = (cam.x, cam.y, cam.width, cam.height);
        for index in 0..8 {
            if self.view_camera(index) == camera_id {
                for (name, val) in [
                    ("view_xview", cx),
                    ("view_yview", cy),
                    ("view_wview", cw),
                    ("view_hview", ch),
                ] {
                    if let Some(Value::Array(arr)) = self.variables.get(name) {
                        let mut arr = arr.borrow_mut();
                        if index < arr.len() {
                            arr[index] = Value::Real(val);
                        }
                    }
                }
            }
        }
    }

    #[inline]
    pub(super) fn instance_sprite(&self, instance: &Instance) -> Option<&crate::graphics::Sprite> {
        let mask = instance.mask_index;
        self.assets.graphics.sprite(if mask < 0 {
            instance.sprite_index
        } else {
            mask
        })
    }

    #[inline]
    pub(super) fn sprite_collision_bounds(sprite: &crate::graphics::Sprite) -> [f64; 4] {
        // Legacy GMS1/2 sprites sometimes store exclusive right == width or
        // bottom == height (e.g. Kris's 19x38 sprites have bbox_bottom = 38),
        // which adds an extra scaled row and softlocks tight diagonal stairs.
        // Intentionally extended manual hitboxes (right > width or
        // bottom > height, e.g. spr_queenart_red_middlepoint 40x60 with
        // bbox_bottom = 69) must NOT be clamped.
        let w = sprite.size[0] as i32;
        let h = sprite.size[1] as i32;
        let right = if w > 0 && sprite.bounds[2] == w && sprite.bounds[0] < w {
            w - 1
        } else {
            sprite.bounds[2]
        };
        let bottom = if h > 0 && sprite.bounds[3] == h && sprite.bounds[1] < h {
            h - 1
        } else {
            sprite.bounds[3]
        };
        [
            f64::from(sprite.bounds[0]),
            f64::from(sprite.bounds[1]),
            f64::from(right) + 1.0,
            f64::from(bottom) + 1.0,
        ]
    }

    #[inline]
    pub fn instance_bounds(&self, instance: &Instance, position: [f64; 2]) -> Option<[f64; 4]> {
        let sprite = self.instance_sprite(instance)?;
        let xscale = instance.image_xscale;
        let yscale = instance.image_yscale;
        let [bl, bt, br, bb] = Self::sprite_collision_bounds(sprite);
        let lx0 = (bl - sprite.origin[0]) * xscale;
        let lx1 = (br - sprite.origin[0]) * xscale;
        let ly0 = (bt - sprite.origin[1]) * yscale;
        let ly1 = (bb - sprite.origin[1]) * yscale;
        if instance.image_angle == 0.0 {
            return Some([
                position[0] + lx0.min(lx1),
                position[1] + ly0.min(ly1),
                position[0] + lx0.max(lx1),
                position[1] + ly0.max(ly1),
            ]);
        }
        let (sin, cos) = instance.image_angle.to_radians().sin_cos();
        let mut min_x = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for lx in [lx0, lx1] {
            for ly in [ly0, ly1] {
                let wx = position[0] + lx * cos + ly * sin;
                let wy = position[1] - lx * sin + ly * cos;
                min_x = min_x.min(wx);
                max_x = max_x.max(wx);
                min_y = min_y.min(wy);
                max_y = max_y.max(wy);
            }
        }
        Some([min_x, min_y, max_x, max_y])
    }

    #[inline]
    pub fn bounds(&self, id: i32, position: [f64; 2]) -> Option<[f64; 4]> {
        let instance = self.instances.get(&id)?;
        self.instance_bounds(instance, position)
    }

    #[inline]
    pub(super) fn instance_collider(
        &self,
        instance: &Instance,
        position: [f64; 2],
    ) -> Option<Collider<'_>> {
        let sprite = self.instance_sprite(instance)?;
        let xscale = instance.image_xscale;
        let yscale = instance.image_yscale;
        if xscale == 0.0 || yscale == 0.0 {
            return None;
        }
        let local_bounds = Self::sprite_collision_bounds(sprite);
        let lx0 = (local_bounds[0] - sprite.origin[0]) * xscale;
        let lx1 = (local_bounds[2] - sprite.origin[0]) * xscale;
        let ly0 = (local_bounds[1] - sprite.origin[1]) * yscale;
        let ly1 = (local_bounds[3] - sprite.origin[1]) * yscale;
        let (sin, cos, aabb, corners) = if instance.image_angle == 0.0 {
            let min_x = position[0] + lx0.min(lx1);
            let max_x = position[0] + lx0.max(lx1);
            let min_y = position[1] + ly0.min(ly1);
            let max_y = position[1] + ly0.max(ly1);
            (
                0.0,
                1.0,
                [min_x, min_y, max_x, max_y],
                [
                    [min_x, min_y],
                    [max_x, min_y],
                    [max_x, max_y],
                    [min_x, max_y],
                ],
            )
        } else {
            let (sin, cos) = instance.image_angle.to_radians().sin_cos();
            let p0 = [
                position[0] + lx0 * cos + ly0 * sin,
                position[1] - lx0 * sin + ly0 * cos,
            ];
            let p1 = [
                position[0] + lx1 * cos + ly0 * sin,
                position[1] - lx1 * sin + ly0 * cos,
            ];
            let p2 = [
                position[0] + lx1 * cos + ly1 * sin,
                position[1] - lx1 * sin + ly1 * cos,
            ];
            let p3 = [
                position[0] + lx0 * cos + ly1 * sin,
                position[1] - lx0 * sin + ly1 * cos,
            ];
            let min_x = p0[0].min(p1[0]).min(p2[0]).min(p3[0]);
            let max_x = p0[0].max(p1[0]).max(p2[0]).max(p3[0]);
            let min_y = p0[1].min(p1[1]).min(p2[1]).min(p3[1]);
            let max_y = p0[1].max(p1[1]).max(p2[1]).max(p3[1]);
            (sin, cos, [min_x, min_y, max_x, max_y], [p0, p1, p2, p3])
        };
        let kind = if sprite.sep_masks == 1 && !sprite.masks.is_empty() {
            let mask_idx = if sprite.masks.len() == 1 {
                0
            } else {
                ((instance.image_index + 1e-9).floor() as i64).rem_euclid(sprite.masks.len() as i64)
                    as usize
            };
            let stride = (sprite.size[0] as usize).div_ceil(8);
            ColliderKind::Precise {
                mask: &sprite.masks[mask_idx],
                stride,
                width: sprite.size[0] as i32,
                height: sprite.size[1] as i32,
                pos: position,
                origin: sprite.origin,
                inv_xscale: 1.0 / xscale,
                inv_yscale: 1.0 / yscale,
                min_abs_scale: xscale.abs().min(yscale.abs()),
                sin,
                cos,
            }
        } else if (sprite.sep_masks == 2 || sprite.sep_masks == 0) && instance.image_angle != 0.0 {
            ColliderKind::Obb {
                corners,
                pos: position,
                origin: sprite.origin,
                inv_xscale: 1.0 / xscale,
                inv_yscale: 1.0 / yscale,
                sin,
                cos,
                local_bounds,
                rect_mask: sprite.sep_masks == 0,
            }
        } else {
            ColliderKind::Aabb
        };
        Some(Collider { aabb, kind })
    }

    #[inline]
    pub fn instances_collide(
        &self,
        a: &Instance,
        pos_a: [f64; 2],
        b: &Instance,
        pos_b: [f64; 2],
    ) -> bool {
        let Some(ca) = self.instance_collider(a, pos_a) else {
            return false;
        };
        let Some(cb) = self.instance_collider(b, pos_b) else {
            return false;
        };
        ca.intersects(&cb)
    }

    pub fn instance_collision(
        &self,
        id: i32,
        position: [f64; 2],
        selector: i32,
        solid: bool,
    ) -> Option<i32> {
        if !self.has_any_for_selector(selector) {
            return None;
        }
        let source = self.instances.get(&id)?;
        let src_collider = self.instance_collider(source, position)?;
        if selector >= INSTANCE_BASE {
            if selector == id {
                return None;
            }
            let target = self.instances.get(&selector)?;
            if solid && !target.solid {
                return None;
            }
            return self
                .instance_collider(target, [target.x, target.y])
                .filter(|c| src_collider.intersects(c))
                .map(|_| selector);
        }
        self.order.iter().copied().find(|&other_id| {
            other_id != id
                && self.matches(other_id, selector)
                && self.instances.get(&other_id).is_some_and(|target| {
                    if solid && !target.solid {
                        return false;
                    }
                    self.instance_collider(target, [target.x, target.y])
                        .is_some_and(|c| src_collider.intersects(&c))
                })
        })
    }

    pub fn instance_collision_list(
        &self,
        id: i32,
        position: [f64; 2],
        selector: i32,
        solid: bool,
    ) -> Vec<i32> {
        if !self.has_any_for_selector(selector) {
            return Vec::new();
        }
        let Some(source) = self.instances.get(&id) else {
            return Vec::new();
        };
        let Some(src_collider) = self.instance_collider(source, position) else {
            return Vec::new();
        };
        if selector >= INSTANCE_BASE {
            if selector == id {
                return Vec::new();
            }
            let Some(target) = self.instances.get(&selector) else {
                return Vec::new();
            };
            if solid && !target.solid {
                return Vec::new();
            }
            return if self
                .instance_collider(target, [target.x, target.y])
                .is_some_and(|c| src_collider.intersects(&c))
            {
                vec![selector]
            } else {
                Vec::new()
            };
        }
        self.order
            .iter()
            .copied()
            .filter(|&other_id| {
                other_id != id
                    && self.matches(other_id, selector)
                    && self.instances.get(&other_id).is_some_and(|target| {
                        if solid && !target.solid {
                            return false;
                        }
                        self.instance_collider(target, [target.x, target.y])
                            .is_some_and(|c| src_collider.intersects(&c))
                    })
            })
            .collect()
    }

    pub fn collision_shape(
        &self,
        shape: CollisionShape,
        selector: i32,
        exclude: Option<i32>,
        precise: bool,
    ) -> Option<i32> {
        if !self.has_any_for_selector(selector) {
            return None;
        }
        if selector >= INSTANCE_BASE {
            if Some(selector) == exclude {
                return None;
            }
            let instance = self.instances.get(&selector)?;
            return self
                .instance_collider(instance, [instance.x, instance.y])
                .filter(|c| shape.intersects_collider(c, precise))
                .map(|_| selector);
        }
        self.order.iter().copied().find(|&id| {
            Some(id) != exclude
                && self.matches(id, selector)
                && self.instances.get(&id).is_some_and(|instance| {
                    self.instance_collider(instance, [instance.x, instance.y])
                        .is_some_and(|c| shape.intersects_collider(&c, precise))
                })
        })
    }

    pub fn collision_shape_list(
        &self,
        shape: CollisionShape,
        selector: i32,
        exclude: Option<i32>,
        precise: bool,
    ) -> Vec<i32> {
        if !self.has_any_for_selector(selector) {
            return Vec::new();
        }
        if selector >= INSTANCE_BASE {
            if Some(selector) == exclude {
                return Vec::new();
            }
            let Some(instance) = self.instances.get(&selector) else {
                return Vec::new();
            };
            return if self
                .instance_collider(instance, [instance.x, instance.y])
                .is_some_and(|c| shape.intersects_collider(&c, precise))
            {
                vec![selector]
            } else {
                Vec::new()
            };
        }
        self.order
            .iter()
            .copied()
            .filter(|&id| {
                Some(id) != exclude
                    && self.matches(id, selector)
                    && self.instances.get(&id).is_some_and(|instance| {
                        self.instance_collider(instance, [instance.x, instance.y])
                            .is_some_and(|c| shape.intersects_collider(&c, precise))
                    })
            })
            .collect()
    }

    pub(super) fn resolve_under_base(base: &Path, path: &Path) -> Option<PathBuf> {
        let candidate = if path.is_absolute() {
            path.to_path_buf()
        } else if path.components().all(|component| {
            matches!(
                component,
                Component::Normal(_) | Component::ParentDir | Component::CurDir
            )
        }) {
            base.join(path)
        } else {
            return None;
        };
        match crate::vfs::canonicalize(&candidate) {
            Ok(path) => Some(path),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound && !candidate.is_symlink() => {
                let mut tail = Vec::new();
                let mut cur = candidate.as_path();
                loop {
                    if let Ok(canon) = crate::vfs::canonicalize(cur) {
                        let mut full = canon;
                        for part in tail.into_iter().rev() {
                            full.push(part);
                        }
                        break Some(full);
                    }
                    tail.push(cur.file_name()?.to_os_string());
                    cur = cur.parent()?;
                }
            }
            Err(_) => None,
        }
    }

    pub(super) fn is_allowed_path(&self, resolved: &Path) -> bool {
        resolved.starts_with(&self.save_root)
            || resolved.starts_with(&self.bundle_root)
            || resolved.starts_with(&self.root)
    }

    pub fn file_path(&self, name: &str) -> Option<PathBuf> {
        let name = name.replace('\\', "/");
        let path = Path::new(&name);
        let resolved = Self::resolve_under_base(&self.save_root, path)?;
        self.is_allowed_path(&resolved).then_some(resolved)
    }

    pub fn read_path(&self, name: &str) -> Option<PathBuf> {
        let normalized = name.replace('\\', "/");
        let path = Path::new(&normalized);
        // 1. Check shared save directory first (shadows bundled or legacy chapter-local saves).
        if let Some(save_candidate) = Self::resolve_under_base(&self.save_root, path) {
            if self.is_allowed_path(&save_candidate) && crate::vfs::is_file(&save_candidate) {
                return Some(save_candidate);
            }
        }
        // 2. Check chapter game directory directly.
        if !path.is_absolute() {
            if let Some(root_candidate) = Self::resolve_under_base(&self.root, path) {
                if self.is_allowed_path(&root_candidate) && crate::vfs::is_file(&root_candidate) {
                    return Some(root_candidate);
                }
            }
        }
        // 3. Case-insensitive search across save_root, root, and bundle_root.
        let trimmed = normalized.trim_start_matches('/');
        for base in [&self.save_root, &self.root, &self.bundle_root] {
            if let Some(found) = resolve_path_ci(base, trimmed) {
                if let Ok(canon) = crate::vfs::canonicalize(&found) {
                    if self.is_allowed_path(&canon) && crate::vfs::is_file(&canon) {
                        return Some(canon);
                    }
                }
            }
        }
        None
    }

    pub fn dir_exists(&self, name: &str) -> bool {
        let normalized = name.replace('\\', "/");
        let path = Path::new(&normalized);
        for base in [&self.save_root, &self.root, &self.bundle_root] {
            if let Some(resolved) = Self::resolve_under_base(base, path) {
                if self.is_allowed_path(&resolved) && crate::vfs::is_dir(&resolved) {
                    return true;
                }
            }
        }
        false
    }

    pub fn list_dir_merged(&self, dir: &str) -> Vec<String> {
        let mut seen = std::collections::BTreeSet::new();
        let mut out = Vec::new();
        let bases: [&Path; 2] = [&self.save_root, &self.root];
        for base in bases {
            let target = if dir.is_empty() {
                Some(base.to_path_buf())
            } else {
                let normalized = dir.replace('\\', "/");
                Self::resolve_under_base(base, Path::new(&normalized))
                    .filter(|p| self.is_allowed_path(p))
            };
            if let Some(target) = target {
                if let Ok(names) = crate::vfs::read_dir_names(&target) {
                    for name in names {
                        if seen.insert(name.to_ascii_lowercase()) {
                            out.push(name);
                        }
                    }
                }
            }
        }
        out
    }

    pub(crate) fn draw_with(
        &mut self,
        draw: impl FnOnce(
            &Graphics,
            &mut Canvas,
            Option<&crate::shaders::PreparedShader<'_>>,
        ) -> Result<()>,
    ) -> Result<()> {
        let shader = crate::shaders::prepare_shader(
            &self.assets.graphics,
            &self.assets.shader_names,
            &self.render,
            self.canvas.as_ref(),
        );
        let screen = if self.drawing_to_window {
            &mut self.presented
        } else {
            &mut self.canvas
        };
        if let Some(target) = self.render.draw_target(screen.as_mut()) {
            draw(&self.assets.graphics, target, shader.as_ref())?;
        }
        Ok(())
    }

    pub fn paint_sprite(&mut self, style: SpriteDraw) -> Result<()> {
        if self.needs_gpu_batch() {
            if let Some(batch) = self.build_sprite_gpu_batch(&style, None, None, false) {
                if self.dispatch_gpu_batch(batch) {
                    return Ok(());
                }
            }
        }
        self.draw_with(|graphics, target, shader| graphics.draw_shaded(target, &style, shader))
    }

    pub fn paint_stretched(&mut self, style: SpriteDraw, dest_size: [f64; 2]) -> Result<()> {
        if self.needs_gpu_batch() {
            if let Some(batch) = self.build_sprite_gpu_batch(&style, Some(dest_size), None, false) {
                if self.dispatch_gpu_batch(batch) {
                    return Ok(());
                }
            }
        }
        self.draw_with(|graphics, target, shader| {
            graphics.draw_stretched_shaded(target, &style, dest_size, shader)
        })
    }

    pub fn paint_part(&mut self, rect: [f64; 4], style: SpriteDraw) -> Result<()> {
        if self.needs_gpu_batch() {
            if let Some(batch) = self.build_sprite_gpu_batch(&style, None, Some(rect), false) {
                if self.dispatch_gpu_batch(batch) {
                    return Ok(());
                }
            }
        }
        self.draw_with(|graphics, target, shader| {
            graphics.draw_part_shaded(target, rect, &style, shader)
        })
    }

    pub fn paint_background(&mut self, rect: [f64; 4], style: SpriteDraw) -> Result<()> {
        if self.needs_gpu_batch() {
            if let Some(batch) = self.build_sprite_gpu_batch(&style, None, Some(rect), true) {
                if self.dispatch_gpu_batch(batch) {
                    return Ok(());
                }
            }
        }
        self.draw_with(|graphics, target, shader| {
            graphics.draw_background_shaded(target, rect, &style, shader)
        })
    }

    pub fn paint_tiled(&mut self, style: SpriteDraw, background: bool) -> Result<()> {
        if self.needs_gpu_batch() {
            let (size, origin) = if background {
                match self.assets.graphics.background_size(style.id) {
                    Some(sz) => (sz.map(f64::from), [0.0; 2]),
                    None => return Ok(()),
                }
            } else {
                match self.assets.graphics.sprite(style.id) {
                    Some(sp) => (sp.size.map(f64::from), sp.origin),
                    None => return Ok(()),
                }
            };
            let step = [
                (size[0] * style.scale[0]).abs(),
                (size[1] * style.scale[1]).abs(),
            ];
            if step[0] > 0.0 && step[1] > 0.0 && step[0].is_finite() && step[1].is_finite() {
                let visible = self
                    .canvas_target()
                    .map(|c| c.visible_rect())
                    .unwrap_or([0.0, 0.0, size[0], size[1]]);
                let shift = [
                    origin[0] * style.scale[0] - (size[0] * style.scale[0]).min(0.0),
                    origin[1] * style.scale[1] - (size[1] * style.scale[1]).min(0.0),
                ];
                let start = [
                    visible[0] + (style.position[0] - shift[0] - visible[0]).rem_euclid(step[0])
                        - step[0],
                    visible[1] + (style.position[1] - shift[1] - visible[1]).rem_euclid(step[1])
                        - step[1],
                ];
                let nx = ((visible[2] / step[0]).ceil() as usize).min(256);
                let ny = ((visible[3] / step[1]).ceil() as usize).min(256);
                if self.uses_gpu_custom_shader() {
                    let mut all_ok = true;
                    for y in 0..ny + 2 {
                        for x in 0..nx + 2 {
                            let mut tile_style = style.clone();
                            tile_style.position = [
                                start[0] + x as f64 * step[0] + shift[0],
                                start[1] + y as f64 * step[1] + shift[1],
                            ];
                            let batch = if background {
                                self.build_sprite_gpu_batch(
                                    &tile_style,
                                    None,
                                    Some([0.0, 0.0, size[0], size[1]]),
                                    true,
                                )
                            } else {
                                self.build_sprite_gpu_batch(&tile_style, None, None, false)
                            };
                            if let Some(b) = batch {
                                if !self.dispatch_gpu_batch(b) {
                                    all_ok = false;
                                    break;
                                }
                            }
                        }
                        if !all_ok {
                            break;
                        }
                    }
                    if all_ok {
                        return Ok(());
                    }
                } else if self.render.gpu_recording {
                    for y in 0..ny + 2 {
                        for x in 0..nx + 2 {
                            let mut tile_style = style.clone();
                            tile_style.position = [
                                start[0] + x as f64 * step[0] + shift[0],
                                start[1] + y as f64 * step[1] + shift[1],
                            ];
                            let batch = if background {
                                self.build_sprite_gpu_batch(
                                    &tile_style,
                                    None,
                                    Some([0.0, 0.0, size[0], size[1]]),
                                    true,
                                )
                            } else {
                                self.build_sprite_gpu_batch(&tile_style, None, None, false)
                            };
                            if let Some(b) = batch {
                                self.render.gpu_frame.push_draw(b);
                            }
                        }
                    }
                }
            }
        }
        self.draw_with(|graphics, target, shader| {
            graphics.draw_tiled_shaded(target, style, background, shader)
        })
    }

    pub fn paint_sprite_pos(
        &mut self,
        id: i32,
        frame: f64,
        corners: [[f64; 2]; 4],
        alpha: f64,
    ) -> Result<()> {
        if self.needs_gpu_batch() {
            if let Some(tex) = self.assets.graphics.sprite_texture_ref(id, frame) {
                let uvs8 = self.assets.graphics.texture_uvs(tex, None);
                let uvs = [
                    [uvs8[0], uvs8[1]],
                    [uvs8[2], uvs8[1]],
                    [uvs8[2], uvs8[3]],
                    [uvs8[0], uvs8[3]],
                ];
                let c = Color::WHITE.rgba(alpha);
                if let Some(batch) = self.build_gpu_quad_batch(corners, uvs, [c; 4], Some(tex)) {
                    if self.dispatch_gpu_batch(batch) {
                        return Ok(());
                    }
                }
            }
        }
        self.draw_with(|graphics, target, shader| {
            graphics.draw_sprite_pos_shaded(target, id, frame, corners, alpha, shader)
        })
    }

    pub fn paint_clear(&mut self, color: Color, alpha: f64) {
        if self.render.gpu_recording {
            let (target_id, target_size) = self.active_gpu_target_info();
            let c = color.rgba(alpha);
            self.render.gpu_frame.push_clear(
                target_id,
                target_size,
                [
                    f32::from(c[0]) / 255.0,
                    f32::from(c[1]) / 255.0,
                    f32::from(c[2]) / 255.0,
                    f32::from(c[3]) / 255.0,
                ],
                true,
            );
        }
        if let Some(canvas) = self.canvas_target() {
            canvas.clear(color, alpha);
        }
    }

    pub fn paint_circle_filled(
        &mut self,
        center: [f64; 2],
        radius: f64,
        colors: [[u8; 4]; 2],
    ) -> Result<()> {
        if !radius.is_finite() || radius < 0.0 {
            return Ok(());
        }
        if self.needs_gpu_batch() && radius > 0.0 {
            let (target_id, target_size) = self.active_gpu_target_info();
            if let Some(canvas) = self.active_canvas_ref() {
                let viewport = [0.0, 0.0, target_size.0 as f32, target_size.1 as f32];
                let clip = canvas.clip_rect();
                let scissor = if clip[0] > 0
                    || clip[1] > 0
                    || clip[2] < target_size.0 as i32
                    || clip[3] < target_size.1 as i32
                {
                    let x = clip[0].max(0) as u32;
                    let y = clip[1].max(0) as u32;
                    let w = (clip[2] - clip[0]).max(1) as u32;
                    let h = (clip[3] - clip[1]).max(1) as u32;
                    Some([x, y, w, h])
                } else {
                    None
                };
                let (world, view, proj) = if canvas.has_matrices_3d() {
                    let cam_mats = self
                        .render
                        .cameras
                        .get(&self.render.active_camera)
                        .map(|c| (c.view_matrix, c.projection_matrix))
                        .unwrap_or((None, None));
                    let w = crate::gpu_cmd::f64_mat_to_f32(&self.render.matrices[2]);
                    let v = crate::gpu_cmd::f64_mat_to_f32(
                        &cam_mats.0.unwrap_or(self.render.matrices[0]),
                    );
                    let p = if let Some(pm) = cam_mats.1 {
                        crate::gpu_cmd::f64_mat_to_f32(&pm)
                    } else if self.render.matrices[1] != crate::render_state::IDENTITY_MATRIX {
                        crate::gpu_cmd::f64_mat_to_f32(&self.render.matrices[1])
                    } else {
                        crate::gpu_cmd::projection_2d_to_mat4(
                            canvas.projection_forward(),
                            target_size.0,
                            target_size.1,
                        )
                    };
                    (w, v, p)
                } else {
                    (
                        crate::gpu_cmd::identity_f32(),
                        crate::gpu_cmd::identity_f32(),
                        crate::gpu_cmd::projection_2d_to_mat4(
                            canvas.projection_forward(),
                            target_size.0,
                            target_size.1,
                        ),
                    )
                };
                let steps = (self.circle_precision.clamp(4, 64) as usize).max(if radius >= 64.0 {
                    48
                } else {
                    24
                });
                let c0 = [
                    f32::from(colors[0][0]) / 255.0,
                    f32::from(colors[0][1]) / 255.0,
                    f32::from(colors[0][2]) / 255.0,
                    f32::from(colors[0][3]) / 255.0,
                ];
                let c1 = [
                    f32::from(colors[1][0]) / 255.0,
                    f32::from(colors[1][1]) / 255.0,
                    f32::from(colors[1][2]) / 255.0,
                    f32::from(colors[1][3]) / 255.0,
                ];
                let center_v = crate::gpu_cmd::GpuVertex {
                    pos: [center[0] as f32, center[1] as f32, 0.0],
                    uv: [0.5, 0.5],
                    color: c0,
                    normal: [0.0, 0.0, 1.0],
                };
                let mut vertices = Vec::with_capacity(steps * 3);
                let step_angle = std::f64::consts::TAU / steps as f64;
                for i in 0..steps {
                    let a0 = step_angle * i as f64;
                    let a1 = step_angle * ((i + 1) % steps) as f64;
                    let (s0, cos0) = a0.sin_cos();
                    let (s1, cos1) = a1.sin_cos();
                    let v0 = crate::gpu_cmd::GpuVertex {
                        pos: [
                            (center[0] + cos0 * radius) as f32,
                            (center[1] + s0 * radius) as f32,
                            0.0,
                        ],
                        uv: [(0.5 + 0.5 * cos0) as f32, (0.5 + 0.5 * s0) as f32],
                        color: c1,
                        normal: [0.0, 0.0, 1.0],
                    };
                    let v1 = crate::gpu_cmd::GpuVertex {
                        pos: [
                            (center[0] + cos1 * radius) as f32,
                            (center[1] + s1 * radius) as f32,
                            0.0,
                        ],
                        uv: [(0.5 + 0.5 * cos1) as f32, (0.5 + 0.5 * s1) as f32],
                        color: c1,
                        normal: [0.0, 0.0, 1.0],
                    };
                    vertices.push(center_v);
                    vertices.push(v0);
                    vertices.push(v1);
                }
                let batch = self.finalize_gpu_batch(
                    target_id,
                    target_size,
                    viewport,
                    scissor,
                    world,
                    view,
                    proj,
                    None,
                    crate::gpu_cmd::GpuTopology::TriangleList,
                    vertices,
                    Vec::new(),
                );
                if self.dispatch_gpu_batch(batch) {
                    return Ok(());
                }
            }
        }
        if let Some(canvas) = self.canvas_target() {
            canvas.circle_color(center, radius, false, colors);
        }
        Ok(())
    }

    pub fn paint_rectangle_filled(
        &mut self,
        lo: [f64; 2],
        hi: [f64; 2],
        colors: [[u8; 4]; 4],
    ) -> Result<()> {
        if self.needs_gpu_batch() {
            let corners = [
                [lo[0], lo[1]],
                [hi[0], lo[1]],
                [hi[0], hi[1]],
                [lo[0], hi[1]],
            ];
            let uvs = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
            if let Some(batch) = self.build_gpu_quad_batch(corners, uvs, colors, None) {
                if self.dispatch_gpu_batch(batch) {
                    return Ok(());
                }
            }
        }
        if self.render.current_shader >= 0
            && colors[0] == colors[1]
            && colors[0] == colors[2]
            && colors[0] == colors[3]
        {
            let color = Color(
                u32::from(colors[0][0])
                    | (u32::from(colors[0][1]) << 8)
                    | (u32::from(colors[0][2]) << 16),
            );
            let alpha = f64::from(colors[0][3]) / 255.0;
            self.draw_with(|_, canvas, shader| {
                if let Some(sh) = shader {
                    canvas.rectangle_shaded(lo, hi, false, color, alpha, sh);
                } else {
                    canvas.rectangle(lo, hi, false, color, alpha);
                }
                Ok(())
            })?;
        } else if let Some(canvas) = self.canvas_target() {
            if colors[0] == colors[1] && colors[0] == colors[2] && colors[0] == colors[3] {
                let color = Color(
                    u32::from(colors[0][0])
                        | (u32::from(colors[0][1]) << 8)
                        | (u32::from(colors[0][2]) << 16),
                );
                let alpha = f64::from(colors[0][3]) / 255.0;
                canvas.rectangle(lo, hi, false, color, alpha);
            } else {
                canvas.rectangle_color(lo, hi, colors, false);
            }
        }
        Ok(())
    }

    #[inline]
    pub(crate) fn can_compile_gpu_shader(&mut self, shader_id: i32) -> bool {
        #[cfg(feature = "gpu")]
        {
            if shader_id < 0 {
                return false;
            }
            let Some(raw) = self.assets.shader_sources.get(shader_id as usize) else {
                return false;
            };
            let (Some(vs), Some(fs)) = (raw.best_vertex(), raw.best_fragment()) else {
                return false;
            };
            if let Some(exec) = self.gpu_shader_exec.as_mut() {
                return exec.can_compile_shader(shader_id, &self.assets.shader_sources);
            }
            crate::shader_transpiler::transpile_gm_shader(&raw.name, vs, fs).is_ok()
        }
        #[cfg(not(feature = "gpu"))]
        {
            let _ = shader_id;
            false
        }
    }

    #[inline]
    pub(super) fn uses_gpu_custom_shader(&self) -> bool {
        #[cfg(feature = "gpu")]
        {
            let sid = self.render.current_shader;
            if sid < 0 {
                return false;
            }
            let Some(raw) = self.assets.shader_sources.get(sid as usize) else {
                return false;
            };
            if raw.best_vertex().is_none() || raw.best_fragment().is_none() {
                return false;
            }
            if self.force_gpu_shaders {
                return true;
            }
            self.assets
                .shader_names
                .get(sid as usize)
                .is_none_or(|name| !crate::shaders::is_shader_supported(name))
        }
        #[cfg(not(feature = "gpu"))]
        {
            false
        }
    }

    #[inline]
    pub(super) fn needs_gpu_batch(&self) -> bool {
        self.render.gpu_recording || self.uses_gpu_custom_shader()
    }

    pub(super) fn active_gpu_target_info(&self) -> (i32, (u32, u32)) {
        let target_id = if self.render.has_target() {
            self.render.target_id().max(0)
        } else {
            0
        };
        let target_size = if target_id > 0 {
            self.render
                .surface(target_id)
                .map(Canvas::dimensions)
                .unwrap_or((640, 480))
        } else if self.drawing_to_window {
            self.presented
                .as_ref()
                .map(Canvas::dimensions)
                .unwrap_or((640, 480))
        } else {
            self.canvas
                .as_ref()
                .map(Canvas::dimensions)
                .unwrap_or((640, 480))
        };
        (target_id, target_size)
    }

    pub(super) fn active_canvas_ref(&self) -> Option<&Canvas> {
        if self.render.has_target() && self.render.target_id() > 0 {
            self.render.surface(self.render.target_id())
        } else if self.drawing_to_window {
            self.presented.as_ref()
        } else {
            self.canvas.as_ref()
        }
    }

    pub(super) fn build_gpu_quad_batch(
        &self,
        corners: [[f64; 2]; 4],
        uvs: [[f64; 2]; 4],
        colors: [[u8; 4]; 4],
        texture: Option<TextureRef>,
    ) -> Option<crate::gpu_cmd::GpuDrawBatch> {
        let (target_id, target_size) = self.active_gpu_target_info();
        let canvas = self.active_canvas_ref()?;
        let viewport = [0.0, 0.0, target_size.0 as f32, target_size.1 as f32];
        let clip = canvas.clip_rect();
        let scissor = if clip[0] > 0
            || clip[1] > 0
            || clip[2] < target_size.0 as i32
            || clip[3] < target_size.1 as i32
        {
            let x = clip[0].max(0) as u32;
            let y = clip[1].max(0) as u32;
            let w = (clip[2] - clip[0]).max(1) as u32;
            let h = (clip[3] - clip[1]).max(1) as u32;
            Some([x, y, w, h])
        } else {
            None
        };
        let (world, view, proj) = if canvas.has_matrices_3d() {
            let cam_mats = self
                .render
                .cameras
                .get(&self.render.active_camera)
                .map(|c| (c.view_matrix, c.projection_matrix))
                .unwrap_or((None, None));
            let w = crate::gpu_cmd::f64_mat_to_f32(&self.render.matrices[2]);
            let v = crate::gpu_cmd::f64_mat_to_f32(&cam_mats.0.unwrap_or(self.render.matrices[0]));
            let p = if let Some(pm) = cam_mats.1 {
                crate::gpu_cmd::f64_mat_to_f32(&pm)
            } else if self.render.matrices[1] != crate::render_state::IDENTITY_MATRIX {
                crate::gpu_cmd::f64_mat_to_f32(&self.render.matrices[1])
            } else {
                crate::gpu_cmd::projection_2d_to_mat4(
                    canvas.projection_forward(),
                    target_size.0,
                    target_size.1,
                )
            };
            (w, v, p)
        } else {
            (
                crate::gpu_cmd::identity_f32(),
                crate::gpu_cmd::identity_f32(),
                crate::gpu_cmd::projection_2d_to_mat4(
                    canvas.projection_forward(),
                    target_size.0,
                    target_size.1,
                ),
            )
        };
        let to_v = |idx: usize| crate::gpu_cmd::GpuVertex {
            pos: [corners[idx][0] as f32, corners[idx][1] as f32, 0.0],
            uv: [uvs[idx][0] as f32, uvs[idx][1] as f32],
            color: [
                f32::from(colors[idx][0]) / 255.0,
                f32::from(colors[idx][1]) / 255.0,
                f32::from(colors[idx][2]) / 255.0,
                f32::from(colors[idx][3]) / 255.0,
            ],
            normal: [0.0, 0.0, 1.0],
        };
        let vertices = vec![to_v(0), to_v(1), to_v(2), to_v(0), to_v(2), to_v(3)];
        Some(self.finalize_gpu_batch(
            target_id,
            target_size,
            viewport,
            scissor,
            world,
            view,
            proj,
            texture,
            crate::gpu_cmd::GpuTopology::TriangleList,
            vertices,
            Vec::new(),
        ))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn finalize_gpu_batch(
        &self,
        target_surface: i32,
        target_size: (u32, u32),
        viewport: [f32; 4],
        scissor: Option<[u32; 4]>,
        world: [f32; 16],
        view: [f32; 16],
        proj: [f32; 16],
        texture: Option<TextureRef>,
        topology: crate::gpu_cmd::GpuTopology,
        vertices: Vec<crate::gpu_cmd::GpuVertex>,
        indices: Vec<u32>,
    ) -> crate::gpu_cmd::GpuDrawBatch {
        let raster = self.render.raster_for_draw();
        let shader_id = self.render.current_shader;
        let uniforms = if shader_id >= 0 {
            self.render.shader_uniforms_for(shader_id)
        } else {
            Vec::new()
        };
        let extra_samplers = if shader_id >= 0 {
            self.render.shader_samplers_for(shader_id)
        } else {
            Vec::new()
        };
        let (fog_enabled, fog_color, fog_start, fog_rcp_range) =
            if let Some(fog) = self.render.fog.filter(|f| f.enabled) {
                let c = fog.color.rgba(1.0);
                let range = (fog.end - fog.start) as f32;
                (
                    true,
                    [
                        f32::from(c[0]) / 255.0,
                        f32::from(c[1]) / 255.0,
                        f32::from(c[2]) / 255.0,
                        1.0,
                    ],
                    fog.start as f32,
                    if range.abs() < 1e-6 { 1.0 } else { 1.0 / range },
                )
            } else {
                (false, [0.0; 4], 0.0, 0.0)
            };
        crate::gpu_cmd::GpuDrawBatch {
            target_surface,
            target_size,
            viewport,
            scissor,
            world,
            view,
            proj,
            shader_id,
            uniforms,
            extra_samplers,
            texture,
            linear: raster.linear,
            repeat: raster.repeat,
            fog_enabled,
            fog_color,
            fog_start,
            fog_rcp_range,
            alpha_test: raster.alpha_test,
            alpha_ref: f32::from(raster.alpha_ref) / 255.0,
            state: crate::gpu_cmd::GpuPipelineState::from(raster),
            topology,
            vertices,
            indices,
        }
    }

    pub(super) fn build_sprite_gpu_batch(
        &self,
        style: &SpriteDraw,
        dest_size: Option<[f64; 2]>,
        part: Option<[f64; 4]>,
        background: bool,
    ) -> Option<crate::gpu_cmd::GpuDrawBatch> {
        if style.id < 0 || style.scale.contains(&0.0) || !style.scale.iter().all(|n| n.is_finite())
        {
            return None;
        }
        let graphics = &self.assets.graphics;
        let (tex, local_rect, uvs, origin, scale) = if background {
            let bg = graphics.background(style.id)?;
            let page = graphics.page_item(bg.page)?;
            let item = if let Some(rect) = part {
                crate::graphics::page_region(page, rect)?
            } else {
                *page
            };
            let (tw, th) = graphics.texture_page_dimensions(item.texture)?;
            let (tw, th) = (tw.max(1) as f64, th.max(1) as f64);
            let u0 = item.source[0] / tw;
            let v0 = item.source[1] / th;
            let u1 = (item.source[0] + item.source[2]) / tw;
            let v1 = (item.source[1] + item.source[3]) / th;
            (
                TextureRef::PageItem(bg.page),
                item.target,
                [[u0, v0], [u1, v0], [u1, v1], [u0, v1]],
                [0.0, 0.0],
                style.scale,
            )
        } else {
            let sprite = graphics.sprite(style.id)?;
            // Let nine-slice sprites use the existing CPU path when scaled.
            if sprite.nineslice.as_ref().is_some_and(|ns| ns.enabled)
                && (dest_size.is_some() || style.scale != [1.0, 1.0])
            {
                return None;
            }
            let (scale, origin, effective_part) = if let Some(ds) = dest_size {
                let [w, h] = sprite.size.map(f64::from);
                if w <= 0.0 || h <= 0.0 {
                    return None;
                }
                ([ds[0] / w, ds[1] / h], [0.0, 0.0], Some([0.0, 0.0, w, h]))
            } else if part.is_some() {
                (style.scale, [0.0, 0.0], part)
            } else {
                (style.scale, sprite.origin, None)
            };
            if let Some(frames) = graphics.dynamic_sprite_frames(style.id) {
                if frames.is_empty() {
                    return None;
                }
                let (fw, fh) = frames[0].dimensions();
                let (fw, fh) = (f64::from(fw.max(1)), f64::from(fh.max(1)));
                let [sx, sy, sw, sh] = effective_part.unwrap_or([0.0, 0.0, fw, fh]);
                let u0 = sx / fw;
                let v0 = sy / fh;
                let u1 = (sx + sw) / fw;
                let v1 = (sy + sh) / fh;
                (
                    TextureRef::DynamicSprite(style.id),
                    [0.0, 0.0, sw, sh],
                    [[u0, v0], [u1, v0], [u1, v1], [u0, v1]],
                    origin,
                    scale,
                )
            } else {
                let tex = graphics.sprite_texture_ref(style.id, style.frame)?;
                let TextureRef::PageItem(ptr) = tex else {
                    return None;
                };
                let page = graphics.page_item(ptr)?;
                let item = if let Some(rect) = effective_part {
                    crate::graphics::page_region(page, rect)?
                } else {
                    *page
                };
                let (tw, th) = graphics.texture_page_dimensions(item.texture)?;
                let (tw, th) = (tw.max(1) as f64, th.max(1) as f64);
                let u0 = item.source[0] / tw;
                let v0 = item.source[1] / th;
                let u1 = (item.source[0] + item.source[2]) / tw;
                let v1 = (item.source[1] + item.source[3]) / th;
                (
                    tex,
                    item.target,
                    [[u0, v0], [u1, v0], [u1, v1], [u0, v1]],
                    origin,
                    scale,
                )
            }
        };

        let [dx, dy, dw, dh] = local_rect;
        if dw <= 0.0 || dh <= 0.0 {
            return None;
        }
        let lx0 = (dx - origin[0]) * scale[0];
        let lx1 = (dx + dw - origin[0]) * scale[0];
        let ly0 = (dy - origin[1]) * scale[1];
        let ly1 = (dy + dh - origin[1]) * scale[1];
        let [px, py] = style.position;
        let corners = if style.angle == 0.0 {
            [
                [px + lx0, py + ly0],
                [px + lx1, py + ly0],
                [px + lx1, py + ly1],
                [px + lx0, py + ly1],
            ]
        } else {
            let (sin, cos) = style.angle.to_radians().sin_cos();
            let rot = |lx: f64, ly: f64| [px + lx * cos + ly * sin, py - lx * sin + ly * cos];
            [rot(lx0, ly0), rot(lx1, ly0), rot(lx1, ly1), rot(lx0, ly1)]
        };
        let colors = if let Some(grad) = style.gradient {
            grad.colors.map(|c| c.rgba(style.alpha))
        } else {
            [style.blend.rgba(style.alpha); 4]
        };
        self.build_gpu_quad_batch(corners, uvs, colors, Some(tex))
    }

    pub(super) fn build_surface_gpu_batch(
        &self,
        surf_id: i32,
        style: &SpriteDraw,
        part: Option<[f64; 4]>,
    ) -> Option<crate::gpu_cmd::GpuDrawBatch> {
        let (sw, sh) = self.surface(surf_id).map(Canvas::dimensions)?;
        let (sw, sh) = (f64::from(sw.max(1)), f64::from(sh.max(1)));
        let [rx, ry, rw, rh] = part.unwrap_or([0.0, 0.0, sw, sh]);
        if rw <= 0.0 || rh <= 0.0 {
            return None;
        }
        let u0 = rx / sw;
        let v0 = ry / sh;
        let u1 = (rx + rw) / sw;
        let v1 = (ry + rh) / sh;
        let lx0 = 0.0;
        let lx1 = rw * style.scale[0];
        let ly0 = 0.0;
        let ly1 = rh * style.scale[1];
        let [px, py] = style.position;
        let corners = if style.angle == 0.0 {
            [
                [px + lx0, py + ly0],
                [px + lx1, py + ly0],
                [px + lx1, py + ly1],
                [px + lx0, py + ly1],
            ]
        } else {
            let (sin, cos) = style.angle.to_radians().sin_cos();
            let rot = |lx: f64, ly: f64| [px + lx * cos + ly * sin, py - lx * sin + ly * cos];
            [rot(lx0, ly0), rot(lx1, ly0), rot(lx1, ly1), rot(lx0, ly1)]
        };
        let colors = if let Some(grad) = style.gradient {
            grad.colors.map(|c| c.rgba(style.alpha))
        } else {
            [style.blend.rgba(style.alpha); 4]
        };
        self.build_gpu_quad_batch(
            corners,
            [[u0, v0], [u1, v0], [u1, v1], [u0, v1]],
            colors,
            Some(TextureRef::Surface(surf_id)),
        )
    }

    /// Dispatches a GPU draw batch: records it into `gpu_frame` if `gpu_recording` is enabled,
    /// and executes it immediately on the GPU into the target `Canvas` if an auto-transpiled
    /// custom shader is active (returning `true` if the CPU draw should be skipped).
    pub(super) fn dispatch_gpu_batch(&mut self, batch: crate::gpu_cmd::GpuDrawBatch) -> bool {
        if self.render.gpu_recording {
            self.render.gpu_frame.push_draw(batch.clone());
        }
        #[cfg(feature = "gpu")]
        {
            if !self.uses_gpu_custom_shader() {
                return false;
            }
            if self.gpu_shader_exec.is_none() && !self.gpu_shader_init_attempted {
                self.gpu_shader_init_attempted = true;
                self.gpu_shader_exec = crate::gpu::GpuShaderExecutor::new_headless();
            }
            let Some(mut exec) = self.gpu_shader_exec.take() else {
                return false;
            };
            let ok = if self.render.has_target() && self.render.target_id() > 0 {
                let tid = self.render.target_id();
                if let Some(mut dest) = self.render.take_surface(tid) {
                    let app_canvas = self.canvas.as_ref();
                    let render_ref = &self.render;
                    let lookup = |sid: i32| {
                        if sid == 0 && render_ref.application_surface_enabled {
                            app_canvas
                        } else {
                            render_ref.surface(sid)
                        }
                    };
                    let ok = exec.draw_batch_into_canvas(
                        &batch,
                        &mut dest,
                        &self.assets.graphics,
                        &lookup,
                        &self.assets.shader_sources,
                    );
                    self.render.restore_surface(tid, dest);
                    ok
                } else {
                    false
                }
            } else if self.drawing_to_window {
                if let Some(dest) = self.presented.as_mut() {
                    let app_canvas = self.canvas.as_ref();
                    let render_ref = &self.render;
                    let lookup = |sid: i32| {
                        if sid == 0 && render_ref.application_surface_enabled {
                            app_canvas
                        } else {
                            render_ref.surface(sid)
                        }
                    };
                    exec.draw_batch_into_canvas(
                        &batch,
                        dest,
                        &self.assets.graphics,
                        &lookup,
                        &self.assets.shader_sources,
                    )
                } else {
                    false
                }
            } else if let Some(dest) = self.canvas.as_mut() {
                let render_ref = &self.render;
                let lookup = |sid: i32| {
                    if sid == 0 {
                        None
                    } else {
                        render_ref.surface(sid)
                    }
                };
                exec.draw_batch_into_canvas(
                    &batch,
                    dest,
                    &self.assets.graphics,
                    &lookup,
                    &self.assets.shader_sources,
                )
            } else {
                false
            };
            self.gpu_shader_exec = Some(exec);
            ok
        }
        #[cfg(not(feature = "gpu"))]
        {
            let _ = batch;
            false
        }
    }

    pub fn draw_primitives(
        &mut self,
        kind: i32,
        vertices: &[PrimitiveVertex],
        texture: Option<TextureRef>,
        use_subregion: bool,
    ) -> Result<()> {
        if vertices.is_empty() {
            return Ok(());
        }
        if self.needs_gpu_batch() {
            if let Some(batch) = self.build_gpu_primitives_batch(kind, vertices, texture) {
                if self.dispatch_gpu_batch(batch) {
                    return Ok(());
                }
            }
        }
        let shader = crate::shaders::prepare_shader(
            &self.assets.graphics,
            &self.assets.shader_names,
            &self.render,
            self.canvas.as_ref(),
        );
        let surface_copy = match texture {
            Some(TextureRef::Surface(surf_id)) => self.surface(surf_id).map(|s| {
                let (w, h) = s.dimensions();
                (w, h, s.pixels().to_vec())
            }),
            _ => None,
        };
        let screen = if self.drawing_to_window {
            &mut self.presented
        } else {
            &mut self.canvas
        };
        let Some(target) = self.render.draw_target(screen.as_mut()) else {
            return Ok(());
        };
        match texture {
            None => target.draw_primitives_shaded(kind, vertices, None, shader.as_ref()),
            Some(TextureRef::Surface(_)) => {
                if let Some((w, h, pixels)) = &surface_copy {
                    let view = crate::graphics::ImageView {
                        width: *w as usize,
                        height: *h as usize,
                        rgba: pixels,
                    };
                    target.draw_primitives_shaded(
                        kind,
                        vertices,
                        Some((view, [0.0, 0.0, f64::from(*w), f64::from(*h)])),
                        shader.as_ref(),
                    );
                } else {
                    target.draw_primitives_shaded(kind, vertices, None, shader.as_ref());
                }
            }
            Some(tex) => {
                let resolved =
                    self.assets
                        .graphics
                        .resolve_texture_image(tex, None, use_subregion)?;
                target.draw_primitives_shaded(kind, vertices, resolved, shader.as_ref());
            }
        }
        Ok(())
    }

    pub(super) fn build_gpu_primitives_batch(
        &self,
        kind: i32,
        vertices: &[PrimitiveVertex],
        texture: Option<TextureRef>,
    ) -> Option<crate::gpu_cmd::GpuDrawBatch> {
        let (target_id, target_size) = self.active_gpu_target_info();
        let canvas = self.active_canvas_ref()?;
        let viewport = [0.0, 0.0, target_size.0 as f32, target_size.1 as f32];
        let clip = canvas.clip_rect();
        let scissor = if clip[0] > 0
            || clip[1] > 0
            || clip[2] < target_size.0 as i32
            || clip[3] < target_size.1 as i32
        {
            Some([
                clip[0].max(0) as u32,
                clip[1].max(0) as u32,
                (clip[2] - clip[0]).max(1) as u32,
                (clip[3] - clip[1]).max(1) as u32,
            ])
        } else {
            None
        };
        let (world, view, proj) = if canvas.has_matrices_3d() {
            let world = crate::gpu_cmd::f64_mat_to_f32(&self.render.matrices[2]);
            let cam_mats = self
                .render
                .cameras
                .get(&self.render.active_camera)
                .map(|c| (c.view_matrix, c.projection_matrix))
                .unwrap_or((None, None));
            let view =
                crate::gpu_cmd::f64_mat_to_f32(&cam_mats.0.unwrap_or(self.render.matrices[0]));
            let proj = if let Some(p) = cam_mats.1 {
                crate::gpu_cmd::f64_mat_to_f32(&p)
            } else if self.render.matrices[1] != crate::render_state::IDENTITY_MATRIX {
                crate::gpu_cmd::f64_mat_to_f32(&self.render.matrices[1])
            } else {
                crate::gpu_cmd::projection_2d_to_mat4(
                    canvas.projection_forward(),
                    target_size.0,
                    target_size.1,
                )
            };
            (world, view, proj)
        } else {
            (
                crate::gpu_cmd::identity_f32(),
                crate::gpu_cmd::identity_f32(),
                crate::gpu_cmd::projection_2d_to_mat4(
                    canvas.projection_forward(),
                    target_size.0,
                    target_size.1,
                ),
            )
        };

        let gpu_verts: Vec<crate::gpu_cmd::GpuVertex> = vertices
            .iter()
            .map(|v| crate::gpu_cmd::GpuVertex {
                pos: [
                    v.position[0] as f32,
                    v.position[1] as f32,
                    v.position[2] as f32,
                ],
                uv: [v.uv[0] as f32, v.uv[1] as f32],
                color: [
                    f32::from(v.color[0]) / 255.0,
                    f32::from(v.color[1]) / 255.0,
                    f32::from(v.color[2]) / 255.0,
                    f32::from(v.color[3]) / 255.0,
                ],
                normal: [v.normal[0] as f32, v.normal[1] as f32, v.normal[2] as f32],
            })
            .collect();
        if gpu_verts.is_empty() {
            return None;
        }
        let mut indices = Vec::new();
        let topology = if kind == 6 && gpu_verts.len() >= 3 {
            for i in 1..(gpu_verts.len() - 1) {
                indices.push(0);
                indices.push(i as u32);
                indices.push((i + 1) as u32);
            }
            crate::gpu_cmd::GpuTopology::TriangleList
        } else {
            crate::gpu_cmd::GpuTopology::from_gm_primitive(kind)
        };
        Some(self.finalize_gpu_batch(
            target_id,
            target_size,
            viewport,
            scissor,
            world,
            view,
            proj,
            texture,
            topology,
            gpu_verts,
            indices,
        ))
    }

    pub fn create_audio_bus(&mut self) -> Value {
        let id = self.next_audio_bus;
        self.next_audio_bus = self.next_audio_bus.saturating_add(1);
        let bus = make_audio_bus_struct(id);
        self.audio_buses.insert(id, bus.clone());
        bus
    }

    pub fn audio_bus_id(val: &Value) -> i32 {
        match val {
            Value::Struct(s) => s
                .borrow()
                .get("__bus_id")
                .map(Value::id)
                .unwrap_or(0)
                .max(0),
            Value::Int(i) => (*i).max(0),
            Value::Real(r) => (*r as i32).max(0),
            _ => 0,
        }
    }

    pub fn audio_bus_value(&self, id: i32) -> Value {
        self.audio_buses
            .get(&id)
            .or_else(|| self.audio_buses.get(&0))
            .cloned()
            .unwrap_or_else(|| make_audio_bus_struct(0))
    }

    pub fn sync_audio_buses(&mut self) {
        let mut updates = Vec::with_capacity(self.audio_buses.len());
        for (&bus_id, bus_val) in &self.audio_buses {
            let Value::Struct(s) = bus_val else {
                continue;
            };
            let b = s.borrow();
            let gain = b
                .get("gain")
                .map(|v| v.real() as f32)
                .filter(|g| g.is_finite())
                .unwrap_or(1.0)
                .max(0.0);
            let bypass = b.get("bypass").is_some_and(Value::truth);
            let mut effects = [None; 8];
            if let Some(Value::Array(arr)) = b.get("effects") {
                let items = arr.borrow();
                for (slot, item) in items.iter().take(8).enumerate() {
                    effects[slot] = parse_audio_effect_struct(item);
                }
            }
            updates.push((
                bus_id,
                crate::audio::AudioBusConfig {
                    gain,
                    bypass,
                    effects,
                },
            ));
        }
        for (bus_id, cfg) in updates {
            self.audio.sync_bus(bus_id, cfg);
        }
    }

    pub fn paint_text(&mut self, text: &str, position: [f64; 2], layout: [f64; 2]) -> Result<()> {
        self.paint_text_at(text, layout, default_sprite_draw(position))
    }

    pub fn paint_text_at(
        &mut self,
        text: &str,
        layout: [f64; 2],
        placement: SpriteDraw,
    ) -> Result<()> {
        let style = crate::fonts::TextStyle {
            color: self.color,
            alpha: if placement.gradient.is_some() {
                placement.alpha
            } else {
                self.alpha
            },
            ..self.text_style
        };
        self.draw_with(|graphics, target, shader| {
            graphics.draw_text_shaded(target, text, placement, style, layout, shader)
        })
    }

    pub fn canvas_target(&mut self) -> Option<&mut Canvas> {
        let screen = if self.drawing_to_window {
            &mut self.presented
        } else {
            &mut self.canvas
        };
        self.render.draw_target(screen.as_mut())
    }

    pub fn surface(&self, id: i32) -> Option<&Canvas> {
        if id == 0 && self.render.application_surface_enabled {
            self.canvas.as_ref()
        } else {
            self.render.surface(id)
        }
    }

    pub fn surface_mut(&mut self, id: i32) -> Option<&mut Canvas> {
        if id == 0 && self.render.application_surface_enabled {
            self.canvas.as_mut()
        } else {
            self.render.surface_mut(id)
        }
    }

    pub fn surface_draw(
        &mut self,
        id: i32,
        style: SpriteDraw,
        part: Option<[f64; 4]>,
    ) -> Result<()> {
        if self.needs_gpu_batch() {
            let valid_source = if id == 0 {
                self.render.application_surface_enabled
                    && (self.drawing_to_window || self.render.has_target())
            } else {
                self.render.target_id() != id
            };
            if valid_source {
                if let Some(batch) = self.build_surface_gpu_batch(id, &style, part) {
                    if self.dispatch_gpu_batch(batch) {
                        return Ok(());
                    }
                }
            }
        }
        let shader = crate::shaders::prepare_shader(
            &self.assets.graphics,
            &self.assets.shader_names,
            &self.render,
            self.canvas.as_ref(),
        );
        if id == 0 {
            if !self.render.application_surface_enabled
                || !(self.drawing_to_window || self.render.has_target())
            {
                return Ok(());
            }
            let target = self.render.draw_target(self.presented.as_mut());
            if let (Some(source), Some(target)) = (&self.canvas, target) {
                if let Some(part) = part {
                    target.draw_canvas_part_shaded(source, part, &style, shader.as_ref());
                } else {
                    target.draw_canvas_shaded(source, &style, shader.as_ref());
                }
            }
        } else {
            let screen = if self.drawing_to_window {
                &mut self.presented
            } else {
                &mut self.canvas
            };
            self.render
                .surface_draw(screen.as_mut(), id, style, part, shader.as_ref())?;
        }
        Ok(())
    }

    pub fn surface_draw_tiled(&mut self, id: i32, mut style: SpriteDraw) -> Result<()> {
        let Some((sw, sh)) = self.surface(id).map(Canvas::dimensions) else {
            return Ok(());
        };
        let step = [
            (f64::from(sw) * style.scale[0]).abs(),
            (f64::from(sh) * style.scale[1]).abs(),
        ];
        if step.iter().any(|&v| v <= 0.0 || !v.is_finite()) {
            return Ok(());
        }
        let visible = self.canvas_target().map(|c| c.visible_rect()).unwrap_or([
            0.0,
            0.0,
            f64::from(sw),
            f64::from(sh),
        ]);
        let start = [
            visible[0] + (style.position[0] - visible[0]).rem_euclid(step[0]) - step[0],
            visible[1] + (style.position[1] - visible[1]).rem_euclid(step[1]) - step[1],
        ];
        let nx = ((visible[2] / step[0]).ceil() as usize).min(256) + 2;
        let ny = ((visible[3] / step[1]).ceil() as usize).min(256) + 2;
        for y in 0..ny {
            for x in 0..nx {
                style.position = [start[0] + x as f64 * step[0], start[1] + y as f64 * step[1]];
                self.surface_draw(id, style.clone(), None)?;
            }
        }
        Ok(())
    }

    pub fn gui_dimensions(&self, window: (u32, u32)) -> [f64; 2] {
        let [sx, sy, _, _] = self.gui_transform;
        let size = match self.gui_size {
            Some(size) => std::array::from_fn(|i| {
                if size[i] < 0 {
                    [window.0, window.1][i]
                } else {
                    size[i].max(1) as u32
                }
            }),
            None => {
                let (w, h) = self
                    .canvas
                    .as_ref()
                    .map(Canvas::dimensions)
                    .or(self.render.application_size)
                    .filter(|_| self.render.application_surface_enabled)
                    .unwrap_or(window);
                [w, h]
            }
        };
        [f64::from(size[0]) / sx, f64::from(size[1]) / sy]
    }

    pub(super) fn start_frame(&mut self, window: (u32, u32), surface: (u32, u32)) -> Result<()> {
        if self.presented.as_ref().map(Canvas::dimensions) != Some(window) {
            self.presented = Some(Canvas::new(window.0, window.1)?);
        }
        if self.render.application_surface_enabled {
            if self.canvas.as_ref().map(Canvas::dimensions) != Some(surface) {
                self.canvas = Some(Canvas::new(surface.0, surface.1)?);
            }
        } else {
            self.canvas = None;
        }
        let preserve = self.room_asset().is_some_and(|room| room.preserve_display);
        let overwritten_by_scene = self.render.application_surface_enabled
            && self.render.application_surface_draw
            && window == surface;
        let target = self.presented.as_mut().unwrap();
        target.reset_projection();
        if !preserve && !overwritten_by_scene {
            target.clear(Color::BLACK, 1.0);
        }
        self.drawing_to_window = true;
        Ok(())
    }

    pub(super) fn finish_scene(&mut self) {
        self.render.reset_targets();
        self.drawing_to_window = true;
        if let Some(target) = self.presented.as_mut() {
            target.reset_projection();
            if self.render.application_surface_draw {
                if let Some(scene) = self.canvas.as_ref() {
                    target.blit_fit(scene);
                }
            }
        }
    }

    pub(super) fn begin_gui(&mut self) {
        self.render.reset_targets();
        if let Some(size) = self.presented.as_ref().map(Canvas::dimensions) {
            let [w, h] = self.gui_dimensions(size);
            let [_, _, x, y] = self.gui_transform;
            let window = [0.0, 0.0, f64::from(size.0), f64::from(size.1)];
            let rect = [x, y, window[2], window[3]];
            let canvas = self.presented.as_mut().unwrap();
            canvas.set_projection(Projection::view([0.0, 0.0, w, h], rect, 0.0), window);
        }
    }

    #[inline]
    pub(super) fn instance_depth(&self, instance: &Instance) -> f64 {
        let id = instance.layer;
        if id >= 0 {
            if let Some(layer) = self.layers.iter().find(|layer| layer.id == id) {
                return f64::from(layer.depth);
            }
        }
        instance.depth
    }

    pub fn paint_instance(&mut self, id: i32) -> Result<()> {
        let Some(instance) = self.instances.get(&id) else {
            return Ok(());
        };
        let draw = SpriteDraw {
            id: instance.sprite_index,
            frame: instance.image_index,
            position: [instance.x, instance.y],
            scale: [instance.image_xscale, instance.image_yscale],
            angle: instance.image_angle,
            blend: Color(instance.image_blend),
            alpha: instance.image_alpha,
            gradient: None,
        };
        self.paint_sprite(draw)
    }

    pub(super) fn view_value(&self, name: &str, index: usize) -> Option<Value> {
        if let Some(Value::Array(values)) = self.variables.get(name) {
            values.borrow().get(index).cloned()
        } else {
            None
        }
    }

    pub fn view_camera(&self, index: usize) -> i32 {
        self.view_value("view_camera", index)
            .map(|v| v.id())
            .unwrap_or(-1)
    }

    pub fn set_view_camera(&mut self, index: usize, camera: i32) -> Result<()> {
        if index >= 8 {
            return Err(Error::new("invalid view index"));
        }
        let cameras = self
            .variables
            .entry(Arc::from("view_camera"))
            .or_insert_with(|| Value::array(vec![Value::Int(-1); 8]));
        crate::vm::array_set(cameras, index, Value::Int(camera))?;
        self.sync_camera_to_views(camera);
        Ok(())
    }

    pub(super) fn view_enabled(&self, room: &Room) -> bool {
        self.variables
            .get("view_enabled")
            .map(Value::truth)
            .unwrap_or(room.views_enabled)
    }

    pub(super) fn visible_viewports(&self) -> Vec<ActiveView> {
        let Some(room) = self.room_asset() else {
            return Vec::new();
        };
        if !self.view_enabled(room) {
            let rect = [
                0.0,
                0.0,
                f64::from(room.width.max(1)),
                f64::from(room.height.max(1)),
            ];
            return vec![ActiveView {
                index: 0,
                rect,
                port: rect,
                angle: 0.0,
            }];
        }
        (0..8)
            .filter_map(|index| {
                let view = room.views.get(index).copied().unwrap_or_default();
                let visible = self
                    .view_value("view_visible", index)
                    .map(|v| v.truth())
                    .unwrap_or(view.visible);
                if !visible {
                    return None;
                }
                let base = [view.x, view.y, view.width, view.height].map(f64::from);
                let camera = self.render.cameras.get(&self.view_camera(index));
                let mut rect = camera
                    .filter(|camera| camera.width > 0.0 && camera.height > 0.0)
                    .map(|camera| [camera.x, camera.y, camera.width, camera.height])
                    .unwrap_or(base);
                for (i, name) in ["view_xview", "view_yview", "view_wview", "view_hview"]
                    .iter()
                    .enumerate()
                {
                    if let Some(legacy) = self
                        .view_value(name, index)
                        .map(|v| v.real())
                        .filter(|v| *v != base[i] && camera.is_none_or(|_| *v != rect[i]))
                    {
                        if camera.is_none() {
                            rect[i] = legacy;
                        }
                    }
                }
                let base_port = [view.port_x, view.port_y, view.port_width, view.port_height];
                let port = ["view_xport", "view_yport", "view_wport", "view_hport"]
                    .map(|name| self.view_value(name, index).map(|v| v.real()));
                let port = std::array::from_fn(|i| port[i].unwrap_or(f64::from(base_port[i])));
                let angle = camera
                    .map(|camera| camera.angle)
                    .filter(|n| n.is_finite())
                    .unwrap_or_default();
                (rect.iter().chain(&port).all(|n| n.is_finite())
                    && rect[2] > 0.0
                    && rect[3] > 0.0
                    && port[2] > 0.0
                    && port[3] > 0.0)
                    .then_some(ActiveView {
                        index,
                        rect,
                        port,
                        angle,
                    })
            })
            .collect()
    }

    pub(super) fn follow_camera_targets(&mut self) {
        let Some(room) = self.room_asset() else {
            return;
        };
        if !self.view_enabled(room) {
            return;
        }
        let limits = [f64::from(room.width), f64::from(room.height)];
        let mut updated = Vec::new();
        let ids: BTreeSet<i32> = (0..8).map(|index| self.view_camera(index)).collect();
        for id in ids {
            let Some(camera) = self.render.cameras.get(&id) else {
                continue;
            };
            if camera.target < 0 {
                continue;
            }
            let Some(target) = self
                .first(camera.target)
                .and_then(|id| self.instances.get(&id))
            else {
                continue;
            };
            let at = [target.x, target.y];
            let sizes = [camera.width, camera.height];
            let mut view = [camera.x, camera.y];
            if at
                .iter()
                .chain(&sizes)
                .chain(&view)
                .chain(&camera.border)
                .chain(&camera.speed)
                .any(|n| !n.is_finite())
            {
                continue;
            }
            for i in 0..2 {
                let size = sizes[i].max(0.0);
                let border = camera.border[i].clamp(0.0, size * 0.5);
                let lo = at[i] - size + border;
                let hi = (at[i] - border).max(lo);
                let goal = view[i]
                    .clamp(lo, hi)
                    .clamp(0.0, (limits[i] - size).max(0.0));
                let speed = camera.speed[i];
                view[i] += if speed >= 0.0 {
                    (goal - view[i]).clamp(-speed, speed)
                } else {
                    goal - view[i]
                };
            }
            if let Some(camera) = self.render.cameras.get_mut(&id) {
                if [camera.x, camera.y] != view {
                    [camera.x, camera.y] = view;
                    updated.push(id);
                }
            }
        }
        for id in updated {
            self.sync_camera_to_views(id);
        }
    }

    pub(crate) fn view_surface_id(&self, index: usize) -> i32 {
        if let Some(Value::Array(arr)) = self.variables.get("view_surface_id") {
            if let Some(val) = arr.borrow().get(index) {
                return val.id();
            }
        }
        self.render.view_surfaces.get(index).copied().unwrap_or(-1)
    }

    pub(crate) fn set_view_surface_id(&mut self, index: usize, surface_id: i32) {
        if let Some(slot) = self.render.view_surfaces.get_mut(index) {
            *slot = surface_id;
        }
        if let Some(Value::Array(arr)) = self.variables.get("view_surface_id") {
            let mut items = arr.borrow_mut();
            if index >= items.len() {
                items.resize(index + 1, Value::Int(-1));
            }
            items[index] = Value::Int(surface_id);
        } else {
            let mut items = vec![Value::Int(-1); 8.max(index + 1)];
            items[index] = Value::Int(surface_id);
            self.variables
                .insert(Arc::from("view_surface_id"), Value::array(items));
        }
    }

    pub(super) fn begin_view(
        &mut self,
        view: &ActiveView,
        port_extent: (u32, u32),
        full_target: bool,
    ) {
        self.variables
            .insert(Arc::from("view_current"), Value::Int(view.index as i32));
        let Some(room) = self.room_asset() else {
            return;
        };
        let color = self
            .variables
            .get("background_color")
            .map(|color| Color(color.id() as u32))
            .unwrap_or(room.color);
        let clear = self
            .variables
            .get("background_showcolor")
            .map(Value::truth)
            .unwrap_or(room.clear);
        let cam_id = self.view_camera(view.index);
        let cam_mats = self
            .render
            .cameras
            .get(&cam_id)
            .map(|c| (c.view_matrix, c.projection_matrix))
            .unwrap_or((None, None));
        let render_mats = self.render.matrices;
        let d3d_enabled = self.render.d3d_enabled;
        if let Some(canvas) = self.canvas_target() {
            let (w, h) = canvas.dimensions();
            let port = if full_target {
                [0.0, 0.0, f64::from(w), f64::from(h)]
            } else {
                let x = f64::from(w) / f64::from(port_extent.0);
                let y = f64::from(h) / f64::from(port_extent.1);
                [
                    view.port[0] * x,
                    view.port[1] * y,
                    view.port[2] * x,
                    view.port[3] * y,
                ]
            };
            canvas.set_projection(Projection::view(view.rect, port, view.angle), port);
            let has_custom_mat = cam_mats.0.is_some()
                || cam_mats.1.is_some()
                || d3d_enabled
                || render_mats[0] != crate::render_state::IDENTITY_MATRIX
                || render_mats[1] != crate::render_state::IDENTITY_MATRIX
                || render_mats[2] != crate::render_state::IDENTITY_MATRIX;
            if has_custom_mat {
                let world_m = render_mats[2];
                let view_m = cam_mats.0.unwrap_or(render_mats[0]);
                let proj_m = cam_mats.1.unwrap_or_else(|| {
                    if render_mats[1] != crate::render_state::IDENTITY_MATRIX {
                        render_mats[1]
                    } else {
                        let [rx, ry, rw, rh] = view.rect;
                        let rw = if rw.abs() < 1e-6 { 1.0 } else { rw };
                        let rh = if rh.abs() < 1e-6 { 1.0 } else { rh };
                        [
                            2.0 / rw,
                            0.0,
                            0.0,
                            0.0,
                            0.0,
                            -2.0 / rh,
                            0.0,
                            0.0,
                            0.0,
                            0.0,
                            1.0 / 32000.0,
                            0.0,
                            -1.0 - 2.0 * rx / rw,
                            1.0 + 2.0 * ry / rh,
                            0.5,
                            1.0,
                        ]
                    }
                });
                canvas.set_matrices_3d(world_m, view_m, proj_m, port);
            } else {
                canvas.clear_matrices_3d();
            }
            if clear {
                canvas.clear_view(color);
            }
        }
        if clear && self.render.gpu_recording {
            let (target_id, target_size) = self.active_gpu_target_info();
            let c = color.rgba(1.0);
            self.render.gpu_frame.push_clear(
                target_id,
                target_size,
                [
                    f32::from(c[0]) / 255.0,
                    f32::from(c[1]) / 255.0,
                    f32::from(c[2]) / 255.0,
                    1.0,
                ],
                true,
            );
        }
    }
}

pub(super) fn make_audio_bus_struct(id: i32) -> Value {
    let mut fields = crate::value::FxHashMap::default();
    fields.insert(Arc::from("bypass"), Value::Bool(false));
    fields.insert(Arc::from("gain"), Value::Real(1.0));
    fields.insert(
        Arc::from("effects"),
        Value::array(vec![Value::Undefined; 8]),
    );
    fields.insert(Arc::from("__bus_id"), Value::Int(id));
    Value::object(fields)
}

pub(crate) fn make_audio_effect_struct(kind: i32, params: Option<&Value>) -> Value {
    let mut fields = crate::value::FxHashMap::default();
    fields.insert(Arc::from("type"), Value::Int(kind));
    fields.insert(Arc::from("bypass"), Value::Bool(false));
    match kind {
        0 => {
            // Bitcrusher
            fields.insert(Arc::from("gain"), Value::Real(1.0));
            fields.insert(Arc::from("factor"), Value::Real(20.0));
            fields.insert(Arc::from("resolution"), Value::Real(8.0));
            fields.insert(Arc::from("mix"), Value::Real(0.8));
        }
        1 => {
            // Delay
            fields.insert(Arc::from("time"), Value::Real(0.2));
            fields.insert(Arc::from("feedback"), Value::Real(0.5));
            fields.insert(Arc::from("mix"), Value::Real(0.35));
        }
        2 => {
            // Gain
            fields.insert(Arc::from("gain"), Value::Real(0.5));
        }
        3 | 4 => {
            // HPF2 / LPF2
            fields.insert(Arc::from("cutoff"), Value::Real(1500.0));
            fields.insert(Arc::from("q"), Value::Real(1.5));
        }
        5 => {
            // Reverb1
            fields.insert(Arc::from("size"), Value::Real(0.6));
            fields.insert(Arc::from("damp"), Value::Real(0.1));
            fields.insert(Arc::from("mix"), Value::Real(0.35));
        }
        6 => {
            // Tremolo
            fields.insert(Arc::from("rate"), Value::Real(5.0));
            fields.insert(Arc::from("intensity"), Value::Real(1.0));
            fields.insert(Arc::from("offset"), Value::Real(0.0));
            fields.insert(Arc::from("shape"), Value::Int(0));
        }
        7..=9 => {
            // PeakEQ / HiShelf / LoShelf
            fields.insert(Arc::from("freq"), Value::Real(1500.0));
            fields.insert(Arc::from("q"), Value::Real(1.0));
            fields.insert(Arc::from("gain"), Value::Real(1.0));
        }
        _ => {}
    }
    if let Some(Value::Struct(p)) = params {
        for (k, v) in p.borrow().iter() {
            if k.as_ref() != "type" {
                fields.insert(k.clone(), v.clone());
            }
        }
    }
    Value::object(fields)
}

pub(super) fn parse_audio_effect_struct(val: &Value) -> Option<crate::audio::AudioEffectParams> {
    let Value::Struct(s) = val else {
        return None;
    };
    let b = s.borrow();
    if b.get("bypass").is_some_and(Value::truth) {
        return None;
    }
    let f = |key: &str, default: f32| -> f32 {
        b.get(key)
            .map(|v| v.real() as f32)
            .filter(|n| n.is_finite())
            .unwrap_or(default)
    };
    let kind = b.get("type").map(Value::id).unwrap_or(-1);
    Some(match kind {
        0 => crate::audio::AudioEffectParams::Bitcrusher {
            gain: f("gain", 1.0),
            factor: f("factor", 20.0),
            resolution: f("resolution", 8.0),
            mix: f("mix", 0.8),
        },
        1 => crate::audio::AudioEffectParams::Delay {
            time: f("time", 0.2),
            feedback: f("feedback", 0.5),
            mix: f("mix", 0.35),
        },
        2 => crate::audio::AudioEffectParams::Gain {
            gain: f("gain", 0.5),
        },
        3 => crate::audio::AudioEffectParams::Hpf2 {
            cutoff: f("cutoff", 1500.0),
            q: f("q", 1.5),
        },
        4 => crate::audio::AudioEffectParams::Lpf2 {
            cutoff: f("cutoff", 1500.0),
            q: f("q", 1.5),
        },
        5 => crate::audio::AudioEffectParams::Reverb1 {
            size: f("size", 0.6),
            damp: f("damp", 0.1),
            mix: f("mix", 0.35),
        },
        6 => crate::audio::AudioEffectParams::Tremolo {
            rate: f("rate", 5.0),
            intensity: f("intensity", 1.0),
            offset: f("offset", 0.0),
            shape: b.get("shape").map(Value::id).unwrap_or(0),
        },
        7 => crate::audio::AudioEffectParams::PeakEq {
            freq: f("freq", 1500.0),
            q: f("q", 1.0),
            gain: f("gain", 1.0),
        },
        8 => crate::audio::AudioEffectParams::HiShelf {
            freq: f("freq", 1500.0),
            q: f("q", 1.0),
            gain: f("gain", 1.0),
        },
        9 => crate::audio::AudioEffectParams::LoShelf {
            freq: f("freq", 1500.0),
            q: f("q", 1.0),
            gain: f("gain", 1.0),
        },
        _ => return None,
    })
}

pub(super) fn lerp_bgr_u32(c1: u32, c2: u32, t: f64) -> u32 {
    let t = t.clamp(0.0, 1.0);
    let mix = |shift: u32| -> u32 {
        let a = f64::from((c1 >> shift) & 255);
        let b = f64::from((c2 >> shift) & 255);
        ((a + (b - a) * t).round().clamp(0.0, 255.0) as u32) << shift
    };
    mix(0) | mix(8) | mix(16)
}

pub(super) fn shared_save_namespace(name: &str, display_name: &str) -> String {
    let lower_name = name.to_ascii_lowercase();
    let lower_disp = display_name.to_ascii_lowercase();
    if lower_name.contains("deltarune")
        || lower_disp.contains("deltarune")
        || lower_name.contains("survey_program")
        || lower_disp.contains("survey_program")
    {
        return "DELTARUNE".to_string();
    }
    let raw = if !name.trim().is_empty() {
        name.trim()
    } else {
        display_name.trim()
    };
    let clean: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ' ') {
                c
            } else {
                '_'
            }
        })
        .collect::<String>()
        .trim()
        .to_string();
    if clean.is_empty() {
        "gmvm_saves".to_string()
    } else {
        clean
    }
}

pub(super) fn canonicalize_best_effort(path: &Path) -> PathBuf {
    if let Ok(canon) = crate::vfs::canonicalize(path) {
        return canon;
    }
    let mut tail = Vec::new();
    let mut cur = path;
    loop {
        if let Ok(canon) = crate::vfs::canonicalize(cur) {
            let mut full = canon;
            for part in tail.into_iter().rev() {
                full.push(part);
            }
            return full;
        }
        let Some(name) = cur.file_name() else {
            return path.to_path_buf();
        };
        tail.push(name.to_os_string());
        let Some(parent) = cur.parent() else {
            return path.to_path_buf();
        };
        cur = parent;
    }
}

pub(super) fn default_save_root(namespace: &str, fallback: &Path) -> PathBuf {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = fallback;
        PathBuf::from(format!("__gmvm_saves/{namespace}"))
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        if let Some(custom) = std::env::var_os("GMVM_SAVE_DIR").filter(|v| !v.is_empty()) {
            return canonicalize_best_effort(&PathBuf::from(custom));
        }
        let base: Option<PathBuf> = {
            #[cfg(target_os = "windows")]
            {
                std::env::var_os("LOCALAPPDATA")
                    .or_else(|| std::env::var_os("APPDATA"))
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from)
            }
            #[cfg(target_os = "macos")]
            {
                std::env::var_os("HOME")
                    .filter(|v| !v.is_empty())
                    .map(|h| PathBuf::from(h).join("Library").join("Application Support"))
            }
            #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
            {
                std::env::var_os("XDG_DATA_HOME")
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from)
                    .or_else(|| {
                        std::env::var_os("HOME")
                            .filter(|v| !v.is_empty())
                            .map(|h| PathBuf::from(h).join(".local").join("share"))
                    })
            }
        };
        match base {
            Some(dir) => canonicalize_best_effort(&dir.join(namespace)),
            None => canonicalize_best_effort(fallback),
        }
    }
}
