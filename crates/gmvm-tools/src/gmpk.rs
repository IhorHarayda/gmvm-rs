//! Native Rust implementation of the GMPK v1 streamable, deduplicated game archive format.
//!
//! Wire-compatible with `qt6/gmvm_pak_tool.py`:
//! - Header (32 bytes, little-endian): `b"GMPK"`, `version = 1 (u16)`, `flags = 0 (u16)`,
//!   `entry_count (u32)`, `chunk_size (u32)`, `index_offset (u64)`, `index_size (u64)`.
//! - Chunk stream (`[32 .. index_offset]`): each unique deduplicated chunk has a 13-byte
//!   header (`codec: u8`, `comp_len: u32`, `raw_len: u32`, `crc32: u32`) followed by payload.
//! - TOC index (`[index_offset .. index_offset + index_size]`): `unique_chunks (u32)`,
//!   sorted entries (`path_len: u16`, `path_utf8`, `uncompressed_size: u64`, `file_crc32: u32`,
//!   `chunk_count: u32`, `chunk_indices: [u32; chunk_count]`), then `chunk_offsets: [u64; unique_chunks]`.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use crc32fast::Hasher as Crc32Hasher;
use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use gmvm_core::{Error, Result};

pub const GMPK_MAGIC: &[u8; 4] = b"GMPK";
pub const GMPK_VERSION: u16 = 1;
pub const GMPK_HEADER_SIZE: usize = 32;
pub const GMPK_CHUNK_HEADER_SIZE: usize = 13;
pub const DEFAULT_CHUNK_SIZE: u32 = 65_536;

pub const CODEC_STORE: u8 = 0;
pub const CODEC_DEFLATE: u8 = 1;
pub const CODEC_LZMA2: u8 = 2;

