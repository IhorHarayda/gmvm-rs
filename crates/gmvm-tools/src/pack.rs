//! Clean `.zip` game packager (`gmvm pack <dir> [-o game.zip]`).
//!
//! Packs only the assets required by `gmvm-rs` / Web player (`data.win`, `game.unx`,
//! `game.ios`, `audiogroup*.dat`, `mus/`, `lang/`, `chapter*` folders, etc.), skipping
//! Windows/macOS/Linux native binaries (`.exe`, `.dll`, `.so`, `.dylib`, `.pdb`) and junk.
//! Uses standard PKZIP Store (method 0) with IEEE 802.3 CRC-32 so the web player unpacks
//! instantaneously with zero extra Cargo dependencies.

use gmvm_core::{Error, Result};
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct PackReport {
    pub output_zip: PathBuf,
    pub files_packed: usize,
    pub files_skipped: usize,
    pub total_bytes: u64,
}

const SKIP_EXTENSIONS: &[&str] = &[
    "exe", "dll", "pdb", "so", "dylib", "lib", "exp", "bat", "cmd", "sh", "ps1", "log", "dmp",
    "mdmp", "zip", "7z", "rar", "tar", "gz", "msi", "appimage", "desktop",
];

const SKIP_FILENAMES: &[&str] = &[
    ".ds_store",
    "thumbs.db",
    "desktop.ini",
    "steam_appid.txt",
    "steam_api.dll",
    "steam_api64.dll",
    "d3dcompiler_47.dll",
    "crashpad_handler.exe",
];

const SKIP_DIRS: &[&str] = &[
    ".git",
    "__macosx",
    "node_modules",
    "target",
    "screenshots",
    "crashdumps",
];

pub fn should_include_file(rel_path: &Path) -> bool {
    let Some(file_name) = rel_path.file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    let lower_name = file_name.to_ascii_lowercase();
    if SKIP_FILENAMES.contains(&lower_name.as_str()) {
        return false;
    }
    if lower_name.starts_with("steam_api") || lower_name.starts_with("vcruntime") {
        return false;
    }
    if let Some(ext) = rel_path.extension().and_then(|s| s.to_str()) {
        let lower_ext = ext.to_ascii_lowercase();
        if SKIP_EXTENSIONS.contains(&lower_ext.as_str()) {
            return false;
        }
    }
    true
}

