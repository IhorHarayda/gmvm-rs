//! Built-in Rust HTTP web server (`gmvm serve [dir|data.win] [--port 8080]`).
//!
//! Serves `web/` (WASM player) and automatically exposes a complete game directory
//! (preserving full PC/VFS layout including `mus/`, `lang/`, and all `chapter*_windows/`
//! subfolders) via `/api/games` and `/api/file/<path>`, enabling instant browser launch,
//! native `game_change()` chapter transitions, and zero-reload chapter switching.

use crate::pack::should_include_file;
use gmvm_core::{Error, Result};
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

#[derive(Debug, Clone)]
pub struct ServeOptions {
    pub host: String,
    pub port: u16,
    pub web_dir: PathBuf,
    pub game_path: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct ServedEntry {
    pub id: String,
    pub name: String,
    pub archive_rel: String,
}

#[derive(Debug, Clone, Default)]
pub struct ServedBundle {
    pub files: Vec<(String, PathBuf, u64)>,
    pub entries: Vec<ServedEntry>,
}

struct ServerState {
    web_dir: PathBuf,
    file_map: HashMap<String, PathBuf>,
    games_json: String,
}

pub fn discover_served_bundle(target: &Path) -> Result<ServedBundle> {
    if target.is_file() {
        let name = target
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|s| s.to_str())
            .unwrap_or("Game")
            .to_string();
        let root_dir = target
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        let archive_rel = target
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("data.win")
            .to_string();
        let files = collect_game_files(&root_dir)?;
        return Ok(ServedBundle {
            files,
            entries: vec![ServedEntry {
                id: "0".into(),
                name,
                archive_rel,
            }],
        });
    }

    if !target.is_dir() {
        return Err(Error::new(format!(
            "game path not found: {}",
            target.display()
        )));
    }

    let mut subdirs: Vec<PathBuf> = Vec::new();
    let mut root_archive: Option<String> = None;

    for entry in fs::read_dir(target)? {
        let entry = entry?;
        let p = entry.path();
        if p.is_file() && is_gm_archive(&p) {
            if root_archive.is_none() {
                root_archive = p.file_name().and_then(|s| s.to_str()).map(str::to_string);
            }
        } else if p.is_dir() {
            subdirs.push(p);
        }
    }
    subdirs.sort();

    // Check immediate subdirectories for chapter/game archives (e.g. chapter1_windows/data.win).
    let mut chapter_dirs: Vec<(String, String)> = Vec::new();
    for sub in &subdirs {
        if let Some(arch) = find_archive_in_dir(sub) {
            if let Some(sub_name) = sub.file_name().and_then(|s| s.to_str()) {
                chapter_dirs.push((sub_name.to_string(), arch));
            }
        }
    }

    let mut entries = Vec::new();
    if let Some(arch) = root_archive {
        let base_name = target
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("Game")
            .to_string();
        let label = if chapter_dirs.is_empty() {
            base_name
        } else {
            format!("{base_name} (Main / Launcher)")
        };
        entries.push(ServedEntry {
            id: entries.len().to_string(),
            name: label,
            archive_rel: arch,
        });
    }

    for (sub_name, arch) in chapter_dirs {
        entries.push(ServedEntry {
            id: entries.len().to_string(),
            name: sub_name.clone(),
            archive_rel: format!("{sub_name}/{arch}"),
        });
    }

    if entries.is_empty() {
        return Err(Error::new(format!(
            "no data.win / game.unx / game.ios found in {}",
            target.display()
        )));
    }

    // Collect the ENTIRE directory tree once so VFS matches the real PC folder layout 1:1
    // (root data.win + mus/ + lang/ + all chapter*_windows/ subfolders).
    let files = collect_game_files(target)?;
    Ok(ServedBundle { files, entries })
}

fn is_gm_archive(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| {
            matches!(
                e.to_ascii_lowercase().as_str(),
                "win" | "unx" | "ios" | "droid"
            )
        })
        .unwrap_or(false)
}

fn find_archive_in_dir(dir: &Path) -> Option<String> {
    let preferred = ["data.win", "game.unx", "game.ios", "game.droid"];
    let entries: Vec<String> = fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_file())
        .filter_map(|e| e.file_name().to_str().map(str::to_string))
        .collect();
    for p in preferred {
        if let Some(found) = entries.iter().find(|name| name.eq_ignore_ascii_case(p)) {
            return Some(found.clone());
        }
    }
    entries
        .into_iter()
        .find(|name| is_gm_archive(Path::new(name)))
}

