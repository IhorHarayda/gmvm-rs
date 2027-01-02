//! Bidirectional save converter between `gmvm-rs` Web JSON backups and native PC save folders.
//!
//! Web backups (exported by `web/app.js`) have the JSON schema:
//! ```json
//! {
//!   "version": 1,
//!   "exportedAt": "2026-12-20T10:00:00.000Z",
//!   "files": {
//!     "__gmvm_saves/DELTARUNE/filech1_0": "<base64>",
//!     "__gmvm_saves/DELTARUNE/dr.ini": "<base64>"
//!   }
//! }
//! ```
//! Native PC saves are stored under `<save_base>/<GameName>/...` (where `<save_base>` defaults
//! to `$GMVM_SAVE_DIR`, `%LOCALAPPDATA%` on Windows, `~/Library/Application Support` on macOS,
//! or `$XDG_DATA_HOME` / `~/.local/share` on Linux).

use gmvm_core::{Error, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const SAVE_PREFIX: &str = "__gmvm_saves/";

/// Controls what happens when a destination file already exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverwritePolicy {
    /// Ask the user interactively on stdin (`[y/N/a/s]`).
    Prompt,
    /// Overwrite all existing files without asking (`--yes`).
    ReplaceAll,
    /// Keep all existing files without overwriting (`--skip-existing`).
    SkipAll,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConvertReport {
    pub games: Vec<String>,
    pub written: usize,
    pub skipped: usize,
    pub output_paths: Vec<PathBuf>,
}

/// Returns the default base directory where the native runner places per-game save folders.
pub fn default_save_base_dir() -> Result<PathBuf> {
    if let Some(custom) = std::env::var_os("GMVM_SAVE_DIR").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(custom));
    }
    #[cfg(target_os = "windows")]
    let base = std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("APPDATA"))
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    #[cfg(target_os = "macos")]
    let base = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(|h| PathBuf::from(h).join("Library").join("Application Support"));
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    let base = std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|v| !v.is_empty())
                .map(|h| PathBuf::from(h).join(".local").join("share"))
        });
    base.ok_or_else(|| {
        Error::new("could not determine default save directory (set GMVM_SAVE_DIR or pass -out)")
    })
}

/// Normalizes a game name into a safe single directory component matching `gmvm-rs` save namespaces.
pub fn sanitize_game_name(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("deltarune") || lower.contains("survey_program") {
        return "DELTARUNE".to_string();
    }
    let clean: String = raw
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ' ') {
                c
            } else {
                '_'
            }
        })
        .collect::<String>()
        .trim()
        .to_string();
    if clean.is_empty() || clean == "." || clean == ".." {
        "gmvm_saves".to_string()
    } else {
        clean
    }
}

/// Lists candidate game save subdirectories inside `base_dir` along with their file counts.
pub fn list_game_folders(base_dir: &Path) -> Result<Vec<(String, usize)>> {
    let mut out = Vec::new();
    if !base_dir.is_dir() {
        return Ok(out);
    }
    for entry in fs::read_dir(base_dir)
        .map_err(|e| Error::new(format!("failed to read {}: {e}", base_dir.display())))?
    {
        let entry = match entry {
            Ok(e) => e,
            Err(_) => continue,
        };
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        let count = count_files_shallow_or_nested(&path, 3);
        if count > 0 {
            out.push((name.to_string(), count));
        }
    }
    // Sort known GameMaker/DELTARUNE folders first, then alphabetically.
    out.sort_by(|a, b| {
        let a_prio = is_known_gm_folder(&a.0);
        let b_prio = is_known_gm_folder(&b.0);
        b_prio.cmp(&a_prio).then_with(|| a.0.cmp(&b.0))
    });
    Ok(out)
}

fn is_known_gm_folder(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    low.contains("deltarune")
        || low.contains("undertale")
        || low.contains("survey_program")
        || low == "gmvm_saves"
}