pub fn pack_game_dir(input_dir: &Path, output_zip: &Path) -> Result<PackReport> {
    if !input_dir.is_dir() {
        return Err(Error::new(format!(
            "game directory not found: {}",
            input_dir.display()
        )));
    }

    let mut files: Vec<(String, PathBuf)> = Vec::new();
    let mut skipped = 0usize;
    collect_files(input_dir, input_dir, &mut files, &mut skipped)?;
    files.sort_by(|a, b| a.0.cmp(&b.0));

    if files.is_empty() {
        return Err(Error::new(format!(
            "no packable game files found in {}",
            input_dir.display()
        )));
    }

    let has_archive = files.iter().any(|(rel, _)| {
        let low = rel.to_ascii_lowercase();
        low.ends_with(".win")
            || low.ends_with(".unx")
            || low.ends_with(".ios")
            || low.ends_with(".droid")
    });
    if !has_archive {
        return Err(Error::new(format!(
            "no data.win / game.unx / game.ios found in {}",
            input_dir.display()
        )));
    }

    if let Some(parent) = output_zip.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }

    let file = File::create(output_zip)?;
    let mut writer = BufWriter::new(file);
    let mut central_dir = Vec::new();
    let mut offset: u32 = 0;
    let mut total_bytes: u64 = 0;

    for (rel_posix, abs_path) in &files {
        let data = fs::read(abs_path)?;
        let size = u32::try_from(data.len()).map_err(|_| {
            Error::new(format!(
                "file exceeds 4 GiB ZIP32 limit: {}",
                abs_path.display()
            ))
        })?;
        let crc = crc32_ieee(&data);
        let name_bytes = rel_posix.as_bytes();
        let name_len = u16::try_from(name_bytes.len())
            .map_err(|_| Error::new(format!("path too long for ZIP: {rel_posix}")))?;

        // Local File Header (30 bytes + name)
        writer.write_all(&0x0403_4b50u32.to_le_bytes())?;
        writer.write_all(&20u16.to_le_bytes())?; // version needed (2.0)
        writer.write_all(&0x0800u16.to_le_bytes())?; // UTF-8 filename flag
        writer.write_all(&0u16.to_le_bytes())?; // compression method: Store (0)
        writer.write_all(&0u16.to_le_bytes())?; // mod time
        writer.write_all(&0x5421u16.to_le_bytes())?; // mod date
        writer.write_all(&crc.to_le_bytes())?;
        writer.write_all(&size.to_le_bytes())?;
        writer.write_all(&size.to_le_bytes())?;
        writer.write_all(&name_len.to_le_bytes())?;
        writer.write_all(&0u16.to_le_bytes())?; // extra len
        writer.write_all(name_bytes)?;
        writer.write_all(&data)?;

        // Central Directory Header (46 bytes + name)
        central_dir.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central_dir.extend_from_slice(&20u16.to_le_bytes()); // version made by
        central_dir.extend_from_slice(&20u16.to_le_bytes()); // version needed
        central_dir.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8 flag
        central_dir.extend_from_slice(&0u16.to_le_bytes()); // method: Store
        central_dir.extend_from_slice(&0u16.to_le_bytes()); // mod time
        central_dir.extend_from_slice(&0x5421u16.to_le_bytes()); // mod date
        central_dir.extend_from_slice(&crc.to_le_bytes());
        central_dir.extend_from_slice(&size.to_le_bytes());
        central_dir.extend_from_slice(&size.to_le_bytes());
        central_dir.extend_from_slice(&name_len.to_le_bytes());
        central_dir.extend_from_slice(&0u16.to_le_bytes()); // extra len
        central_dir.extend_from_slice(&0u16.to_le_bytes()); // comment len
        central_dir.extend_from_slice(&0u16.to_le_bytes()); // disk start
        central_dir.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        central_dir.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        central_dir.extend_from_slice(&offset.to_le_bytes());
        central_dir.extend_from_slice(name_bytes);

        let entry_total = 30u32
            .checked_add(u32::from(name_len))
            .and_then(|v| v.checked_add(size))
            .ok_or_else(|| Error::new("ZIP archive exceeds 4 GiB ZIP32 limit"))?;
        offset = offset
            .checked_add(entry_total)
            .ok_or_else(|| Error::new("ZIP archive exceeds 4 GiB ZIP32 limit"))?;
        total_bytes += u64::from(size);
    }

    let cd_size = u32::try_from(central_dir.len())
        .map_err(|_| Error::new("ZIP central directory too large"))?;
    let entry_count = u16::try_from(files.len())
        .map_err(|_| Error::new("too many files for standard ZIP"))?;

    writer.write_all(&central_dir)?;

    // End of Central Directory Record (22 bytes)
    writer.write_all(&0x0605_4b50u32.to_le_bytes())?;
    writer.write_all(&0u16.to_le_bytes())?; // disk number
    writer.write_all(&0u16.to_le_bytes())?; // cd start disk
    writer.write_all(&entry_count.to_le_bytes())?;
    writer.write_all(&entry_count.to_le_bytes())?;
    writer.write_all(&cd_size.to_le_bytes())?;
    writer.write_all(&offset.to_le_bytes())?;
    writer.write_all(&0u16.to_le_bytes())?; // comment len
    writer.flush()?;

    Ok(PackReport {
        output_zip: output_zip.to_path_buf(),
        files_packed: files.len(),
        files_skipped: skipped,
        total_bytes,
    })
}

fn collect_files(
    root: &Path,
    dir: &Path,
    out: &mut Vec<(String, PathBuf)>,
    skipped: &mut usize,
) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if SKIP_DIRS.contains(&name.as_str()) {
                continue;
            }
            collect_files(root, &path, out, skipped)?;
        } else if file_type.is_file() {
            let rel = path
                .strip_prefix(root)
                .map_err(|e| Error::new(e.to_string()))?;
            if should_include_file(rel) {
                let rel_posix = rel
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy())
                    .collect::<Vec<_>>()
                    .join("/");
                out.push((rel_posix, path));
            } else {
                *skipped += 1;
            }
        }
    }
    Ok(())
}

fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32_matches_standard_vector() {
        assert_eq!(crc32_ieee(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn packs_game_dir_and_skips_windows_binaries() {
        let base = std::env::temp_dir().join(format!("gmvm_pack_test_{}", std::process::id()));
        let game_dir = base.join("DELTARUNE");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(game_dir.join("mus")).unwrap();
        fs::write(game_dir.join("data.win"), b"FORM\x00\x00\x00\x00").unwrap();
        fs::write(game_dir.join("mus").join("menu.ogg"), b"OggS1234").unwrap();
        fs::write(game_dir.join("DELTARUNE.exe"), b"MZ").unwrap();
        fs::write(game_dir.join("steam_api64.dll"), b"DLL").unwrap();

        let out_zip = base.join("deltarune.zip");
        let report = pack_game_dir(&game_dir, &out_zip).unwrap();
        assert_eq!(report.files_packed, 2);
        assert_eq!(report.files_skipped, 2);

        let zip_bytes = fs::read(&out_zip).unwrap();
        assert_eq!(&zip_bytes[0..4], &0x0403_4b50u32.to_le_bytes());
        // EOCD signature at end - 22
        let eocd = &zip_bytes[zip_bytes.len() - 22..];
        assert_eq!(&eocd[0..4], &0x0605_4b50u32.to_le_bytes());
        assert_eq!(u16::from_le_bytes([eocd[10], eocd[11]]), 2);

        let _ = fs::remove_dir_all(&base);
    }
}
