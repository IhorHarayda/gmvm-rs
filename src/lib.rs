#![recursion_limit = "256"]
//! Xbox 360 Pure-Rust GameMaker Runner VM (`gmvm-xbox360`).
//!
//! Stripped of all browser (WASM) and PC-desktop (SDL2/wgpu/Qt6/HTTP/decompiler) code;
//! backed by a bounded-RAM streaming `.gmpk` virtual filesystem for Xbox 360!

pub mod gmpk;
pub mod gpu_cmd;
pub mod inflate;
pub mod layer_fx;
pub mod sequences;
pub mod shader_transpiler;

mod archive;
mod audio;
pub use audio::{AudioOutput, SAMPLE_RATE};
mod buffers;
mod builtins;
pub mod bytecode;
mod crypto;
mod ds;
mod fonts;
pub mod game;
mod gamepad;
pub mod graphics;
mod ini;
pub mod profile;
mod program;
mod raster;
mod render_state;
mod room_layers;
mod shaders;
mod text_files;
pub mod value;
pub mod vfs;
mod video;
pub mod vm;

pub use program::Program;
pub use value::Value;
pub use vm::Vm;

use std::path::{Path, PathBuf};
use std::sync::Arc;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Debug)]
pub struct Error(String);

impl Error {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }

    pub(crate) fn context(self, label: &str) -> Self {
        Self(format!("{label}: {}", self.0))
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Self(error.to_string())
    }
}

/// Self-contained Xbox 360 Game Runtime backed by a streaming `.gmpk` archive!
pub struct Xbox360GameRuntime {
    pub vm: Vm,
}

impl Xbox360GameRuntime {
    /// Boot directly from a mounted `.gmpk` archive (embedded or disk-streamed).
    /// `entry_rel` defaults to `"data.win"` (or e.g. `"chapter5_windows/data.win"`).
    pub fn boot_from_gmpk(archive: Arc<gmpk::GmpkArchive>, entry_rel: &str) -> Result<Self> {
        vfs::mount_gmpk(archive);
        let norm = vfs::normalize(Path::new(entry_rel));
        // Free the temporary raw `data.win` byte vector immediately before `start_game()`
        // to minimize peak Xbox 360 RAM usage!
        let mut vm = {
            let bytes = vfs::read(Path::new(&norm))?;
            Vm::read_game(&bytes)?
        };
        let root = Path::new(&norm)
            .parent()
            .unwrap_or_else(|| Path::new(""))
            .to_path_buf();
        vm.set_vfs_roots(root, PathBuf::from("__xbox360_saves"));
        vm.start_game()?;
        Ok(Self { vm })
    }

    /// Tick one frame (DELTARUNE `game_change` chapter transitions happen seamlessly via streaming VFS!).
    pub fn tick_frame(&mut self, delta_us: f64) -> Result<()> {
        self.vm.set_delta_time_us(delta_us);
        self.vm.tick()
    }

    pub fn frame_rgba(&self) -> (u32, u32, &[u8]) {
        if let Some(f) = self.vm.frame() {
            let (w, h) = f.dimensions();
            (w, h, f.pixels())
        } else {
            let (w, h) = self.vm.window_size();
            (w, h, &[])
        }
    }

    pub fn audio_samples_f32(&self) -> &[f32] {
        self.vm.audio_samples()
    }
}
