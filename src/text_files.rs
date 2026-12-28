use crate::{Error, Result};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
#[cfg(target_arch = "wasm32")]
use std::io::Cursor;
#[cfg(target_arch = "wasm32")]
use std::path::PathBuf;

#[cfg(not(target_arch = "wasm32"))]
use std::fs::{File, OpenOptions};
#[cfg(not(target_arch = "wasm32"))]
use std::io::BufWriter;

#[cfg(not(target_arch = "wasm32"))]
pub(crate) enum TextFile {
    Read(BufReader<File>),
    Write(BufWriter<File>),
}

#[cfg(target_arch = "wasm32")]
pub(crate) enum TextFile {
    Read(BufReader<Cursor<Vec<u8>>>),
    Write { path: PathBuf, buffer: Vec<u8> },
}

#[derive(Default)]
pub(crate) struct TextFiles {
    files: BTreeMap<i32, TextFile>,
    next: i32,
}

impl TextFiles {
    pub fn open(&mut self, path: &Path, mode: &str) -> i32 {
        if self.files.len() >= 32 {
            return -1;
        }
        if mode != "read" {
            if let Some(parent) = path.parent() {
                let _ = crate::vfs::create_dir_all(parent);
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        let file = match mode {
            "read" => File::open(path).map(|file| TextFile::Read(BufReader::new(file))),
            "write" => File::create(path).map(|file| TextFile::Write(BufWriter::new(file))),
            _ => OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .map(|file| TextFile::Write(BufWriter::new(file))),
        };
        #[cfg(target_arch = "wasm32")]
        let file: std::io::Result<TextFile> = match mode {
            "read" => {
                crate::vfs::read(path).map(|bytes| TextFile::Read(BufReader::new(Cursor::new(bytes))))
            }
            "write" => Ok(TextFile::Write {
                path: path.to_path_buf(),
                buffer: Vec::new(),
            }),
            _ => {
                let existing = crate::vfs::read(path).unwrap_or_default();
                Ok(TextFile::Write {
                    path: path.to_path_buf(),
                    buffer: existing,
                })
            }
        };
        let Ok(file) = file else { return -1 };
        let id = self.next;
        self.next = self.next.checked_add(1).unwrap_or(0);
        self.files.insert(id, file);
        id
    }

    pub fn close(&mut self, id: i32) -> Result<()> {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(TextFile::Write(mut file)) = self.files.remove(&id) {
            file.flush()?;
        }
        #[cfg(target_arch = "wasm32")]
        if let Some(TextFile::Write { path, buffer }) = self.files.remove(&id) {
            crate::vfs::write(&path, &buffer)?;
        }
        Ok(())
    }

    pub fn read(&mut self, id: i32, consume_ending: bool) -> Result<String> {
        let reader = self.reader(id)?;
        let mut bytes = Vec::new();
        loop {
            let buffer = reader.fill_buf()?;
            if buffer.is_empty() {
                break;
            }
            let count = buffer
                .iter()
                .position(|b| matches!(b, b'\r' | b'\n'))
                .unwrap_or(buffer.len());
            if bytes.len() + count > 8 * 1024 * 1024 {
                return Err(Error::new("game text line is too long"));
            }
            bytes.extend_from_slice(&buffer[..count]);
            let ended = count < buffer.len();
            reader.consume(count);
            if ended {
                if consume_ending {
                    let carriage_return = reader.fill_buf()?.first() == Some(&b'\r');
                    reader.consume(1);
                    if carriage_return && reader.fill_buf()?.first() == Some(&b'\n') {
                        reader.consume(1);
                    }
                }
                break;
            }
        }
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    pub fn peek(&mut self, id: i32) -> Result<Option<u8>> {
        Ok(self.reader(id)?.fill_buf()?.first().copied())
    }

    pub fn write(&mut self, id: i32, text: &[u8]) -> Result<()> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let Some(TextFile::Write(writer)) = self.files.get_mut(&id) else {
                return Err(Error::new(format!("invalid writable text file {id}")));
            };
            writer.write_all(text)?;
        }
        #[cfg(target_arch = "wasm32")]
        {
            let Some(TextFile::Write { buffer, .. }) = self.files.get_mut(&id) else {
                return Err(Error::new(format!("invalid writable text file {id}")));
            };
            buffer.write_all(text)?;
        }
        Ok(())
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn reader(&mut self, id: i32) -> Result<&mut BufReader<File>> {
        let Some(TextFile::Read(reader)) = self.files.get_mut(&id) else {
            return Err(Error::new(format!("invalid readable text file {id}")));
        };
        Ok(reader)
    }

    #[cfg(target_arch = "wasm32")]
    fn reader(&mut self, id: i32) -> Result<&mut BufReader<Cursor<Vec<u8>>>> {
        let Some(TextFile::Read(reader)) = self.files.get_mut(&id) else {
            return Err(Error::new(format!("invalid readable text file {id}")));
        };
        Ok(reader)
    }
}
