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
        dbg_print, exit_process, ke_query_system_time, sleep_100ns, xam_input_get_state,
        xam_input_set_rumble, xaudio_init, xaudio_push_stereo_44100, xenos_present_rgba,
        Xbox360Allocator,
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

    /// Convert an Xbox 360 `XInputGamepad` into GameMaker's exact 16-button + 4-axis layout:
    /// buttons[0..16] = [A, B, X, Y, LB, RB, LT, RT, Back, Start, LStick, RStick, DUp, DDown, DLeft, DRight]
    /// axes[0..4]     = [LeftX, LeftY(+down), RightX, RightY(+down)]
    fn poll_xbox360_gamepads_vm(vm: &mut gmvm::Vm) {
        vm.enable_gamepads();
        for slot in 0..4u32 {
            if let Some(gp) = xam_input_get_state(slot) {
                let b = gp.buttons;
                let btn = |mask: u16| -> f64 { if (b & mask) != 0 { 1.0 } else { 0.0 } };
                let buttons: [f64; 16] = [
                    btn(0x1000),                           //  0: gp_face1       (A)
                    btn(0x2000),                           //  1: gp_face2       (B)
                    btn(0x4000),                           //  2: gp_face3       (X)
                    btn(0x8000),                           //  3: gp_face4       (Y)
                    btn(0x0100),                           //  4: gp_shoulderl   (LB)
                    btn(0x0200),                           //  5: gp_shoulderr   (RB)
                    (gp.left_trigger as f64) / 255.0,      //  6: gp_shoulderlb  (LT)
                    (gp.right_trigger as f64) / 255.0,     //  7: gp_shoulderrb  (RT)
                    btn(0x0020),                           //  8: gp_select      (Back)
                    btn(0x0010),                           //  9: gp_start       (Start)
                    btn(0x0040),                           // 10: gp_stickl      (L3)
                    btn(0x0080),                           // 11: gp_stickr      (R3)
                    btn(0x0001),                           // 12: gp_padu        (D-Pad Up)
                    btn(0x0002),                           // 13: gp_padd        (D-Pad Down)
                    btn(0x0004),                           // 14: gp_padl        (D-Pad Left)
                    btn(0x0008),                           // 15: gp_padr        (D-Pad Right)
                ];
                // XInput Y-axis is +UP; GameMaker / SDL2 Y-axis is +DOWN -> negate thumb_ly/thumb_ry!
                let norm = |v: i16| -> f64 { (v as f64 / 32767.0).clamp(-1.0, 1.0) };
                let axes: [f64; 4] = [
                    norm(gp.thumb_lx),
                    -norm(gp.thumb_ly),
                    norm(gp.thumb_rx),
                    -norm(gp.thumb_ry),
                ];
                vm.update_gamepad(slot as i32, "Xbox 360 Controller", buttons, axes);
                if let (Some((left, right)), _) = vm.take_gamepad_feedback(slot as i32) {
                    xam_input_set_rumble(slot, left, right);
                }
            } else {
                vm.remove_gamepad(slot as i32);
            }
        }
    }

    #[inline]
    fn poll_xbox360_gamepads(rt: &mut Xbox360GameRuntime) {
        poll_xbox360_gamepads_vm(&mut rt.vm);
    }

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

        let mut rt = match Xbox360GameRuntime::boot_from_gmpk_with_setup(arc, "data.win", |vm| {
            poll_xbox360_gamepads_vm(vm);
        }) {
            Ok(r) => r,
            Err(e) => {
                dbg_print(&format!("GMVM boot_from_gmpk failed: {e}"));
                exit_process(3);
            }
        };
        let mut compiled_shaders = rt.compile_xenos_shaders();
        let mut last_gen = rt.game_generation();
        let xenos_ok_count = compiled_shaders.iter().filter(|s| s.is_some()).count();
        let xaudio_ok = xaudio_init();
        let (nw, nh) = rt.vm.window_size();
        let fps = rt.target_fps();
        dbg_print(&format!(
            "[GMVM] Booted 'data.win' on bare-metal PowerPC Big-Endian! native={}x{}, fps={:.1} (Gamepad x4 + Rumble + XAudio={} + XenosR500 shaders={}/{})",
            nw, nh, fps, if xaudio_ok { "ON" } else { "OFF" }, xenos_ok_count, compiled_shaders.len()
        ));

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
            let t0 = ke_query_system_time();
            poll_xbox360_gamepads(&mut rt);

            let target_fps = rt.target_fps().max(1.0);
            let dt_us = 1_000_000.0 / target_fps;
            if let Err(e) = rt.tick_frame(dt_us) {
                dbg_print(&format!("GMVM tick error on frame {frame}: {e}"));
                exit_process(4);
            }
            if rt.game_generation() != last_gen {
                last_gen = rt.game_generation();
                compiled_shaders = rt.compile_xenos_shaders();
                let ok_cnt = compiled_shaders.iter().filter(|s| s.is_some()).count();
                dbg_print(&format!(
                    "[XENOS] Chapter generation {} loaded — transpiled {}/{} GameMaker GLSL shaders -> Xenos R500 microcode!",
                    last_gen, ok_cnt, compiled_shaders.len()
                ));
            }
            let (w, h, pixels) = rt.frame_rgba();
            if w > 0 && h > 0 && pixels.len() == (w as usize) * (h as usize) * 4 {
                let _ = xenos_present_rgba(pixels, w, h);
            }
            let audio_pcm = rt.audio_samples_f32();
            if !audio_pcm.is_empty() {
                xaudio_push_stereo_44100(audio_pcm);
            }
            frame = frame.wrapping_add(1);
            if max_frames > 0 && frame >= max_frames {
                break;
            }
            // Exact adaptive 30.0 FPS pacing via KeQuerySystemTime + KeDelayExecutionThread!
            if max_frames == 0 {
                let frame_100ns = (10_000_000.0 / target_fps) as u64;
                let elapsed = ke_query_system_time().saturating_sub(t0);
                if elapsed + 10_000 < frame_100ns {
                    sleep_100ns(frame_100ns - elapsed);
                }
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
