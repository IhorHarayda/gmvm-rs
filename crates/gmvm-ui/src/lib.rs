//! Native Rust `egui` UI for `gmvm-rs` in Material Design 3 Dark Red.
//!
//! Provides two automatic modes:
//! - **Standalone Launcher** (`run_launcher`): RPCS3-grade library & native toolset when
//!   no `data.win` is found next to the executable (or via `gmvm ui`).
//! - **In-Game `F1` Overlay** (`run_overlay`): NVIDIA App-style right-docked M3 Modal Side Sheet
//!   with Emphasized Decelerate/Accelerate curves and Android 12+ stretch overscroll.
//!
//! Uses `eframe` on desktop (Linux/Windows/macOS) and an `sdl2` + `egui_glow` backend on
//! Android / Termux:X11 (`target_os = "android"`) so Termux builds cleanly without `proot-distro`
//! or `android-activity`.

pub mod file_dialog;
pub mod i18n;
pub mod launcher;
pub mod motion;
pub mod overlay;
pub mod overscroll;
#[cfg(any(target_os = "android", feature = "sdl2-backend"))]
pub mod sdl2_backend;
pub mod settings_panel;
pub mod state;
pub mod theme;
pub mod tools_panel;
#[cfg(feature = "wgpu-overlay")]
pub mod wgpu_overlay;

pub use egui;
#[cfg(feature = "wgpu-overlay")]
pub use wgpu;

use std::path::PathBuf;

use gmvm_core::Result;

pub use overlay::OverlayLaunchInfo;
pub use state::{GameSourceKind, RecentGame, UiSettings, detect_game_source, find_archive_in_dir};

/// Launch the RPCS3-grade Material Design 3 Dark Red standalone launcher window.
pub fn run_launcher(initial_target: Option<PathBuf>) -> Result<()> {
    #[cfg(not(target_os = "android"))]
    {
        use egui::ViewportBuilder;
        use gmvm_core::Error;

        let options = eframe::NativeOptions {
            viewport: ViewportBuilder::default()
                .with_title("gmvm-rs • v27.2")
                .with_inner_size([1060.0, 680.0])
                .with_min_inner_size([760.0, 520.0])
                .with_drag_and_drop(true),
            ..Default::default()
        };
        eframe::run_native(
            "gmvm-rs",
            options,
            Box::new(move |_cc| Ok(Box::new(launcher::LauncherApp::new(initial_target)))),
        )
        .map_err(|e| Error::new(format!("egui launcher error: {e}")))
    }

    #[cfg(target_os = "android")]
    {
        let mut app = launcher::LauncherApp::new(initial_target);
        sdl2_backend::run_sdl2_app(
            sdl2_backend::SdlWindowSpec {
                title: "gmvm-rs • v27.2",
                width: 1060,
                height: 680,
                borderless: false,
                always_on_top: false,
                dock_right: false,
                clear_rgba: sdl2_backend::surface_clear_rgba(),
            },
            move |ctx| app.update_ui(ctx),
        )
    }
}

/// Launch the NVIDIA App-style right-docked `F1` in-game overlay side sheet.
pub fn run_overlay(info: OverlayLaunchInfo) -> Result<()> {
    #[cfg(not(target_os = "android"))]
    {
        use egui::ViewportBuilder;
        use gmvm_core::Error;

        // Fullscreen transparent borderless viewport so the dim scrim covers the game
        // and the right-docked Material Design 3 side sheet slides smoothly from the right edge.
        let options = eframe::NativeOptions {
            viewport: ViewportBuilder::default()
                .with_title("gmvm-rs Overlay")
                .with_fullscreen(true)
                .with_decorations(false)
                .with_transparent(true)
                .with_always_on_top(),
            ..Default::default()
        };
        eframe::run_native(
            "gmvm-rs Overlay",
            options,
            Box::new(move |_cc| Ok(Box::new(overlay::OverlayApp::new(info)))),
        )
        .map_err(|e| Error::new(format!("egui overlay error: {e}")))
    }

    #[cfg(target_os = "android")]
    {
        let mut app = overlay::OverlayApp::new(info);
        sdl2_backend::run_sdl2_app(
            sdl2_backend::SdlWindowSpec {
                title: "gmvm-rs Overlay",
                width: 480,
                height: 760,
                borderless: true,
                always_on_top: true,
                dock_right: true,
                clear_rgba: sdl2_backend::surface_clear_rgba(),
            },
            move |ctx| app.update_ui(ctx),
        )
    }
}
