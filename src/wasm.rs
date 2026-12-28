use crate::graphics::Canvas;
use crate::Vm;
use std::path::{Path, PathBuf};
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
pub fn vfs_clear() {
    crate::vfs::clear();
}

#[wasm_bindgen]
pub fn vfs_write(path: &str, bytes: &[u8]) {
    crate::vfs::insert(path, bytes.to_vec());
}

#[wasm_bindgen]
pub fn vfs_read(path: &str) -> Option<Vec<u8>> {
    crate::vfs::read(Path::new(path)).ok()
}

#[wasm_bindgen]
pub fn vfs_drain_save_events() -> String {
    let events: Vec<serde_json::Value> = crate::vfs::drain_save_events()
        .into_iter()
        .map(|(path, written)| {
            serde_json::json!({
                "path": path,
                "op": if written { "write" } else { "delete" }
            })
        })
        .collect();
    serde_json::to_string(&events).unwrap_or_else(|_| "[]".to_string())
}

#[wasm_bindgen]
pub fn vfs_list_prefix(prefix: &str) -> String {
    let items = crate::vfs::list_prefix(prefix);
    serde_json::to_string(&items).unwrap_or_else(|_| "[]".to_string())
}

#[wasm_bindgen]
pub struct WebVm {
    vm: Vm,
    icon: Option<Canvas>,
    icon_caption: String,
}

fn apply_platform_hint(vm: &mut Vm, filename: &str) {
    let lower = filename.to_ascii_lowercase();
    if lower.ends_with(".ios") {
        vm.set_target_os(1);
    } else if lower.ends_with(".unx") {
        vm.set_target_os(6);
    } else if lower.ends_with(".droid") {
        vm.set_target_os(4);
    }
}

#[wasm_bindgen]
impl WebVm {
    #[wasm_bindgen(constructor)]
    pub fn new(bytes: &[u8], filename: &str) -> Result<WebVm, JsValue> {
        crate::vfs::clear();
        crate::vfs::insert(filename, bytes.to_vec());
        let mut vm = Vm::read_game(bytes).map_err(|err| JsValue::from_str(&err.to_string()))?;
        let root = Path::new(filename)
            .parent()
            .unwrap_or_else(|| Path::new(""))
            .to_path_buf();
        vm.set_vfs_roots(root, PathBuf::new());
        apply_platform_hint(&mut vm, filename);
        vm.start_game()
            .map_err(|err| JsValue::from_str(&err.to_string()))?;
        let icon = vm.game_icon();
        let icon_caption = vm.window_caption().to_owned();
        Ok(Self {
            vm,
            icon,
            icon_caption,
        })
    }

    pub fn from_vfs(entry_path: &str) -> Result<WebVm, JsValue> {
        let normalized = crate::vfs::normalize(Path::new(entry_path));
        let bytes = crate::vfs::read(Path::new(&normalized))
            .map_err(|err| JsValue::from_str(&format!("{entry_path}: {err}")))?;
        let mut vm = Vm::read_game(&bytes).map_err(|err| JsValue::from_str(&err.to_string()))?;
        let root = Path::new(&normalized)
            .parent()
            .unwrap_or_else(|| Path::new(""))
            .to_path_buf();
        vm.set_vfs_roots(root, PathBuf::new());
        apply_platform_hint(&mut vm, &normalized);
        vm.start_game()
            .map_err(|err| JsValue::from_str(&err.to_string()))?;
        let icon = vm.game_icon();
        let icon_caption = vm.window_caption().to_owned();
        Ok(Self {
            vm,
            icon,
            icon_caption,
        })
    }

    pub fn set_delta_time_us(&mut self, microseconds: f64) {
        self.vm.set_delta_time_us(microseconds);
    }

    pub fn tick(&mut self) -> Result<(), JsValue> {
        self.vm
            .tick()
            .map_err(|err| JsValue::from_str(&err.to_string()))?;
        if self.vm.window_caption() != self.icon_caption {
            self.icon_caption = self.vm.window_caption().to_owned();
            if let Some(icon) = self.vm.game_icon() {
                self.icon = Some(icon);
            }
        }
        Ok(())
    }