fn count_files_shallow_or_nested(dir: &Path, depth: usize) -> usize {
    if depth == 0 {
        return 0;
    }
    let Ok(rd) = fs::read_dir(dir) else {
        return 0;
    };
    let mut total = 0;
    for entry in rd.flatten() {
        let p = entry.path();
        if p.is_file() {
            total += 1;
        } else if p.is_dir() {
            total += count_files_shallow_or_nested(&p, depth - 1);
        }
        if total > 500 {
            break;
        }
    }
    total
}

/// Converts a Web JSON save backup (`gmvm-saves-*.json`) into native PC save files.
///
/// Files are always placed under `<base_dir>/<GameName>/...` so different games never collide.
/// When `install` is true, `<base_dir>` is automatically resolved to the runner's default save
/// root (e.g. `~/.local/share` on Linux, `%LOCALAPPDATA%` on Windows).
pub fn web_json_to_pc(
    json_path: &Path,
    out_dir: Option<&Path>,
    game_override: Option<&str>,
    install: bool,
    mut policy: OverwritePolicy,
) -> Result<ConvertReport> {
    let raw = fs::read_to_string(json_path)
        .map_err(|e| Error::new(format!("{}: {e}", json_path.display())))?;
    let parsed: serde_json::Value = serde_json::from_str(&raw)
        .map_err(|e| Error::new(format!("invalid JSON in {}: {e}", json_path.display())))?;

    let files_obj = parsed
        .get("files")
        .and_then(|v| v.as_object())
        .or_else(|| parsed.as_object())
        .ok_or_else(|| Error::new("expected JSON object with a \"files\" map"))?;

    let base_dir = if install {
        default_save_base_dir()?
    } else if let Some(dir) = out_dir {
        dir.to_path_buf()
    } else {
        PathBuf::from("pc_saves")
    };

    let override_ns = game_override.map(sanitize_game_name);

    // Parse entries into (game_namespace, safe_relative_path, decoded_bytes).
    let mut items: Vec<(String, PathBuf, Vec<u8>)> = Vec::new();
    for (key, val) in files_obj {
        let Some(b64) = val.as_str() else {
            continue;
        };
        let bytes = base64_decode(b64)
            .map_err(|e| Error::new(format!("invalid base64 for '{key}': {e}")))?;
        let (detected_game, rel) = split_web_save_key(key)?;
        let game_ns = override_ns.clone().unwrap_or(detected_game);
        items.push((game_ns, rel, bytes));
    }

    if items.is_empty() {
        return Err(Error::new("no save files found in JSON backup"));
    }

    let mut games_set = BTreeSet::new();
    let mut output_roots = BTreeSet::new();
    let mut written = 0usize;
    let mut skipped = 0usize;

    for (game_ns, rel, bytes) in items {
        let game_root = base_dir.join(&game_ns);
        let dest = game_root.join(&rel);
        if dest.exists() {
            match ask_overwrite(&dest, &mut policy)? {
                true => {}
                false => {
                    skipped += 1;
                    games_set.insert(game_ns);
                    output_roots.insert(game_root);
                    continue;
                }
            }
        }
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| Error::new(format!("failed to create {}: {e}", parent.display())))?;
        }
        fs::write(&dest, &bytes)
            .map_err(|e| Error::new(format!("failed to write {}: {e}", dest.display())))?;
        written += 1;
        games_set.insert(game_ns);
        output_roots.insert(game_root);
    }

    Ok(ConvertReport {
        games: games_set.into_iter().collect(),
        written,
        skipped,
        output_paths: output_roots.into_iter().collect(),
    })
}

