use super::world::*;
use super::*;

impl Vm {
    pub fn read_game(bytes: &[u8]) -> Result<Self> {
        let archive = Archive::parse(bytes)?;
        let program = Program::parse(&archive)?;
        let assets = GameAssets::parse(&archive, &program)?;
        let mut vm = Self::new(program);
        vm.world.assets = assets;
        vm.world.ensure_count_tables();
        if let Ok(id) = i32::try_from(vm.program.info.last_instance) {
            vm.world.next_id = INSTANCE_BASE.max(id.saturating_add(1));
        }
        vm.set_game_directory(PathBuf::from("."));
        vm.world.audio = crate::audio::Audio::parse(&archive, &vm.program.info)?;
        if vm.program.info.version[0] < 2 {
            vm.world.render.forced_depth = Some(0);
        }
        Ok(vm)
    }

    pub fn save_namespace(&self) -> String {
        shared_save_namespace(&self.program.info.name, &self.program.info.display_name)
    }

    pub(super) fn refresh_default_save_root(&mut self) {
        if self.world.save_root_explicit {
            return;
        }
        let ns = self.save_namespace();
        self.world.save_root = default_save_root(&ns, &self.world.root);
    }

    pub fn set_save_directory(&mut self, path: PathBuf) {
        self.world.save_root = canonicalize_best_effort(&path);
        self.world.save_root_explicit = true;
    }

    pub fn save_directory(&self) -> &Path {
        &self.world.save_root
    }

    pub fn set_game_directory(&mut self, path: PathBuf) {
        self.world.root = crate::vfs::canonicalize(&path).unwrap_or(path);
        self.world.bundle_root = self.world.root.clone();
        self.refresh_default_save_root();
    }

    pub fn set_target_os(&mut self, os: i32) {
        self.world.target_os = os;
    }

    pub fn set_vfs_roots(&mut self, root: PathBuf, bundle_root: PathBuf) {
        self.world.root = root;
        self.world.bundle_root = bundle_root;
        self.refresh_default_save_root();
    }

    pub(crate) fn request_game_change(&mut self, directory: &str, arguments: &str) -> Result<()> {
        let directory = directory.replace('\\', "/");
        let trimmed_dir = directory.trim_start_matches('/');
        let resolve_dir = |rel: &str| -> Option<PathBuf> {
            resolve_path_ci(&self.world.root, rel)
                .or_else(|| resolve_path_ci(&self.world.bundle_root, rel))
        };
        let root = if trimmed_dir.is_empty() || trimmed_dir == "." {
            self.world.root.clone()
        } else {
            resolve_dir(trimmed_dir)
                .or_else(|| {
                    if trimmed_dir.contains("_windows") {
                        resolve_dir(&trimmed_dir.replace("_windows", "_mac"))
                    } else if trimmed_dir.contains("_mac") {
                        resolve_dir(&trimmed_dir.replace("_mac", "_windows"))
                    } else {
                        None
                    }
                })
                .unwrap_or_else(|| self.world.root.join(trimmed_dir))
        };
        let root = crate::vfs::canonicalize(&root)
            .map_err(|err| Error::new(format!("game_change directory {directory:?}: {err}")))?;
        if !root.starts_with(&self.world.bundle_root) {
            return Err(Error::new("game_change directory outside the game bundle"));
        }
        let mut parameters = launch_words(arguments)?;
        let game_file = if let Some(index) = parameters.iter().position(|arg| arg == "-game") {
            if index + 1 == parameters.len() {
                return Err(Error::new("game_change -game requires a filename"));
            }
            let raw = parameters[index + 1].replace('\\', "/");
            parameters.drain(index..index + 2);
            raw
        } else {
            String::new()
        };
        let trimmed_file = game_file.trim_start_matches('/');
        let mut candidates: Vec<&str> = Vec::new();
        if !trimmed_file.is_empty() {
            candidates.push(trimmed_file);
        }
        for fallback in ["game.ios", "data.ios", "data.win", "game.unx", "game.droid"] {
            if !candidates.contains(&fallback) {
                candidates.push(fallback);
            }
        }
        let archive_candidate = candidates
            .iter()
            .find_map(|name| {
                resolve_path_ci(&root, name)
                    .or_else(|| resolve_path_ci(&self.world.root, name))
                    .or_else(|| resolve_path_ci(&self.world.bundle_root, name))
                    .filter(|p| crate::vfs::is_file(p))
            })
            .unwrap_or_else(|| {
                root.join(if trimmed_file.is_empty() {
                    "data.win"
                } else {
                    trimmed_file
                })
            });
        let archive = crate::vfs::canonicalize(&archive_candidate)
            .map_err(|err| Error::new(format!("game_change archive {game_file:?}: {err}")))?;
        if !archive.starts_with(&self.world.bundle_root) || !crate::vfs::is_file(&archive) {
            return Err(Error::new("game_change archive outside the game bundle"));
        }
        self.world.pending_game = Some(GameChange {
            archive,
            parameters,
        });
        self.world.ended = true;
        Ok(())
    }

    pub(super) fn change_game_if_requested(&mut self) -> Result<()> {
        let Some(request) = self.world.pending_game.take() else {
            return Ok(());
        };
        let bytes = crate::vfs::read(&request.archive)?;
        let mut next = Self::read_game(&bytes)?;
        self.world.ended = false;
        self.broadcast(7, 3, false)?;
        if let Some(ini) = self.ini.take() {
            ini.close()?;
        }
        next.world.root = request
            .archive
            .parent()
            .unwrap_or(&self.world.root)
            .to_path_buf();
        next.world.bundle_root = self.world.bundle_root.clone();
        next.world.save_root = self.world.save_root.clone();
        next.world.save_root_explicit = self.world.save_root_explicit;
        next.world.target_os = self.world.target_os;
        next.world.launch_args = request.parameters;
        next.world.render.fullscreen = self.world.render.fullscreen;
        next.world.render.display_size = self.world.render.display_size;
        next.world.render.window_size = self.world.render.window_size;
        next.world.render.gpu_recording = self.world.render.gpu_recording;
        next.world.game_generation = self.world.game_generation.saturating_add(1);
        #[cfg(feature = "gpu")]
        {
            if let Some(mut exec) = self.world.gpu_shader_exec.take() {
                exec.reset_asset_caches();
                next.world.gpu_shader_exec = Some(exec);
            }
            next.world.gpu_shader_init_attempted = self.world.gpu_shader_init_attempted;
            next.world.force_gpu_shaders = self.world.force_gpu_shaders;
        }
        next.world.delta_time_us = self.world.delta_time_us;
        next.instruction_limit = self.instruction_limit;
        next.total_instructions = self.total_instructions;
        next.debug_log = std::mem::take(&mut self.debug_log);
        next.trace = self.trace;
        next.start_game()?;
        self.world.audio.handoff_device(&mut next.world.audio);
        *self = next;
        Ok(())
    }

    pub(super) fn restart_game_if_requested(&mut self) -> Result<()> {
        if !self.world.restart_requested {
            return Ok(());
        }
        self.world.restart_requested = false;
        self.broadcast(7, 3, false)?;
        self.world.audio.clear();
        self.world.activate_all();
        for id in self.world.order.clone() {
            self.destroy_instance(id, false, 0)?;
        }
        self.world.remove_destroyed();
        self.world.room = -1;
        self.world.next_room = None;
        self.world.render.application_size = None;
        self.world.ticks = 0;
        self.time_sources.clear();
        let first = self.program.info.room_order.first().copied().unwrap_or(0);
        self.change_room(first)
    }

    pub fn start_game(&mut self) -> Result<()> {
        self.world.ensure_count_tables();
        let order = self.program.info.room_order.clone();
        let room = order.first().copied().unwrap_or(0);
        self.world
            .variables
            .insert(Arc::from("room_first"), Value::Int(room));
        if let Some(&last) = order.last() {
            self.world
                .variables
                .insert(Arc::from("room_last"), Value::Int(last));
        }
        self.run_initializers()?;
        self.change_room(room)
    }

    pub fn set_gpu_recording(&mut self, enabled: bool) {
        self.world.render.gpu_recording = enabled;
    }

    #[cfg(feature = "gpu")]
    pub fn attach_gpu_executor(&mut self, exec: crate::gpu::GpuShaderExecutor) {
        self.world.gpu_shader_exec = Some(exec);
        self.world.gpu_shader_init_attempted = true;
    }

    #[cfg(feature = "gpu")]
    pub fn set_force_gpu_shaders(&mut self, enabled: bool) {
        self.world.force_gpu_shaders = enabled;
    }

    pub fn game_generation(&self) -> u64 {
        self.world.game_generation
    }

    pub fn gpu_frame(&self) -> &crate::gpu_cmd::GpuFrame {
        &self.world.render.gpu_frame
    }

    pub fn prewarm_textures(&self) {
        self.world.assets.graphics.prewarm_textures();
    }

    pub fn graphics(&self) -> &crate::graphics::Graphics {
        &self.world.assets.graphics
    }

    pub fn shader_sources(&self) -> &[crate::shader_transpiler::RawShaderSource] {
        &self.world.assets.shader_sources
    }

    pub fn room_count(&self) -> usize {
        self.world.assets.rooms.len()
    }

    pub fn room_name(&self) -> &str {
        self.world
            .room_asset()
            .map(|r| r.name.as_ref())
            .unwrap_or("")
    }

    pub fn goto_room_index(&mut self, id: i32) -> Result<()> {
        self.world.next_room = Some(id);
        self.world.target_room = id;
        Ok(())
    }

    pub fn frame(&self) -> Option<&Canvas> {
        self.world.presented.as_ref().or(self.world.canvas.as_ref())
    }

    pub fn audio_samples(&self) -> &[f32] {
        self.world.audio.mixed()
    }

    pub fn audio_output(&self) -> crate::AudioOutput {
        self.world.audio.output()
    }

    pub fn use_audio_device_clock(&mut self) {
        self.world.audio.use_device_clock();
    }

    pub fn frame_rate(&self) -> f64 {
        self.world.fps
    }

    pub fn set_delta_time_us(&mut self, microseconds: f64) {
        if microseconds.is_finite() && microseconds >= 0.0 {
            self.world.delta_time_us = Some(microseconds);
        }
    }

    pub fn reset_delta_time(&mut self) {
        self.world.delta_time_us = None;
    }

    pub fn game_location(&self) -> String {
        match self.world.room_asset() {
            Some(room) => format!("{} / {}", self.program.info.display_name, room.name),
            None => self.program.info.display_name.to_string(),
        }
    }

    /// Debug helper: formats the given variables of every instance of `object` (by name or "global").
    pub fn debug_watch(&self, object: &str, vars: &[String]) -> String {
        if object == "global" {
            return vars
                .iter()
                .map(|v| {
                    format!(
                        "{v}={}",
                        self.globals.get(v.as_str()).cloned().unwrap_or_default()
                    )
                })
                .collect::<Vec<_>>()
                .join(" ");
        }
        let Some(&obj) = self.world.assets.names.get(object) else {
            return format!("{object}: unknown");
        };
        let mut out = Vec::new();
        for id in self.world.select(obj) {
            let fields: Vec<String> = vars
                .iter()
                .map(|v| {
                    let val = self.world.get_instance_var(id, v).unwrap_or_default();
                    format!("{v}={val}")
                })
                .collect();
            out.push(format!("{id}[{}]", fields.join(" ")));
        }
        out.join(" | ")
    }

    pub fn debug_instance_var(&self, object: &str, var: &str) -> Vec<(i32, Value)> {
        let Some(&obj) = self.world.assets.names.get(object) else {
            return Vec::new();
        };
        self.world
            .select(obj)
            .into_iter()
            .map(|id| (id, self.world.get_instance_var(id, var).unwrap_or_default()))
            .collect()
    }