    pub fn width(&self) -> u32 {
        self.vm
            .frame()
            .map(|f| f.dimensions().0)
            .unwrap_or_else(|| self.vm.window_size().0)
    }

    pub fn height(&self) -> u32 {
        self.vm
            .frame()
            .map(|f| f.dimensions().1)
            .unwrap_or_else(|| self.vm.window_size().1)
    }

    pub fn frame_rate(&self) -> f64 {
        self.vm.frame_rate()
    }

    pub fn sample_rate(&self) -> u32 {
        crate::SAMPLE_RATE
    }

    pub fn ended(&self) -> bool {
        self.vm.ended()
    }

    pub fn caption(&self) -> String {
        self.vm.window_caption().to_owned()
    }

    pub fn save_dir(&self) -> String {
        crate::vfs::normalize(self.vm.save_directory())
    }

    pub fn save_namespace(&self) -> String {
        self.vm.save_namespace()
    }

    pub fn frame_ptr(&self) -> *const u8 {
        self.vm
            .frame()
            .map(|f| f.pixels().as_ptr())
            .unwrap_or(std::ptr::null())
    }

    pub fn frame_len(&self) -> usize {
        self.vm.frame().map(|f| f.pixels().len()).unwrap_or(0)
    }

    pub fn audio_ptr(&self) -> *const f32 {
        self.vm.audio_samples().as_ptr()
    }

    pub fn audio_len(&self) -> usize {
        self.vm.audio_samples().len()
    }

    pub fn key(&mut self, code: i32, down: bool) {
        self.vm.key(code, down);
    }

    pub fn clear_input(&mut self) {
        self.vm.clear_input();
    }

    pub fn icon_width(&self) -> u32 {
        self.icon.as_ref().map(|c| c.dimensions().0).unwrap_or(0)
    }

    pub fn icon_height(&self) -> u32 {
        self.icon.as_ref().map(|c| c.dimensions().1).unwrap_or(0)
    }

    pub fn icon_ptr(&self) -> *const u8 {
        self.icon
            .as_ref()
            .map(|c| c.pixels().as_ptr())
            .unwrap_or(std::ptr::null())
    }

    pub fn icon_len(&self) -> usize {
        self.icon.as_ref().map(|c| c.pixels().len()).unwrap_or(0)
    }

    pub fn mouse_move(&mut self, x: f64, y: f64) {
        self.vm.mouse_move(x, y);
    }

    pub fn mouse_button(&mut self, button: i32, down: bool) {
        self.vm.mouse_button(button, down);
    }

    pub fn mouse_wheel(&mut self, delta: i32) {
        self.vm.mouse_wheel(delta);
    }

    pub fn set_display_size(&mut self, width: u32, height: u32) {
        self.vm.set_display_size(width, height);
    }

    pub fn drain_logs(&mut self) -> String {
        self.vm.debug_log.drain(..).collect::<Vec<_>>().join("\n")
    }

    pub fn poll_video_command(&mut self) -> Option<String> {
        self.vm.world.render.video.pending_commands.pop_front()
    }

    pub fn push_video_meta(&mut self, width: u32, height: u32, duration_ms: f64) {
        self.vm
            .world
            .render
            .video
            .push_web_meta(width, height, duration_ms);
    }

    pub fn push_video_frame(&mut self, width: u32, height: u32, position_ms: f64, rgba: &[u8]) {
        if width == 0 || height == 0 || rgba.len() != width as usize * height as usize * 4 {
            return;
        }
        let current_id = self.vm.world.render.video.surface_id;
        if let Some((surf_id, canvas_ptr)) =
            self.vm.world.render.ensure_video_surface(current_id, width, height)
        {
            self.vm.world.render.video.surface_id = surf_id;
            unsafe {
                let canvas = &mut *canvas_ptr;
                if canvas.pixels().len() == rgba.len() {
                    canvas.pixels_mut().copy_from_slice(rgba);
                    self.vm.world.render.video.has_frame = true;
                }
            }
            if position_ms.is_finite() && position_ms >= 0.0 {
                self.vm.world.render.video.position_ms = position_ms;
            }
        }
    }

    pub fn push_video_ended(&mut self) {
        self.vm.world.render.video.push_web_ended();
    }
}
