//! Bounded-RAM Streaming `.gmpk` Archive Reader for Xbox 360 (`gmvm-xbox360`).
//!
//! Supports BOTH:
//! - Single-binary embedded archives (`GmpkBacking::Embedded(&'static [u8])`)
//! - Seekable disk-streamed archives (`GmpkBacking::File(Mutex<File>)`)
//!
//! Uses a fixed 16-chunk (1 MiB) LRU cache + pure-Rust RFC 1950/1951 DEFLATE decompression,
//! allowing a 650+ MiB multi-chapter DELTARUNE archive to stream on Xbox 360 with ~1 MiB VFS RAM!

use crate::inflate::{crc32_ieee, inflate_zlib};
use crate::std::collections::{BTreeMap, BTreeSet, VecDeque};
#[cfg(not(target_os = "none"))]
use std::fs::File;
use crate::std::io::{self, Read, Seek, SeekFrom};
#[cfg(not(target_os = "none"))]
use std::path::Path;
use crate::std::sync::{Arc, Mutex};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

const GMPK_MAGIC: &[u8; 4] = b"GMPK";
const GMPK_VERSION: u16 = 1;
const CODEC_STORE: u8 = 0;
const CODEC_DEFLATE: u8 = 1;
const MAX_CACHED_CHUNKS: usize = 16; // 16 * 64 KiB = 1 MiB max VFS decompression cache!

#[derive(Debug, Clone)]
pub struct GmpkEntry {
    pub path: String,
    pub uncompressed_size: u64,
    pub file_crc32: u32,
    pub chunk_indices: Vec<u32>,
}

enum GmpkBacking {
    Embedded(&'static [u8]),
    #[cfg(target_os = "none")]
    Xbox360Disc { handle: u32, size: u64 },
    #[cfg(not(target_os = "none"))]
    File(Mutex<File>),
}

impl GmpkBacking {
    fn read_at(&self, offset: u64, len: usize) -> io::Result<Vec<u8>> {
        match self {
            Self::Embedded(slice) => {
                let start = offset as usize;
                let end = start.checked_add(len).ok_or_else(|| {
                    io::Error::new(io::ErrorKind::UnexpectedEof, "gmpk embedded overflow")
                })?;
                if end > slice.len() {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "gmpk embedded OOB",
                    ));
                }
                Ok(slice[start..end].to_vec())
            }
            #[cfg(target_os = "none")]
            Self::Xbox360Disc { handle, size } => {
                if offset.saturating_add(len as u64) > *size {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "gmpk Xbox 360 disc OOB",
                    ));
                }
                let mut buf = vec![0u8; len];
                let got = crate::xbox360_sys::disc_read_at(*handle, offset, &mut buf);
                if got != len {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "gmpk Xbox 360 disc short read",
                    ));
                }
                Ok(buf)
            }
            #[cfg(not(target_os = "none"))]
            Self::File(file_mtx) => {
                let mut f = file_mtx.lock().unwrap();
                f.seek(SeekFrom::Start(offset))?;
                let mut buf = vec![0u8; len];
                f.read_exact(&mut buf)?;
                Ok(buf)
            }
        }
    }
}

struct ChunkCache {
    order: VecDeque<u32>,
    data: BTreeMap<u32, Arc<[u8]>>,
}

impl ChunkCache {
    fn new() -> Self {
        Self {
            order: VecDeque::with_capacity(MAX_CACHED_CHUNKS + 1),
            data: BTreeMap::new(),
        }
    }

    fn get(&mut self, id: u32) -> Option<Arc<[u8]>> {
        let hit = self.data.get(&id).cloned()?;
        if let Some(pos) = self.order.iter().position(|&x| x == id) {
            self.order.remove(pos);
        }
        self.order.push_back(id);
        Some(hit)
    }

    fn insert(&mut self, id: u32, bytes: Arc<[u8]>) {
        if self.data.contains_key(&id) {
            return;
        }
        if self.order.len() >= MAX_CACHED_CHUNKS {
            if let Some(evict) = self.order.pop_front() {
                self.data.remove(&evict);
            }
        }
        self.order.push_back(id);
        self.data.insert(id, bytes);
    }
}

pub struct GmpkArchive {
    backing: GmpkBacking,
    pub chunk_size: u32,
    entries: Vec<GmpkEntry>,
    by_lower: BTreeMap<String, usize>,
    chunk_offsets: Vec<u64>,
    cache: Mutex<ChunkCache>,
}

impl GmpkArchive {
    pub fn from_embedded(bytes: &'static [u8]) -> io::Result<Self> {
        Self::parse(GmpkBacking::Embedded(bytes))
    }

