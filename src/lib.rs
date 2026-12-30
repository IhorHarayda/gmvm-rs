#![cfg_attr(target_os = "none", no_std)]
#![recursion_limit = "256"]
//! Xbox 360 Pure-Rust GameMaker Runner VM (`gmvm-xbox360`).
//!
//! Stripped of all browser (WASM) and PC-desktop (SDL2/wgpu/Qt6/HTTP/decompiler) code;
//! supports BOTH host testing and true bare-metal `#![no_std]` + `alloc` PowerPC Big-Endian
//! Xbox 360 `.xex` compilation with embedded streaming `.gmpk` VFS!

extern crate alloc;

#[cfg(target_os = "none")]
pub mod float_ext;
#[cfg(target_os = "none")]
pub mod std_shim;
#[cfg(target_os = "none")]
pub use std_shim as std;
#[cfg(not(target_os = "none"))]
pub use ::std;
#[cfg(target_os = "none")]
pub mod xbox360_sys;

#[cfg(target_os = "none")]
#[macro_export]
macro_rules! eprintln {
    () => { $crate::xbox360_sys::dbg_print(""); };
    ($($arg:tt)*) => {{
        $crate::xbox360_sys::dbg_print(&alloc::format!($($arg)*));
    }};
}

#[cfg(target_os = "none")]
#[macro_export]
macro_rules! println {
    () => { $crate::xbox360_sys::dbg_print(""); };
    ($($arg:tt)*) => {{
        $crate::xbox360_sys::dbg_print(&alloc::format!($($arg)*));
    }};
}

pub mod gmpk;
pub mod gpu_cmd;
pub mod inflate;
pub mod layer_fx;
pub mod nostd_codecs;
pub mod vorbis_nostd;
pub mod sequences;
pub mod shader_transpiler;
pub mod xenos_gpu;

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

#[cfg(target_os = "none")]
use alloc::{format, string::{String, ToString}};
use crate::std::path::{Path, PathBuf};
use crate::std::sync::Arc;

pub type Result<T> = core::result::Result<T, Error>;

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

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(&self.0)
    }
}

impl core::error::Error for Error {}