/// Converts a native PC save folder into a Web JSON backup compatible with `web/app.js`.
///
/// If `input_dir` is `None`, the runner's default save root is used and the game subfolder
/// is chosen via `game_name` (or interactively from existing folders if omitted).
pub fn pc_dir_to_web_json(
    input_dir: Option<&Path>,
    out_json: Option<&Path>,
    game_name: Option<&str>,
    mut policy: OverwritePolicy,
) -> Result<ConvertReport> {
    let (src_dir, game_ns) = match input_dir {
        Some(dir) => {
            if !dir.is_dir() {
                return Err(Error::new(format!(
                    "save folder does not exist: {}",
                    dir.display()
                )));
            }
            let inferred = game_name
                .map(sanitize_game_name)
                .unwrap_or_else(|| infer_game_name_from_dir(dir));
            (dir.to_path_buf(), inferred)
        }
        None => {
            let base = default_save_base_dir()?;
            let chosen_game = match game_name {
                Some(g) => sanitize_game_name(g),
                None => prompt_select_game_folder(&base)?,
            };
            let dir = base.join(&chosen_game);
            if !dir.is_dir() {
                return Err(Error::new(format!(
                    "default save folder for '{chosen_game}' not found: {}",
                    dir.display()
                )));
            }
            (dir, chosen_game)
        }
    };

    let mut files_map = BTreeMap::<String, String>::new();
    collect_files_recursive(&src_dir, &src_dir, &game_ns, &mut files_map)?;

    if files_map.is_empty() {
        return Err(Error::new(format!(
            "no save files found in {}",
            src_dir.display()
        )));
    }

    let out_path = out_json
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from(format!("gmvm-saves-{game_ns}.json")));

    if out_path.exists() && !ask_overwrite(&out_path, &mut policy)? {
        return Ok(ConvertReport {
            games: vec![game_ns],
            written: 0,
            skipped: files_map.len(),
            output_paths: vec![out_path],
        });
    }

    let mut json_files = serde_json::Map::new();
    for (k, v) in &files_map {
        json_files.insert(k.clone(), serde_json::Value::String(v.clone()));
    }
    let payload = serde_json::json!({
        "version": 1,
        "exportedAt": iso_timestamp_utc(),
        "files": json_files,
    });
    let text = serde_json::to_string_pretty(&payload)
        .map_err(|e| Error::new(format!("JSON serialization failed: {e}")))?;
    if let Some(parent) = out_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)
            .map_err(|e| Error::new(format!("failed to create {}: {e}", parent.display())))?;
    }
    fs::write(&out_path, text)
        .map_err(|e| Error::new(format!("failed to write {}: {e}", out_path.display())))?;

    Ok(ConvertReport {
        games: vec![game_ns],
        written: files_map.len(),
        skipped: 0,
        output_paths: vec![out_path],
    })
}

fn infer_game_name_from_dir(dir: &Path) -> String {
    // Check if folder contains DELTARUNE save signatures first.
    if let Ok(rd) = fs::read_dir(dir) {
        for entry in rd.flatten() {
            if let Some(name) = entry.file_name().to_str() {
                let low = name.to_ascii_lowercase();
                if low == "dr.ini" || low.starts_with("filech") {
                    return "DELTARUNE".to_string();
                }
            }
        }
    }
    dir.file_name()
        .and_then(|n| n.to_str())
        .map(sanitize_game_name)
        .unwrap_or_else(|| "gmvm_saves".to_string())
}