    pub fn debug_instance_vars(&self, object: &str) -> Vec<(i32, Vec<(String, Value)>)> {
        let Some(&obj) = self.world.assets.names.get(object) else {
            return Vec::new();
        };
        self.world
            .select(obj)
            .into_iter()
            .filter_map(|id| {
                let inst = self.world.instances.get(&id)?;
                let mut pairs: Vec<(String, Value)> = inst
                    .vars
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.clone()))
                    .collect();
                pairs.sort_by(|a, b| a.0.cmp(&b.0));
                Some((id, pairs))
            })
            .collect()
    }

    pub fn ended(&self) -> bool {
        self.world.ended && self.world.pending_game.is_none()
    }

    pub fn set_launch_args(&mut self, args: Vec<String>) {
        self.world.launch_args = args;
    }

    pub fn enable_gamepads(&mut self) {
        self.world.pads.available = true;
    }

    pub fn update_gamepad(&mut self, slot: i32, name: &str, buttons: [f64; 16], axes: [f64; 4]) {
        self.world.pads.update(slot, name, buttons, axes);
    }

    pub fn remove_gamepad(&mut self, slot: i32) {
        self.world.pads.remove(slot);
    }

    pub fn take_gamepad_feedback(&mut self, slot: i32) -> (Option<(f64, f64)>, Option<[u8; 3]>) {
        self.world.pads.take_feedback(slot)
    }

    pub fn gamepad_vibration(&self, slot: i32) -> (f64, f64) {
        self.world.pads.vibration(slot)
    }

    pub fn stop_gamepad_vibration(&mut self) {
        self.world.pads.stop_all_vibration();
    }

    pub fn key(&mut self, key: i32, down: bool) {
        self.world.input.key(key, down);
    }

    pub fn clear_input(&mut self) {
        self.world.input.clear_all();
    }

    /// Extract a window/tab icon from a sibling `.exe` (PE `RT_GROUP_ICON`) if present,
    /// otherwise fall back to the best icon/logo sprite embedded in `data.win`.
    pub fn game_icon(&self) -> Option<Canvas> {
        let mut search_dirs = Vec::new();
        search_dirs.push(self.world.root.clone());
        if let Some(parent) = self.world.root.parent() {
            if !search_dirs.iter().any(|p| p == parent) {
                search_dirs.push(parent.to_path_buf());
            }
        }
        if !self.world.bundle_root.as_os_str().is_empty()
            && !search_dirs.iter().any(|p| p == &self.world.bundle_root)
        {
            search_dirs.push(self.world.bundle_root.clone());
        }
        let game_name = self.program.info.name.to_ascii_lowercase();
        let display_name = self.program.info.display_name.to_ascii_lowercase();
        for dir in search_dirs {
            let Ok(mut names) = crate::vfs::read_dir_names(&dir) else {
                continue;
            };
            names.retain(|n| n.to_ascii_lowercase().ends_with(".exe"));
            names.sort_by_key(|n| {
                let stem = n
                    .strip_suffix(".exe")
                    .or_else(|| n.strip_suffix(".EXE"))
                    .unwrap_or(n)
                    .to_ascii_lowercase();
                let exact = stem == game_name || stem == display_name;
                (!exact, n.clone())
            });
            for name in names {
                let path = if dir.as_os_str().is_empty() {
                    PathBuf::from(&name)
                } else {
                    dir.join(&name)
                };
                if let Ok(bytes) = crate::vfs::read(&path) {
                    if let Some(icon) = crate::graphics::decode_pe_icon(&bytes) {
                        return Some(icon);
                    }
                }
            }
        }
        self.world.assets.graphics.extract_sprite_icon()
    }

    pub fn mouse_move(&mut self, x: f64, y: f64) {
        self.world.input.mouse_pos = [x, y];
    }

    pub fn mouse_button(&mut self, button: i32, down: bool) {
        self.world.input.mouse_button(button, down);
    }

    pub fn mouse_wheel(&mut self, delta: i32) {
        self.world.input.mouse_wheel += delta;
    }

    pub fn set_display_size(&mut self, width: u32, height: u32) {
        self.world.render.display_size = Some((width.max(1), height.max(1)));
    }

    pub fn display_size(&self) -> (u32, u32) {
        self.world
            .render
            .display_size
            .unwrap_or_else(|| self.window_size())
    }

    pub fn has_explicit_window_size(&self) -> bool {
        self.world.render.window_size.is_some()
    }

    pub fn window_size(&self) -> (u32, u32) {
        if let Some(size) = self.world.render.window_size {
            return size;
        }
        if let Some(size) = self.world.render.application_size {
            return size;
        }
        if let Some(room) = self.world.room_asset() {
            if self.world.view_enabled(room) {
                if let Some(size) = port_extent(&self.world.visible_viewports()) {
                    return size;
                }
            }
        }
        let info = &self.program.info;
        (info.width.max(1), info.height.max(1))
    }

    pub fn window_caption(&self) -> &str {
        self.world
            .render
            .window_caption
            .as_deref()
            .unwrap_or(&self.program.info.display_name)
    }

    pub fn fullscreen(&self) -> bool {
        self.world.render.fullscreen
    }

    pub fn borderless_fullscreen(&self) -> bool {
        self.world.render.borderless_fullscreen
    }

    pub(super) fn change_room(&mut self, room: i32) -> Result<()> {
        self.reset_budget();
        let definition = self
            .world
            .assets
            .rooms
            .get(room as usize)
            .cloned()
            .ok_or_else(|| Error::new(format!("unknown room {room}")))?;
        self.world.next_room = None;
        let first_room = self.world.room < 0;
        let prev_room = self.world.room;
        if !first_room {
            self.broadcast(7, 5, false)?;
            self.world.remove_destroyed();
            let prev_persistent = prev_room != room
                && self
                    .world
                    .assets
                    .rooms
                    .get(prev_room as usize)
                    .is_some_and(|r| r.persistent);
            if prev_persistent {
                let mut saved_instances = Vec::new();
                for id in self.world.order.clone() {
                    if self
                        .world
                        .instances
                        .get(&id)
                        .is_some_and(|instance| !instance.persistent)
                    {
                        let was_deactivated = self.world.deactivated.remove(&id);
                        if let Some(inst) = self.world.instances.remove(&id) {
                            self.world.remove_object_instance(inst.object, id);
                            if !was_deactivated {
                                self.world.sub_active_counts(inst.object);
                            }
                            saved_instances.push((id, inst, was_deactivated));
                        }
                    }
                }
                self.world
                    .order
                    .retain(|id| self.world.instances.contains_key(id));
                let mut view_cameras = Vec::new();
                if let Some(Value::Array(arr)) = self.world.variables.get("view_camera") {
                    for (idx, val) in arr.borrow().iter().enumerate() {
                        let cam_id = val.id();
                        if let Some(cam) = self.world.render.cameras.get(&cam_id) {
                            view_cameras.push((idx, cam.clone()));
                        }
                    }
                }
                let mut view_vars = Vec::new();
                for name in [
                    "view_enabled",
                    "view_visible",
                    "view_xview",
                    "view_yview",
                    "view_wview",
                    "view_hview",
                    "view_xport",
                    "view_yport",
                    "view_wport",
                    "view_hport",
                    "view_surface_id",
                ] {
                    if let Some(val) = self.world.variables.get(name) {
                        view_vars.push((name, val.clone()));
                    }
                }
                let saved_layers = std::mem::take(&mut self.world.layers);
                self.world.persistent_rooms.insert(
                    prev_room,
                    SavedRoomState {
                        instances: saved_instances,
                        layers: saved_layers,
                        view_cameras,
                        view_vars,
                    },
                );
            } else {
                self.world.persistent_rooms.remove(&prev_room);
                for id in self.world.order.clone() {
                    if self
                        .world
                        .instances
                        .get(&id)
                        .is_some_and(|instance| !instance.persistent)
                    {
                        self.destroy_instance(id, false, 0)?;
                    }
                }
                self.world.remove_destroyed();
            }
        }
        self.world.detached_instances.clear();
        self.world
            .method_bound_instances
            .retain(|id| self.world.instances.contains_key(id));
        self.world.activate_all();
        self.world.room = room;
        self.world.variables.remove("background_color");
        self.world.variables.remove("background_showcolor");
        self.world.fps = if self.program.info.fps.is_finite()
            && (1.0..=1000.0).contains(&self.program.info.fps)
        {
            self.program.info.fps
        } else {
            f64::from(definition.speed.clamp(1, 1000))
        };
        self.world.render.view_surfaces = [-1; 8];
        self.world
            .render
            .part_systems
            .retain(|_, sys| sys.persistent);
        for id in self.world.render.room_cameras.drain(..) {
            self.world.render.cameras.remove(&id);
        }
        self.world.render.set_default_camera(Camera {
            width: f64::from(definition.width.max(1)),
            height: f64::from(definition.height.max(1)),
            ..Camera::default()
        });

        if let Some(saved) = self.world.persistent_rooms.remove(&room) {
            self.world.layers = saved.layers;
            let mut camera_ids = vec![Value::Int(-1); 8];
            for (idx, cam) in saved.view_cameras {
                if let Some(slot) = camera_ids.get_mut(idx) {
                    let id = self.world.render.set_room_camera(idx, cam);
                    *slot = Value::Int(id);
                }
            }
            self.world
                .variables
                .insert(Arc::from("view_camera"), Value::array(camera_ids));
            self.world
                .variables
                .insert(Arc::from("view_current"), Value::Int(0));
            for (name, val) in saved.view_vars {
                self.world.variables.insert(Arc::from(name), val);
            }
            for (id, inst, was_deactivated) in saved.instances {
                if self.world.instances.contains_key(&id) {
                    continue;
                }
                let obj = inst.object;
                self.world.destroyed_instances.remove(&id);
                self.world.instances.insert(id, inst);
                self.world.order.push(id);
                self.world.push_object_instance(obj, id);
                if was_deactivated {
                    self.world.deactivated.insert(id);
                } else {
                    self.world.add_active_counts(obj);
                }
            }
            self.broadcast(7, 4, false)?;
            return Ok(());
        }

        self.world.layers = definition.layers;
        let mut camera_ids = vec![Value::Int(-1); 8];
        for (idx, slot) in camera_ids.iter_mut().enumerate() {
            if let Some(view) = definition.views.get(idx) {
                let width = if view.width > 0 {
                    f64::from(view.width)
                } else {
                    f64::from(definition.width.max(1))
                };
                let height = if view.height > 0 {
                    f64::from(view.height)
                } else {
                    f64::from(definition.height.max(1))
                };
                let id = self.world.render.set_room_camera(
                    idx,
                    Camera {
                        x: f64::from(view.x),
                        y: f64::from(view.y),
                        width,
                        height,
                        target: view.target,
                        border: view.border.map(f64::from),
                        speed: view.speed.map(f64::from),
                        ..Camera::default()
                    },
                );
                *slot = Value::Int(id);
            } else if idx == 0 {
                let id = self.world.render.set_room_camera(
                    0,
                    Camera {
                        width: f64::from(definition.width.max(1)),
                        height: f64::from(definition.height.max(1)),
                        ..Camera::default()
                    },
                );
                *slot = Value::Int(id);
            }
        }
        self.world
            .variables
            .insert(Arc::from("view_camera"), Value::array(camera_ids));
        self.world.variables.insert(
            Arc::from("view_enabled"),
            Value::Bool(definition.views_enabled),
        );
        self.world
            .variables
            .insert(Arc::from("view_current"), Value::Int(0));
        let views: [View; 8] =
            std::array::from_fn(|i| definition.views.get(i).copied().unwrap_or_default());
        for (name, values) in [
            ("view_visible", views.map(|v| Value::Bool(v.visible))),
            ("view_xview", views.map(|v| Value::Int(v.x))),
            ("view_yview", views.map(|v| Value::Int(v.y))),
            ("view_wview", views.map(|v| Value::Int(v.width))),
            ("view_hview", views.map(|v| Value::Int(v.height))),
            ("view_xport", views.map(|v| Value::Int(v.port_x))),
            ("view_yport", views.map(|v| Value::Int(v.port_y))),
            ("view_wport", views.map(|v| Value::Int(v.port_width))),
            ("view_hport", views.map(|v| Value::Int(v.port_height))),
            ("view_surface_id", [const { Value::Int(-1) }; 8]),
        ] {
            self.world
                .variables
                .insert(Arc::from(name), Value::array(values.into()));
        }
        if self.world.render.application_size.is_none() {
            let active_views = self.world.visible_viewports();
            let fallback = if definition.width > 0 && definition.height > 0 {
                (definition.width, definition.height)
            } else {
                self.window_size()
            };
            let extent = port_extent(&active_views).unwrap_or(fallback);
            self.world.render.application_size = Some(extent);
        }
        let mut created = Vec::with_capacity(definition.placements.len());
        for placement in definition.placements {
            if self.world.instances.contains_key(&placement.id) {
                continue;
            }
            self.insert_instance(placement)?;
            created.push(placement);
        }
        for placement in created {
            self.create_events(placement, 0)?;
        }
        if first_room {
            self.broadcast(7, 2, false)?;
        }
        if let Some(code) = definition.creation {
            let dummy = Receiver::Struct(Default::default());
            let context = Context {
                this: dummy.clone(),
                other: dummy,
                event: None,
            };
            self.run_code(code, context, Vec::new(), 0)?;
        }
        self.broadcast(7, 4, false)?;
        Ok(())
    }

    pub(super) fn insert_instance(&mut self, placement: Placement) -> Result<()> {
        let object = self
            .world
            .assets
            .objects
            .get(placement.obj as usize)
            .ok_or_else(|| Error::new(format!("unknown object {}", placement.obj)))?;
        if self.world.instances.len() >= MAX_INSTANCES
            || placement.id < INSTANCE_BASE
            || self.world.instances.contains_key(&placement.id)
        {
            return Err(Error::new(format!(
                "cannot allocate instance {}",
                placement.id
            )));
        }
        let [x, y] = placement.position;
        let mut inst = Instance {
            object: placement.obj,
            x,
            y,
            xstart: x,
            ystart: y,
            xprevious: x,
            yprevious: y,
            hspeed: 0.0,
            vspeed: 0.0,
            speed: 0.0,
            direction: 0.0,
            friction: 0.0,
            gravity: 0.0,
            gravity_direction: 270.0,
            sprite_index: object.sprite,
            mask_index: object.mask,
            image_index: placement.image_index,
            image_speed: placement.image_speed,
            image_xscale: placement.scale[0],
            image_yscale: placement.scale[1],
            image_angle: placement.rotation,
            image_alpha: f64::from(placement.color >> 24) / 255.0,
            image_blend: placement.color & 0x00ff_ffff,
            depth: f64::from(placement.depth.unwrap_or(object.depth)),
            depth_order: 0,
            layer: placement.layer.unwrap_or(-1),
            visible: object.visible,
            solid: object.solid,
            persistent: object.persistent,
            path_index: -1,
            path_position: 0.0,
            path_positionprevious: 0.0,
            path_speed: 0.0,
            path_scale: 1.0,
            path_orientation: 0.0,
            path_endaction: 0,
            path_origin: [0.0, 0.0],
            path_anchor: [0.0, 0.0],
            timeline_index: -1,
            timeline_position: 0.0,
            timeline_speed: 1.0,
            timeline_running: false,
            timeline_loop: false,
            alarm: [-1; 12],
            alarm_array: None,
            vars: FxHashMap::default(),
        };
        inst.depth_order = self.world.alloc_depth_order();
        self.world.destroyed_instances.remove(&placement.id);
        self.world.instances.insert(placement.id, inst);
        self.world.order.push(placement.id);
        self.world.push_object_instance(placement.obj, placement.id);
        self.world.add_active_counts(placement.obj);
        self.world.next_id = self.world.next_id.max(placement.id.saturating_add(1));
        Ok(())
    }

    pub(crate) fn spawn(
        &mut self,
        x: f64,
        y: f64,
        object: i32,
        layer: Option<(i32, i32)>,
        depth: usize,
    ) -> Result<i32> {
        self.spawn_with_vars(x, y, object, layer, None, depth)
    }

    pub(crate) fn spawn_with_vars(
        &mut self,
        x: f64,
        y: f64,
        object: i32,
        layer: Option<(i32, i32)>,
        var_struct: Option<crate::value::Struct>,
        depth: usize,
    ) -> Result<i32> {
        let id = self.world.next_id;
        let placement = Placement {
            obj: object,
            id,
            position: [x, y],
            scale: [1.0, 1.0],
            rotation: 0.0,
            color: 0xff_ff_ff_ff,
            image_index: 0.0,
            image_speed: 1.0,
            pre_create: None,
            creation: None,
            depth: layer.map(|(_, depth)| depth),
            layer: layer.map(|(id, _)| id),
        };
        self.insert_instance(placement)?;
        if let Some((layer_id, _)) = layer {
            if layer_id >= 0 {
                if let Some(target_layer) = self.world.layers.iter_mut().find(|l| l.id == layer_id)
                {
                    if let LayerData::Instances(instances) = &mut target_layer.data {
                        instances.push(id);
                    }
                }
            }
        }
        self.create_events_with_vars(placement, var_struct, depth)?;
        Ok(id)
    }

    pub(crate) fn copy_instance(
        &mut self,
        src_id: i32,
        perform_event: bool,
        depth: usize,
    ) -> Result<i32> {
        let Some(mut copied) = self
            .world
            .instances
            .get(&src_id)
            .map(Instance::clone_for_copy)
        else {
            return Ok(-4);
        };
        if self.world.instances.len() >= MAX_INSTANCES {
            return Err(Error::new("cannot allocate copied instance"));
        }
        copied.depth_order = self.world.alloc_depth_order();
        let new_id = self.world.next_id;
        let obj = copied.object;
        let layer_id = copied.layer;
        self.world.destroyed_instances.remove(&new_id);
        self.world.instances.insert(new_id, copied);
        self.world.order.push(new_id);
        self.world.push_object_instance(obj, new_id);
        self.world.add_active_counts(obj);
        self.world.next_id = self.world.next_id.max(new_id.saturating_add(1));
        if layer_id >= 0 {
            if let Some(target_layer) = self.world.layers.iter_mut().find(|l| l.id == layer_id) {
                if let LayerData::Instances(instances) = &mut target_layer.data {
                    instances.push(new_id);
                }
            }
        }
        if perform_event {
            self.dispatch(new_id, new_id, 0, 0, depth)?;
        }
        Ok(new_id)
    }

    pub(super) fn create_events(&mut self, placement: Placement, depth: usize) -> Result<()> {
        self.create_events_with_vars(placement, None, depth)
    }

    pub(super) fn create_events_with_vars(
        &mut self,
        placement: Placement,
        var_struct: Option<crate::value::Struct>,
        depth: usize,
    ) -> Result<()> {
        let id = placement.id;
        if !self.world.instances.contains_key(&id) || self.world.pending_destroy.contains(&id) {
            return Ok(());
        }
        self.dispatch(id, id, 14, 0, depth)?;
        if let Some(code) = placement.pre_create {
            if !self.world.instances.contains_key(&id) || self.world.pending_destroy.contains(&id) {
                return Ok(());
            }
            self.run_code(code, Context::instance(id), Vec::new(), depth)?;
        }
        if let Some(vars) = var_struct {
            if self.world.instances.contains_key(&id) && !self.world.pending_destroy.contains(&id) {
                let entries: Vec<(Arc<str>, Value)> = {
                    let borrowed = vars.borrow();
                    borrowed
                        .fields
                        .iter()
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect()
                };
                for (name, val) in entries {
                    self.world.set_instance_var(id, name, val)?;
                }
            }
        }
        if !self.world.instances.contains_key(&id) || self.world.pending_destroy.contains(&id) {
            return Ok(());
        }
        self.dispatch(id, id, 0, 0, depth)?;
        if let Some(code) = placement.creation {
            if !self.world.instances.contains_key(&id) || self.world.pending_destroy.contains(&id) {
                return Ok(());
            }
            self.run_code(code, Context::instance(id), Vec::new(), depth)?;
        }
        Ok(())
    }

    pub(crate) fn destroy_instance(
        &mut self,
        id: i32,
        run_destroy: bool,
        depth: usize,
    ) -> Result<()> {
        if !self.world.instances.contains_key(&id)
            || self.world.pending_destroy.contains(&id)
            || !self.world.destroying.insert(id)
        {
            return Ok(());
        }
        let result = (|| {
            if run_destroy {
                self.dispatch(id, id, 1, 0, depth)?;
            }
            self.dispatch(id, id, 12, 0, depth)
        })();
        self.world.destroying.remove(&id);
        result?;
        if self.world.pending_destroy.insert(id) && !self.world.deactivated.contains(&id) {
            if let Some(obj) = self.world.instances.get(&id).map(|i| i.object) {
                self.world.sub_active_counts(obj);
            }
        }
        if self.execution_depth == 0 {
            self.world.remove_destroyed();
        }
        Ok(())
    }

    #[inline]
    pub(super) fn event(
        &self,
        object: i32,
        kind: u32,
        subtype: u32,
    ) -> Option<(usize, Arc<[usize]>)> {
        self.world
            .assets
            .objects
            .get(object as usize)?
            .resolved_events
            .get(&(kind, subtype))
            .map(|(owner, codes)| (*owner, codes.clone()))
    }

    #[inline]
    pub(super) fn has_event(&self, object: i32, kind: u32, subtype: u32) -> bool {
        self.world
            .assets
            .objects
            .get(object as usize)
            .is_some_and(|obj| obj.resolved_events.contains_key(&(kind, subtype)))
    }

    pub(crate) fn dispatch(
        &mut self,
        id: i32,
        other: i32,
        kind: u32,
        subtype: u32,
        depth: usize,
    ) -> Result<()> {
        let Some(object) = self.world.instances.get(&id).map(|i| i.object) else {
            return Ok(());
        };
        let Some((owner, codes)) = self.event(object, kind, subtype) else {
            return Ok(());
        };
        let context = Context {
            this: Receiver::Instance(id),
            other: Receiver::Instance(other),
            event: Some((owner, kind, subtype)),
        };
        for &code in codes.iter() {
            self.run_code(code, context.clone(), Vec::new(), depth)?;
        }
        Ok(())
    }

    pub(crate) fn dispatch_from(
        &mut self,
        mut context: Context,
        object: i32,
        kind: u32,
        subtype: u32,
        depth: usize,
    ) -> Result<()> {
        if let Some((owner, codes)) = self.event(object, kind, subtype) {
            context.event = Some((owner, kind, subtype));
            for &code in codes.iter() {
                self.run_code(code, context.clone(), Vec::new(), depth)?;
            }
        }
        Ok(())
    }

    pub(super) fn has_active_event_listener(&self, kind: u32, subtype: u32) -> bool {
        let Some(objs) = self.world.assets.event_objects.get(&(kind, subtype)) else {
            return false;
        };
        objs.iter()
            .any(|&obj| self.world.object_counts.get(obj).copied().unwrap_or(0) > 0)
    }

    pub(super) fn collect_broadcast_targets(
        &self,
        kind: u32,
        subtype: u32,
        visible_only: bool,
    ) -> Vec<i32> {
        // For non-draw events, GameMaker dispatches per-object (in object index order, and in
        // creation order within each object). Iterating only objects registered for (kind, subtype)
        // with active instances also avoids scanning unrelated static room instances (walls, etc.).
        if kind != 8 {
            let mut list = Vec::new();
            if let Some(objs) = self.world.assets.event_objects.get(&(kind, subtype)) {
                for &obj in objs {
                    if self.world.object_counts.get(obj).copied().unwrap_or(0) == 0 {
                        continue;
                    }
                    if let Some(bucket) = self.world.object_instances.get(obj) {
                        for &id in bucket {
                            if !self.world.deactivated.contains(&id)
                                && !self.world.pending_destroy.contains(&id)
                                && (!visible_only
                                    || self
                                        .world
                                        .instances
                                        .get(&id)
                                        .is_some_and(|instance| instance.visible))
                            {
                                list.push(id);
                            }
                        }
                    }
                }
            }
            list
        } else {
            self.world
                .order
                .iter()
                .copied()
                .filter(|&id| {
                    !self.world.deactivated.contains(&id)
                        && !self.world.pending_destroy.contains(&id)
                        && self.world.instances.get(&id).is_some_and(|instance| {
                            (!visible_only || instance.visible)
                                && self.has_event(instance.object, kind, subtype)
                        })
                })
                .collect()
        }
    }

    #[inline]
    pub(super) fn should_stop_tick_events(&self) -> bool {
        self.world.ended || self.world.restart_requested || self.world.next_room.is_some()
    }

    pub(super) fn broadcast(&mut self, kind: u32, subtype: u32, visible_only: bool) -> Result<()> {
        if !self.has_active_event_listener(kind, subtype) {
            return Ok(());
        }
        let stop_on_room_change = !matches!((kind, subtype), (7, 2) | (7, 3) | (7, 4) | (7, 5));
        let targets = self.collect_broadcast_targets(kind, subtype, visible_only);
        for id in targets {
            if self.world.ended
                || self.world.restart_requested
                || (stop_on_room_change && self.world.next_room.is_some())
            {
                break;
            }
            if self.world.deactivated.contains(&id) || self.world.pending_destroy.contains(&id) {
                continue;
            }
            if kind == 8 {
                if let Some(instance) = self.world.instances.get(&id) {
                    if visible_only && !instance.visible {
                        continue;
                    }
                    self.world.render.draw_depth = self.world.instance_depth(instance);
                } else {
                    continue;
                }
            }
            self.dispatch(id, id, kind, subtype, 0)?;
        }
        Ok(())
    }

    pub fn tick(&mut self) -> Result<()> {
        if self.world.ended {
            return self.change_game_if_requested();
        }
        self.reset_budget();
        if self.world.restart_requested {
            self.restart_game_if_requested()?;
        }
        if let Some(next) = self.world.next_room.take() {
            self.change_room(next)?;
        }
        for (&id, instance) in self.world.instances.iter_mut() {
            if !self.world.deactivated.contains(&id) && !self.world.pending_destroy.contains(&id) {
                instance.xprevious = instance.x;
                instance.yprevious = instance.y;
            }
        }
        let t_tick = crate::profile::start();
        self.process_video()?;
        if !self.should_stop_tick_events() {
            let t = crate::profile::start();
            self.broadcast(3, 1, false)?;
            crate::profile::record(t, "tick.step_begin", 0);
        }
        if !self.should_stop_tick_events() {
            let t = crate::profile::start();
            self.process_time_sources()?;
            if !self.should_stop_tick_events() {
                self.process_alarms()?;
            }
            if !self.should_stop_tick_events() {
                self.process_keys()?;
            }
            crate::profile::record(t, "tick.alarms_keys", 0);
        }
        if !self.should_stop_tick_events() {
            let t = crate::profile::start();
            self.broadcast(3, 0, false)?;
            crate::profile::record(t, "tick.step_normal", 0);
        }
        if !self.should_stop_tick_events() {
            let t = crate::profile::start();
            self.move_instances()?;
            crate::profile::record(t, "tick.move", 0);
        }
        if !self.should_stop_tick_events() {
            let t = crate::profile::start();
            self.process_collisions()?;
            crate::profile::record(t, "tick.collisions", 0);
        }
        if !self.should_stop_tick_events() {
            let t = crate::profile::start();
            self.broadcast(3, 2, false)?;
            crate::profile::record(t, "tick.step_end", 0);
        }
        if !self.should_stop_tick_events() {
            let t = crate::profile::start();
            // Advance active layer sequences for this tick.
            {
                let fps = self.world.fps.max(1.0);
                let seq_keys: Vec<i32> = self.world.layer_sequences.keys().copied().collect();
                for k in seq_keys {
                    if let Some(mut inst) = self.world.layer_sequences.remove(&k) {
                        let asset =
                            self.world
                                .runtime_sequences
                                .get(&inst.sequence_id)
                                .or_else(|| {
                                    usize::try_from(inst.sequence_id)
                                        .ok()
                                        .and_then(|i| self.world.assets.sequences.get(i))
                                });
                        inst.step(asset, fps);
                        self.world.layer_sequences.insert(k, inst);
                    }
                }
            }
            self.draw_frame()?;
            crate::profile::record(t, "tick.draw_frame", 0);
        }
        if !self.should_stop_tick_events() {
            let t = crate::profile::start();
            self.advance_animations()?;
            crate::profile::record(t, "tick.animations", 0);
        }
        let t = crate::profile::start();
        self.world.sync_audio_buses();
        self.world.audio.mix_frame(self.world.fps);
        crate::profile::record(t, "tick.audio", 0);
        crate::profile::record(t_tick, "tick.TOTAL", 0);
        self.world.pads.advance();
        self.world.input.end_tick();
        self.world.ticks += 1;
        if self.world.restart_requested {
            self.restart_game_if_requested()?;
        } else if let Some(next) = self.world.next_room.take() {
            self.change_room(next)?;
        }
        self.change_game_if_requested()?;
        Ok(())
    }

    pub(super) fn process_video(&mut self) -> Result<()> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let dt_ms = self
                .world
                .delta_time_us
                .unwrap_or_else(|| 1_000_000.0 / self.world.fps.max(1.0))
                / 1000.0;
            // Temporarily move `video` out of `render` so `advance_desktop` can update video surfaces.
            let mut video = std::mem::take(&mut self.world.render.video);
            video.advance_desktop(dt_ms, |id, w, h| {
                self.world.render.ensure_video_surface(id, w, h)
            });
            self.world.render.video = video;
        }
        while let Some(event_type) = self.world.render.video.pending_events.pop_front() {
            if self.should_stop_tick_events() {
                break;
            }
            let mut map = crate::ds::DsMap::default();
            map.set(
                Value::Text(Arc::from("type")),
                Value::Text(Arc::from(event_type)),
            );
            let map_id = self.data.create(crate::ds::DataStructure::Map(map))?;
            let prev = self.world.async_load;
            self.world.async_load = map_id;
            let res = self.broadcast(7, 70, false);
            self.world.async_load = prev;
            self.data.destroy(map_id);
            res?;
        }
        Ok(())
    }

    pub(super) fn process_alarms(&mut self) -> Result<()> {
        let mut to_fire: Vec<(i32, u32, i32)> = Vec::new();
        for &id in &self.world.order {
            if self.world.deactivated.contains(&id) || self.world.pending_destroy.contains(&id) {
                continue;
            }
            let Some(instance) = self.world.instances.get_mut(&id) else {
                continue;
            };
            let obj = instance.object;
            if let Some(arr) = &instance.alarm_array {
                let mut arr = arr.borrow_mut();
                for (index, slot) in arr.iter_mut().take(12).enumerate() {
                    let count = slot.id();
                    if count >= 0 {
                        *slot = Value::Int(if count <= 1 { -1 } else { count - 1 });
                        if count == 0 || count == 1 {
                            to_fire.push((id, index as u32, obj));
                        }
                    }
                }
            } else {
                for (index, slot) in instance.alarm.iter_mut().enumerate() {
                    let count = *slot;
                    if count >= 0 {
                        *slot = if count <= 1 { -1 } else { count - 1 };
                        if count == 0 || count == 1 {
                            to_fire.push((id, index as u32, obj));
                        }
                    }
                }
            }
        }
        // GameMaker dispatches alarms by alarm index (0..12), then object index order,
        // preserving instance creation order within each object (stable sort).
        to_fire.sort_by_key(|&(_, index, obj)| (index, obj));
        for (id, index, _) in to_fire {
            if self.should_stop_tick_events() {
                break;
            }
            if !self.world.deactivated.contains(&id) && !self.world.pending_destroy.contains(&id) {
                self.dispatch(id, id, 2, index, 0)?;
            }
        }
        Ok(())
    }

    pub(super) fn process_keys(&mut self) -> Result<()> {
        for kind in [5, 9, 10] {
            if self.should_stop_tick_events() {
                break;
            }
            let is_empty = match kind {
                9 => self.world.input.pressed.is_empty(),
                10 => self.world.input.released.is_empty(),
                _ => self.world.input.down.is_empty(),
            };
            let special = if is_empty { 0u32 } else { 1u32 };
            if self.has_active_event_listener(kind, special) {
                self.broadcast(kind, special, false)?;
                if self.should_stop_tick_events() {
                    break;
                }
            }
            if !is_empty {
                let codes: Vec<i32> = match kind {
                    9 => self.world.input.pressed.iter().copied().collect(),
                    10 => self.world.input.released.iter().copied().collect(),
                    _ => self.world.input.down.iter().copied().collect(),
                };
                for key in codes {
                    if self.should_stop_tick_events() {
                        break;
                    }
                    if self.has_active_event_listener(kind, key as u32) {
                        self.broadcast(kind, key as u32, false)?;
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) fn move_instances(&mut self) -> Result<()> {
        let fps = self.world.fps;
        for layer in &mut self.world.layers {
            layer.advance(&self.world.assets.graphics, fps);
        }
        // Advance automatic particle systems without work when none exist
        if !self.world.render.part_systems.is_empty() {
            let auto_ids: Vec<i32> = self
                .world
                .render
                .part_systems
                .iter()
                .filter(|(_, s)| {
                    s.auto_update
                        && (!s.particles.is_empty()
                            || s.emitters
                                .values()
                                .any(|e| e.enabled && e.stream_type >= 0 && e.stream_count != 0))
                })
                .map(|(&id, _)| id)
                .collect();
            for sys_id in auto_ids {
                self.update_particle_system(sys_id);
            }
        }
        let mut path_ended = Vec::new();
        let paths = &self.world.assets.paths;
        let deactivated = &self.world.deactivated;
        let pending_destroy = &self.world.pending_destroy;
        for (&inst_id, instance) in self.world.instances.iter_mut() {
            if deactivated.contains(&inst_id) || pending_destroy.contains(&inst_id) {
                continue;
            }
            let mut h = instance.hspeed;
            let mut v = instance.vspeed;
            let friction = instance.friction;
            let gravity = instance.gravity;
            if friction != 0.0 && instance.speed != 0.0 {
                let next_speed = if instance.speed > 0.0 {
                    if instance.speed - friction > 0.0 {
                        instance.speed - friction
                    } else {
                        0.0
                    }
                } else if instance.speed + friction < 0.0 {
                    instance.speed + friction
                } else {
                    0.0
                };
                instance.speed = next_speed;
                let (sin, cos) = instance.direction.to_radians().sin_cos();
                h = cos * next_speed;
                v = -sin * next_speed;
                instance.hspeed = h;
                instance.vspeed = v;
            }
            if gravity != 0.0 {
                let (sin, cos) = instance.gravity_direction.to_radians().sin_cos();
                h += gravity * cos;
                v -= gravity * sin;
                instance.hspeed = h;
                instance.vspeed = v;
                instance.speed = h.hypot(v);
                if h != 0.0 || v != 0.0 {
                    instance.direction = (-v).atan2(h).to_degrees().rem_euclid(360.0);
                }
            }
            if h != 0.0 {
                instance.x += h;
            }
            if v != 0.0 {
                instance.y += v;
            }
            let path_id = instance.path_index;
            let path_speed = instance.path_speed;
            if path_id >= 0 && path_speed != 0.0 {
                if let Some(Some(path)) = paths.get(path_id as usize) {
                    let scale = instance.path_scale;
                    let len = path.length() * scale.abs();
                    if len > 0.0 {
                        instance.path_positionprevious = instance.path_position;
                        let mut pos = instance.path_position + path_speed / len;
                        let orientation = instance.path_orientation;
                        if path.closed {
                            pos = pos.rem_euclid(1.0);
                        } else if pos >= 1.0 {
                            match instance.path_endaction {
                                1 => pos = (pos - 1.0).rem_euclid(1.0), // path_action_restart
                                2 => {
                                    // path_action_continue: shift origin by full path span
                                    let p0 = path.sample(0.0);
                                    let p1 = path.sample(1.0);
                                    let delta = PathAsset::transform_point(
                                        p1,
                                        p0,
                                        [0.0, 0.0],
                                        scale,
                                        orientation,
                                    );
                                    instance.path_origin[0] += delta[0];
                                    instance.path_origin[1] += delta[1];
                                    pos = (pos - 1.0).rem_euclid(1.0);
                                }
                                3 => {
                                    // path_action_reverse
                                    pos = (2.0 - pos).clamp(0.0, 1.0);
                                    instance.path_speed = -path_speed;
                                }
                                _ => {
                                    pos = 1.0;
                                    instance.path_index = -1;
                                    path_ended.push((inst_id, instance.object));
                                }
                            }
                        } else if pos <= 0.0 {
                            match instance.path_endaction {
                                1 => pos = (1.0 + pos).rem_euclid(1.0),
                                2 => {
                                    let p0 = path.sample(0.0);
                                    let p1 = path.sample(1.0);
                                    let delta = PathAsset::transform_point(
                                        p0,
                                        p1,
                                        [0.0, 0.0],
                                        scale,
                                        orientation,
                                    );
                                    instance.path_origin[0] += delta[0];
                                    instance.path_origin[1] += delta[1];
                                    pos = (1.0 + pos).rem_euclid(1.0);
                                }
                                3 => {
                                    pos = (-pos).clamp(0.0, 1.0);
                                    instance.path_speed = -path_speed;
                                }
                                _ => {
                                    pos = 0.0;
                                    instance.path_index = -1;
                                    path_ended.push((inst_id, instance.object));
                                }
                            }
                        }
                        instance.path_position = pos;
                        let sampled = path.sample(pos);
                        let [px, py] = PathAsset::transform_point(
                            sampled,
                            instance.path_anchor,
                            instance.path_origin,
                            scale,
                            orientation,
                        );
                        let dx = px - instance.x;
                        let dy = py - instance.y;
                        instance.x = px;
                        instance.y = py;
                        if dx != 0.0 || dy != 0.0 {
                            instance.direction = (-dy).atan2(dx).to_degrees().rem_euclid(360.0);
                        }
                    }
                }
            }
        }
        for (inst_id, obj) in path_ended {
            if self.should_stop_tick_events() {
                return Ok(());
            }
            if self.has_event(obj, 7, 8) {
                self.dispatch(inst_id, inst_id, 7, 8, 0)?;
            }
        }
        Ok(())
    }

    pub(super) fn advance_animations(&mut self) -> Result<()> {
        let fps = self.world.fps;
        let graphics = &self.world.assets.graphics;
        let deactivated = &self.world.deactivated;
        let pending_destroy = &self.world.pending_destroy;
        let mut anim_ended = Vec::new();
        for &inst_id in &self.world.order {
            if deactivated.contains(&inst_id) || pending_destroy.contains(&inst_id) {
                continue;
            }
            let Some(instance) = self.world.instances.get_mut(&inst_id) else {
                continue;
            };
            if let Some(sprite) = graphics
                .sprite(instance.sprite_index)
                .filter(|sprite| !sprite.frames.is_empty())
            {
                // GMS2 CInstance stores m_imageindex and m_imagespeed as 32-bit floats (f32).
                // Accumulating in f32 matches both:
                // - Ch4 Asgore (20 * 0.15_f32 = 3.0000005 -> floor 3, not 2.9999999999999991)
                // - Ch3 Roaring Knight droop_up (30 * 0.2_f32 = 5.9999986 < 6.0 -> stays on
                //   final upright frame 5 instead of wrapping to hunched frame 0).
                let frames = sprite.frames.len() as f32;
                if instance.image_speed != 0.0 {
                    let rate = match sprite.speed {
                        Some((speed, true)) => speed,
                        Some((speed, false)) => speed / fps,
                        None => 1.0,
                    };
                    let delta = (instance.image_speed * rate) as f32;
                    let index = (instance.image_index as f32) + delta;
                    if (delta > 0.0 && index >= frames) || (delta < 0.0 && index < 0.0) {
                        anim_ended.push((inst_id, instance.object));
                    }
                    let mut wrapped = index.rem_euclid(frames);
                    if wrapped >= frames {
                        wrapped = 0.0;
                    }
                    instance.image_index = f64::from(wrapped);
                } else {
                    let index = instance.image_index as f32;
                    if index >= frames || index < 0.0 {
                        // GMS2 wraps image_index into [0, image_number) at end of frame
                        // even when image_speed == 0 (e.g. obj_bullet_dice incrementing
                        // image_index manually in Draw_0 and reading floor(image_index)/4),
                        // without firing Animation End.
                        let mut wrapped = index.rem_euclid(frames);
                        if wrapped >= frames {
                            wrapped = 0.0;
                        }
                        instance.image_index = f64::from(wrapped);
                    }
                }
            } else if instance.image_speed != 0.0 {
                // GameMaker still advances image_index by image_speed when
                // sprite_index == -1 (e.g. obj_projector_footage drawing
                // spr_projector_footage with its own image_index).
                let index = (instance.image_index as f32) + (instance.image_speed as f32);
                instance.image_index = f64::from(index);
            }
        }
        for (inst_id, obj) in anim_ended {
            if self.should_stop_tick_events() {
                return Ok(());
            }
            if self.world.deactivated.contains(&inst_id)
                || self.world.pending_destroy.contains(&inst_id)
                || !self.world.instances.contains_key(&inst_id)
            {
                continue;
            }
            if self.has_event(obj, 7, 7) {
                self.dispatch(inst_id, inst_id, 7, 7, 0)?;
            }
        }
        Ok(())
    }

    pub(super) fn process_collisions(&mut self) -> Result<()> {
        if !self.world.assets.any_collision_events || self.world.active_count < 2 {
            return Ok(());
        }
        // Only collect active instances whose object actually defines at least one collision event.
        let listeners: Vec<(i32, i32)> = self
            .world
            .order
            .iter()
            .copied()
            .filter_map(|id| {
                if self.world.deactivated.contains(&id) || self.world.pending_destroy.contains(&id)
                {
                    return None;
                }
                let inst = self.world.instances.get(&id)?;
                let obj = self.world.assets.objects.get(inst.object as usize)?;
                if obj.collision_targets.is_empty() {
                    return None;
                }
                // Also verify at least one target object has active instances!
                let any_target = obj.collision_targets.iter().any(|&t| {
                    self.world
                        .ancestor_counts
                        .get(t as usize)
                        .copied()
                        .unwrap_or(0)
                        > 0
                });
                any_target.then_some((id, inst.object))
            })
            .collect();
        if listeners.is_empty() {
            return Ok(());
        }
        // Precompute bounds once for all active instances that could be collided with
        let mut candidates: Vec<(i32, i32, [f64; 4])> = Vec::new();
        for &id in &self.world.order {
            if self.world.deactivated.contains(&id) || self.world.pending_destroy.contains(&id) {
                continue;
            }
            if let Some(inst) = self.world.instances.get(&id) {
                if let Some(rect) = self.world.instance_bounds(inst, [inst.x, inst.y]) {
                    candidates.push((id, inst.object, rect));
                }
            }
        }
        let mut checks = 0;
        for (id, object) in listeners {
            if self.should_stop_tick_events() {
                break;
            }
            if self.world.deactivated.contains(&id) || self.world.pending_destroy.contains(&id) {
                continue;
            }
            let Some(rect) = self
                .world
                .instances
                .get(&id)
                .and_then(|a| self.world.instance_bounds(a, [a.x, a.y]))
            else {
                continue;
            };
            for &(other, other_obj, other_rect) in &candidates {
                if self.should_stop_tick_events() {
                    break;
                }
                if id == other {
                    continue;
                }
                if !overlaps(rect, other_rect) {
                    continue;
                }
                checks += 1;
                if checks > 1_000_000 {
                    return Err(Error::new("collision check budget exceeded"));
                }
                if self.world.pending_destroy.contains(&id)
                    || self.world.deactivated.contains(&id)
                    || !self.world.instances.contains_key(&id)
                {
                    break;
                }
                if self.world.pending_destroy.contains(&other)
                    || self.world.deactivated.contains(&other)
                    || !self.world.instances.contains_key(&other)
                {
                    continue;
                }
                let matched_target =
                    self.world
                        .assets
                        .objects
                        .get(other_obj as usize)
                        .and_then(|o| {
                            o.ancestors
                                .iter()
                                .copied()
                                .find(|&anc| self.has_event(object, 4, anc as u32))
                        });
                if let Some(target) = matched_target {
                    let collides = self
                        .world
                        .instances
                        .get(&id)
                        .zip(self.world.instances.get(&other))
                        .is_some_and(|(a, b)| {
                            self.world.instances_collide(a, [a.x, a.y], b, [b.x, b.y])
                        });
                    if collides {
                        self.dispatch(id, other, 4, target as u32, 0)?;
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) fn draw_frame(&mut self) -> Result<()> {
        let window = self.window_size();
        let views = self.world.visible_viewports();
        let extent = port_extent(&views).unwrap_or(window);
        // In GameMaker Studio 2, application_surface is initialized once from the first room's
        // viewport extent and stays that size across room transitions unless surface_resize is called.
        let surface = *self.world.render.application_size.get_or_insert(extent);
        // When automatic application_surface drawing is active, present directly at `surface`
        // resolution (e.g. 640x480) and let the GPU/browser upscale cleanly instead of inflating
        // the CPU framebuffer to window_set_size (e.g. 1280x960).
        let present_size = if self.world.render.application_surface_enabled
            && self.world.render.application_surface_draw
        {
            surface
        } else {
            window
        };
        let t = crate::profile::start();
        self.world.start_frame(present_size, surface)?;
        if self.world.render.gpu_recording {
            self.world
                .render
                .gpu_frame
                .reset(present_size.0, present_size.1);
            self.world
                .render
                .gpu_frame
                .push_clear(0, present_size, [0.0, 0.0, 0.0, 1.0], true);
        }
        self.broadcast(8, 76, true)?;
        crate::profile::record(t, "draw.start_and_predraw", 0);
        if self.should_stop_tick_events() {
            self.world.render.reset_targets();
            self.world.drawing_to_window = false;
            return Ok(());
        }
        self.world.render.reset_targets();
        self.world.follow_camera_targets();
        let cam_ctx = crate::vm::Context {
            this: crate::vm::Receiver::Global,
            other: crate::vm::Receiver::Global,
            event: Some((0, 8, 0)),
        };
        let update_scripts: Vec<Value> = (0..8)
            .filter_map(|i| {
                let cam_id = self.world.view_camera(i);
                self.world
                    .render
                    .cameras
                    .get(&cam_id)
                    .and_then(|c| c.update_script.clone())
            })
            .collect();
        for script in update_scripts {
            if self.should_stop_tick_events() {
                break;
            }
            if let Some(script) = self.valid_script_callback(script) {
                self.call_value(script, Value::Undefined, &cam_ctx, Vec::new(), 0)?;
            }
        }
        let views = self.world.visible_viewports();
        let extent = port_extent(&views).unwrap_or(extent);
        self.world.drawing_to_window = self.world.canvas.is_none();
        let preserve = self
            .world
            .room_asset()
            .is_some_and(|room| room.preserve_display);
        if !preserve {
            if let Some(canvas) = self.world.canvas.as_mut() {
                canvas.clear(Color::BLACK, 0.0);
            }
        }
        self.world.render.current_shader = -1;
        for view in views {
            if self.should_stop_tick_events() {
                break;
            }
            let cam_id = self.world.view_camera(view.index);
            self.world.render.active_camera = cam_id;
            let (begin_script, end_script) = self
                .world
                .render
                .cameras
                .get(&cam_id)
                .map(|c| (c.begin_script.clone(), c.end_script.clone()))
                .unwrap_or((None, None));
            let view_surf = self.world.view_surface_id(view.index);
            let pushed_view_surf = view_surf >= 0 && self.world.render.set_target(view_surf);
            self.world.begin_view(&view, extent, pushed_view_surf);
            if let Some(script) = begin_script.and_then(|s| self.valid_script_callback(s)) {
                self.call_value(script, Value::Undefined, &cam_ctx, Vec::new(), 0)?;
            }
            if !self.should_stop_tick_events() {
                let t = crate::profile::start();
                self.broadcast(8, 72, true)?;
                crate::profile::record(t, "draw.draw_begin", 0);
            }
            if !self.should_stop_tick_events() {
                let t = crate::profile::start();
                self.draw_room_assets()?;
                crate::profile::record(t, "draw.room_assets", 0);
            }
            if !self.should_stop_tick_events() {
                let t = crate::profile::start();
                self.broadcast(8, 73, true)?;
                crate::profile::record(t, "draw.draw_end", 0);
            }
            if !self.should_stop_tick_events() {
                if let Some(script) = end_script.and_then(|s| self.valid_script_callback(s)) {
                    self.call_value(script, Value::Undefined, &cam_ctx, Vec::new(), 0)?;
                }
            }
            self.world.render.current_shader = -1;
            self.world.render.reset_targets();
        }
        self.world.render.current_shader = -1;
        self.world
            .variables
            .insert(Arc::from("view_current"), Value::Int(0));
        let t = crate::profile::start();
        self.world.finish_scene();
        crate::profile::record(t, "draw.finish_scene", 0);
        if !self.should_stop_tick_events() {
            let t = crate::profile::start();
            self.broadcast(8, 77, true)?;
            crate::profile::record(t, "draw.post_draw", 0);
        }
        if !self.should_stop_tick_events() {
            self.world.begin_gui();
            let t = crate::profile::start();
            for subtype in [74, 64, 75] {
                if self.should_stop_tick_events() {
                    break;
                }
                self.broadcast(8, subtype, true)?;
            }
            crate::profile::record(t, "draw.gui", 0);
        }
        self.world.render.reset_targets();
        if let Some(frame) = self.world.presented.as_mut() {
            frame.reset_projection();
            frame.make_opaque();
        }
        self.world.drawing_to_window = false;
        Ok(())
    }

    pub(super) fn draw_room_assets(&mut self) -> Result<()> {
        enum Item {
            Layer(i32),
            Instance(i32),
            ParticleSystem(i32),
        }
        // Layers with custom scripts or shaders that own instances must group those
        // instances inside their begin/end script & shader brackets.
        let mut grouped_instance_layers: FxHashMap<i32, i32> = FxHashMap::default();
        let mut hidden_layers: FxHashSet<i32> = FxHashSet::default();
        for layer in &self.world.layers {
            if !layer.visible {
                hidden_layers.insert(layer.id);
                continue;
            }
            if matches!(layer.data, LayerData::Instances(_))
                && (layer.begin_script.is_some() || layer.end_script.is_some() || layer.shader >= 0)
            {
                grouped_instance_layers.insert(layer.id, layer.depth);
            }
        }
        let mut grouped_instances: FxHashMap<i32, Vec<i32>> = FxHashMap::default();
        // Tie-break bucket at identical depth (matches GMS2 CLayerManager insertion order):
        // 0 = dynamic depth-assigned instances (layer < 0 -> runtime managed layer inserted
        //     before/behind pre-existing IDE room layers of the same depth),
        // 1 = room layers & particle systems,
        // 2 = layer-owned instances (layer >= 0).
        let mut order: Vec<(f64, u8, u64, i32, Item)> =
            Vec::with_capacity(self.world.active_count + self.world.layers.len());
        for (&id, instance) in &self.world.instances {
            if !instance.visible
                || self.world.deactivated.contains(&id)
                || self.world.pending_destroy.contains(&id)
                || (instance.layer >= 0 && hidden_layers.contains(&instance.layer))
            {
                continue;
            }
            let depth = self.world.instance_depth(instance);
            if let Some(&layer_depth) = grouped_instance_layers.get(&instance.layer) {
                if (depth - f64::from(layer_depth)).abs() < 1e-6 {
                    grouped_instances
                        .entry(instance.layer)
                        .or_default()
                        .push(id);
                    continue;
                }
            }
            let bucket = if instance.layer < 0 { 0 } else { 2 };
            order.push((depth, bucket, instance.depth_order, id, Item::Instance(id)));
        }
        for (layer_idx, layer) in self.world.layers.iter().enumerate() {
            let has_seq = self
                .world
                .layer_sequences
                .values()
                .any(|s| s.layer_id == layer.id);
            let has_fx = layer.fx.is_some() && layer.fx_enabled;
            if layer.visible
                && (layer.has_drawable_assets()
                    || layer.begin_script.is_some()
                    || layer.end_script.is_some()
                    || layer.shader >= 0
                    || has_seq
                    || has_fx)
            {
                order.push((
                    f64::from(layer.depth),
                    1,
                    layer_idx as u64,
                    layer.id,
                    Item::Layer(layer.id),
                ));
            }
        }
        for (&sys_id, sys) in &self.world.render.part_systems {
            if sys.auto_draw && !sys.particles.is_empty() {
                let depth = if sys.layer >= 0 {
                    if let Some(layer) = self.world.layers.iter().find(|l| l.id == sys.layer) {
                        if !layer.visible {
                            continue;
                        }
                        f64::from(layer.depth)
                    } else {
                        f64::from(sys.depth)
                    }
                } else {
                    f64::from(sys.depth)
                };
                order.push((depth, 1, 0, sys_id, Item::ParticleSystem(sys_id)));
            }
        }
        order.sort_unstable_by(|a, b| {
            b.0.total_cmp(&a.0)
                .then_with(|| a.1.cmp(&b.1))
                .then_with(|| match (&a.4, &b.4) {
                    (Item::Instance(_), Item::Instance(_)) | (Item::Layer(_), Item::Layer(_)) => {
                        b.2.cmp(&a.2).then_with(|| b.3.cmp(&a.3))
                    }
                    _ => a.3.cmp(&b.3),
                })
        });
        let layer_ctx = crate::vm::Context {
            this: crate::vm::Receiver::Global,
            other: crate::vm::Receiver::Global,
            event: Some((0, 8, 0)),
        };
        for (depth, _, _, _, item) in order {
            if self.should_stop_tick_events() {
                break;
            }
            self.world.render.draw_depth = depth;
            match item {
                Item::Layer(layer_id) => {
                    let Some((layer_shader, begin_script, end_script, has_assets)) = self
                        .world
                        .layers
                        .iter()
                        .find(|l| l.id == layer_id)
                        .filter(|l| l.visible)
                        .map(|l| {
                            (
                                l.shader,
                                l.begin_script.clone(),
                                l.end_script.clone(),
                                l.has_drawable_assets(),
                            )
                        })
                    else {
                        continue;
                    };
                    let prev_shader = self.world.render.current_shader;
                    if layer_shader >= 0 {
                        self.world.render.current_shader = layer_shader;
                    }
                    if let Some(script) = begin_script.and_then(|s| self.valid_script_callback(s)) {
                        self.call_value(script, Value::Undefined, &layer_ctx, Vec::new(), 0)?;
                    }
                    if has_assets && !self.should_stop_tick_events() {
                        if let Some(index) = self
                            .world
                            .layers
                            .iter()
                            .position(|l| l.id == layer_id && l.visible)
                        {
                            let world = &mut self.world;
                            let shader = crate::shaders::prepare_shader(
                                &world.assets.graphics,
                                &world.assets.shader_names,
                                &world.render,
                                world.canvas.as_ref(),
                            );
                            let screen = if world.drawing_to_window {
                                &mut world.presented
                            } else {
                                &mut world.canvas
                            };
                            if let Some(canvas) = world.render.draw_target(screen.as_mut()) {
                                let t_l = crate::profile::start();
                                world.layers[index].draw(
                                    &world.assets.graphics,
                                    canvas,
                                    world.ticks,
                                    world.fps,
                                    shader.as_ref(),
                                )?;
                                if t_l.is_some() {
                                    let kind = match &world.layers[index].data {
                                        LayerData::Background(_) => "layer.bg",
                                        LayerData::Assets { .. } => "layer.assets",
                                        LayerData::TileMap(_) => "layer.tilemap",
                                        LayerData::Instances(_) => "layer.inst_extras",
                                        LayerData::Empty => "layer.empty",
                                    };
                                    crate::profile::record(t_l, kind, 0);
                                }
                            }
                        }
                    }
                    // Render active sequences attached to this layer.
                    if !self.should_stop_tick_events() {
                        let seq_ids: Vec<i32> = self
                            .world
                            .layer_sequences
                            .iter()
                            .filter(|(_, s)| s.layer_id == layer_id)
                            .map(|(&id, _)| id)
                            .collect();
                        if !seq_ids.is_empty() {
                            let world = &mut self.world;
                            let screen = if world.drawing_to_window {
                                &mut world.presented
                            } else {
                                &mut world.canvas
                            };
                            if let Some(canvas) = world.render.draw_target(screen.as_mut()) {
                                for sid in seq_ids {
                                    if let Some(inst) = world.layer_sequences.get(&sid) {
                                        let asset = world
                                            .runtime_sequences
                                            .get(&inst.sequence_id)
                                            .or_else(|| {
                                                usize::try_from(inst.sequence_id)
                                                    .ok()
                                                    .and_then(|i| world.assets.sequences.get(i))
                                            });
                                        if let Some(asset) = asset {
                                            crate::sequences::draw_sequence_instance(
                                                inst,
                                                asset,
                                                &world.assets.graphics,
                                                canvas,
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }
                    // Apply layer FX filter if enabled on this layer.
                    if !self.should_stop_tick_events() {
                        let layer_fx = self
                            .world
                            .layers
                            .iter()
                            .find(|l| l.id == layer_id && l.visible && l.fx_enabled)
                            .and_then(|l| l.fx.clone());
                        if let Some(fx_val) = layer_fx {
                            let time_sec =
                                (self.world.ticks as f64 / self.world.fps.max(1.0)) as f32;
                            let world = &mut self.world;
                            let screen = if world.drawing_to_window {
                                &mut world.presented
                            } else {
                                &mut world.canvas
                            };
                            if let Some(canvas) = world.render.draw_target(screen.as_mut()) {
                                crate::layer_fx::apply_layer_fx(canvas, &fx_val, time_sec);
                            }
                        }
                    }
                    if let Some(mut ids) = grouped_instances.remove(&layer_id) {
                        ids.sort_unstable_by(|a, b| {
                            let da = self.world.instances.get(a).map_or(0, |i| i.depth_order);
                            let db = self.world.instances.get(b).map_or(0, |i| i.depth_order);
                            db.cmp(&da).then_with(|| b.cmp(a))
                        });
                        for id in ids {
                            if self.should_stop_tick_events() {
                                break;
                            }
                            self.draw_single_instance(id)?;
                        }
                    }
                    if let Some(script) = end_script.and_then(|s| self.valid_script_callback(s)) {
                        if !self.should_stop_tick_events() {
                            self.call_value(script, Value::Undefined, &layer_ctx, Vec::new(), 0)?;
                        }
                    }
                    if layer_shader >= 0 {
                        self.world.render.current_shader = prev_shader;
                    }
                }
                Item::Instance(id) => {
                    self.draw_single_instance(id)?;
                }
                Item::ParticleSystem(sys_id) => {
                    self.draw_particle_system(sys_id);
                }
            }
        }
        Ok(())
    }

    pub(crate) fn spawn_particles(
        &mut self,
        sys_id: i32,
        px: f64,
        py: f64,
        kind: i32,
        raw_count: i32,
        color_override: Option<u32>,
    ) {
        if raw_count == 0 {
            return;
        }
        let count = if raw_count < 0 {
            let denom = raw_count.unsigned_abs();
            if self.rng.next().is_multiple_of(denom) {
                1
            } else {
                0
            }
        } else {
            raw_count.min(2048) as usize
        };
        if count == 0 || !self.world.render.part_systems.contains_key(&sys_id) {
            return;
        }
        let pt = self
            .world
            .render
            .part_types
            .get(&kind)
            .cloned()
            .unwrap_or_default();
        let frame_count = if pt.sprite >= 0 {
            self.world
                .assets
                .graphics
                .sprite(pt.sprite)
                .map(|s| s.frames.len())
                .unwrap_or(1)
                .max(1)
        } else {
            1
        };
        let mut spawned = Vec::with_capacity(count);
        for _ in 0..count {
            let speed = pt.speed[0] + self.rng.unit() * (pt.speed[1] - pt.speed[0]);
            let dir = pt.dir[0] + self.rng.unit() * (pt.dir[1] - pt.dir[0]);
            let (s, c) = dir.to_radians().sin_cos();
            let life = (pt.life[0] + self.rng.unit() * (pt.life[1] - pt.life[0])).max(1.0);
            let same_size = pt.size_x == pt.size_y;
            let sx = pt.size_x[0] + self.rng.unit() * (pt.size_x[1] - pt.size_x[0]);
            let sy = if same_size {
                sx
            } else {
                pt.size_y[0] + self.rng.unit() * (pt.size_y[1] - pt.size_y[0])
            };
            let base_ang = pt.orient[0] + self.rng.unit() * (pt.orient[1] - pt.orient[0]);
            let angle = if pt.orient_relative {
                dir + base_ang
            } else {
                base_ang
            };
            let frame = if pt.sprite_random {
                (self.rng.next() as usize % frame_count) as f64
            } else {
                f64::from(pt.subimage)
            };
            let col = color_override.or_else(|| match pt.color_mode {
                crate::render_state::ParticleColorMode::Stops { .. } => None,
                crate::render_state::ParticleColorMode::Mix(c1, c2) => {
                    Some(lerp_bgr_u32(c1, c2, self.rng.unit()))
                }
                crate::render_state::ParticleColorMode::Rgb([r0, r1, g0, g1, b0, b1]) => {
                    let ch = |a: u8, b: u8, u: f64| -> u32 {
                        let lo = f64::from(a.min(b));
                        let hi = f64::from(a.max(b));
                        (lo + u * (hi - lo)).round().clamp(0.0, 255.0) as u32
                    };
                    let r = ch(r0, r1, self.rng.unit());
                    let g = ch(g0, g1, self.rng.unit());
                    let b = ch(b0, b1, self.rng.unit());
                    Some(r | (g << 8) | (b << 16))
                }
                crate::render_state::ParticleColorMode::Hsv([h0, h1, s0, s1, v0, v1]) => {
                    let ch = |a: u8, b: u8, u: f64| -> f64 {
                        let lo = f64::from(a.min(b));
                        let hi = f64::from(a.max(b));
                        (lo + u * (hi - lo)) / 255.0
                    };
                    let h = ch(h0, h1, self.rng.unit()) * 6.0;
                    let sat = ch(s0, s1, self.rng.unit());
                    let val = ch(v0, v1, self.rng.unit());
                    let c = val * sat;
                    let x = c * (1.0 - ((h % 2.0) - 1.0).abs());
                    let m = val - c;
                    let (r, g, b) = match (h.floor() as i32).rem_euclid(6) {
                        0 => (c, x, 0.0),
                        1 => (x, c, 0.0),
                        2 => (0.0, c, x),
                        3 => (0.0, x, c),
                        4 => (x, 0.0, c),
                        _ => (c, 0.0, x),
                    };
                    let to_u8 = |v: f64| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u32;
                    Some(to_u8(r) | (to_u8(g) << 8) | (to_u8(b) << 16))
                }
            });
            spawned.push(crate::render_state::Particle {
                kind,
                x: px,
                y: py,
                vx: speed * c,
                vy: -speed * s,
                speed,
                dir,
                size_x: sx,
                size_y: sy,
                angle,
                color_override: col,
                frame,
                life,
                max_life: life,
            });
        }
        if let Some(sys) = self.world.render.part_systems.get_mut(&sys_id) {
            let cap = 8192usize.saturating_sub(sys.particles.len());
            sys.particles.extend(spawned.into_iter().take(cap));
        }
    }

    pub(crate) fn spawn_emitter_particles(
        &mut self,
        sys_id: i32,
        emitter_id: i32,
        kind: i32,
        raw_count: i32,
    ) {
        if raw_count == 0 {
            return;
        }
        let Some((rect, shape, distr)) = self
            .world
            .render
            .part_systems
            .get(&sys_id)
            .and_then(|s| s.emitters.get(&emitter_id))
            .map(|e| (e.rect, e.shape, e.distr))
        else {
            return;
        };
        let count = if raw_count < 0 {
            let denom = raw_count.unsigned_abs();
            if self.rng.next().is_multiple_of(denom) {
                1
            } else {
                0
            }
        } else {
            raw_count.min(2048) as usize
        };
        if count == 0 {
            return;
        }
        let [xmin, xmax, ymin, ymax] = rect;
        let cx = (xmin + xmax) * 0.5;
        let cy = (ymin + ymax) * 0.5;
        let rx = (xmax - xmin) * 0.5;
        let ry = (ymax - ymin) * 0.5;
        let sample_distr = |rng: &mut crate::builtins::Random| -> f64 {
            match distr {
                1 => {
                    // Gaussian-like bell centered at 0.5 in [0, 1]
                    (rng.unit() + rng.unit() + rng.unit()) / 3.0
                }
                2 => {
                    // Inverse Gaussian (biased toward edges 0 and 1)
                    let u = (rng.unit() + rng.unit() + rng.unit()) / 3.0;
                    if u < 0.5 { 0.5 - u } else { 1.5 - u }
                }
                _ => rng.unit(),
            }
        };
        for _ in 0..count {
            let (px, py) = match shape {
                1 => {
                    // ps_shape_ellipse
                    let a = self.rng.unit() * std::f64::consts::TAU;
                    let r = match distr {
                        1 => (self.rng.unit() + self.rng.unit()) * 0.5,
                        2 => 1.0 - (self.rng.unit() * self.rng.unit()),
                        _ => self.rng.unit().sqrt(),
                    };
                    (cx + a.cos() * rx * r, cy + a.sin() * ry * r)
                }
                2 => {
                    // ps_shape_diamond
                    let u = sample_distr(&mut self.rng) * 2.0 - 1.0;
                    let v = sample_distr(&mut self.rng) * 2.0 - 1.0;
                    (cx + (u + v) * 0.5 * rx, cy + (u - v) * 0.5 * ry)
                }
                3 => {
                    // ps_shape_line
                    let t = sample_distr(&mut self.rng);
                    (xmin + (xmax - xmin) * t, ymin + (ymax - ymin) * t)
                }
                _ => {
                    // ps_shape_rectangle
                    let tx = sample_distr(&mut self.rng);
                    let ty = sample_distr(&mut self.rng);
                    (xmin + (xmax - xmin) * tx, ymin + (ymax - ymin) * ty)
                }
            };
            self.spawn_particles(sys_id, px, py, kind, 1, None);
        }
    }

    pub(crate) fn update_particle_system(&mut self, sys_id: i32) {
        // 1. Process enabled streaming emitters
        let stream_jobs: Vec<(i32, i32, i32)> = {
            let Some(sys) = self.world.render.part_systems.get_mut(&sys_id) else {
                return;
            };
            let mut jobs = Vec::new();
            for (&em_id, em) in &mut sys.emitters {
                if !em.enabled || em.stream_type < 0 || em.stream_count == 0 {
                    continue;
                }
                if em.delay_left > 0.0 {
                    em.delay_left -= 1.0;
                    continue;
                }
                if em.interval_left > 0.0 {
                    em.interval_left -= 1.0;
                    continue;
                }
                jobs.push((em_id, em.stream_type, em.stream_count));
                if em.interval_max > 0.0 {
                    em.interval_left = em.interval_min
                        + self.rng.unit() * (em.interval_max - em.interval_min).max(0.0);
                }
            }
            jobs
        };
        for (em_id, kind, count) in stream_jobs {
            self.spawn_emitter_particles(sys_id, em_id, kind, count);
        }

        // 2. Advance existing particles & collect step/death spawns
        let mut child_spawns: Vec<(f64, f64, i32, i32)> = Vec::new();
        let fps = self.world.fps.max(1.0);
        if let Some(sys) = self.world.render.part_systems.get_mut(&sys_id) {
            let part_types = &self.world.render.part_types;
            let graphics = &self.world.assets.graphics;
            for p in &mut sys.particles {
                if let Some(pt) = part_types.get(&p.kind) {
                    if pt.speed[2] != 0.0 || pt.dir[2] != 0.0 {
                        p.speed = (p.speed + pt.speed[2]).max(0.0);
                        p.dir += pt.dir[2];
                        let (s, c) = p.dir.to_radians().sin_cos();
                        p.vx = p.speed * c;
                        p.vy = -p.speed * s;
                    }
                    if pt.gravity != 0.0 {
                        let (s, c) = pt.gravity_dir.to_radians().sin_cos();
                        p.vx += pt.gravity * c;
                        p.vy -= pt.gravity * s;
                        p.speed = p.vx.hypot(p.vy);
                        if p.speed > 1e-9 {
                            p.dir = (-p.vy).atan2(p.vx).to_degrees().rem_euclid(360.0);
                        }
                    }
                    p.x += p.vx;
                    p.y += p.vy;
                    p.size_x = (p.size_x + pt.size_x[2]).max(0.0);
                    p.size_y = (p.size_y + pt.size_y[2]).max(0.0);
                    if pt.orient_relative {
                        p.angle = p.dir + pt.orient[2];
                    } else {
                        p.angle += pt.orient[2];
                    }
                    if pt.sprite >= 0 && pt.sprite_animate {
                        if let Some(spr) = graphics.sprite(pt.sprite) {
                            let n = spr.frames.len().max(1) as f64;
                            if pt.sprite_stretch {
                                let t = (1.0 - p.life / p.max_life.max(1.0)).clamp(0.0, 1.0);
                                p.frame = (t * n).min(n - 1.0);
                            } else {
                                let rate = match spr.speed {
                                    Some((spd, true)) => spd,
                                    Some((spd, false)) => spd / fps,
                                    None => 1.0,
                                };
                                p.frame = (p.frame + rate).rem_euclid(n);
                            }
                        }
                    }
                    if pt.step_count != 0 && pt.step_type >= 0 && pt.step_type != p.kind {
                        child_spawns.push((p.x, p.y, pt.step_type, pt.step_count));
                    }
                } else {
                    p.x += p.vx;
                    p.y += p.vy;
                }
                p.life -= 1.0;
                if p.life <= 0.0 {
                    if let Some(pt) = part_types.get(&p.kind) {
                        if pt.death_count != 0 && pt.death_type >= 0 && pt.death_type != p.kind {
                            child_spawns.push((p.x, p.y, pt.death_type, pt.death_count));
                        }
                    }
                }
            }
            sys.particles.retain(|p| p.life > 0.0);
        }
        for (cx, cy, kind, count) in child_spawns {
            self.spawn_particles(sys_id, cx, cy, kind, count, None);
        }
    }

    pub(crate) fn draw_particle_system(&mut self, sys_id: i32) {
        let Some((sys_pos, old_to_new, particles)) = self
            .world
            .render
            .part_systems
            .get(&sys_id)
            .filter(|s| !s.particles.is_empty())
            .map(|s| (s.position, s.old_to_new, s.particles.clone()))
        else {
            return;
        };
        let part_types = self.world.render.part_types.clone();
        let saved_raster = self.world.render.raster;
        let iter: Box<dyn Iterator<Item = &crate::render_state::Particle>> = if old_to_new {
            Box::new(particles.iter())
        } else {
            Box::new(particles.iter().rev())
        };
        for p in iter {
            let pt = part_types.get(&p.kind);
            let t = (1.0 - p.life / p.max_life.max(1.0)).clamp(0.0, 1.0);
            let alpha = if let Some(pt) = pt {
                match pt.alpha_count {
                    1 => pt.alphas[0],
                    2 => pt.alphas[0] + (pt.alphas[1] - pt.alphas[0]) * t,
                    _ => {
                        if t < 0.5 {
                            pt.alphas[0] + (pt.alphas[1] - pt.alphas[0]) * (t * 2.0)
                        } else {
                            pt.alphas[1] + (pt.alphas[2] - pt.alphas[1]) * ((t - 0.5) * 2.0)
                        }
                    }
                }
            } else {
                (1.0 - t).clamp(0.0, 1.0)
            }
            .clamp(0.0, 1.0);
            if alpha <= 0.0 {
                continue;
            }
            let color = p.color_override.unwrap_or_else(|| {
                pt.map(|pt| match pt.color_mode {
                    crate::render_state::ParticleColorMode::Stops { colors, count } => {
                        match count {
                            1 => colors[0],
                            2 => lerp_bgr_u32(colors[0], colors[1], t),
                            _ => {
                                if t < 0.5 {
                                    lerp_bgr_u32(colors[0], colors[1], t * 2.0)
                                } else {
                                    lerp_bgr_u32(colors[1], colors[2], (t - 0.5) * 2.0)
                                }
                            }
                        }
                    }
                    _ => 0x00ff_ffff,
                })
                .unwrap_or(0x00ff_ffff)
            });
            let additive = pt.is_some_and(|t| t.additive);
            if additive {
                self.world.render.raster.set_blend_mode(1);
            } else {
                self.world.render.raster = saved_raster;
            }
            let px = sys_pos[0] + p.x;
            let py = sys_pos[1] + p.y;
            let sx = p.size_x * pt.map(|t| t.scale[0]).unwrap_or(1.0);
            let sy = p.size_y * pt.map(|t| t.scale[1]).unwrap_or(1.0);
            if let Some(spr) = pt.map(|t| t.sprite).filter(|&s| s >= 0) {
                let mut style = default_sprite_draw([px, py]);
                style.id = spr;
                style.frame = p.frame;
                style.scale = [sx, sy];
                style.angle = p.angle;
                style.blend = Color(color & 0x00ff_ffff);
                style.alpha = alpha;
                let _ = self.world.paint_sprite(style);
            } else {
                let raster = self.world.render.raster_for_draw();
                if let Some(canvas) = self.world.canvas_target() {
                    canvas.raster = raster;
                    let shape = pt.map(|t| t.shape).unwrap_or(0);
                    let col = Color(color & 0x00ff_ffff);
                    let rx = (sx * 4.0).abs().max(0.5);
                    let ry = (sy * 4.0).abs().max(0.5);
                    match shape {
                        0 => {
                            // pt_shape_pixel
                            let hx = sx.abs().max(0.5) * 0.5;
                            let hy = sy.abs().max(0.5) * 0.5;
                            canvas.rectangle(
                                [px - hx, py - hy],
                                [px + hx, py + hy],
                                false,
                                col,
                                alpha,
                            );
                        }
                        2 => {
                            // pt_shape_square
                            canvas.rectangle(
                                [px - rx, py - ry],
                                [px + rx, py + ry],
                                false,
                                col,
                                alpha,
                            );
                        }
                        3 => {
                            // pt_shape_line
                            let (sn, cs) = p.angle.to_radians().sin_cos();
                            let dx = cs * rx * 1.5;
                            let dy = -sn * ry * 1.5;
                            canvas.line([px - dx, py - dy], [px + dx, py + dy], col, alpha);
                        }
                        5 | 6 => {
                            // pt_shape_circle / pt_shape_ring
                            canvas.ellipse_color(
                                [px - rx, py - ry],
                                [px + rx, py + ry],
                                true,
                                [col.rgba(alpha); 2],
                            );
                        }
                        4 | 8 | 9 | 13 => {
                            // pt_shape_star / flare / spark / snow
                            let (sn, cs) = p.angle.to_radians().sin_cos();
                            canvas.line(
                                [px - cs * rx, py + sn * ry],
                                [px + cs * rx, py - sn * ry],
                                col,
                                alpha,
                            );
                            canvas.line(
                                [px - sn * rx, py - cs * ry],
                                [px + sn * rx, py + cs * ry],
                                col,
                                alpha,
                            );
                        }
                        _ => {
                            // pt_shape_disk / sphere / explosion / cloud / smoke
                            let edge_col = if matches!(shape, 7 | 10 | 11 | 12) {
                                col.rgba(0.0)
                            } else {
                                col.rgba(alpha)
                            };
                            canvas.ellipse_color(
                                [px - rx, py - ry],
                                [px + rx, py + ry],
                                false,
                                [col.rgba(alpha), edge_col],
                            );
                        }
                    }
                }
            }
        }
        self.world.render.raster = saved_raster;
    }

    pub(super) fn draw_single_instance(&mut self, id: i32) -> Result<()> {
        if self.world.deactivated.contains(&id) || self.world.pending_destroy.contains(&id) {
            return Ok(());
        }
        let Some(instance) = self.world.instances.get(&id) else {
            return Ok(());
        };
        if !instance.visible {
            return Ok(());
        }
        let t_inst = crate::profile::start();
        let inst_obj_id = instance.object;
        let inst_layer = instance.layer;
        if inst_layer >= 0
            && self
                .world
                .layers
                .iter()
                .any(|layer| layer.id == inst_layer && !layer.visible)
        {
            return Ok(());
        }
        let has_draw = self
            .world
            .assets
            .objects
            .get(instance.object as usize)
            .is_some_and(|o| o.has_draw_event);
        if has_draw {
            self.dispatch(id, id, 8, 0, 0)?;
        } else {
            self.world.paint_instance(id)?;
        }
        if t_inst.is_some() {
            let name = self
                .world
                .assets
                .objects
                .get(inst_obj_id as usize)
                .map(|o| o.name.as_ref())
                .unwrap_or("unknown");
            let key = if has_draw {
                format!("draw_obj.{name}")
            } else {
                "draw_obj.<default_sprite>".to_string()
            };
            crate::profile::record(t_inst, &key, 0);
        }
        Ok(())
    }

    #[cfg(target_arch = "wasm32")]
    pub fn web_poll_video_command(&mut self) -> Option<String> {
        self.world.render.video.pending_commands.pop_front()
    }

    #[cfg(target_arch = "wasm32")]
    pub fn web_push_video_meta(&mut self, width: u32, height: u32, duration_ms: f64) {
        self.world
            .render
            .video
            .push_web_meta(width, height, duration_ms);
    }

    #[cfg(target_arch = "wasm32")]
    pub fn web_push_video_frame(&mut self, width: u32, height: u32, position_ms: f64, rgba: &[u8]) {
        if width == 0 || height == 0 || rgba.len() != width as usize * height as usize * 4 {
            return;
        }
        let current_id = self.world.render.video.surface_id;
        if let Some((surf_id, canvas_ptr)) = self
            .world
            .render
            .ensure_video_surface(current_id, width, height)
        {
            self.world.render.video.surface_id = surf_id;
            unsafe {
                let canvas = &mut *canvas_ptr;
                if canvas.pixels().len() == rgba.len() {
                    canvas.pixels_mut().copy_from_slice(rgba);
                    self.world.render.video.has_frame = true;
                }
            }
            if position_ms.is_finite() && position_ms >= 0.0 {
                self.world.render.video.position_ms = position_ms;
            }
        }
    }

    #[cfg(target_arch = "wasm32")]
    pub fn web_push_video_ended(&mut self) {
        self.world.render.video.push_web_ended();
    }
}

pub(super) fn port_extent(views: &[ActiveView]) -> Option<(u32, u32)> {
    let mut size = [0.0_f64; 2];
    for view in views {
        for i in 0..2 {
            size[i] = size[i].max(view.port[i] + view.port[i + 2]);
        }
    }
    (size[0] > 0.0 && size[1] > 0.0).then(|| {
        let [w, h] = size.map(|v| v.ceil().min(8192.0) as u32);
        (w, h)
    })
}

pub(super) fn launch_words(command: &str) -> Result<Vec<String>> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quoted = false;
    let mut started = false;
    let mut chars = command.chars().peekable();
    while let Some(character) = chars.next() {
        match character {
            '"' => {
                quoted = !quoted;
                started = true;
            }
            '\\' if chars.peek() == Some(&'"') => {
                chars.next();
                word.push('"');
                started = true;
            }
            ch if ch.is_whitespace() && !quoted => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            ch => {
                word.push(ch);
                started = true;
            }
        }
    }
    if quoted {
        return Err(Error::new("unterminated game_change argument"));
    }
    if started {
        words.push(word);
    }
    Ok(words)
}

pub(super) fn resolve_path_ci(base: &Path, relative: &str) -> Option<PathBuf> {
    let direct = base.join(relative);
    if crate::vfs::exists(&direct) {
        return Some(direct);
    }
    let mut current = base.to_path_buf();
    for component in Path::new(relative).components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                current.push("..");
            }
            Component::Normal(part) => {
                let exact = current.join(part);
                if crate::vfs::exists(&exact) {
                    current = exact;
                } else {
                    let target = part.to_string_lossy().to_ascii_lowercase();
                    let matched = crate::vfs::read_dir_names(&current)
                        .ok()?
                        .into_iter()
                        .find(|name| name.to_ascii_lowercase() == target)?;
                    current = current.join(matched);
                }
            }
            _ => return None,
        }
    }
    Some(current)
}
