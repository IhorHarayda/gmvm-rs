#![recursion_limit = "256"]

pub use gmvm_audio as audio;
pub use gmvm_audio::{AudioOutput, SAMPLE_RATE};
pub use gmvm_core::{
    Error, INSTANCE_BASE, Program, Result, Value, archive, buffers, bytecode, crypto, gamepad, ini,
    profile, program, text_files, value, vfs,
};
#[cfg(not(target_arch = "wasm32"))]
pub use gmvm_core::hotkeys;
#[cfg(feature = "gpu")]
pub use gmvm_gfx::gpu;
pub use gmvm_gfx::{
    fonts, gpu_cmd, graphics, layer_fx, raster, render_state, room_layers, sequences, shaders,
    video,
};
pub use gmvm_shader as shader_transpiler;

pub mod builtins;
pub mod ds;
pub mod game;
pub mod vm;

pub use vm::Vm;