const SKIP_EXTENSIONS: &[&str] = &[
    "exe", "dll", "pdb", "so", "dylib", "lib", "exp", "bat", "cmd", "sh", "ps1", "log", "dmp",
    "mdmp", "zip", "7z", "rar", "tar", "gz", "msi", "appimage", "desktop", "gmpk",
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
const PRECOMPRESSED_EXTS: &[&str] = &[
    "ogg", "mp3", "opus", "flac", "png", "jpg", "jpeg", "webp", "mp4", "webm",
];
const NATIVE_BIN_MAGICS: &[&[u8]] = &[
    b"\x7fELF",
    b"MZ",
    b"\xcf\xfa\xed\xfe",
    b"\xfe\xed\xfa\xcf",
    b"\xca\xfe\xba\xbe",
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GmpkCodecMode {
    /// Smart default: DEFLATE level 6 for pre-compressed media (only if saving >32B),
    /// DEFLATE level 9 for game data/scripts/text, Store if incompressible.
    #[default]
    Auto,
    /// DEFLATE (zlib) compression.
    Deflate,
    /// Store chunks uncompressed (still deduplicated and CRC-32 verified).
    Store,
}

#[derive(Clone, Debug)]
pub struct GmpkEntry {
    pub path: String,
    pub uncompressed_size: u64,
    pub file_crc32: u32,
    pub chunk_indices: Vec<u32>,
}

#[derive(Clone, Debug)]
pub struct GmpkPackReport {
    pub output_path: PathBuf,
    pub files_packed: usize,
    pub files_skipped: usize,
    pub total_chunk_refs: usize,
    pub unique_chunks: usize,
    pub dedup_chunks_saved: usize,
    pub raw_bytes: u64,
    pub packed_bytes: u64,
    pub codec_counts: BTreeMap<u8, usize>,
    pub elapsed_secs: f64,
}

impl GmpkPackReport {
    pub fn saved_percent(&self) -> f64 {
        if self.raw_bytes == 0 {
            0.0
        } else {
            (1.0 - (self.packed_bytes as f64 / self.raw_bytes as f64)) * 100.0
        }
    }
}

#[derive(Clone, Debug)]
pub struct GmpkInspectReport {
    pub archive_path: PathBuf,
    pub version: u16,
    pub entry_count: usize,
    pub unique_chunks: usize,
    pub total_chunk_refs: usize,
    pub chunk_size: u32,
    pub raw_bytes: u64,
    pub packed_bytes: u64,
    pub entries: Vec<GmpkEntry>,
}

#[derive(Clone, Debug)]
pub struct GmpkVerifyReport {
    pub files_verified: usize,
    pub bytes_verified: u64,
    pub elapsed_secs: f64,
}

fn is_native_executable(path: &Path) -> bool {
    let Ok(mut f) = File::open(path) else {
        return false;
    };
    let mut head = [0u8; 4];
    let Ok(n) = f.read(&mut head) else {
        return false;
    };
    NATIVE_BIN_MAGICS
        .iter()
        .any(|magic| n >= magic.len() && &head[..magic.len()] == *magic)
}

pub fn should_include_file(rel_path: &Path, abs_path: Option<&Path>) -> bool {
    let Some(name_os) = rel_path.file_name() else {
        return false;
    };
    let name = name_os.to_string_lossy().to_ascii_lowercase();
    if name.is_empty() || SKIP_FILENAMES.contains(&name.as_str()) {
        return false;
    }
    if name.starts_with("steam_api") || name.starts_with("vcruntime") {
        return false;
    }
    let ext = rel_path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if !ext.is_empty() && SKIP_EXTENSIONS.contains(&ext.as_str()) {
        return false;
    }
    if ext.is_empty()
        && let Some(abs) = abs_path
        && is_native_executable(abs)
    {
        return false;
    }
    true
}

pub fn collect_game_files(root_dir: &Path) -> Result<(Vec<(String, PathBuf)>, usize)> {
    let mut files = Vec::new();
    let mut skipped = 0usize;
    let mut stack = vec![root_dir.to_path_buf()];

    while let Some(dir) = stack.pop() {
        let mut subdirs = Vec::new();
        let mut dir_files = Vec::new();
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let path = entry.path();
            let ft = entry.file_type()?;
            if ft.is_dir() {
                let dname = entry.file_name().to_string_lossy().to_ascii_lowercase();
                if !SKIP_DIRS.contains(&dname.as_str()) {
                    subdirs.push(path);
                }
            } else if ft.is_file() {
                dir_files.push(path);
            }
        }
        subdirs.sort();
        dir_files.sort();
        for sub in subdirs.into_iter().rev() {
            stack.push(sub);
        }
        for full in dir_files {
            let rel = full
                .strip_prefix(root_dir)
                .map_err(|e| Error::new(format!("relative path error: {e}")))?;
            if should_include_file(rel, Some(&full)) {
                let posix = rel
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy())
                    .collect::<Vec<_>>()
                    .join("/");
                files.push((posix, full));
            } else {
                skipped += 1;
            }
        }
    }

    files.sort_by(|a, b| a.0.cmp(&b.0));
    Ok((files, skipped))
}

fn compress_chunk(chunk: &[u8], mode: GmpkCodecMode, ext: &str) -> Result<(u8, Vec<u8>)> {
    if chunk.is_empty() || mode == GmpkCodecMode::Store {
        return Ok((CODEC_STORE, chunk.to_vec()));
    }
    let is_precompressed = PRECOMPRESSED_EXTS.contains(&ext);
    let level = if is_precompressed {
        Compression::new(6)
    } else {
        Compression::best()
    };
    let mut encoder = ZlibEncoder::new(Vec::new(), level);
    encoder.write_all(chunk)?;
    let cand = encoder.finish()?;
    let min_gain = if is_precompressed { 32 } else { 0 };
    if cand.len() + min_gain < chunk.len() {
        Ok((CODEC_DEFLATE, cand))
    } else {
        Ok((CODEC_STORE, chunk.to_vec()))
    }
}