fn collect_game_files(root: &Path) -> Result<Vec<(String, PathBuf, u64)>> {
    let mut out = Vec::new();
    collect_recursive(root, root, &mut out)?;
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

fn collect_recursive(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf, u64)>) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let ft = entry.file_type()?;
        if ft.is_dir() {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if matches!(
                name.as_str(),
                ".git" | "__macosx" | "target" | "screenshots"
            ) {
                continue;
            }
            collect_recursive(root, &path, out)?;
        } else if ft.is_file() {
            let rel = path
                .strip_prefix(root)
                .map_err(|e| Error::new(e.to_string()))?;
            if should_include_file(rel) {
                let rel_posix = rel
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy())
                    .collect::<Vec<_>>()
                    .join("/");
                let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
                out.push((rel_posix, path, size));
            }
        }
    }
    Ok(())
}

pub fn default_web_dir() -> PathBuf {
    let cwd_web = PathBuf::from("web");
    if cwd_web.join("index.html").is_file() {
        return cwd_web;
    }
    if let Ok(exe) = std::env::current_exe() {
        for anc in exe.ancestors().skip(1).take(4) {
            let candidate = anc.join("web");
            if candidate.join("index.html").is_file() {
                return candidate;
            }
        }
    }
    cwd_web
}

pub fn serve(opts: ServeOptions) -> Result<()> {
    if !opts.web_dir.join("index.html").is_file() {
        return Err(Error::new(format!(
            "web/index.html not found in {} (pass --web-dir <path>)",
            opts.web_dir.display()
        )));
    }
    let bundle = match &opts.game_path {
        Some(p) => discover_served_bundle(p)?,
        None => ServedBundle::default(),
    };

    let games_json = build_games_json(&bundle);
    let file_map: HashMap<String, PathBuf> = bundle
        .files
        .iter()
        .map(|(rel, abs, _)| (rel.clone(), abs.clone()))
        .collect();

    let addr = format!("{}:{}", opts.host, opts.port);
    let listener =
        TcpListener::bind(&addr).map_err(|e| Error::new(format!("failed to bind {addr}: {e}")))?;

    println!("gmvm serve -> http://{}:{}", opts.host, opts.port);
    if opts.host == "0.0.0.0" {
        println!("  Local: http://127.0.0.1:{}", opts.port);
    }
    println!("  Web root: {}", opts.web_dir.display());
    if !opts.web_dir.join("pkg").join("gmvm.js").is_file() {
        println!(
            "  [!] WARNING: {}/pkg/gmvm.js not found — build WASM first (./build_web.sh)",
            opts.web_dir.display()
        );
    }
    if bundle.entries.is_empty() {
        println!("  Games: (manual upload mode — pass a game folder or data.win to auto-load)");
    } else {
        println!("  Bundle files: {} (full shared VFS)", bundle.files.len());
        println!("  Auto-loaded entries ({}):", bundle.entries.len());
        for g in &bundle.entries {
            println!("    [{}] {} (entry: {})", g.id, g.name, g.archive_rel);
        }
    }
    println!("  Press Ctrl+C to stop.");

    let state = Arc::new(ServerState {
        web_dir: opts.web_dir,
        file_map,
        games_json,
    });

    for stream in listener.incoming() {
        match stream {
            Ok(stream) => {
                let state = Arc::clone(&state);
                std::thread::spawn(move || {
                    let _ = handle_client(stream, &state);
                });
            }
            Err(err) => eprintln!("gmvm serve: accept error: {err}"),
        }
    }
    Ok(())
}

fn build_games_json(bundle: &ServedBundle) -> String {
    let bundle_files: Vec<serde_json::Value> = bundle
        .files
        .iter()
        .map(|(rel, _, size)| {
            serde_json::json!({
                "path": rel,
                "size": size,
                "url": format!("/api/file/{}", percent_encode_path(rel)),
            })
        })
        .collect();
    let games: Vec<serde_json::Value> = bundle
        .entries
        .iter()
        .map(|g| {
            serde_json::json!({
                "id": g.id,
                "name": g.name,
                "entry": g.archive_rel,
            })
        })
        .collect();
    serde_json::json!({
        "bundleFiles": bundle_files,
        "games": games,
    })
    .to_string()
}

