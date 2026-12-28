#![recursion_limit = "256"]
#[cfg(feature = "gpu")]
pub mod gpu;
pub mod gpu_cmd;
pub mod layer_fx;
pub mod sequences;
pub mod shader_transpiler;
#[cfg(feature = "web")]
pub mod wasm;
#[cfg(not(target_arch = "wasm32"))]
pub mod decompiler;
#[cfg(not(target_arch = "wasm32"))]
pub mod hotkeys;
#[cfg(not(target_arch = "wasm32"))]
pub mod pack;
#[cfg(not(target_arch = "wasm32"))]
pub mod saves;
#[cfg(not(target_arch = "wasm32"))]
pub mod serve;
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
mod vfs;
mod video;
pub mod value;
pub mod vm;

pub use program::Program;
pub use value::Value;
pub use vm::Vm;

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
