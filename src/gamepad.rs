#[cfg(target_os = "none")]
#[allow(unused_imports)]
use crate::{float_ext::FloatMath as _, std};
#[cfg(target_os = "none")]
#[allow(unused_imports)]
use alloc::{borrow::ToOwned, boxed::Box, format, string::{String, ToString}, vec, vec::Vec};
use std::collections::{BTreeMap, VecDeque};

#[derive(Default)]
pub(crate) struct Gamepads {
    devices: BTreeMap<i32, Pad>,
    pub available: bool,
    pending_events: VecDeque<(&'static str, i32)>,
}

struct Pad {
    name: String,
    buttons: [f64; 16],
    previous: [f64; 16],
    axes: [f64; 4],
    threshold: f64,
    deadzone: f64,
    vibration: (f64, f64),
    vibration_dirty: bool,
    led_color: Option<[u8; 3]>,
    led_dirty: bool,
}

impl Gamepads {
    pub fn update(&mut self, slot: i32, name: &str, buttons: [f64; 16], axes: [f64; 4]) {
        let is_new = !self.devices.contains_key(&slot);
        let device = self.devices.entry(slot).or_insert_with(|| Pad {
            name: name.to_owned(),
            buttons: [0.0; 16],
            previous: [0.0; 16],
            axes: [0.0; 4],
            threshold: 0.5,
            deadzone: 0.0,
            vibration: (0.0, 0.0),
            vibration_dirty: false,
            led_color: None,
            led_dirty: false,
        });
        device.buttons = buttons;
        device.axes = axes;
        if is_new {
            self.pending_events.push_back(("gamepad discovered", slot));
        }
    }

    pub fn remove(&mut self, slot: i32) {
        if self.devices.remove(&slot).is_some() {
            self.pending_events.push_back(("gamepad lost", slot));
        }
    }

    pub fn take_event(&mut self) -> Option<(&'static str, i32)> {
        self.pending_events.pop_front()
    }

    /// Re-queue `"gamepad discovered"` for all currently connected pads (e.g. after `game_change`
    /// so the newly loaded chapter's `obj_gamecontroller` Async - System event discovers them!).
    pub fn requeue_connected(&mut self) {
        for &slot in self.devices.keys() {
            self.pending_events.push_back(("gamepad discovered", slot));
        }
    }

    pub fn connected(&self, slot: i32) -> bool {
        self.devices.contains_key(&slot)
    }

    pub fn name(&self, slot: i32) -> &str {
        self.devices
            .get(&slot)
            .map(|pad| pad.name.as_str())
            .unwrap_or_default()
    }

    pub fn slots(&self) -> i32 {
        self.devices
            .last_key_value()
            .map(|(&slot, _)| slot + 1)
            .unwrap_or(0)
    }

    pub fn value(&self, slot: i32, key: i32) -> f64 {
        let Some(pad) = self.devices.get(&slot) else {
            return 0.0;
        };
        let key = key.saturating_sub(32769) as usize;
        pad.buttons
            .get(key)
            .copied()
            .or_else(|| {
                let axis = pad.axes.get(key.checked_sub(16)?)?;
                if axis.abs() <= pad.deadzone {
                    Some(0.0)
                } else {
                    Some(
                        axis.signum() * (axis.abs() - pad.deadzone)
                            / (1.0 - pad.deadzone).max(0.0001),
                    )
                }
            })
            .unwrap_or_default()
    }

    pub fn check(&self, slot: i32, key: i32, edge: i32) -> bool {
        let Some(pad) = self.devices.get(&slot) else {
            return false;
        };
        let key = key.saturating_sub(32769) as usize;
        let Some(value) = pad.buttons.get(key) else {
            return false;
        };
        let down = *value >= pad.threshold;
        let previous = pad.previous[key] >= pad.threshold;
        match edge {
            1 => down && !previous,
            -1 => !down && previous,
            _ => down,
        }
    }

    pub fn threshold(&self, slot: i32) -> f64 {
        self.devices
            .get(&slot)
            .map(|pad| pad.threshold)
            .unwrap_or(0.5)
    }

    pub fn set_threshold(&mut self, slot: i32, threshold: f64) {
        if let Some(pad) = self.devices.get_mut(&slot) {
            pad.threshold = threshold.clamp(0.0001, 1.0);
        }
    }

    pub fn deadzone(&self, slot: i32) -> f64 {
        self.devices
            .get(&slot)
            .map(|pad| pad.deadzone)
            .unwrap_or_default()
    }

    pub fn set_deadzone(&mut self, slot: i32, deadzone: f64) {
        if let Some(pad) = self.devices.get_mut(&slot) {
            pad.deadzone = deadzone.clamp(0.0, 1.0);
        }
    }

    pub fn set_vibration(&mut self, slot: i32, left: f64, right: f64) {
        let left = if left.is_finite() {
            left.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let right = if right.is_finite() {
            right.clamp(0.0, 1.0)
        } else {
            0.0
        };
        if let Some(pad) = self.devices.get_mut(&slot) {
            if pad.vibration != (left, right) {
                pad.vibration = (left, right);
                pad.vibration_dirty = true;
            }
        }
    }

    pub fn vibration(&self, slot: i32) -> (f64, f64) {
        self.devices
            .get(&slot)
            .map(|pad| pad.vibration)
            .unwrap_or((0.0, 0.0))
    }

    pub fn set_color(&mut self, slot: i32, bgr: u32) {
        let rgb = [
            (bgr & 0xff) as u8,
            ((bgr >> 8) & 0xff) as u8,
            ((bgr >> 16) & 0xff) as u8,
        ];
        if let Some(pad) = self.devices.get_mut(&slot) {
            if pad.led_color != Some(rgb) {
                pad.led_color = Some(rgb);
                pad.led_dirty = true;
            }
        }
    }

    pub fn take_feedback(&mut self, slot: i32) -> (Option<(f64, f64)>, Option<[u8; 3]>) {
        let Some(pad) = self.devices.get_mut(&slot) else {
            return (None, None);
        };
        let vib = if pad.vibration_dirty {
            pad.vibration_dirty = false;
            Some(pad.vibration)
        } else {
            None
        };
        let led = if pad.led_dirty {
            pad.led_dirty = false;
            pad.led_color
        } else {
            None
        };
        (vib, led)
    }

    pub fn stop_all_vibration(&mut self) {
        for pad in self.devices.values_mut() {
            if pad.vibration != (0.0, 0.0) {
                pad.vibration = (0.0, 0.0);
                pad.vibration_dirty = true;
            }
        }
    }

    pub fn advance(&mut self) {
        for pad in self.devices.values_mut() {
            pad.previous = pad.buttons;
        }
    }
}