fn collect_files_recursive(
    root: &Path,
    current: &Path,
    game_ns: &str,
    out: &mut BTreeMap<String, String>,
) -> Result<()> {
    let mut entries: Vec<PathBuf> = fs::read_dir(current)
        .map_err(|e| Error::new(format!("failed to read {}: {e}", current.display())))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    entries.sort();
    for path in entries {
        let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if fname == ".DS_Store" || fname.eq_ignore_ascii_case("thumbs.db") {
            continue;
        }
        if path.is_dir() {
            collect_files_recursive(root, &path, game_ns, out)?;
        } else if path.is_file() {
            let rel = path
                .strip_prefix(root)
                .map_err(|e| Error::new(format!("strip_prefix failed: {e}")))?;
            let rel_posix = rel
                .components()
                .filter_map(|c| match c {
                    Component::Normal(s) => s.to_str(),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("/");
            if rel_posix.is_empty() {
                continue;
            }
            let bytes = fs::read(&path)
                .map_err(|e| Error::new(format!("failed to read {}: {e}", path.display())))?;
            let key = format!("{SAVE_PREFIX}{game_ns}/{rel_posix}");
            out.insert(key, base64_encode(&bytes));
        }
    }
    Ok(())
}

fn split_web_save_key(key: &str) -> Result<(String, PathBuf)> {
    let normalized = key.replace('\\', "/");
    let trimmed = normalized.trim_start_matches('/');
    let (game_raw, rel_str) = if let Some(rest) = trimmed.strip_prefix(SAVE_PREFIX) {
        match rest.split_once('/') {
            Some((game, rel)) => (game, rel),
            None => return Err(Error::new(format!("invalid save key '{key}'"))),
        }
    } else if let Some((first, rel)) = trimmed.split_once('/') {
        (first, rel)
    } else {
        let low = trimmed.to_ascii_lowercase();
        let default_game = if low == "dr.ini" || low.starts_with("filech") {
            "DELTARUNE"
        } else {
            "gmvm_saves"
        };
        (default_game, trimmed)
    };

    let game_ns = sanitize_game_name(game_raw);
    let mut safe_rel = PathBuf::new();
    for comp in Path::new(rel_str).components() {
        match comp {
            Component::Normal(part) => safe_rel.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(Error::new(format!(
                    "unsafe path in save backup key '{key}'"
                )));
            }
        }
    }
    if safe_rel.as_os_str().is_empty() {
        return Err(Error::new(format!("empty relative path in key '{key}'")));
    }
    Ok((game_ns, safe_rel))
}

fn ask_overwrite(dest: &Path, policy: &mut OverwritePolicy) -> Result<bool> {
    match *policy {
        OverwritePolicy::ReplaceAll => return Ok(true),
        OverwritePolicy::SkipAll => return Ok(false),
        OverwritePolicy::Prompt => {}
    }
    eprint!(
        "Файл '{}' вже існує. Замінити? [y/N/a(всі)/s(пропустити всі)]: ",
        dest.display()
    );
    let _ = io::stderr().flush();
    let mut line = String::new();
    io::stdin()
        .read_line(&mut line)
        .map_err(|e| Error::new(format!("failed to read confirmation: {e}")))?;
    match line.trim().to_ascii_lowercase().as_str() {
        "y" | "yes" | "так" | "т" => Ok(true),
        "a" | "all" | "всі" => {
            *policy = OverwritePolicy::ReplaceAll;
            Ok(true)
        }
        "s" | "skip" => {
            *policy = OverwritePolicy::SkipAll;
            Ok(false)
        }
        _ => Ok(false),
    }
}

fn prompt_select_game_folder(base: &Path) -> Result<String> {
    let folders = list_game_folders(base)?;
    if folders.is_empty() {
        return Err(Error::new(format!(
            "no game save folders found in {} (pass a folder path or --game <Name>)",
            base.display()
        )));
    }
    eprintln!("Дефолтна папка сейвів: {}", base.display());
    eprintln!("Виберіть гру для конвертації в JSON:");
    for (idx, (name, count)) in folders.iter().enumerate() {
        eprintln!("  [{}] {} ({} файлів)", idx + 1, name, count);
    }
    eprint!("Введіть номер або назву гри: ");
    let _ = io::stderr().flush();
    let mut line = String::new();
    io::stdin()
        .read_line(&mut line)
        .map_err(|e| Error::new(format!("failed to read game selection: {e}")))?;
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return Err(Error::new("game selection cancelled"));
    }
    if let Ok(num) = trimmed.parse::<usize>() {
        if let Some((name, _)) = num.checked_sub(1).and_then(|i| folders.get(i)) {
            return Ok(name.clone());
        }
    }
    if let Some((name, _)) = folders
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(trimmed))
    {
        return Ok(name.clone());
    }
    Ok(sanitize_game_name(trimmed))
}

fn iso_timestamp_utc() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // Howard Hinnant civil_from_days algorithm (no external chrono dependency needed).
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    let sec = rem % 60;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}-{m:02}-{d:02}T{hour:02}:{min:02}:{sec:02}.000Z")
}

