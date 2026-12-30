//! Xbox 360 Streaming Virtual File System (`gmvm-xbox360`).
//!
//! 2-tier VFS with minimal RAM footprint:
//!   1. Writable RAM Save Overlay (save files `filech*_0`, `dr.ini`, `true_config.ini`)
//!   2. Read-Only Streaming `.gmpk` Archive (either compiled directly into the binary via
//!      `embed-pak` or streamed chunk-by-chunk from disk via 1 MiB bounded LRU cache!)

use crate::gmpk::{GmpkArchive, GmpkFileStream};
use crate::std::collections::{BTreeMap, BTreeSet};
use crate::std::io;
use crate::std::path::{Path, PathBuf};
use crate::std::sync::{Arc, Mutex, OnceLock, RwLock};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

static ARCHIVE: OnceLock<RwLock<Option<Arc<GmpkArchive>>>> = OnceLock::new();
static OVERLAY: OnceLock<Mutex<BTreeMap<String, Option<Vec<u8>>>>> = OnceLock::new();
static SAVE_HOST_DIR: OnceLock<RwLock<Option<PathBuf>>> = OnceLock::new();

fn archive_slot() -> &'static RwLock<Option<Arc<GmpkArchive>>> {
    ARCHIVE.get_or_init(|| RwLock::new(None))
}

fn overlay_slot() -> &'static Mutex<BTreeMap<String, Option<Vec<u8>>>> {
    OVERLAY.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn save_dir_slot() -> &'static RwLock<Option<PathBuf>> {
    SAVE_HOST_DIR.get_or_init(|| RwLock::new(None))
}

pub fn mount_gmpk(archive: Arc<GmpkArchive>) {
    *archive_slot().write().unwrap() = Some(archive);
}

pub fn set_host_save_dir(dir: Option<PathBuf>) {
    *save_dir_slot().write().unwrap() = dir;
}

pub fn active_archive() -> Option<Arc<GmpkArchive>> {
    archive_slot().read().unwrap().clone()
}

pub fn normalize(path: impl AsRef<Path>) -> String {
    let s = path.as_ref().to_string_lossy().replace('\\', "/");
    let mut parts: Vec<&str> = Vec::new();
    for comp in s.split('/') {
        match comp {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

fn find_overlay_key<'a>(map: &'a BTreeMap<String, Option<Vec<u8>>>, key: &str) -> Option<&'a String> {
    if map.contains_key(key) {
        return map.get_key_value(key).map(|(k, _)| k);
    }
    let lower = key.to_ascii_lowercase();
    map.keys().find(|k| k.to_ascii_lowercase() == lower)
}

pub fn open_stream(path: impl AsRef<Path>) -> io::Result<GmpkFileStream> {
    let key = normalize(path);
    let arc = active_archive()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no GMPK archive mounted"))?;
    arc.open_stream(&key)
}

/// Return the uncompressed size of a file in the VFS without reading its contents into RAM.
pub fn file_size(path: impl AsRef<Path>) -> io::Result<u64> {
    let key = normalize(&path);
    {
        let map = overlay_slot().lock().unwrap();
        if let Some(actual) = find_overlay_key(&map, &key) {
            return match map.get(actual).unwrap() {
                Some(bytes) => Ok(bytes.len() as u64),
                None => Err(io::Error::new(io::ErrorKind::NotFound, format!("{key} deleted"))),
            };
        }
    }
    #[cfg(not(target_os = "none"))]
    if let Some(sdir) = save_dir_slot().read().unwrap().as_ref() {
        let host_p = sdir.join(&key);
        if let Ok(meta) = std::fs::metadata(&host_p) {
            if meta.is_file() {
                return Ok(meta.len());
            }
        }
    }
    if let Some(arc) = active_archive() {
        if let Some(ent) = arc.find_entry(&key) {
            return Ok(ent.uncompressed_size);
        }
    }
    Err(io::Error::new(io::ErrorKind::NotFound, format!("{key} not found in Xbox 360 VFS")))
}

/// Stream a byte slice `[offset .. offset + buf.len())` directly from the VFS without allocating the whole file!
pub fn read_range(path: impl AsRef<Path>, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
    let key = normalize(&path);
    {
        let map = overlay_slot().lock().unwrap();
        if let Some(actual) = find_overlay_key(&map, &key) {
            return match map.get(actual).unwrap() {
                Some(bytes) => {
                    let start = (offset as usize).min(bytes.len());
                    let take = (bytes.len() - start).min(buf.len());
                    buf[..take].copy_from_slice(&bytes[start..start + take]);
                    Ok(take)
                }
                None => Err(io::Error::new(io::ErrorKind::NotFound, format!("{key} deleted"))),
            };
        }
    }
    if let Some(arc) = active_archive() {
        if let Ok(n) = arc.read_range(&key, offset, buf) {
            return Ok(n);
        }
    }
    #[cfg(not(target_os = "none"))]
    if let Some(sdir) = save_dir_slot().read().unwrap().as_ref() {
        let host_p = sdir.join(&key);
        if host_p.is_file() {
            use std::io::{Read, Seek, SeekFrom};
            let mut f = std::fs::File::open(host_p)?;
            f.seek(SeekFrom::Start(offset))?;
            return f.read(buf);
        }
    }
    Err(io::Error::new(io::ErrorKind::NotFound, format!("{key} not found in Xbox 360 VFS")))
}

pub fn read(path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
    let key = normalize(&path);
    // 1. Check writable RAM overlay first
    {
        let map = overlay_slot().lock().unwrap();
        if let Some(actual) = find_overlay_key(&map, &key) {
            return match map.get(actual).unwrap() {
                Some(bytes) => Ok(bytes.clone()),
                None => Err(io::Error::new(io::ErrorKind::NotFound, format!("{key} deleted"))),
            };
        }
    }
    // 2. Check optional persisted host save dir
    #[cfg(not(target_os = "none"))]
    if let Some(sdir) = save_dir_slot().read().unwrap().as_ref() {
        let host_p = sdir.join(&key);
        if host_p.is_file() {
            return std::fs::read(host_p);
        }
    }
    // 3. Stream directly from compressed `.gmpk` archive!
    if let Some(arc) = active_archive() {
        if let Ok(bytes) = arc.read_all(&key) {
            return Ok(bytes);
        }
    }
    Err(io::Error::new(io::ErrorKind::NotFound, format!("{key} not found in Xbox 360 VFS")))
}

pub fn read_to_string(path: impl AsRef<Path>) -> io::Result<String> {
    let bytes = read(path)?;
    String::from_utf8(bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

pub fn write(path: impl AsRef<Path>, data: impl AsRef<[u8]>) -> io::Result<()> {
    let key = normalize(path);
    if key.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "empty path"));
    }
    let slice = data.as_ref();
    overlay_slot().lock().unwrap().insert(key.clone(), Some(slice.to_vec()));
    #[cfg(not(target_os = "none"))]
    if let Some(sdir) = save_dir_slot().read().unwrap().as_ref() {
        let host_p = sdir.join(&key);
        if let Some(parent) = host_p.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(host_p, slice);
    }
    Ok(())
}