    #[cfg(target_os = "none")]
    pub fn open_xbox360_disc(iso_rel_path: &str) -> io::Result<Self> {
        let handle = crate::xbox360_sys::disc_open(iso_rel_path);
        if handle == 0 {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("game:\\{iso_rel_path} not found on Xbox 360 ISO"),
            ));
        }
        let size = crate::xbox360_sys::disc_size(handle);
        Self::parse(GmpkBacking::Xbox360Disc { handle, size })
    }

    #[cfg(not(target_os = "none"))]
    pub fn open_file(path: impl AsRef<Path>) -> io::Result<Self> {
        let f = File::open(path)?;
        Self::parse(GmpkBacking::File(Mutex::new(f)))
    }

    fn parse(backing: GmpkBacking) -> io::Result<Self> {
        let hdr = backing.read_at(0, 32)?;
        if &hdr[0..4] != GMPK_MAGIC {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "not a GMPK archive"));
        }
        let version = u16::from_le_bytes([hdr[4], hdr[5]]);
        if version != GMPK_VERSION {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unsupported GMPK version {version}"),
            ));
        }
        let entry_count = u32::from_le_bytes(hdr[8..12].try_into().unwrap()) as usize;
        let chunk_size = u32::from_le_bytes(hdr[12..16].try_into().unwrap());
        let index_offset = u64::from_le_bytes(hdr[16..24].try_into().unwrap());
        let index_size = u64::from_le_bytes(hdr[24..32].try_into().unwrap()) as usize;

        let toc = backing.read_at(index_offset, index_size)?;
        let mut cur = 0usize;
        let read_u16 = |c: &mut usize| -> io::Result<u16> {
            let s = toc.get(*c..*c + 2).ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "toc u16"))?;
            *c += 2;
            Ok(u16::from_le_bytes([s[0], s[1]]))
        };
        let read_u32 = |c: &mut usize| -> io::Result<u32> {
            let s = toc.get(*c..*c + 4).ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "toc u32"))?;
            *c += 4;
            Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        };
        let read_u64 = |c: &mut usize| -> io::Result<u64> {
            let s = toc.get(*c..*c + 8).ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "toc u64"))?;
            *c += 8;
            Ok(u64::from_le_bytes(s.try_into().unwrap()))
        };

        let unique_chunks = read_u32(&mut cur)? as usize;
        let mut entries = Vec::with_capacity(entry_count);
        let mut by_lower = BTreeMap::new();
        for idx in 0..entry_count {
            let plen = read_u16(&mut cur)? as usize;
            let pbytes = toc
                .get(cur..cur + plen)
                .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "toc path"))?;
            cur += plen;
            let path = String::from_utf8_lossy(pbytes).into_owned();
            let uncompressed_size = read_u64(&mut cur)?;
            let file_crc32 = read_u32(&mut cur)?;
            let ccount = read_u32(&mut cur)? as usize;
            let mut chunk_indices = Vec::with_capacity(ccount);
            for _ in 0..ccount {
                chunk_indices.push(read_u32(&mut cur)?);
            }
            by_lower.insert(path.to_ascii_lowercase(), idx);
            entries.push(GmpkEntry {
                path,
                uncompressed_size,
                file_crc32,
                chunk_indices,
            });
        }

        let mut chunk_offsets = Vec::with_capacity(unique_chunks);
        for _ in 0..unique_chunks {
            chunk_offsets.push(read_u64(&mut cur)?);
        }

        Ok(Self {
            backing,
            chunk_size,
            entries,
            by_lower,
            chunk_offsets,
            cache: Mutex::new(ChunkCache::new()),
        })
    }

    pub fn entry_count(&self) -> usize {
        self.entries.len()
    }

    pub fn unique_chunk_count(&self) -> usize {
        self.chunk_offsets.len()
    }

    pub fn find_entry(&self, norm_path: &str) -> Option<&GmpkEntry> {
        let lower = norm_path.to_ascii_lowercase();
        self.by_lower.get(&lower).map(|&idx| &self.entries[idx])
    }

    pub fn is_dir(&self, norm_path: &str) -> bool {
        if norm_path.is_empty() {
            return true;
        }
        let prefix = format!("{}/", norm_path.to_ascii_lowercase());
        self.by_lower.keys().any(|k| k.starts_with(&prefix))
    }

    pub fn list_dir_names(&self, norm_path: &str) -> Vec<String> {
        let prefix = if norm_path.is_empty() {
            String::new()
        } else {
            format!("{}/", norm_path.to_ascii_lowercase())
        };
        let mut names = BTreeSet::new();
        for ent in &self.entries {
            let lower = ent.path.to_ascii_lowercase();
            if lower.starts_with(&prefix) {
                let rest = &ent.path[prefix.len()..];
                if let Some((first, _)) = rest.split_once('/') {
                    names.insert(first.to_string());
                } else if !rest.is_empty() {
                    names.insert(rest.to_string());
                }
            }
        }
        names.into_iter().collect()
    }

    fn read_chunk(&self, unique_id: u32) -> io::Result<Arc<[u8]>> {
        if let Some(hit) = self.cache.lock().unwrap().get(unique_id) {
            return Ok(hit);
        }
        let offset = *self.chunk_offsets.get(unique_id as usize).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "chunk id OOB")
        })?;
        let chdr = self.backing.read_at(offset, 13)?;
        let codec = chdr[0];
        let comp_len = u32::from_le_bytes(chdr[1..5].try_into().unwrap()) as usize;
        let raw_len = u32::from_le_bytes(chdr[5..9].try_into().unwrap()) as usize;
        let expected_crc = u32::from_le_bytes(chdr[9..13].try_into().unwrap());
        let payload = self.backing.read_at(offset + 13, comp_len)?;

        let decoded: Vec<u8> = match codec {
            CODEC_STORE => payload,
            CODEC_DEFLATE => inflate_zlib(&payload, raw_len)?,
            other => {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    format!(
                        "GMPK chunk codec {other} requires --codec deflate for pure-Rust Xbox 360 streaming"
                    ),
                ));
            }
        };
        if decoded.len() != raw_len {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "chunk raw_len mismatch"));
        }
        if crc32_ieee(&decoded) != expected_crc {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "chunk CRC-32 mismatch"));
        }
        let arc: Arc<[u8]> = Arc::from(decoded.into_boxed_slice());
        self.cache.lock().unwrap().insert(unique_id, Arc::clone(&arc));
        Ok(arc)
    }

    /// Stream an arbitrary byte slice `[offset .. offset + len)` directly from compressed chunks!
    pub fn read_range(&self, norm_path: &str, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let ent = self
            .find_entry(norm_path)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("{norm_path} not found in GMPK")))?;
        if offset >= ent.uncompressed_size || buf.is_empty() {
            return Ok(0);
        }
        let end = ent.uncompressed_size.min(offset + buf.len() as u64);
        let total = (end - offset) as usize;
        let csize = self.chunk_size as u64;
        let mut written = 0usize;
        let mut pos = offset;
        while written < total {
            let local_chunk = (pos / csize) as usize;
            let in_chunk = (pos % csize) as usize;
            let chunk = self.read_chunk(ent.chunk_indices[local_chunk])?;
            let take = (chunk.len() - in_chunk).min(total - written);
            buf[written..written + take].copy_from_slice(&chunk[in_chunk..in_chunk + take]);
            written += take;
            pos += take as u64;
        }
        Ok(written)
    }

    /// Read a complete file by streaming its 64 KiB chunks sequentially.
    pub fn read_all(&self, norm_path: &str) -> io::Result<Vec<u8>> {
        let ent = self
            .find_entry(norm_path)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("{norm_path} not found in GMPK")))?;
        let mut out = vec![0u8; ent.uncompressed_size as usize];
        let mut off = 0usize;
        for &cid in &ent.chunk_indices {
            let chunk = self.read_chunk(cid)?;
            out[off..off + chunk.len()].copy_from_slice(&chunk);
            off += chunk.len();
        }
        Ok(out)
    }

    /// Open a zero-copy `Read + Seek` streaming cursor for audio/data streaming without loading the whole file!
    pub fn open_stream(self: &Arc<Self>, norm_path: &str) -> io::Result<GmpkFileStream> {
        let ent = self
            .find_entry(norm_path)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("{norm_path} not found in GMPK")))?;
        Ok(GmpkFileStream {
            archive: Arc::clone(self),
            path: ent.path.clone(),
            size: ent.uncompressed_size,
            pos: 0,
        })
    }
}

pub struct GmpkFileStream {
    archive: Arc<GmpkArchive>,
    path: String,
    size: u64,
    pos: u64,
}

impl Read for GmpkFileStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.archive.read_range(&self.path, self.pos, buf)?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for GmpkFileStream {
    fn seek(&mut self, style: SeekFrom) -> io::Result<u64> {
        let next = match style {
            SeekFrom::Start(p) => p as i64,
            SeekFrom::End(d) => (self.size as i64) + d,
            SeekFrom::Current(d) => (self.pos as i64) + d,
        };
        if next < 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "negative seek"));
        }
        self.pos = next as u64;
        Ok(self.pos)
    }
}
