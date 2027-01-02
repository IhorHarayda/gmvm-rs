use std::io;
use std::path::{Path, PathBuf};

#[cfg(not(target_arch = "wasm32"))]
mod imp {
    use super::*;

    pub fn read(path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
        std::fs::read(path)
    }

    pub fn read_to_string(path: impl AsRef<Path>) -> io::Result<String> {
        std::fs::read_to_string(path)
    }

    pub fn write(path: impl AsRef<Path>, data: impl AsRef<[u8]>) -> io::Result<()> {
        if let Some(parent) = path.as_ref().parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        std::fs::write(path, data)
    }

    pub fn create_dir_all(path: impl AsRef<Path>) -> io::Result<()> {
        std::fs::create_dir_all(path)
    }

    pub fn remove_file(path: impl AsRef<Path>) -> io::Result<()> {
        std::fs::remove_file(path)
    }

    pub fn remove_dir_all(path: impl AsRef<Path>) -> io::Result<()> {
        std::fs::remove_dir_all(path)
    }

    pub fn copy(src: impl AsRef<Path>, dst: impl AsRef<Path>) -> io::Result<u64> {
        if let Some(parent) = dst.as_ref().parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        std::fs::copy(src, dst)
    }

    pub fn rename(src: impl AsRef<Path>, dst: impl AsRef<Path>) -> io::Result<()> {
        if let Some(parent) = dst.as_ref().parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        std::fs::rename(src, dst)
    }

    pub fn is_file(path: impl AsRef<Path>) -> bool {
        path.as_ref().is_file()
    }

    pub fn is_dir(path: impl AsRef<Path>) -> bool {
        path.as_ref().is_dir()
    }

    pub fn exists(path: impl AsRef<Path>) -> bool {
        path.as_ref().exists()
    }

    pub fn canonicalize(path: impl AsRef<Path>) -> io::Result<PathBuf> {
        std::fs::canonicalize(path)
    }

    pub fn read_dir_names(path: impl AsRef<Path>) -> io::Result<Vec<String>> {
        let mut names = Vec::new();
        for entry in std::fs::read_dir(path)? {
            if let Ok(entry) = entry {
                names.push(entry.file_name().to_string_lossy().into_owned());
            }
        }
        Ok(names)
    }
}

#[cfg(target_arch = "wasm32")]
mod imp {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::{Mutex, OnceLock};

    pub const SAVE_PREFIX: &str = "__gmvm_saves/";

    static FILES: OnceLock<Mutex<BTreeMap<String, Vec<u8>>>> = OnceLock::new();
    static SAVE_EVENTS: OnceLock<Mutex<BTreeMap<String, bool>>> = OnceLock::new();

    fn store() -> &'static Mutex<BTreeMap<String, Vec<u8>>> {
        FILES.get_or_init(|| Mutex::new(BTreeMap::new()))
    }

    fn save_events() -> &'static Mutex<BTreeMap<String, bool>> {
        SAVE_EVENTS.get_or_init(|| Mutex::new(BTreeMap::new()))
    }

    fn is_save_key(key: &str) -> bool {
        key.starts_with(SAVE_PREFIX)
    }

    fn record_save_event(key: &str, written: bool) {
        if is_save_key(key) {
            save_events()
                .lock()
                .unwrap()
                .insert(key.to_string(), written);
        }
    }

    pub fn drain_save_events() -> Vec<(String, bool)> {
        let mut events = save_events().lock().unwrap();
        let out = events.iter().map(|(k, &v)| (k.clone(), v)).collect();
        events.clear();
        out
    }

    pub fn list_prefix(prefix: &str) -> Vec<String> {
        let norm = normalize(Path::new(prefix));
        let pref = if norm.is_empty() {
            String::new()
        } else {
            format!("{}/", norm.to_ascii_lowercase())
        };
        let map = store().lock().unwrap();
        map.keys()
            .filter(|k| pref.is_empty() || k.to_ascii_lowercase().starts_with(&pref))
            .cloned()
            .collect()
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

    pub fn clear() {
        store().lock().unwrap().clear();
        save_events().lock().unwrap().clear();
    }

    pub fn insert(path: &str, data: Vec<u8>) {
        let key = normalize(Path::new(path));
        if !key.is_empty() {
            store().lock().unwrap().insert(key, data);
        }
    }

    fn find_key<'a>(map: &'a BTreeMap<String, Vec<u8>>, key: &str) -> Option<&'a String> {
        if let Some((k, _)) = map.get_key_value(key) {
            return Some(k);
        }
        let lower = key.to_ascii_lowercase();
        map.keys().find(|k| k.to_ascii_lowercase() == lower)
    }

    pub fn read(path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
        let key = normalize(path);
        let map = store().lock().unwrap();
        let actual = find_key(&map, &key)
            .cloned()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("{key} not found")))?;
        Ok(map.get(&actual).unwrap().clone())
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
        store()
            .lock()
            .unwrap()
            .insert(key.clone(), data.as_ref().to_vec());
        record_save_event(&key, true);
        Ok(())
    }

    pub fn create_dir_all(_path: impl AsRef<Path>) -> io::Result<()> {
        Ok(())
    }

    pub fn remove_file(path: impl AsRef<Path>) -> io::Result<()> {
        let key = normalize(path);
        let mut map = store().lock().unwrap();
        if let Some(actual) = find_key(&map, &key).cloned() {
            map.remove(&actual);
            record_save_event(&actual, false);
        }
        Ok(())
    }

    pub fn remove_dir_all(path: impl AsRef<Path>) -> io::Result<()> {
        let key = normalize(path);
        let mut map = store().lock().unwrap();
        if key.is_empty() {
            map.clear();
            return Ok(());
        }
        let prefix = format!("{}/", key.to_ascii_lowercase());
        let removed: Vec<String> = map
            .keys()
            .filter(|k| k.to_ascii_lowercase().starts_with(&prefix))
            .cloned()
            .collect();
        for k in removed {
            map.remove(&k);
            record_save_event(&k, false);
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
        let key = normalize(path);
        let map = store().lock().unwrap();
        find_key(&map, &key).is_some()
    }

    pub fn is_dir(path: impl AsRef<Path>) -> bool {
        let key = normalize(path);
        if key.is_empty() {
            return true;
        }
        let prefix = format!("{}/", key.to_ascii_lowercase());
        let map = store().lock().unwrap();
        map.keys()
            .any(|k| k.to_ascii_lowercase().starts_with(&prefix))
    }

    pub fn exists(path: impl AsRef<Path>) -> bool {
        is_file(&path) || is_dir(&path)
    }

    pub fn canonicalize(path: impl AsRef<Path>) -> io::Result<PathBuf> {
        Ok(PathBuf::from(normalize(path)))
    }

    pub fn read_dir_names(path: impl AsRef<Path>) -> io::Result<Vec<String>> {
        let key = normalize(path);
        let prefix = if key.is_empty() {
            String::new()
        } else {
            format!("{}/", key.to_ascii_lowercase())
        };
        let map = store().lock().unwrap();
        let mut names = BTreeSet::new();
        for k in map.keys() {
            let kl = k.to_ascii_lowercase();
            if kl.starts_with(&prefix) {
                let rest = &k[prefix.len()..];
                if let Some((first, _)) = rest.split_once('/') {
                    names.insert(first.to_string());
                } else if !rest.is_empty() {
                    names.insert(rest.to_string());
                }
            }
        }
        Ok(names.into_iter().collect())
    }
}

pub use imp::*;