fn handle_client(mut stream: TcpStream, state: &ServerState) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line)? == 0 {
        return Ok(());
    }
    // Drain headers
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 || line == "\r\n" || line == "\n" {
            break;
        }
    }

    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let raw_target = parts.next().unwrap_or("/");
    if method != "GET" && method != "HEAD" {
        return write_simple(
            &mut stream,
            "405 Method Not Allowed",
            "text/plain",
            b"Method Not Allowed",
            method == "HEAD",
        );
    }

    let path_only = raw_target.split('?').next().unwrap_or("/");
    let decoded = percent_decode(path_only);

    if decoded == "/api/games" {
        return write_simple(
            &mut stream,
            "200 OK",
            "application/json; charset=utf-8",
            state.games_json.as_bytes(),
            method == "HEAD",
        );
    }

    if let Some(file_rel) = decoded.strip_prefix("/api/file/") {
        if let Some(abs_path) = state.file_map.get(file_rel) {
            return write_file(&mut stream, abs_path, method == "HEAD");
        }
        return write_simple(
            &mut stream,
            "404 Not Found",
            "text/plain",
            b"Not Found",
            method == "HEAD",
        );
    }

    // Legacy compatibility: /api/game/<id>/file/<relpath>
    if let Some(rest) = decoded.strip_prefix("/api/game/") {
        if let Some((_, file_rel)) = rest.split_once("/file/") {
            if let Some(abs_path) = state.file_map.get(file_rel) {
                return write_file(&mut stream, abs_path, method == "HEAD");
            }
        }
        return write_simple(
            &mut stream,
            "404 Not Found",
            "text/plain",
            b"Not Found",
            method == "HEAD",
        );
    }

    let rel = if decoded == "/" {
        "index.html"
    } else {
        decoded.trim_start_matches('/')
    };
    let Some(safe_rel) = sanitize_rel_path(rel) else {
        return write_simple(
            &mut stream,
            "403 Forbidden",
            "text/plain",
            b"Forbidden",
            method == "HEAD",
        );
    };
    let full_path = state.web_dir.join(safe_rel);
    if full_path.is_file() {
        write_file(&mut stream, &full_path, method == "HEAD")
    } else {
        write_simple(
            &mut stream,
            "404 Not Found",
            "text/plain",
            b"Not Found",
            method == "HEAD",
        )
    }
}

fn write_simple(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    body: &[u8],
    head_only: bool,
) -> std::io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {}\r\n\
         Cache-Control: no-store, no-cache, must-revalidate, max-age=0\r\n\
         Connection: close\r\n\r\n",
        body.len()
    )?;
    if !head_only {
        stream.write_all(body)?;
    }
    stream.flush()
}

fn write_file(stream: &mut TcpStream, path: &Path, head_only: bool) -> std::io::Result<()> {
    let mut file = fs::File::open(path)?;
    let len = file.metadata()?.len();
    let mime = guess_mime(path);
    write!(
        stream,
        "HTTP/1.1 200 OK\r\n\
         Content-Type: {mime}\r\n\
         Content-Length: {len}\r\n\
         Cache-Control: no-store, no-cache, must-revalidate, max-age=0\r\n\
         Connection: close\r\n\r\n"
    )?;
    if !head_only {
        let mut buf = [0u8; 65536];
        loop {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            stream.write_all(&buf[..n])?;
        }
    }
    stream.flush()
}

fn guess_mime(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "application/javascript; charset=utf-8",
        Some("wasm") => "application/wasm",
        Some("css") => "text/css; charset=utf-8",
        Some("json") => "application/json; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("ico") => "image/x-icon",
        Some("ogg") => "audio/ogg",
        Some("wav") => "audio/wav",
        Some("txt" | "ini") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn sanitize_rel_path(rel: &str) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for comp in Path::new(rel).components() {
        match comp {
            Component::Normal(p) => out.push(p),
            Component::CurDir => {}
            _ => return None,
        }
    }
    Some(out)
}

fn percent_encode_path(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
                out.push(b as char);
            }
            _ => {
                out.push_str(&format!("%{b:02X}"));
            }
        }
    }
    out
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_encode_decode_round_trip() {
        let orig = "mus/my track (1).ogg";
        let enc = percent_encode_path(orig);
        assert_eq!(enc, "mus/my%20track%20%281%29.ogg");
        assert_eq!(percent_decode(&enc), orig);
    }

    #[test]
    fn discovers_multi_chapter_game_folder() {
        let base = std::env::temp_dir().join(format!("gmvm_serve_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("mus")).unwrap();
        fs::create_dir_all(base.join("chapter1_windows").join("mus")).unwrap();
        fs::create_dir_all(base.join("chapter2_windows")).unwrap();
        fs::write(base.join("data.win"), b"MAIN").unwrap();
        fs::write(base.join("mus").join("shared.ogg"), b"OGG0").unwrap();
        fs::write(base.join("chapter1_windows").join("data.win"), b"CH1").unwrap();
        fs::write(
            base.join("chapter1_windows").join("mus").join("a.ogg"),
            b"OGG1",
        )
        .unwrap();
        fs::write(base.join("chapter2_windows").join("data.win"), b"CH2").unwrap();

        let bundle = discover_served_bundle(&base).unwrap();
        assert_eq!(bundle.files.len(), 5);
        assert_eq!(bundle.entries.len(), 3);
        assert_eq!(bundle.entries[0].archive_rel, "data.win");
        assert_eq!(bundle.entries[1].name, "chapter1_windows");
        assert_eq!(bundle.entries[1].archive_rel, "chapter1_windows/data.win");
        assert_eq!(bundle.entries[2].name, "chapter2_windows");
        assert_eq!(bundle.entries[2].archive_rel, "chapter2_windows/data.win");

        let _ = fs::remove_dir_all(&base);
    }
}
