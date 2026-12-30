#[cfg(target_os = "none")]
#[allow(unused_imports)]
use crate::{float_ext::FloatMath as _, std};
#[cfg(target_os = "none")]
#[allow(unused_imports)]
use alloc::{borrow::ToOwned, boxed::Box, format, string::{String, ToString}, vec, vec::Vec};
use crate::{Error, Result};
use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;

pub(crate) struct Ini {
    path: Option<PathBuf>,
    sections: BTreeMap<String, BTreeMap<String, String>>,
    dirty: bool,
}

impl Ini {
    pub fn open_with_fallback(path: PathBuf, fallback_read: Option<PathBuf>) -> Result<Self> {
        let read_target = if crate::vfs::is_file(&path) {
            Some(path.clone())
        } else {
            fallback_read
        };
        let text = match read_target {
            Some(ref src) => match crate::vfs::read_to_string(src) {
                Ok(text) => text,
                Err(err) if err.kind() == io::ErrorKind::NotFound => String::new(),
                Err(err) => return Err(err.into()),
            },
            None => String::new(),
        };
        Ok(Self::parse(Some(path), &text))
    }

    pub fn from_string(text: &str) -> Self {
        Self::parse(None, text)
    }

    fn parse(path: Option<PathBuf>, text: &str) -> Self {
        let mut sections = BTreeMap::<String, BTreeMap<String, String>>::new();
        let mut section = "";
        for line in text.trim_start_matches('\u{feff}').lines() {
            let line = line.trim();
            if line.starts_with([';', '#']) || line.is_empty() {
                continue;
            }
            if let Some(name) = line
                .strip_prefix('[')
                .and_then(|line| line.strip_suffix(']'))
            {
                section = name;
            } else if let Some((key, value)) = line.split_once('=') {
                let value = value.trim();
                let value = value
                    .strip_prefix('"')
                    .and_then(|text| text.strip_suffix('"'))
                    .unwrap_or(value);
                sections
                    .entry(section.into())
                    .or_default()
                    .insert(key.trim().into(), value.into());
            }
        }
        Self {
            path,
            sections,
            dirty: false,
        }
    }

    pub fn read(&self, section: &str, key: &str) -> Option<&str> {
        self.sections.get(section)?.get(key).map(String::as_str)
    }

    pub fn write(&mut self, section: String, key: String, value: String) -> Result<()> {
        if section.contains(['[', ']', '\r', '\n']) || key.contains(['=', '\r', '\n']) {
            return Err(Error::new("invalid INI section or key"));
        }
        self.sections
            .entry(section)
            .or_default()
            .insert(key, value.replace(['\r', '\n'], " "));
        self.dirty = true;
        Ok(())
    }

    pub fn has_section(&self, section: &str) -> bool {
        self.sections.contains_key(section)
    }

    pub fn delete_section(&mut self, section: &str) {
        self.dirty |= self.sections.remove(section).is_some();
    }

    pub fn delete_key(&mut self, section: &str, key: &str) {
        if let Some(values) = self.sections.get_mut(section) {
            self.dirty |= values.remove(key).is_some();
        }
    }

    pub fn close(&self) -> Result<String> {
        let mut data = String::new();
        for (section, keys) in &self.sections {
            if !section.is_empty() {
                data.push_str(&format!("[{section}]\n"));
            }
            for (key, value) in keys {
                data.push_str(&format!("{key}={value}\n"));
            }
        }
        if let Some(path) = self.path.as_ref().filter(|_| self.dirty) {
            if let Some(parent) = path.parent() {
                let _ = crate::vfs::create_dir_all(parent);
            }
            crate::vfs::write(path, &data)?;
        }
        Ok(data)
    }
}
