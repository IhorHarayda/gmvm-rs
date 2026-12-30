//! Standalone Bare-Metal `#![no_std]` + `alloc` PowerPC Big-Endian Xbox 360 Game Binary!
//!
//! Compiles the ENTIRE GameMaker Runner VM (`gmvm-rs-xbox360`) + an embedded compressed `.gmpk`
//! archive (`GMVM_EMBED_PAK`) directly into ONE self-contained PowerPC Big-Endian `.xex` binary!

#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(target_os = "none")]
mod baremetal {
    extern crate alloc;

    use alloc::format;
    use alloc::sync::Arc;
    use core::panic::PanicInfo;
    use gmvm::gmpk::GmpkArchive;
    use gmvm::xbox360_sys::{
        dbg_print, exit_process, xam_input_get_buttons, xenos_present_rgba, Xbox360Allocator,
    };
    use gmvm::Xbox360GameRuntime;

    #[global_allocator]
    static ALLOC: Xbox360Allocator = Xbox360Allocator::new();

    #[panic_handler]
    fn panic(info: &PanicInfo) -> ! {
        let msg = format!("GMVM-XBOX360 BARE-METAL PANIC: {info}");
        dbg_print(&msg);
        exit_process(1)
    }

    #[cfg(feature = "embed-pak")]
    static EMBEDDED_GMPK: &[u8] = include_bytes!(env!("GMVM_EMBED_PAK"));

    #[cfg(not(feature = "embed-pak"))]
    static EMBEDDED_GMPK: &[u8] = b"";

    #[unsafe(no_mangle)]
    #[unsafe(link_section = ".text._start")]
    pub extern "C" fn _start() -> ! {
        dbg_print("=== GMVM-RS Xbox 360 Bare-Metal PowerPC Big-Endian Boot ===");

        let (arc, source_label) = if !EMBEDDED_GMPK.is_empty() {
            match GmpkArchive::from_embedded(EMBEDDED_GMPK) {
                Ok(a) => (Arc::new(a), format!("embedded .gmpk ({} bytes)", EMBEDDED_GMPK.len())),
                Err(e) => {
                    dbg_print(&format!("Embedded GMPK mount failed: {e}"));
                    exit_process(2);
                }
            }
        } else {
            match GmpkArchive::open_xbox360_disc("deltarune.gmpk") {
                Ok(a) => (Arc::new(a), format!("game:\\deltarune.gmpk (ISO streaming)")),
                Err(e) => {
                    dbg_print(&format!("ISO GMPK mount failed: {e}"));
                    exit_process(2);
                }
            }
        };
        dbg_print(&format!(
            "[VFS] Mounted {source_label} ({} files, {} unique 64 KiB chunks, 1 MiB LRU cache)",
            arc.entry_count(),
            arc.unique_chunk_count()
        ));

        let mut rt = match Xbox360GameRuntime::boot_from_gmpk(arc, "data.win") {
            Ok(r) => r,
            Err(e) => {
                dbg_print(&format!("GMVM boot_from_gmpk failed: {e}"));
                exit_process(3);
            }
        };
        let (nw, nh) = rt.vm.window_size();
        let fps = rt.target_fps();
        dbg_print(&format!(
            "[GMVM] Booted 'data.win' on bare-metal PowerPC Big-Endian! native={}x{}, fps={:.1}",
            nw, nh, fps
        ));

        // Run live interactive Xbox 360 game loop!
        // Map Xbox 360 gamepad buttons -> GameMaker virtual key codes:
        // DPad Up/Down/Left/Right -> 38/40/37/39, A -> 90 ('Z'), B -> 88 ('X'), X -> 67 ('C'), Start -> 13 (Enter)
        let max_frames: u32 = option_env!("GMVM_MAX_FRAMES")
            .and_then(|s| {
                let mut v = 0u32;
                for &b in s.as_bytes() {
                    if b.is_ascii_digit() {
                        v = v.saturating_mul(10).saturating_add((b - b'0') as u32);
                    }
                }
                (v > 0).then_some(v)
            })
            .unwrap_or(0);

        let mut frame: u32 = 0;
        loop {
            let btns = xam_input_get_buttons(0);
            rt.vm.key(38, (btns & 0x0001) != 0); // DPAD_UP
            rt.vm.key(40, (btns & 0x0002) != 0); // DPAD_DOWN
            rt.vm.key(37, (btns & 0x0004) != 0); // DPAD_LEFT
            rt.vm.key(39, (btns & 0x0008) != 0); // DPAD_RIGHT
            rt.vm.key(13, (btns & 0x0010) != 0); // START
            rt.vm.key(90, (btns & 0x1000) != 0); // A -> Z
            rt.vm.key(88, (btns & 0x2000) != 0); // B -> X
            rt.vm.key(67, (btns & 0x4000) != 0); // X -> C

            let dt_us = 1_000_000.0 / rt.target_fps();
            if let Err(e) = rt.tick_frame(dt_us) {
                dbg_print(&format!("GMVM tick error on frame {frame}: {e}"));
                exit_process(4);
            }
            let (w, h, pixels) = rt.frame_rgba();
            if w > 0 && h > 0 && pixels.len() == (w as usize) * (h as usize) * 4 {
                let _ = xenos_present_rgba(pixels, w, h);
            }
            frame = frame.wrapping_add(1);
            if max_frames > 0 && frame >= max_frames {
                break;
            }
        }
        dbg_print(&format!(
            "[GMVM] Rendered {frame} real frames on bare-metal PowerPC Big-Endian Xbox 360!"
        ));
        exit_process(0)
    }
}

#[cfg(not(target_os = "none"))]
fn main() {
    println!("Build this binary for bare-metal Xbox 360 PowerPC using targets/powerpc-xbox360.json!");
}