impl From<crate::std::io::Error> for Error {
    fn from(error: crate::std::io::Error) -> Self {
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
    /// Enables Xbox 360 gamepads BEFORE `start_game()` so GML `Create`/`Game Start` scripts
    /// immediately detect connected controllers!
    pub fn boot_from_gmpk(archive: Arc<gmpk::GmpkArchive>, entry_rel: &str) -> Result<Self> {
        Self::boot_from_gmpk_with_setup(archive, entry_rel, |_| {})
    }

    pub fn boot_from_gmpk_with_setup(
        archive: Arc<gmpk::GmpkArchive>,
        entry_rel: &str,
        setup: impl FnOnce(&mut Vm),
    ) -> Result<Self> {
        vfs::mount_gmpk(archive);
        let norm = vfs::normalize(Path::new(entry_rel));
        // Stream `data.win` with lazy zero-RAM `AUDO` so even 165 MB Chapter 5 boots under ~45 MB!
        let mut vm = Vm::read_game_from_vfs(Path::new(&norm))?;
        let root = Path::new(&norm)
            .parent()
            .unwrap_or_else(|| Path::new(""))
            .to_path_buf();
        vm.set_vfs_roots(root, PathBuf::new());
        vm.enable_gamepads();
        setup(&mut vm);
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

    pub fn target_fps(&self) -> f64 {
        self.vm.world.fps.max(1.0)
    }

    pub fn audio_samples_f32(&self) -> &[f32] {
        self.vm.audio_samples()
    }

    pub fn game_generation(&self) -> u64 {
        self.vm.world.game_generation
    }

    pub fn compile_xenos_shaders(&self) -> alloc::vec::Vec<Option<xenos_gpu::XenosShaderProgram>> {
        xenos_gpu::compile_chapter_shaders(&self.vm.world.assets.shader_sources)
    }
}

#[cfg(test)]
mod xbox360_vfs_tests {
    use super::*;

    #[test]
    fn deltarune_chapter_select_game_change_works() {
        let pak_path = Path::new("/home/igor/Завантажене/xenia/xenia-rs/deltarune_xbox360.gmpk");
        if !pak_path.is_file() {
            return;
        }
        let arc = Arc::new(gmpk::GmpkArchive::open_file(pak_path).expect("open gmpk"));
        let mut rt = Xbox360GameRuntime::boot_from_gmpk(arc, "data.win").expect("boot launcher");
        // Verify VFS sees every chapter directory
        for ch in 1..=5 {
            let dir = format!("chapter{ch}_windows");
            assert!(
                rt.vm.world.dir_exists(&dir),
                "VFS must see {dir} from launcher"
            );
        }
        // Tick launcher frames
        for _ in 0..10 {
            rt.tick_frame(33_333.3).expect("launcher tick");
        }
        // Simulate real GML chapter-select confirm (press Z twice: select Ch1 + confirm Play!)
        let mut changed = false;
        for frame in 0..120 {
            let press_z = frame == 15 || frame == 40;
            rt.vm.key(90, press_z); // 'Z'
            rt.tick_frame(33_333.3).expect("tick during chapter-select");
            if rt.vm.world.game_generation > 0 {
                changed = true;
                break;
            }
        }
        assert!(changed, "obj_CHAPTER_SELECT must transition via game_change!");
        // Tick 5 frames inside the newly loaded chapter to prove assets/music/rooms work!
        for _ in 0..5 {
            rt.tick_frame(33_333.3).expect("chapter tick");
        }
        // Also test direct transition to Chapter 5!
        rt.vm
            .request_game_change("chapter5_windows", "-game data.win")
            .expect("request game_change to chapter5");
        rt.tick_frame(33_333.3).expect("execute game_change to chapter5");
        assert!(rt.vm.world.game_generation >= 2);
        for _ in 0..5 {
            rt.tick_frame(33_333.3).expect("chapter5 tick");
        }
    }

    #[test]
    fn deltarune_xbox360_gamepad_controls_work() {
        let pak_path = Path::new("/home/igor/Завантажене/xenia/xenia-rs/deltarune_xbox360.gmpk");
        if !pak_path.is_file() {
            return;
        }
        let arc = Arc::new(gmpk::GmpkArchive::open_file(pak_path).expect("open gmpk"));
        let mut rt = Xbox360GameRuntime::boot_from_gmpk_with_setup(arc, "data.win", |vm| {
            vm.update_gamepad(0, "Xbox 360 Controller", [0.0; 16], [0.0; 4]);
        })
        .expect("boot launcher with gamepad");

        let mut changed = false;
        for frame in 0..120 {
            let mut btns = [0.0f64; 16];
            if frame == 15 || frame == 40 {
                btns[0] = 1.0; // Xbox 360 A (gp_face1) — ZERO keyboard keys!
            }
            rt.vm
                .update_gamepad(0, "Xbox 360 Controller", btns, [0.0; 4]);
            rt.tick_frame(33_333.3).expect("gamepad tick");
            if rt.vm.world.game_generation > 0 {
                changed = true;
                break;
            }
        }
        assert!(
            changed,
            "DELTARUNE Launcher must transition to Chapter 1 using ONLY Xbox 360 Gamepad A (gp_face1)!"
        );
        // Verify gamepad remains connected after game_change!
        assert!(rt.vm.world.pads.available);
        assert!(rt.vm.world.pads.connected(0));
    }

    #[test]
    fn deltarune_all_five_chapters_stream_and_resolve_external_resources() {
        let pak_path = Path::new("/home/igor/Завантажене/xenia/xenia-rs/deltarune_xbox360.gmpk");
        if !pak_path.is_file() {
            return;
        }
        let arc = Arc::new(gmpk::GmpkArchive::open_file(pak_path).expect("open gmpk"));
        let mut rt = Xbox360GameRuntime::boot_from_gmpk_with_setup(arc, "data.win", |vm| {
            vm.update_gamepad(0, "Xbox 360 Controller", [0.0; 16], [0.0; 4]);
        })
        .expect("boot launcher");
        for _ in 0..5 {
            rt.tick_frame(33_333.3).expect("launcher tick");
        }

        // Transition sequentially through ALL 5 chapters (Ch1 -> Ch2 -> Ch3 -> Ch4 -> Ch5)
        // proving streaming data.win + lazy AUDO + external mus/ + lang/ + audiogroup1.dat!
        for ch in 1..=5 {
            let dir = format!("chapter{ch}_windows");
            rt.vm
                .request_game_change(&dir, "-game data.win")
                .unwrap_or_else(|e| panic!("request_game_change({dir}) failed: {e}"));
            rt.tick_frame(33_333.3)
                .unwrap_or_else(|e| panic!("game_change({dir}) tick failed: {e}"));
            assert_eq!(rt.vm.world.game_generation, ch as u64);

            // Verify ALL external resource path variants resolve cleanly from inside each chapter!
            assert!(
                rt.vm.world.read_path("mus/battle.ogg").is_some(),
                "ch{ch}: mus/battle.ogg must resolve"
            );
            assert!(
                rt.vm.world.read_path("../mus/battle.ogg").is_some(),
                "ch{ch}: ../mus/battle.ogg must resolve"
            );
            assert!(
                rt.vm
                    .world
                    .read_path(&format!("{dir}/mus/battle.ogg"))
                    .is_some(),
                "ch{ch}: working_directory + mus/battle.ogg must resolve"
            );
            assert!(
                rt.vm
                    .world
                    .read_path(&format!("{dir}/../mus/battle.ogg"))
                    .is_some(),
                "ch{ch}: working_directory + ../mus/battle.ogg must resolve"
            );
            assert!(
                rt.vm.world.read_path("/mus/battle.ogg").is_some(),
                "ch{ch}: program_directory + mus/battle.ogg must resolve"
            );
            assert!(
                rt.vm.world.read_path("audiogroup1.dat").is_some(),
                "ch{ch}: audiogroup1.dat must resolve"
            );
            assert!(
                rt.vm.world.read_path("lang/lang_ja.json").is_some(),
                "ch{ch}: lang/lang_ja.json must resolve"
            );
            assert!(
                rt.vm.world.dir_exists("mus") && rt.vm.world.dir_exists("../mus"),
                "ch{ch}: mus directory must exist"
            );

            // Tick 15 real frames inside each chapter!
            for f in 0..15 {
                rt.tick_frame(33_333.3)
                    .unwrap_or_else(|e| panic!("ch{ch} frame {f} tick failed: {e}"));
            }
            println!(
                "Chapter {ch} OK! room={}, instances={}, window={:?}",
                rt.vm.world.room,
                rt.vm.world.instances.len(),
                rt.vm.window_size()
            );
        }

        // Verify pure-Rust #![no_std] Ogg Vorbis decoder on real DELTARUNE AUDIO_INTRONOISE.ogg + mus/battle.ogg!
        for ogg_rel in ["chapter5_windows/AUDIO_INTRONOISE.ogg", "mus/battle.ogg"] {
            let raw = vfs::read(ogg_rel).expect("read ogg from gmpk");
            let mut rdr = vorbis_nostd::OggStreamReader::new(std::io::Cursor::new(raw.as_slice()))
                .expect("vorbis_nostd open");
            let rate = rdr.ident_hdr.audio_sample_rate;
            let ch = rdr.ident_hdr.audio_channels;
            let mut total = 0usize;
            while let Ok(Some(pkt)) = rdr.read_dec_packet_itl() {
                total += pkt.len();
            }
            assert!(total > 44100, "vorbis_nostd must decode real PCM for {ogg_rel}");
            println!("vorbis_nostd decoded {ogg_rel}: {rate} Hz, {ch}ch, {total} samples!");
        }

        // Verify Chapter 5 Toriel's house (room 16) -> Krisyard exit (room 18) runs cleanly with zero errors!
        for target_room in [72i32, 13, 16, 18] {
            rt.vm.world.next_room = Some(target_room);
            for f in 0..10 {
                rt.tick_frame(33_333.3)
                    .unwrap_or_else(|e| panic!("ch5 room {target_room} frame {f} failed: {e}"));
            }
            println!(
                "Ch5 room {target_room} OK! active_room={}, instances={}",
                rt.vm.world.room,
                rt.vm.world.instances.len()
            );
        }
    }
}
