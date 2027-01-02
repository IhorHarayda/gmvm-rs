use super::*;

#[derive(Default)]
pub(crate) struct Input {
    pub down: BTreeSet<i32>,
    pub pressed: BTreeSet<i32>,
    pub released: BTreeSet<i32>,
    pub pending_release: BTreeSet<i32>,
    pub last: i32,
    pub last_char: String,
    pub keyboard_string: String,
    pub mouse_pos: [f64; 2],
    pub mouse_down: BTreeSet<i32>,
    pub mouse_pressed: BTreeSet<i32>,
    pub mouse_released: BTreeSet<i32>,
    pub mouse_last_button: i32,
    pub mouse_wheel: i32,
}

impl Input {
    pub fn key(&mut self, code: i32, down: bool) {
        if down {
            self.pending_release.remove(&code);
            if self.down.insert(code) {
                self.pressed.insert(code);
                self.last = code;
                if (32..=126).contains(&code) {
                    let ch = char::from(code as u8);
                    self.last_char.clear();
                    self.last_char.push(ch);
                    if self.keyboard_string.len() < 1024 {
                        self.keyboard_string.push(ch);
                    }
                } else if code == 8 {
                    self.keyboard_string.pop();
                }
            }
        } else if self.pressed.contains(&code) {
            // Keep fast taps (keydown + keyup within one 30 FPS frame) visible to `keyboard_check`
            // for this tick, then release them after the tick completes.
            self.pending_release.insert(code);
        } else if self.down.remove(&code) {
            self.released.insert(code);
        }
    }

    pub fn end_tick(&mut self) {
        self.pressed.clear();
        self.released.clear();
        let pending = std::mem::take(&mut self.pending_release);
        for code in pending {
            if self.down.remove(&code) {
                self.released.insert(code);
            }
        }
        self.mouse_pressed.clear();
        self.mouse_released.clear();
        self.mouse_wheel = 0;
    }

    pub fn clear_key(&mut self, code: i32) {
        if code == 1 {
            self.down.clear();
            self.pressed.clear();
            self.released.clear();
            self.pending_release.clear();
        } else {
            self.down.remove(&code);
            self.pressed.remove(&code);
            self.released.remove(&code);
            self.pending_release.remove(&code);
        }
    }

    pub fn clear_mouse(&mut self, button: i32) {
        if button == -1 {
            self.mouse_down.clear();
            self.mouse_pressed.clear();
            self.mouse_released.clear();
        } else {
            self.mouse_down.remove(&button);
            self.mouse_pressed.remove(&button);
            self.mouse_released.remove(&button);
        }
    }

    pub fn clear_all(&mut self) {
        self.down.clear();
        self.pressed.clear();
        self.released.clear();
        self.pending_release.clear();
        self.mouse_down.clear();
        self.mouse_pressed.clear();
        self.mouse_released.clear();
        self.mouse_wheel = 0;
    }

    pub fn mouse_button(&mut self, button: i32, down: bool) {
        if down {
            if self.mouse_down.insert(button) {
                self.mouse_pressed.insert(button);
                self.mouse_last_button = button;
            }
        } else if self.mouse_down.remove(&button) {
            self.mouse_released.insert(button);
        }
    }

    pub fn check_mouse(&self, button: i32, edge: i32) -> bool {
        let set = match edge {
            1 => &self.mouse_pressed,
            -1 => &self.mouse_released,
            _ => &self.mouse_down,
        };
        match button {
            0 => set.is_empty(),
            -1 => !set.is_empty(),
            b => set.contains(&b),
        }
    }

    pub fn check(&self, code: i32, kind: u32) -> bool {
        let keys = match kind {
            9 => &self.pressed,
            10 => &self.released,
            _ => &self.down,
        };
        match code {
            0 => keys.is_empty(),
            1 => !keys.is_empty(),
            code => keys.contains(&code),
        }
    }
}