pub fn create_dir_all(_path: impl AsRef<Path>) -> io::Result<()> {
    Ok(())
}

pub fn remove_file(path: impl AsRef<Path>) -> io::Result<()> {
    let key = normalize(path);
    overlay_slot().lock().unwrap().insert(key.clone(), None);
    #[cfg(not(target_os = "none"))]
    if let Some(sdir) = save_dir_slot().read().unwrap().as_ref() {
        let _ = std::fs::remove_file(sdir.join(&key));
    }
    Ok(())
}

pub fn remove_dir_all(path: impl AsRef<Path>) -> io::Result<()> {
    let key = normalize(path);
    let prefix = format!("{}/", key.to_ascii_lowercase());
    let mut map = overlay_slot().lock().unwrap();
    let victims: Vec<String> = map
        .keys()
        .filter(|k| k.to_ascii_lowercase().starts_with(&prefix))
        .cloned()
        .collect();
    for v in victims {
        map.insert(v, None);
    }
    Ok(())
}

pub fn copy(src: impl AsRef<Path>, dst: impl AsRef<Path>) -> io::Result<u64> {
    let data = read(src)?;
    let len = data.len() as u64;
    write(dst, &data)?;
    Ok(len)
}

pub fn rename(src: impl AsRef<Path>, dst: impl AsRef<Path>) -> io::Result<()> {
    let data = read(&src)?;
    write(dst, &data)?;
    remove_file(src)?;
    Ok(())
}

pub fn is_file(path: impl AsRef<Path>) -> bool {
    let key = normalize(&path);
    {
        let map = overlay_slot().lock().unwrap();
        if let Some(actual) = find_overlay_key(&map, &key) {
            return map.get(actual).unwrap().is_some();
        }
    }
    #[cfg(not(target_os = "none"))]
    if let Some(sdir) = save_dir_slot().read().unwrap().as_ref() {
        if sdir.join(&key).is_file() {
            return true;
        }
    }
    active_archive()
        .map(|arc| arc.find_entry(&key).is_some())
        .unwrap_or(false)
}

pub fn is_dir(path: impl AsRef<Path>) -> bool {
    let key = normalize(&path);
    if key.is_empty() {
        return true;
    }
    let prefix = format!("{}/", key.to_ascii_lowercase());
    {
        let map = overlay_slot().lock().unwrap();
        if map
            .iter()
            .any(|(k, v)| v.is_some() && k.to_ascii_lowercase().starts_with(&prefix))
        {
            return true;
        }
    }
    active_archive()
        .map(|arc| arc.is_dir(&key))
        .unwrap_or(false)
}

pub fn exists(path: impl AsRef<Path>) -> bool {
    is_file(&path) || is_dir(&path)
}

pub fn canonicalize(path: impl AsRef<Path>) -> io::Result<PathBuf> {
    Ok(PathBuf::from(normalize(path)))
}

pub fn read_dir_names(path: impl AsRef<Path>) -> io::Result<Vec<String>> {
    let key = normalize(&path);
    let prefix = if key.is_empty() {
        String::new()
    } else {
        format!("{}/", key.to_ascii_lowercase())
    };
    let mut names = BTreeSet::new();
    if let Some(arc) = active_archive() {
        for n in arc.list_dir_names(&key) {
            names.insert(n);
        }
    }
    {
        let map = overlay_slot().lock().unwrap();
        for (k, v) in map.iter() {
            let kl = k.to_ascii_lowercase();
            if kl.starts_with(&prefix) {
                let rest = &k[prefix.len()..];
                if let Some((first, _)) = rest.split_once('/') {
                    if v.is_some() {
                        names.insert(first.to_string());
                    }
                } else if !rest.is_empty() {
                    if v.is_some() {
                        names.insert(rest.to_string());
                    } else {
                        names.remove(rest);
                    }
                }
            }
        }
    }
    Ok(names.into_iter().collect())
}