/// Standard RFC 4648 Base64 encoder.
pub fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = chunk.get(1).copied().map(u32::from).unwrap_or(0);
        let b2 = chunk.get(2).copied().map(u32::from).unwrap_or(0);
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// Standard RFC 4648 Base64 decoder (ignores ASCII whitespace).
pub fn base64_decode(input: &str) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity((input.len() / 4) * 3);
    let mut buf = [0u8; 4];
    let mut len = 0usize;
    let mut pad = 0usize;
    for byte in input.bytes() {
        if byte.is_ascii_whitespace() {
            continue;
        }
        let val = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => {
                pad += 1;
                0
            }
            _ => return Err(Error::new(format!("invalid base64 byte 0x{byte:02x}"))),
        };
        buf[len] = val;
        len += 1;
        if len == 4 {
            let triple = (u32::from(buf[0]) << 18)
                | (u32::from(buf[1]) << 12)
                | (u32::from(buf[2]) << 6)
                | u32::from(buf[3]);
            out.push(((triple >> 16) & 0xFF) as u8);
            if pad < 2 {
                out.push(((triple >> 8) & 0xFF) as u8);
            }
            if pad < 1 {
                out.push((triple & 0xFF) as u8);
            }
            len = 0;
            pad = 0;
        }
    }
    if len != 0 {
        return Err(Error::new("truncated base64 input"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_round_trip() {
        for sample in [
            b"".as_slice(),
            b"a",
            b"ab",
            b"abc",
            b"DELTARUNE\x00\xff\x80\x7f",
        ] {
            let enc = base64_encode(sample);
            let dec = base64_decode(&enc).unwrap();
            assert_eq!(dec, sample);
        }
    }

    #[test]
    fn web_pc_round_trip_and_overwrite_policies() {
        let tmp = std::env::temp_dir().join(format!(
            "gmvm_saves_test_{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let pc_in = tmp.join("DELTARUNE");
        fs::create_dir_all(&pc_in).unwrap();
        fs::write(pc_in.join("dr.ini"), b"[G0]\nName=\"Kris\"\n").unwrap();
        fs::write(pc_in.join("filech4_0"), b"Kris\n100\n").unwrap();

        let json_out = tmp.join("backup.json");
        let rep1 = pc_dir_to_web_json(
            Some(&pc_in),
            Some(&json_out),
            None,
            OverwritePolicy::ReplaceAll,
        )
        .unwrap();
        assert_eq!(rep1.games, vec!["DELTARUNE"]);
        assert_eq!(rep1.written, 2);
        assert!(json_out.is_file());

        // Convert back to a fresh PC output root (should create DELTARUNE/ subfolder)
        let pc_out = tmp.join("extracted");
        let rep2 = web_json_to_pc(
            &json_out,
            Some(&pc_out),
            None,
            false,
            OverwritePolicy::ReplaceAll,
        )
        .unwrap();
        assert_eq!(rep2.games, vec!["DELTARUNE"]);
        assert_eq!(rep2.written, 2);
        assert_eq!(
            fs::read(pc_out.join("DELTARUNE/dr.ini")).unwrap(),
            b"[G0]\nName=\"Kris\"\n"
        );

        // Modify file and verify SkipAll preserves existing file
        fs::write(pc_out.join("DELTARUNE/dr.ini"), b"KEEP_ME").unwrap();
        let rep3 = web_json_to_pc(
            &json_out,
            Some(&pc_out),
            None,
            false,
            OverwritePolicy::SkipAll,
        )
        .unwrap();
        assert_eq!(rep3.written, 0);
        assert_eq!(rep3.skipped, 2);
        assert_eq!(
            fs::read(pc_out.join("DELTARUNE/dr.ini")).unwrap(),
            b"KEEP_ME"
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn rejects_path_traversal_in_web_key() {
        assert!(split_web_save_key("__gmvm_saves/DELTARUNE/../evil.txt").is_err());
    }
}