fn decompress_chunk(codec: u8, payload: &[u8], expected_raw_len: usize) -> Result<Vec<u8>> {
    let out = match codec {
        CODEC_STORE => payload.to_vec(),
        CODEC_DEFLATE => {
            let mut dec = ZlibDecoder::new(payload);
            let mut buf = Vec::with_capacity(expected_raw_len);
            dec.read_to_end(&mut buf)?;
            buf
        }
        CODEC_LZMA2 => {
            return Err(Error::new(
                "GMPK chunk uses LZMA2 codec (id 2), which is not yet enabled in the native reader",
            ));
        }
        other => {
            return Err(Error::new(format!(
                "unsupported GMPK chunk codec: {other}"
            )));
        }
    };
    if out.len() != expected_raw_len {
        return Err(Error::new(format!(
            "GMPK chunk size mismatch: got {}, expected {expected_raw_len}",
            out.len()
        )));
    }
    Ok(out)
}

/// Pack a GameMaker / DELTARUNE directory into a deduplicated, O(1)-seekable `.gmpk` v1 archive.
pub fn pack_gmpk_archive<F>(
    input_dir: &Path,
    output_file: &Path,
    codec_mode: GmpkCodecMode,
    chunk_size: u32,
    mut progress: Option<F>,
    cancel: Option<&AtomicBool>,
) -> Result<GmpkPackReport>
where
    F: FnMut(u64, u64, &str),
{
    let t0 = Instant::now();
    if !input_dir.is_dir() {
        return Err(Error::new(format!(
            "game directory not found: {}",
            input_dir.display()
        )));
    }
    if chunk_size < 4096 || !chunk_size.is_power_of_two() {
        return Err(Error::new(
            "chunk_size must be a power of two >= 4096 bytes",
        ));
    }

    let (files, skipped) = collect_game_files(input_dir)?;
    if files.is_empty() {
        return Err(Error::new(format!(
            "no game assets found in {}",
            input_dir.display()
        )));
    }
    let has_archive = files.iter().any(|(rel, _)| {
        let lower = rel.to_ascii_lowercase();
        lower.ends_with(".win")
            || lower.ends_with(".unx")
            || lower.ends_with(".ios")
            || lower.ends_with(".droid")
    });
    if !has_archive {
        return Err(Error::new(format!(
            "no data.win / game.unx / game.ios / game.droid found in {}",
            input_dir.display()
        )));
    }

    if let Some(parent) = output_file.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    let mut total_raw_bytes = 0u64;
    for (_, p) in &files {
        total_raw_bytes += fs::metadata(p)?.len();
    }

    let mut out = File::create(output_file)?;
    out.write_all(&[0u8; GMPK_HEADER_SIZE])?;

    let mut processed_raw_bytes = 0u64;
    let mut entries = Vec::with_capacity(files.len());
    let mut chunk_offsets: Vec<u64> = Vec::new();
    let mut dedup_map: HashMap<([u8; 32], usize), u32> = HashMap::new();
    let mut dedup_saved = 0usize;
    let mut total_refs = 0usize;
    let mut codec_counts: BTreeMap<u8, usize> = BTreeMap::new();
    let mut buf = vec![0u8; chunk_size as usize];

    for (rel_posix, abs_path) in &files {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(Error::new("GMPK packing cancelled"));
        }

        let ext = abs_path
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let file_size = fs::metadata(abs_path)?.len();
        let mut file_crc = Crc32Hasher::new();
        let mut file_chunks = Vec::new();
        let mut src = File::open(abs_path)?;

        loop {
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                return Err(Error::new("GMPK packing cancelled"));
            }
            let n = read_full_chunk(&mut src, &mut buf)?;
            if n == 0 {
                break;
            }
            let raw_chunk = &buf[..n];
            file_crc.update(raw_chunk);
            total_refs += 1;

            let sig = (sha256_bytes(raw_chunk), n);
            if let Some(&existing_idx) = dedup_map.get(&sig) {
                file_chunks.push(existing_idx);
                dedup_saved += 1;
            } else {
                let mut chunk_crc = Crc32Hasher::new();
                chunk_crc.update(raw_chunk);
                let crc = chunk_crc.finalize();

                let (codec, payload) = compress_chunk(raw_chunk, codec_mode, &ext)?;
                *codec_counts.entry(codec).or_insert(0) += 1;

                let new_idx = chunk_offsets.len() as u32;
                let offset = out.stream_position()?;
                dedup_map.insert(sig, new_idx);
                chunk_offsets.push(offset);

                let mut chdr = [0u8; GMPK_CHUNK_HEADER_SIZE];
                chdr[0] = codec;
                chdr[1..5].copy_from_slice(&(payload.len() as u32).to_le_bytes());
                chdr[5..9].copy_from_slice(&(n as u32).to_le_bytes());
                chdr[9..13].copy_from_slice(&crc.to_le_bytes());
                out.write_all(&chdr)?;
                out.write_all(&payload)?;
                file_chunks.push(new_idx);
            }

            processed_raw_bytes += n as u64;
            if let Some(cb) = progress.as_mut() {
                cb(processed_raw_bytes, total_raw_bytes.max(1), rel_posix);
            }
        }

        entries.push(GmpkEntry {
            path: rel_posix.clone(),
            uncompressed_size: file_size,
            file_crc32: file_crc.finalize(),
            chunk_indices: file_chunks,
        });
    }

    // Write TOC Index + Chunk Offset Table at EOF
    let index_offset = out.stream_position()?;
    let mut toc = Vec::new();
    toc.extend_from_slice(&(chunk_offsets.len() as u32).to_le_bytes());
    for ent in &entries {
        let pb = ent.path.as_bytes();
        let plen: u16 = pb
            .len()
            .try_into()
            .map_err(|_| Error::new(format!("GMPK path too long: {}", ent.path)))?;
        toc.extend_from_slice(&plen.to_le_bytes());
        toc.extend_from_slice(pb);
        toc.extend_from_slice(&ent.uncompressed_size.to_le_bytes());
        toc.extend_from_slice(&ent.file_crc32.to_le_bytes());
        toc.extend_from_slice(&(ent.chunk_indices.len() as u32).to_le_bytes());
        for &idx in &ent.chunk_indices {
            toc.extend_from_slice(&idx.to_le_bytes());
        }
    }
    for &off in &chunk_offsets {
        toc.extend_from_slice(&off.to_le_bytes());
    }
    out.write_all(&toc)?;
    let index_size = toc.len() as u64;

    // Patch final 32-byte header
    out.seek(SeekFrom::Start(0))?;
    let mut hdr = [0u8; GMPK_HEADER_SIZE];
    hdr[0..4].copy_from_slice(GMPK_MAGIC);
    hdr[4..6].copy_from_slice(&GMPK_VERSION.to_le_bytes());
    hdr[6..8].copy_from_slice(&0u16.to_le_bytes());
    hdr[8..12].copy_from_slice(&(entries.len() as u32).to_le_bytes());
    hdr[12..16].copy_from_slice(&chunk_size.to_le_bytes());
    hdr[16..24].copy_from_slice(&index_offset.to_le_bytes());
    hdr[24..32].copy_from_slice(&index_size.to_le_bytes());
    out.write_all(&hdr)?;
    out.flush()?;

    let packed_bytes = fs::metadata(output_file)?.len();
    Ok(GmpkPackReport {
        output_path: output_file.to_path_buf(),
        files_packed: entries.len(),
        files_skipped: skipped,
        total_chunk_refs: total_refs,
        unique_chunks: chunk_offsets.len(),
        dedup_chunks_saved: dedup_saved,
        raw_bytes: total_raw_bytes,
        packed_bytes,
        codec_counts,
        elapsed_secs: t0.elapsed().as_secs_f64(),
    })
}

