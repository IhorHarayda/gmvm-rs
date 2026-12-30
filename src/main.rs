//! Xbox 360 Single-Binary Entrypoint (`gmvm-xbox360`).
//!
//! No file picker / no desktop GUI: boots directly from embedded `.gmpk` (`embed-pak` feature)
//! or a supplied `.gmpk` stream path for headless smoke tests and frame dumps.

use gmvm::gmpk::GmpkArchive;
use gmvm::Xbox360GameRuntime;
use std::path::PathBuf;
use std::sync::Arc;

#[cfg(feature = "embed-pak")]
static EMBEDDED_PAK: &[u8] = include_bytes!(env!("GMVM_EMBED_PAK"));

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut entry = String::from("data.win");
    let mut frames = 30usize;
    let mut out_png: Option<PathBuf> = None;
    let mut pak_path: Option<PathBuf> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--entry" if i + 1 < args.len() => {
                entry = args[i + 1].clone();
                i += 2;
            }
            "--frames" if i + 1 < args.len() => {
                frames = args[i + 1].parse().unwrap_or(30);
                i += 2;
            }
            "--out" if i + 1 < args.len() => {
                out_png = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            other => {
                pak_path = Some(PathBuf::from(other));
                i += 1;
            }
        }
    }

    #[cfg(feature = "embed-pak")]
    let archive = Arc::new(
        GmpkArchive::from_embedded(EMBEDDED_PAK).expect("Failed to mount embedded .gmpk"),
    );

    #[cfg(not(feature = "embed-pak"))]
    let archive = {
        let p = pak_path.expect("Pass <archive.gmpk> or build with --features embed-pak + GMVM_EMBED_PAK=...");
        Arc::new(GmpkArchive::open_file(&p).expect("Failed to open .gmpk"))
    };

    println!(
        "[gmvm-xbox360] Mounted streaming .gmpk: {} files, {} unique chunks (1 MiB LRU cache)",
        archive.entry_count(),
        archive.unique_chunk_count()
    );

    let mut rt = Xbox360GameRuntime::boot_from_gmpk(archive, &entry).expect("Failed to boot game");
    println!(
        "[gmvm-xbox360] Booted '{}' — caption='{}', target_fps={:.1}",
        entry,
        rt.vm.window_caption(),
        rt.vm.frame_rate()
    );

    let dt = 1_000_000.0 / rt.vm.frame_rate().max(30.0);
    for _ in 0..frames {
        rt.tick_frame(dt).expect("VM tick failed");
        if rt.vm.ended() {
            break;
        }
    }

    let (w, h, pixels) = rt.frame_rgba();
    println!(
        "[gmvm-xbox360] Rendered {} frames -> {}x{} RGBA8 ({} bytes), audio={} samples",
        frames,
        w,
        h,
        pixels.len(),
        rt.audio_samples_f32().len()
    );

    if let Some(png_path) = out_png {
        if !pixels.is_empty() {
            let file = std::fs::File::create(&png_path).expect("create png");
            let mut enc = png::Encoder::new(file, w, h);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut writer = enc.write_header().expect("png header");
            writer.write_image_data(pixels).expect("png data");
            println!("[gmvm-xbox360] Saved frame -> {}", png_path.display());
        }
    }
}
