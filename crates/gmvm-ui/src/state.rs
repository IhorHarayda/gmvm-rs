//! Persistent UI settings, recent games library, and smart game/archive auto-detection.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use gmvm_core::hotkeys::HotkeyConfig;
use gmvm_tools::gmpk::GmpkStreamReader;
use serde::{Deserialize, Serialize};

use crate::i18n::Lang;
use crate::theme::ThemePreset;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GameSourceKind {
    DataWin,
    GameUnx,
    GameIos,
    GameDroid,
    Folder,
    Gmpk,
    Zip,
}

impl GameSourceKind {
    pub fn badge(self) -> &'static str {
        match self {
            Self::DataWin => "DATA.WIN",
            Self::GameUnx => "GAME.UNX",
            Self::GameIos => "GAME.IOS",
            Self::GameDroid => "DROID",
            Self::Folder => "FOLDER",
            Self::Gmpk => "GMPK",
            Self::Zip => "ZIP",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RecentGame {
    pub title: String,
    pub path: PathBuf,
    pub kind: GameSourceKind,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct UiSettings {
    pub lang: Lang,
    pub theme: ThemePreset,
    pub scale: u32, // 0 = Auto, 1..=4 = fixed integer scale
    pub fullscreen: bool,
    pub volume: f32,
    pub extra_args: String,
    pub overscroll_enabled: bool,
    pub recent_games: Vec<RecentGame>,
}

impl Default for UiSettings {
    fn default() -> Self {
        Self {
            lang: Lang::En,
            theme: ThemePreset::CrimsonRed,
            scale: 0,
            fullscreen: false,
            volume: 1.0,
            extra_args: String::new(),
            overscroll_enabled: true,
            recent_games: Vec::new(),
        }
    }
}

impl UiSettings {
    pub fn config_path() -> PathBuf {
        HotkeyConfig::config_path()
            .parent()
            .map(|p| p.join("ui_settings.json"))
            .unwrap_or_else(|| PathBuf::from("ui_settings.json"))
    }

    pub fn load_or_default() -> Self {
        let path = Self::config_path();
        fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<Self>(&raw).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let path = Self::config_path();
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = fs::write(path, json);
        }
    }

    pub fn record_recent(&mut self, game: RecentGame) {
        self.recent_games.retain(|g| g.path != game.path);
        self.recent_games.insert(0, game);
        self.recent_games.truncate(24);
        self.save();
    }
}

/// Automatically classify a user-selected file or directory (`data.win`, `game.unx`,
/// `game.ios`, `game.droid`, `.gmpk`, `.zip`, or a game directory containing one).
pub fn detect_game_source(path: &Path) -> Result<RecentGame, String> {
    if !path.exists() {
        return Err(format!("Path does not exist: {}", path.display()));
    }
    if path.is_dir() {
        if find_archive_in_dir(path).is_none() {
            return Err(format!(
                "No data.win / game.unx / game.ios / game.droid found inside {}",
                path.display()
            ));
        }
        let title = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "Game".to_string());
        return Ok(RecentGame {
            title,
            path: path.to_path_buf(),
            kind: GameSourceKind::Folder,
        });
    }

    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let kind = match ext.as_str() {
        "win" => GameSourceKind::DataWin,
        "unx" => GameSourceKind::GameUnx,
        "ios" => GameSourceKind::GameIos,
        "droid" => GameSourceKind::GameDroid,
        "gmpk" => GameSourceKind::Gmpk,
        "zip" => GameSourceKind::Zip,
        _ => {
            return Err(format!(
                "Unsupported file type: {} (expected data.win, game.unx, .gmpk, .zip, or folder)",
                path.display()
            ));
        }
    };

    let title = match kind {
        GameSourceKind::Gmpk | GameSourceKind::Zip => path
            .file_stem()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "Archive".to_string()),
        _ => path
            .parent()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                path.file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| "Game".to_string())
            }),
    };

    Ok(RecentGame {
        title,
        path: path.to_path_buf(),
        kind,
    })
}

/// Find the primary GameMaker archive inside a directory (root first, then chapter subdirs).
pub fn find_archive_in_dir(dir: &Path) -> Option<PathBuf> {
    for candidate in ["data.win", "game.unx", "game.ios", "game.droid"] {
        let p = dir.join(candidate);
        if p.is_file() {
            return Some(p);
        }
    }
    let entries = fs::read_dir(dir).ok()?;
    let mut subdirs: Vec<PathBuf> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    subdirs.sort();
    for sub in subdirs {
        for candidate in ["data.win", "game.unx", "game.ios", "game.droid"] {
            let p = sub.join(candidate);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

/// Resolve a `.gmpk` archive into a cached playable directory if needed, then spawn `gmvm play`.
pub fn launch_game(
    target: &RecentGame,
    settings: &UiSettings,
) -> Result<(std::process::Child, String), String> {
    let play_target: PathBuf = match target.kind {
        GameSourceKind::Gmpk => {
            let cache_dir = std::env::temp_dir()
                .join("gmvm-gmpk-cache")
                .join(sanitize_cache_name(&target.title));
            let mut reader = GmpkStreamReader::open(&target.path, 32)
                .map_err(|e| format!("Failed to open GMPK: {e}"))?;
            reader
                .extract_all(&cache_dir)
                .map_err(|e| format!("Failed to extract GMPK: {e}"))?;
            find_archive_in_dir(&cache_dir).unwrap_or(cache_dir)
        }
        GameSourceKind::Zip => {
            return Err(
                "Direct .zip launch is for the Web player — use Tools -> Web Server or extract first."
                    .to_string(),
            );
        }
        GameSourceKind::Folder => {
            find_archive_in_dir(&target.path).unwrap_or_else(|| target.path.clone())
        }
        _ => target.path.clone(),
    };

    let exe = std::env::current_exe().map_err(|e| format!("Cannot find gmvm executable: {e}"))?;
    let mut cmd = Command::new(exe);
    cmd.arg("play").arg(&play_target);
    if settings.fullscreen {
        cmd.arg("--fullscreen");
    }
    if settings.scale > 0 {
        cmd.arg("--scale").arg(settings.scale.to_string());
    }
    if (settings.volume - 1.0).abs() > 0.01 {
        cmd.arg("--volume").arg(format!("{:.2}", settings.volume));
    }
    let extra = settings.extra_args.trim();
    if !extra.is_empty() {
        cmd.arg("--");
        for tok in extra.split_whitespace() {
            cmd.arg(tok);
        }
    }

    let child = cmd
        .spawn()
        .map_err(|e| format!("Failed to launch gmvm: {e}"))?;
    Ok((child, format!("Launched {}", target.title)))
}

fn sanitize_cache_name(raw: &str) -> String {
    raw.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_supported_game_sources() {
        let tmp = std::env::temp_dir().join(format!("gmvm_ui_detect_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let data_win = tmp.join("data.win");
        fs::write(&data_win, b"FORM").unwrap();
        let gmpk = tmp.join("deltarune.gmpk");
        fs::write(&gmpk, b"GMPK").unwrap();

        assert_eq!(
            detect_game_source(&data_win).unwrap().kind,
            GameSourceKind::DataWin
        );
        assert_eq!(
            detect_game_source(&gmpk).unwrap().kind,
            GameSourceKind::Gmpk
        );
        assert_eq!(
            detect_game_source(&tmp).unwrap().kind,
            GameSourceKind::Folder
        );

        let _ = fs::remove_dir_all(&tmp);
    }
}