fn read_full_chunk(src: &mut File, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut total = 0;
    while total < buf.len() {
        let n = src.read(&mut buf[total..])?;
        if n == 0 {
            break;
        }
        total += n;
    }
    Ok(total)
}

/// Bounded-RAM O(1)-seekable stream reader for `.gmpk` v1 archives.
pub struct GmpkStreamReader {
    path: PathBuf,
    file: File,
    version: u16,
    chunk_size: u32,
    entries: Vec<GmpkEntry>,
    by_lower: HashMap<String, usize>,
    chunk_offsets: Vec<u64>,
    cache_order: VecDeque<u32>,
    cache: HashMap<u32, Vec<u8>>,
    max_cached_chunks: usize,
}

impl GmpkStreamReader {
    pub fn open(archive_path: &Path, max_cached_chunks: usize) -> Result<Self> {
        let mut file = File::open(archive_path)?;
        let mut hdr = [0u8; GMPK_HEADER_SIZE];
        file.read_exact(&mut hdr)
            .map_err(|_| Error::new("GMPK archive truncated (short header)"))?;

        if &hdr[0..4] != GMPK_MAGIC {
            return Err(Error::new("invalid GMPK magic header"));
        }
        let version = u16::from_le_bytes([hdr[4], hdr[5]]);
        if version != GMPK_VERSION {
            return Err(Error::new(format!(
                "unsupported GMPK version: {version}"
            )));
        }
        let entry_count = u32::from_le_bytes([hdr[8], hdr[9], hdr[10], hdr[11]]) as usize;
        let chunk_size = u32::from_le_bytes([hdr[12], hdr[13], hdr[14], hdr[15]]);
        let index_offset = u64::from_le_bytes(hdr[16..24].try_into().unwrap());
        let index_size = u64::from_le_bytes(hdr[24..32].try_into().unwrap()) as usize;

        file.seek(SeekFrom::Start(index_offset))?;
        let mut toc = vec![0u8; index_size];
        file.read_exact(&mut toc)?;

        let mut cur = 0usize;
        let read_u16 = |c: &mut usize| -> Result<u16> {
            let s = toc
                .get(*c..*c + 2)
                .ok_or_else(|| Error::new("truncated GMPK TOC"))?;
            *c += 2;
            Ok(u16::from_le_bytes([s[0], s[1]]))
        };
        let read_u32 = |c: &mut usize| -> Result<u32> {
            let s = toc
                .get(*c..*c + 4)
                .ok_or_else(|| Error::new("truncated GMPK TOC"))?;
            *c += 4;
            Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        };
        let read_u64 = |c: &mut usize| -> Result<u64> {
            let s = toc
                .get(*c..*c + 8)
                .ok_or_else(|| Error::new("truncated GMPK TOC"))?;
            *c += 8;
            Ok(u64::from_le_bytes(s.try_into().unwrap()))
        };

        let unique_chunks = read_u32(&mut cur)? as usize;
        let mut entries = Vec::with_capacity(entry_count);
        let mut by_lower = HashMap::with_capacity(entry_count);
        for i in 0..entry_count {
            let plen = read_u16(&mut cur)? as usize;
            let pbytes = toc
                .get(cur..cur + plen)
                .ok_or_else(|| Error::new("truncated GMPK entry path"))?;
            cur += plen;
            let path = std::str::from_utf8(pbytes)
                .map_err(|_| Error::new("invalid UTF-8 path in GMPK TOC"))?
                .to_string();
            let uncompressed_size = read_u64(&mut cur)?;
            let file_crc32 = read_u32(&mut cur)?;
            let ccount = read_u32(&mut cur)? as usize;
            let mut chunk_indices = Vec::with_capacity(ccount);
            for _ in 0..ccount {
                chunk_indices.push(read_u32(&mut cur)?);
            }
            by_lower.insert(path.to_ascii_lowercase(), i);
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
            path: archive_path.to_path_buf(),
            file,
            version,
            chunk_size,
            entries,
            by_lower,
            chunk_offsets,
            cache_order: VecDeque::new(),
            cache: HashMap::new(),
            max_cached_chunks: max_cached_chunks.max(1),
        })
    }

    pub fn entries(&self) -> &[GmpkEntry] {
        &self.entries
    }

    pub fn chunk_size(&self) -> u32 {
        self.chunk_size
    }

    pub fn find_entry(&self, rel_path: &str) -> Option<&GmpkEntry> {
        let norm = rel_path
            .replace('\\', "/")
            .trim_start_matches('/')
            .to_ascii_lowercase();
        self.by_lower.get(&norm).map(|&idx| &self.entries[idx])
    }

    pub fn inspect(&self) -> Result<GmpkInspectReport> {
        let raw_bytes = self.entries.iter().map(|e| e.uncompressed_size).sum();
        let total_chunk_refs = self.entries.iter().map(|e| e.chunk_indices.len()).sum();
        let packed_bytes = fs::metadata(&self.path)?.len();
        Ok(GmpkInspectReport {
            archive_path: self.path.clone(),
            version: self.version,
            entry_count: self.entries.len(),
            unique_chunks: self.chunk_offsets.len(),
            total_chunk_refs,
            chunk_size: self.chunk_size,
            raw_bytes,
            packed_bytes,
            entries: self.entries.clone(),
        })
    }

    fn load_chunk(&mut self, chunk_idx: u32) -> Result<Vec<u8>> {
        if let Some(cached) = self.cache.get(&chunk_idx) {
            return Ok(cached.clone());
        }
        let &offset = self
            .chunk_offsets
            .get(chunk_idx as usize)
            .ok_or_else(|| Error::new(format!("invalid GMPK chunk index: {chunk_idx}")))?;
        self.file.seek(SeekFrom::Start(offset))?;
        let mut chdr = [0u8; GMPK_CHUNK_HEADER_SIZE];
        self.file.read_exact(&mut chdr)?;
        let codec = chdr[0];
        let comp_len = u32::from_le_bytes([chdr[1], chdr[2], chdr[3], chdr[4]]) as usize;
        let raw_len = u32::from_le_bytes([chdr[5], chdr[6], chdr[7], chdr[8]]) as usize;
        let expected_crc = u32::from_le_bytes([chdr[9], chdr[10], chdr[11], chdr[12]]);

        let mut payload = vec![0u8; comp_len];
        self.file.read_exact(&mut payload)?;
        let raw = decompress_chunk(codec, &payload, raw_len)?;

        let mut hasher = Crc32Hasher::new();
        hasher.update(&raw);
        let actual_crc = hasher.finalize();
        if actual_crc != expected_crc {
            return Err(Error::new(format!(
                "GMPK chunk {chunk_idx} CRC-32 mismatch: got {actual_crc:#010x}, expected {expected_crc:#010x}"
            )));
        }

        if self.cache.len() >= self.max_cached_chunks
            && let Some(evicted) = self.cache_order.pop_front()
        {
            self.cache.remove(&evicted);
        }
        self.cache.insert(chunk_idx, raw.clone());
        self.cache_order.push_back(chunk_idx);
        Ok(raw)
    }

    pub fn read_file(&mut self, rel_path: &str) -> Result<Vec<u8>> {
        let entry = self
            .find_entry(rel_path)
            .ok_or_else(|| Error::new(format!("file not found in GMPK: {rel_path}")))?
            .clone();
        let mut out = Vec::with_capacity(entry.uncompressed_size as usize);
        for &cidx in &entry.chunk_indices {
            let chunk = self.load_chunk(cidx)?;
            out.extend_from_slice(&chunk);
        }
        Ok(out)
    }

    pub fn read_range(&mut self, rel_path: &str, offset: u64, len: usize) -> Result<Vec<u8>> {
        let entry = self
            .find_entry(rel_path)
            .ok_or_else(|| Error::new(format!("file not found in GMPK: {rel_path}")))?
            .clone();
        if offset >= entry.uncompressed_size || len == 0 {
            return Ok(Vec::new());
        }
        let available = (entry.uncompressed_size - offset) as usize;
        let to_read = len.min(available);
        let cs = self.chunk_size as u64;
        let mut out = Vec::with_capacity(to_read);
        let mut pos = offset;
        let mut remaining = to_read;

        while remaining > 0 {
            let local_chunk = (pos / cs) as usize;
            let in_chunk = (pos % cs) as usize;
            let cidx = *entry.chunk_indices.get(local_chunk).ok_or_else(|| {
                Error::new(format!("GMPK range out of chunk bounds for {rel_path}"))
            })?;
            let chunk = self.load_chunk(cidx)?;
            let take = remaining.min(chunk.len().saturating_sub(in_chunk));
            out.extend_from_slice(&chunk[in_chunk..in_chunk + take]);
            pos += take as u64;
            remaining -= take;
        }
        Ok(out)
    }

    pub fn verify(&mut self) -> Result<GmpkVerifyReport> {
        let t0 = Instant::now();
        let entries = self.entries.clone();
        let mut bytes_verified = 0u64;
        for entry in &entries {
            let mut hasher = Crc32Hasher::new();
            let mut total = 0u64;
            for &cidx in &entry.chunk_indices {
                let chunk = self.load_chunk(cidx)?;
                hasher.update(&chunk);
                total += chunk.len() as u64;
            }
            if total != entry.uncompressed_size {
                return Err(Error::new(format!(
                    "GMPK file {} size mismatch: got {total}, expected {}",
                    entry.path, entry.uncompressed_size
                )));
            }
            let crc = hasher.finalize();
            if crc != entry.file_crc32 {
                return Err(Error::new(format!(
                    "GMPK file {} CRC-32 mismatch: got {crc:#010x}, expected {:#010x}",
                    entry.path, entry.file_crc32
                )));
            }
            bytes_verified += total;
        }
        Ok(GmpkVerifyReport {
            files_verified: entries.len(),
            bytes_verified,
            elapsed_secs: t0.elapsed().as_secs_f64(),
        })
    }

    pub fn extract_all(&mut self, output_dir: &Path) -> Result<usize> {
        fs::create_dir_all(output_dir)?;
        let entries = self.entries.clone();
        for entry in &entries {
            let dest = output_dir.join(&entry.path);
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent)?;
            }
            let data = self.read_file(&entry.path)?;
            fs::write(&dest, data)?;
        }
        Ok(entries.len())
    }
}

