//! Configurable runner hotkeys shared between `gmvm play` and the Qt6 side overlay.
//!
//! Stored at `~/.config/gmvm/hotkeys.json` (or `$XDG_CONFIG_HOME/gmvm/hotkeys.json`,
//! `%APPDATA%/gmvm/hotkeys.json` on Windows) so changes made in the Qt6 Bindings tab
//! take effect live in the running player without restarting.

use crate::{Error, Result};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HotkeyConfig {
    pub toggle_menu: String,
    pub pause: String,
    pub toggle_fps: String,
    pub toggle_mute: String,
    pub toggle_fullscreen: String,
    pub screenshot: String,
    pub fast_forward: String,
}

impl Default for HotkeyConfig {
    fn default() -> Self {
        Self {
            toggle_menu: "F1".into(),
            pause: "F2".into(),
            toggle_fps: "F3".into(),
            toggle_mute: "F8".into(),
            toggle_fullscreen: "F11".into(),
            screenshot: "F12".into(),
            fast_forward: "Tab".into(),
        }
    }
}

impl HotkeyConfig {
    pub fn config_path() -> PathBuf {
        if let Ok(custom) = std::env::var("GMVM_HOTKEYS_PATH") {
            let trimmed = custom.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed);
            }
        }
        #[cfg(target_os = "windows")]
        {
            if let Ok(appdata) = std::env::var("APPDATA") {
                if !appdata.trim().is_empty() {
                    return PathBuf::from(appdata).join("gmvm").join("hotkeys.json");
                }
            }
        }
        if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
            if !xdg.trim().is_empty() {
                return PathBuf::from(xdg).join("gmvm").join("hotkeys.json");
            }
        }
        if let Ok(home) = std::env::var("HOME") {
            if !home.trim().is_empty() {
                return PathBuf::from(home)
                    .join(".config")
                    .join("gmvm")
                    .join("hotkeys.json");
            }
        }
        PathBuf::from("hotkeys.json")
    }

    pub fn load_or_default() -> Self {
        let path = Self::config_path();
        if let Ok(cfg) = Self::load_from(&path) {
            return cfg;
        }
        let def = Self::default();
        let _ = def.save_to(&path);
        def
    }

    pub fn load_from(path: &Path) -> Result<Self> {
        let raw = std::fs::read_to_string(path)?;
        let val: serde_json::Value =
            serde_json::from_str(&raw).map_err(|e| Error::new(format!("hotkeys.json: {e}")))?;
        let mut cfg = Self::default();
        let get_str = |key: &str, fallback: &str| -> String {
            val.get(key)
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(fallback)
                .to_string()
        };
        cfg.toggle_menu = get_str("toggle_menu", &cfg.toggle_menu);
        cfg.pause = get_str("pause", &cfg.pause);
        cfg.toggle_fps = get_str("toggle_fps", &cfg.toggle_fps);
        cfg.toggle_mute = get_str("toggle_mute", &cfg.toggle_mute);
        cfg.toggle_fullscreen = get_str("toggle_fullscreen", &cfg.toggle_fullscreen);
        cfg.screenshot = get_str("screenshot", &cfg.screenshot);
        cfg.fast_forward = get_str("fast_forward", &cfg.fast_forward);
        Ok(cfg)
    }

    pub fn save_to(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let json = serde_json::json!({
            "toggle_menu": self.toggle_menu,
            "pause": self.pause,
            "toggle_fps": self.toggle_fps,
            "toggle_mute": self.toggle_mute,
            "toggle_fullscreen": self.toggle_fullscreen,
            "screenshot": self.screenshot,
            "fast_forward": self.fast_forward,
        });
        let pretty = serde_json::to_string_pretty(&json)
            .map_err(|e| Error::new(format!("serialize hotkeys: {e}")))?;
        std::fs::write(path, format!("{pretty}\n"))?;
        Ok(())
    }

    pub fn mtime(path: &Path) -> Option<SystemTime> {
        std::fs::metadata(path).ok()?.modified().ok()
    }

    pub fn toggle_menu_vk(&self) -> Option<i32> {
        parse_key_name(&self.toggle_menu)
    }
    pub fn pause_vk(&self) -> Option<i32> {
        parse_key_name(&self.pause)
    }
    pub fn toggle_fps_vk(&self) -> Option<i32> {
        parse_key_name(&self.toggle_fps)
    }
    pub fn toggle_mute_vk(&self) -> Option<i32> {
        parse_key_name(&self.toggle_mute)
    }
    pub fn toggle_fullscreen_vk(&self) -> Option<i32> {
        parse_key_name(&self.toggle_fullscreen)
    }
    pub fn screenshot_vk(&self) -> Option<i32> {
        parse_key_name(&self.screenshot)
    }
    pub fn fast_forward_vk(&self) -> Option<i32> {
        parse_key_name(&self.fast_forward)
    }
}

/// Convert a human-readable key name (as stored in `hotkeys.json`) into the GM/SDL VK code.
pub fn parse_key_name(name: &str) -> Option<i32> {
    let norm = name.trim().to_ascii_uppercase();
    if norm.is_empty() || norm == "NONE" || norm == "UNBOUND" {
        return None;
    }
    if norm.len() == 1 {
        let ch = norm.as_bytes()[0];
        if ch.is_ascii_uppercase() || ch.is_ascii_digit() {
            return Some(i32::from(ch));
        }
    }
    Some(match norm.as_str() {
        "F1" => 112,
        "F2" => 113,
        "F3" => 114,
        "F4" => 115,
        "F5" => 116,
        "F6" => 117,
        "F7" => 118,
        "F8" => 119,
        "F9" => 120,
        "F10" => 121,
        "F11" => 122,
        "F12" => 123,
        "TAB" => 9,
        "BACKSPACE" | "BACK" => 8,
        "ENTER" | "RETURN" => 13,
        "ESCAPE" | "ESC" => 27,
        "SPACE" => 32,
        "PAGEUP" | "PGUP" => 33,
        "PAGEDOWN" | "PGDN" => 34,
        "END" => 35,
        "HOME" => 36,
        "LEFT" => 37,
        "UP" => 38,
        "RIGHT" => 39,
        "DOWN" => 40,
        "INSERT" | "INS" => 45,
        "DELETE" | "DEL" => 46,
        "GRAVE" | "TILDE" | "`" => 192,
        "MINUS" | "-" => 189,
        "EQUALS" | "=" => 187,
        "[" | "LEFTBRACKET" => 219,
        "]" | "RIGHTBRACKET" => 221,
        "\\" | "BACKSLASH" => 220,
        ";" | "SEMICOLON" => 186,
        "'" | "APOSTROPHE" => 222,
        "," | "COMMA" => 188,
        "." | "PERIOD" => 190,
        "/" | "SLASH" => 191,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotkey_round_trip_and_parse() {
        let dir = std::env::temp_dir().join(format!(
            "gmvm_hotkeys_test_{}",
            std::process::id()
        ));
        let path = dir.join("hotkeys.json");
        let mut cfg = HotkeyConfig::default();
        cfg.screenshot = "F9".into();
        cfg.fast_forward = "Backspace".into();
        cfg.save_to(&path).unwrap();

        let loaded = HotkeyConfig::load_from(&path).unwrap();
        assert_eq!(loaded, cfg);
        assert_eq!(loaded.screenshot_vk(), Some(120));
        assert_eq!(loaded.fast_forward_vk(), Some(8));
        assert_eq!(loaded.toggle_menu_vk(), Some(112));
        assert_eq!(parse_key_name("None"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
