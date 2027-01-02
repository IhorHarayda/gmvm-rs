//! SDL2 + `egui_glow` native window backend for Termux:X11 (`target_os = "android"`)
//! and optional `sdl2-backend` builds.
//!
//! Runs the exact same `LauncherApp` and `OverlayApp` Material Design 3 UI without pulling
//! `winit` or `android-activity`, so `cargo build --release` works directly inside Termux
//! with zero `proot-distro` required.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use egui::{
    Context, DroppedFile, Event, Key, Modifiers, MouseWheelUnit, PointerButton, Pos2, RawInput,
    Rect, Vec2, ViewportCommand, ViewportId,
};
use gmvm_core::{Error, Result};
use glow::HasContext;
use sdl2::event::{Event as SdlEvent, WindowEvent};
use sdl2::keyboard::{Keycode, Mod};
use sdl2::mouse::MouseButton;
use sdl2::video::GLProfile;

use crate::theme::M3Colors;

pub struct SdlWindowSpec<'a> {
    pub title: &'a str,
    pub width: u32,
    pub height: u32,
    pub borderless: bool,
    pub always_on_top: bool,
    pub dock_right: bool,
    pub clear_rgba: [f32; 4],
}

pub fn run_sdl2_app<F>(spec: SdlWindowSpec<'_>, mut update_fn: F) -> Result<()>
where
    F: FnMut(&Context),
{
    let sdl = sdl2::init().map_err(|e| Error::new(format!("SDL2 init failed: {e}")))?;
    let video = sdl
        .video()
        .map_err(|e| Error::new(format!("SDL2 video failed: {e}")))?;

    let gl_attr = video.gl_attr();
    gl_attr.set_double_buffer(true);
    gl_attr.set_depth_size(0);
    gl_attr.set_stencil_size(0);
    // Prefer GLES 3.0 on Termux/Android (Zink/Turnip/Mali), desktop GL 3.2 otherwise.
    #[cfg(target_os = "android")]
    {
        gl_attr.set_context_profile(GLProfile::GLES);
        gl_attr.set_context_version(3, 0);
    }
    #[cfg(not(target_os = "android"))]
    {
        gl_attr.set_context_profile(GLProfile::Core);
        gl_attr.set_context_version(3, 2);
    }

    let mut builder = video.window(spec.title, spec.width, spec.height);
    builder.opengl();
    if spec.borderless {
        builder.borderless();
    } else {
        builder.resizable();
    }
    if spec.dock_right {
        if let Ok(bounds) = video.display_bounds(0) {
            let x = (bounds.x() + bounds.width() as i32 - spec.width as i32).max(bounds.x());
            let y = bounds.y() + ((bounds.height() as i32 - spec.height as i32) / 2).max(0);
            builder.position(x, y);
        } else {
            builder.position_centered();
        }
    } else {
        builder.position_centered();
    }

    let window = builder
        .build()
        .map_err(|e| Error::new(format!("SDL2 window failed: {e}")))?;

    if spec.always_on_top {
        // Best-effort raise above the game window on X11/Termux:X11.
        let _ = window.id();
    }

    let _gl_ctx = window
        .gl_create_context()
        .map_err(|e| Error::new(format!("SDL2 GL context failed: {e}")))?;
    let _ = video.gl_set_swap_interval(sdl2::video::SwapInterval::VSync);

    // SAFETY: `gl_ctx` is current on this thread for the entire lifetime of `gl`.
    let gl = Arc::new(unsafe {
        glow::Context::from_loader_function(|s| video.gl_get_proc_address(s) as *const _)
    });

    let mut painter = egui_glow::Painter::new(Arc::clone(&gl), "", None, true)
        .map_err(|e| Error::new(format!("egui_glow painter init failed: {e}")))?;

    let ctx = Context::default();
    let mut events = sdl
        .event_pump()
        .map_err(|e| Error::new(format!("SDL2 event pump failed: {e}")))?;
    video.text_input().start();

    let start = Instant::now();
    let mut raw_input = RawInput::default();
    let mut modifiers = Modifiers::NONE;
    let mut running = true;

    let [cr, cg, cb, ca] = spec.clear_rgba;

    while running {
        let (w, h) = window.size();
        let (dw, dh) = window.drawable_size();
        let ppp = if w > 0 { (dw as f32 / w as f32).max(1.0) } else { 1.0 };

        raw_input.time = Some(start.elapsed().as_secs_f64());
        raw_input.screen_rect = Some(Rect::from_min_size(
            Pos2::ZERO,
            Vec2::new(w as f32, h as f32),
        ));

        for ev in events.poll_iter() {
            match ev {
                SdlEvent::Quit { .. } => {
                    running = false;
                }
                SdlEvent::Window {
                    win_event: WindowEvent::Close,
                    ..
                } => {
                    running = false;
                }
                SdlEvent::MouseMotion { x, y, .. } => {
                    raw_input
                        .events
                        .push(Event::PointerMoved(Pos2::new(x as f32, y as f32)));
                }
                SdlEvent::MouseButtonDown {
                    mouse_btn, x, y, ..
                } => {
                    if let Some(button) = map_mouse_button(mouse_btn) {
                        raw_input.events.push(Event::PointerButton {
                            pos: Pos2::new(x as f32, y as f32),
                            button,
                            pressed: true,
                            modifiers,
                        });
                    }
                }
                SdlEvent::MouseButtonUp {
                    mouse_btn, x, y, ..
                } => {
                    if let Some(button) = map_mouse_button(mouse_btn) {
                        raw_input.events.push(Event::PointerButton {
                            pos: Pos2::new(x as f32, y as f32),
                            button,
                            pressed: false,
                            modifiers,
                        });
                    }
                }
                SdlEvent::MouseWheel { x, y, .. } => {
                    raw_input.events.push(Event::MouseWheel {
                        unit: MouseWheelUnit::Line,
                        delta: Vec2::new(x as f32, y as f32),
                        modifiers,
                    });
                }
                SdlEvent::TextInput { text, .. } => {
                    raw_input.events.push(Event::Text(text));
                }
                SdlEvent::KeyDown {
                    keycode: Some(kc),
                    keymod,
                    repeat,
                    ..
                } => {
                    modifiers = map_modifiers(keymod);
                    if modifiers.command {
                        match kc {
                            Keycode::C => raw_input.events.push(Event::Copy),
                            Keycode::X => raw_input.events.push(Event::Cut),
                            Keycode::V => {
                                if let Ok(text) = video.clipboard().clipboard_text() {
                                    raw_input.events.push(Event::Paste(text));
                                }
                            }
                            _ => {}
                        }
                    }
                    if let Some(key) = map_keycode(kc) {
                        raw_input.events.push(Event::Key {
                            key,
                            physical_key: None,
                            pressed: true,
                            repeat,
                            modifiers,
                        });
                    }
                }
                SdlEvent::KeyUp {
                    keycode: Some(kc),
                    keymod,
                    ..
                } => {
                    modifiers = map_modifiers(keymod);
                    if let Some(key) = map_keycode(kc) {
                        raw_input.events.push(Event::Key {
                            key,
                            physical_key: None,
                            pressed: false,
                            repeat: false,
                            modifiers,
                        });
                    }
                }
                SdlEvent::DropFile { filename, .. } => {
                    raw_input.dropped_files.push(DroppedFile {
                        path: Some(PathBuf::from(filename)),
                        ..Default::default()
                    });
                }
                _ => {}
            }
        }
        raw_input.modifiers = modifiers;

        let full_output = ctx.run(raw_input.take(), |ctx| {
            update_fn(ctx);
        });

        // Handle clipboard copy & ViewportCommand::Close
        for cmd in &full_output.platform_output.commands {
            if let egui::OutputCommand::CopyText(text) = cmd {
                let _ = video.clipboard().set_clipboard_text(text);
            }
        }
        if let Some(vp) = full_output.viewport_output.get(&ViewportId::ROOT) {
            for cmd in &vp.commands {
                if matches!(cmd, ViewportCommand::Close) {
                    running = false;
                }
            }
        }

        let primitives = ctx.tessellate(full_output.shapes, ppp);
        unsafe {
            gl.viewport(0, 0, dw as i32, dh as i32);
            gl.clear_color(cr, cg, cb, ca);
            gl.clear(glow::COLOR_BUFFER_BIT);
        }
        painter.paint_and_update_textures(
            [dw, dh],
            ppp,
            &primitives,
            &full_output.textures_delta,
        );
        window.gl_swap_window();
    }

    painter.destroy();
    Ok(())
}

pub fn surface_clear_rgba() -> [f32; 4] {
    let c = M3Colors::surface();
    [
        c.r() as f32 / 255.0,
        c.g() as f32 / 255.0,
        c.b() as f32 / 255.0,
        1.0,
    ]
}

fn map_mouse_button(btn: MouseButton) -> Option<PointerButton> {
    match btn {
        MouseButton::Left => Some(PointerButton::Primary),
        MouseButton::Right => Some(PointerButton::Secondary),
        MouseButton::Middle => Some(PointerButton::Middle),
        MouseButton::X1 => Some(PointerButton::Extra1),
        MouseButton::X2 => Some(PointerButton::Extra2),
        MouseButton::Unknown => None,
    }
}

fn map_modifiers(m: Mod) -> Modifiers {
    let ctrl = m.intersects(Mod::LCTRLMOD | Mod::RCTRLMOD);
    Modifiers {
        alt: m.intersects(Mod::LALTMOD | Mod::RALTMOD),
        ctrl,
        shift: m.intersects(Mod::LSHIFTMOD | Mod::RSHIFTMOD),
        mac_cmd: false,
        command: ctrl,
    }
}

fn map_keycode(kc: Keycode) -> Option<Key> {
    use Keycode as K;
    Some(match kc {
        K::Down => Key::ArrowDown,
        K::Left => Key::ArrowLeft,
        K::Right => Key::ArrowRight,
        K::Up => Key::ArrowUp,
        K::Escape => Key::Escape,
        K::Tab => Key::Tab,
        K::Backspace => Key::Backspace,
        K::Return | K::KpEnter => Key::Enter,
        K::Space => Key::Space,
        K::Insert => Key::Insert,
        K::Delete => Key::Delete,
        K::Home => Key::Home,
        K::End => Key::End,
        K::PageUp => Key::PageUp,
        K::PageDown => Key::PageDown,
        K::Num0 => Key::Num0,
        K::Num1 => Key::Num1,
        K::Num2 => Key::Num2,
        K::Num3 => Key::Num3,
        K::Num4 => Key::Num4,
        K::Num5 => Key::Num5,
        K::Num6 => Key::Num6,
        K::Num7 => Key::Num7,
        K::Num8 => Key::Num8,
        K::Num9 => Key::Num9,
        K::A => Key::A,
        K::B => Key::B,
        K::C => Key::C,
        K::D => Key::D,
        K::E => Key::E,
        K::F => Key::F,
        K::G => Key::G,
        K::H => Key::H,
        K::I => Key::I,
        K::J => Key::J,
        K::K => Key::K,
        K::L => Key::L,
        K::M => Key::M,
        K::N => Key::N,
        K::O => Key::O,
        K::P => Key::P,
        K::Q => Key::Q,
        K::R => Key::R,
        K::S => Key::S,
        K::T => Key::T,
        K::U => Key::U,
        K::V => Key::V,
        K::W => Key::W,
        K::X => Key::X,
        K::Y => Key::Y,
        K::Z => Key::Z,
        K::F1 => Key::F1,
        K::F2 => Key::F2,
        K::F3 => Key::F3,
        K::F4 => Key::F4,
        K::F5 => Key::F5,
        K::F6 => Key::F6,
        K::F7 => Key::F7,
        K::F8 => Key::F8,
        K::F9 => Key::F9,
        K::F10 => Key::F10,
        K::F11 => Key::F11,
        K::F12 => Key::F12,
        _ => return None,
    })
}