/// Compact pure-Rust SHA-256 (FIPS 180-4) for content-addressed chunk deduplication.
fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity((data.len() + 9).div_ceil(64) * 64);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for block in padded.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (i, chunk) in block.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_standard_vector() {
        let digest = sha256_bytes(b"abc");
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hex,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn pack_deduplicates_verifies_and_seeks_gmpk() {
        let tmp = std::env::temp_dir().join(format!("gmvm_gmpk_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let game_dir = tmp.join("game");
        fs::create_dir_all(game_dir.join("chapter1_windows")).unwrap();
        fs::create_dir_all(game_dir.join("chapter2_windows")).unwrap();

        // Identical 8 KiB block shared across two chapters -> deduplicated into 2 chunks
        let shared_block: Vec<u8> = (0..8192).map(|i| (i % 251) as u8).collect();
        fs::write(game_dir.join("data.win"), &shared_block).unwrap();
        fs::write(game_dir.join("chapter1_windows/data.win"), &shared_block).unwrap();
        fs::write(
            game_dir.join("chapter2_windows/lang.json"),
            b"{\"hello\":\"world\"}",
        )
        .unwrap();
        // Should be skipped
        fs::write(game_dir.join("DELTARUNE.exe"), b"MZ\x90\x00dummy").unwrap();
        fs::write(game_dir.join("gmvm_runner"), b"\x7fELFdummy").unwrap();

        let out_gmpk = tmp.join("deltarune.gmpk");
        let report = pack_gmpk_archive::<fn(u64, u64, &str)>(
            &game_dir,
            &out_gmpk,
            GmpkCodecMode::Auto,
            4096,
            None,
            None,
        )
        .unwrap();

        assert_eq!(report.files_packed, 3);
        assert_eq!(report.files_skipped, 2);
        assert!(report.dedup_chunks_saved >= 2);

        let mut reader = GmpkStreamReader::open(&out_gmpk, 8).unwrap();
        let info = reader.inspect().unwrap();
        assert_eq!(info.entry_count, 3);
        assert_eq!(info.version, GMPK_VERSION);

        let verify = reader.verify().unwrap();
        assert_eq!(verify.files_verified, 3);

        // Verify range read across chunk boundary (4090..4110 spans chunk 0 and chunk 1)
        let slice = reader.read_range("data.win", 4090, 20).unwrap();
        assert_eq!(slice, &shared_block[4090..4110]);
        assert_eq!(
            reader.read_file("chapter2_windows/lang.json").unwrap(),
            b"{\"hello\":\"world\"}"
        );

        let _ = fs::remove_dir_all(&tmp);
    }
}
