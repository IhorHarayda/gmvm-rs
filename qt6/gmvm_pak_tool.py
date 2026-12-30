#!/usr/bin/env python3
"""
gmvm-rs Streamable Ultra-Compressed Game Archive Packer (.gmpk) & Qt6 GUI Module.

Packs an entire GameMaker / DELTARUNE game directory (all chapter data.win files,
external mus/*.ogg, audiogroup*.dat, lang/*.json, fonts, ini, etc.) into a single
strongly compressed, SHA-256 chunk-deduplicated, O(1)-seekable streamable archive
(.gmpk) that preserves the exact relative virtual filesystem paths expected by data.win.

Binary layout (GMPK v1, Little-Endian):
  Header (32 bytes):
    [0..4]   magic        = b"GMPK"
    [4..6]   version      = 1 (u16)
    [6..8]   flags        = 0 (u16)
    [8..12]  entry_count  (u32)
    [12..16] chunk_size   (u32, bytes per seekable chunk, default 65536)
    [16..24] index_offset (u64, byte offset of TOC index at EOF)
    [24..32] index_size   (u64, byte size of TOC + chunk offset table)

  Chunk Stream ([32 .. index_offset]):
    Each unique deduplicated chunk record:
      codec    (u8):  0 = Store, 1 = Deflate/Zlib (level 9), 2 = LZMA2 Raw (preset 9e)
      comp_len (u32): compressed payload length
      raw_len  (u32): uncompressed chunk length (<= chunk_size)
      crc32    (u32): IEEE CRC-32 of uncompressed chunk bytes
      payload  [u8; comp_len]

  TOC Index ([index_offset .. index_offset + index_size]):
    unique_chunks (u32)
    For each entry (sorted by POSIX path):
      path_len          (u16)
      path_utf8         [u8; path_len]
      uncompressed_size (u64)
      file_crc32        (u32)
      chunk_count       (u32)
      chunk_indices     [u32; chunk_count]   (indices into unique chunk_offsets!)
    Chunk Offset Table:
      chunk_offsets     [u64; unique_chunks] (absolute file offset of each unique chunk)

CLI usage:
  python3 qt6/gmvm_pak_tool.py pack <game_dir> -o <out.gmpk> [--codec auto|lzma|deflate] [--chunk-kb 64]
  python3 qt6/gmvm_pak_tool.py inspect <archive.gmpk>
  python3 qt6/gmvm_pak_tool.py verify <archive.gmpk>
"""

from __future__ import annotations

import argparse
from collections import OrderedDict
import hashlib
import lzma
import os
from pathlib import Path
import struct
import sys
import time
import zlib
from dataclasses import dataclass
from typing import Callable, Optional

GMPK_MAGIC = b"GMPK"
GMPK_VERSION = 1
HEADER_STRUCT = struct.Struct("<4sHHIIQQ")
CHUNK_HDR_STRUCT = struct.Struct("<BIII")

CODEC_STORE = 0
CODEC_DEFLATE = 1
CODEC_LZMA2 = 2

SKIP_EXTENSIONS = {
    "exe", "dll", "pdb", "so", "dylib", "lib", "exp", "bat", "cmd", "sh", "ps1",
    "log", "dmp", "mdmp", "zip", "7z", "rar", "tar", "gz", "msi", "appimage",
    "desktop", "gmpk",
}
SKIP_FILENAMES = {
    ".ds_store", "thumbs.db", "desktop.ini", "steam_appid.txt",
    "steam_api.dll", "steam_api64.dll", "d3dcompiler_47.dll", "crashpad_handler.exe",
}
SKIP_DIRS = {
    ".git", "__macosx", "node_modules", "target", "screenshots", "crashdumps",
}
PRECOMPRESSED_EXTS = {"ogg", "mp3", "opus", "flac", "png", "jpg", "jpeg", "webp", "mp4", "webm"}
NATIVE_BIN_MAGICS = (b"\x7fELF", b"MZ", b"\xcf\xfa\xed\xfe", b"\xfe\xed\xfa\xcf", b"\xca\xfe\xba\xbe")


@dataclass
class GmpkEntry:
    path: str
    uncompressed_size: int
    file_crc32: int
    chunk_indices: list[int]

    @property
    def chunk_count(self) -> int:
        return len(self.chunk_indices)


@dataclass
class GmpkPackReport:
    output_path: Path
    files_packed: int
    files_skipped: int
    total_chunk_refs: int
    unique_chunks: int
    dedup_chunks_saved: int
    raw_bytes: int
    packed_bytes: int
    codec_counts: dict[int, int]
    elapsed_sec: float

    @property
    def saved_percent(self) -> float:
        if self.raw_bytes == 0:
            return 0.0
        return (1.0 - (self.packed_bytes / self.raw_bytes)) * 100.0


def _is_native_executable(path: Path) -> bool:
    try:
        with open(path, "rb") as f:
            head = f.read(4)
        return any(head.startswith(m) for m in NATIVE_BIN_MAGICS)
    except OSError:
        return False


def should_include_file(rel_path: Path, abs_path: Optional[Path] = None) -> bool:
    name = rel_path.name.lower()
    if not name or name in SKIP_FILENAMES:
        return False
    if name.startswith("steam_api") or name.startswith("vcruntime"):
        return False
    ext = rel_path.suffix.lstrip(".").lower()
    if ext in SKIP_EXTENSIONS:
        return False
    # Also skip extensionless native binaries (e.g., ELF Linux runners like `gmvm`)
    if not ext and abs_path is not None and _is_native_executable(abs_path):
        return False
    return True


def collect_game_files(root_dir: Path) -> tuple[list[tuple[str, Path]], int]:
    files: list[tuple[str, Path]] = []
    skipped = 0
    for cur_root, dirnames, filenames in os.walk(root_dir):
        dirnames[:] = sorted(d for d in dirnames if d.lower() not in SKIP_DIRS)
        cur_path = Path(cur_root)
        for fname in sorted(filenames):
            full = cur_path / fname
            rel = full.relative_to(root_dir)
            if should_include_file(rel, full):
                files.append((rel.as_posix(), full))
            else:
                skipped += 1
    files.sort(key=lambda item: item[0])
    return files, skipped


def _compress_chunk(chunk: bytes, codec_mode: str, ext: str) -> tuple[int, bytes]:
    if not chunk or codec_mode == "store":
        return CODEC_STORE, chunk

    if codec_mode == "auto" and ext in PRECOMPRESSED_EXTS:
        cand = zlib.compress(chunk, level=6)
        if len(cand) + 32 < len(chunk):
            return CODEC_DEFLATE, cand
        return CODEC_STORE, chunk

    if codec_mode == "deflate":
        if ext in PRECOMPRESSED_EXTS:
            cand = zlib.compress(chunk, level=6)
            if len(cand) + 32 < len(chunk):
                return CODEC_DEFLATE, cand
            return CODEC_STORE, chunk
        cand = zlib.compress(chunk, level=9)
        if len(cand) < len(chunk):
            return CODEC_DEFLATE, cand
        return CODEC_STORE, chunk

    filters = [{"id": lzma.FILTER_LZMA2, "preset": 9 | lzma.PRESET_EXTREME}]
    cand = lzma.compress(chunk, format=lzma.FORMAT_RAW, filters=filters)
    if len(cand) < len(chunk):
        return CODEC_LZMA2, cand
    return CODEC_STORE, chunk


def _decompress_chunk(codec: int, payload: bytes, expected_raw_len: int) -> bytes:
    if codec == CODEC_STORE:
        out = payload
    elif codec == CODEC_DEFLATE:
        out = zlib.decompress(payload)
    elif codec == CODEC_LZMA2:
        filters = [{"id": lzma.FILTER_LZMA2}]
        out = lzma.decompress(payload, format=lzma.FORMAT_RAW, filters=filters)
    else:
        raise ValueError(f"Unsupported GMPK chunk codec: {codec}")
    if len(out) != expected_raw_len:
        raise ValueError(f"GMPK chunk size mismatch: got {len(out)}, expected {expected_raw_len}")
    return out


def pack_gmpk_archive(
    input_dir: Path,
    output_file: Path,
    codec_mode: str = "auto",
    chunk_size: int = 65536,
    progress_cb: Optional[Callable[[int, int, str], None]] = None,
    cancel_check: Optional[Callable[[], bool]] = None,
) -> GmpkPackReport:
    """Pack a GameMaker / DELTARUNE directory into a deduplicated seekable `.gmpk` stream archive."""
    t0 = time.monotonic()
    input_dir = Path(input_dir)
    output_file = Path(output_file)

    if not input_dir.is_dir():
        raise FileNotFoundError(f"Папку гри не знайдено: {input_dir}")
    if chunk_size < 4096 or (chunk_size & (chunk_size - 1)) != 0:
        raise ValueError("chunk_size має бути степенем двійки >= 4096")

    files, skipped = collect_game_files(input_dir)
    if not files:
        raise ValueError(f"У папці {input_dir} не знайдено ресурсів гри")

    has_archive = any(
        rel.lower().endswith((".win", ".unx", ".ios", ".droid")) for rel, _ in files
    )
    if not has_archive:
        raise ValueError(f"У папці {input_dir} не знайдено data.win / game.unx / game.ios")

    if output_file.parent and str(output_file.parent) != "":
        output_file.parent.mkdir(parents=True, exist_ok=True)

    total_raw_bytes = sum(p.stat().st_size for _, p in files)
    processed_raw_bytes = 0
    entries: list[GmpkEntry] = []
    chunk_offsets: list[int] = []
    dedup_map: dict[tuple[bytes, int], int] = {}
    dedup_saved = 0
    total_refs = 0
    codec_counts = {CODEC_STORE: 0, CODEC_DEFLATE: 0, CODEC_LZMA2: 0}

    with open(output_file, "wb") as out:
        out.write(b"\x00" * HEADER_STRUCT.size)

        for rel_posix, abs_path in files:
            if cancel_check and cancel_check():
                raise RuntimeError("Пакування скасовано користувачем")

            ext = abs_path.suffix.lstrip(".").lower()
            file_size = abs_path.stat().st_size
            file_crc = 0
            file_chunks: list[int] = []

            with open(abs_path, "rb") as src:
                while True:
                    if cancel_check and cancel_check():
                        raise RuntimeError("Пакування скасовано користувачем")
                    raw_chunk = src.read(chunk_size)
                    if not raw_chunk:
                        break
                    file_crc = zlib.crc32(raw_chunk, file_crc) & 0xFFFF_FFFF
                    total_refs += 1

                    # SHA-256 content-addressed chunk deduplication across all chapters!
                    sig = (hashlib.sha256(raw_chunk).digest(), len(raw_chunk))
                    existing_idx = dedup_map.get(sig)
                    if existing_idx is not None:
                        file_chunks.append(existing_idx)
                        dedup_saved += 1
                    else:
                        chunk_crc = zlib.crc32(raw_chunk) & 0xFFFF_FFFF
                        codec, payload = _compress_chunk(raw_chunk, codec_mode, ext)
                        codec_counts[codec] = codec_counts.get(codec, 0) + 1
                        new_idx = len(chunk_offsets)
                        dedup_map[sig] = new_idx
                        chunk_offsets.append(out.tell())
                        out.write(CHUNK_HDR_STRUCT.pack(codec, len(payload), len(raw_chunk), chunk_crc))
                        out.write(payload)
                        file_chunks.append(new_idx)

                    processed_raw_bytes += len(raw_chunk)
                    if progress_cb:
                        progress_cb(processed_raw_bytes, max(total_raw_bytes, 1), rel_posix)

            entries.append(
                GmpkEntry(
                    path=rel_posix,
                    uncompressed_size=file_size,
                    file_crc32=file_crc,
                    chunk_indices=file_chunks,
                )
            )

        # Write TOC Index + Chunk Offset Table at EOF
        index_offset = out.tell()
        toc = bytearray()
        toc.extend(struct.pack("<I", len(chunk_offsets)))
        for ent in entries:
            pb = ent.path.encode("utf-8")
            toc.extend(struct.pack("<H", len(pb)))
            toc.extend(pb)
            toc.extend(struct.pack("<QII", ent.uncompressed_size, ent.file_crc32, len(ent.chunk_indices)))
            if ent.chunk_indices:
                toc.extend(struct.pack(f"<{len(ent.chunk_indices)}I", *ent.chunk_indices))
        if chunk_offsets:
            toc.extend(struct.pack(f"<{len(chunk_offsets)}Q", *chunk_offsets))
        out.write(toc)
        index_size = len(toc)

        # Patch final 32-byte header
        out.seek(0)
        out.write(
            HEADER_STRUCT.pack(
                GMPK_MAGIC,
                GMPK_VERSION,
                0,
                len(entries),
                chunk_size,
                index_offset,
                index_size,
            )
        )

    packed_bytes = output_file.stat().st_size
    return GmpkPackReport(
        output_path=output_file,
        files_packed=len(entries),
        files_skipped=skipped,
        total_chunk_refs=total_refs,
        unique_chunks=len(chunk_offsets),
        dedup_chunks_saved=dedup_saved,
        raw_bytes=total_raw_bytes,
        packed_bytes=packed_bytes,
        codec_counts=codec_counts,
        elapsed_sec=time.monotonic() - t0,
    )


class GmpkStreamReader:
    """Bounded-RAM O(1)-seekable stream reader for `.gmpk` archives."""

    def __init__(self, archive_path: Path, max_cached_chunks: int = 16):
        self.path = Path(archive_path)
        self._fp = open(self.path, "rb")
        self._cache: OrderedDict[int, bytes] = OrderedDict()
        self._max_cached_chunks = max(1, max_cached_chunks)

        hdr = self._fp.read(HEADER_STRUCT.size)
        if len(hdr) != HEADER_STRUCT.size:
            raise ValueError("GMPK файл пошкоджено (короткий заголовок)")
        magic, version, _flags, entry_count, chunk_size, index_offset, index_size = HEADER_STRUCT.unpack(hdr)
        if magic != GMPK_MAGIC or version != GMPK_VERSION:
            raise ValueError(f"Невірний формат GMPK (magic={magic!r}, version={version})")

        self.chunk_size = chunk_size
        self.entries: list[GmpkEntry] = []
        self._by_lower: dict[str, GmpkEntry] = {}

        self._fp.seek(index_offset)
        toc = self._fp.read(index_size)
        cur = 0
        (unique_chunks,) = struct.unpack_from("<I", toc, cur)
        cur += 4
        for _ in range(entry_count):
            (plen,) = struct.unpack_from("<H", toc, cur)
            cur += 2
            pstr = toc[cur : cur + plen].decode("utf-8")
            cur += plen
            usize, fcrc, ccount = struct.unpack_from("<QII", toc, cur)
            cur += 16
            cindices = list(struct.unpack_from(f"<{ccount}I", toc, cur)) if ccount else []
            cur += ccount * 4
            ent = GmpkEntry(pstr, usize, fcrc, cindices)
            self.entries.append(ent)
            self._by_lower[pstr.lower()] = ent

        self.chunk_offsets = list(struct.unpack_from(f"<{unique_chunks}Q", toc, cur)) if unique_chunks else []

    def close(self):
        if not self._fp.closed:
            self._fp.close()

    def __enter__(self):
        return self

    def __exit__(self, *_exc):
        self.close()

    def get_entry(self, rel_path: str) -> Optional[GmpkEntry]:
        norm = rel_path.replace("\\", "/").lstrip("/").lower()
        return self._by_lower.get(norm)

    def _read_chunk(self, unique_chunk_idx: int) -> bytes:
        if unique_chunk_idx in self._cache:
            self._cache.move_to_end(unique_chunk_idx)
            return self._cache[unique_chunk_idx]

        self._fp.seek(self.chunk_offsets[unique_chunk_idx])
        chdr = self._fp.read(CHUNK_HDR_STRUCT.size)
        codec, comp_len, raw_len, expected_crc = CHUNK_HDR_STRUCT.unpack(chdr)
        payload = self._fp.read(comp_len)
        raw = _decompress_chunk(codec, payload, raw_len)
        actual_crc = zlib.crc32(raw) & 0xFFFF_FFFF
        if actual_crc != expected_crc:
            raise ValueError(f"CRC-32 mismatch у чанку #{unique_chunk_idx}")

        self._cache[unique_chunk_idx] = raw
        if len(self._cache) > self._max_cached_chunks:
            self._cache.popitem(last=False)
        return raw

    def read_range(self, rel_path: str, offset: int, length: int) -> bytes:
        """Stream an arbitrary byte range from any packed file without decompressing the whole file."""
        ent = self.get_entry(rel_path)
        if ent is None:
            raise FileNotFoundError(f"Файл '{rel_path}' не знайдено в GMPK")
        if offset >= ent.uncompressed_size or length <= 0:
            return b""
        end = min(ent.uncompressed_size, offset + length)
        out = bytearray(end - offset)
        written = 0
        pos = offset
        while pos < end:
            local_chunk = pos // self.chunk_size
            in_chunk_off = pos % self.chunk_size
            chunk_bytes = self._read_chunk(ent.chunk_indices[local_chunk])
            take = min(len(chunk_bytes) - in_chunk_off, end - pos)
            out[written : written + take] = chunk_bytes[in_chunk_off : in_chunk_off + take]
            written += take
            pos += take
        return bytes(out)

    def verify_all(self) -> tuple[int, int]:
        """Verify CRC-32 of every chunk and every file in the archive."""
        total_bytes = 0
        for ent in self.entries:
            crc = 0
            for cid in ent.chunk_indices:
                chunk = self._read_chunk(cid)
                crc = zlib.crc32(chunk, crc) & 0xFFFF_FFFF
                total_bytes += len(chunk)
            if crc != ent.file_crc32:
                raise ValueError(f"Пошкоджено файл '{ent.path}' (CRC mismatch)")
        return len(self.entries), total_bytes


def format_bytes(n: int) -> str:
    units = ("Б", "КіБ", "МіБ", "ГіБ")
    val = float(n)
    for u in units:
        if val < 1024.0 or u == units[-1]:
            return f"{val:.2f} {u}" if u != "Б" else f"{int(val)} {u}"
        val /= 1024.0
    return f"{n} Б"


# ── Optional Qt6 GUI Module (imported cleanly by qt6/gmvm_overlay.py) ────────
def build_gmpk_subtab(overlay, make_label, make_button, make_row, make_form, make_log):
    """Build the standalone 'Архів .gmpk' sub-tab widget for gmvm_overlay.py."""
    try:
        from PyQt6.QtCore import QThread, pyqtSignal as Signal
        from PyQt6.QtWidgets import QComboBox, QLineEdit, QProgressBar
    except ImportError:
        from PySide6.QtCore import QThread, Signal
        from PySide6.QtWidgets import QComboBox, QLineEdit, QProgressBar

    class _PackWorker(QThread):
        progress = Signal(int, int, str)
        finished_ok = Signal(object)
        failed = Signal(str)

        def __init__(self, in_dir: Path, out_file: Path, codec: str, chunk_size: int):
            super().__init__()
            self.in_dir = in_dir
            self.out_file = out_file
            self.codec = codec
            self.chunk_size = chunk_size
            self._cancel = False

        def cancel(self):
            self._cancel = True

        def run(self):
            try:
                rep = pack_gmpk_archive(
                    self.in_dir,
                    self.out_file,
                    codec_mode=self.codec,
                    chunk_size=self.chunk_size,
                    progress_cb=lambda cur, tot, name: self.progress.emit(cur, tot, name),
                    cancel_check=lambda: self._cancel,
                )
                self.finished_ok.emit(rep)
            except Exception as exc:
                self.failed.emit(str(exc))

    scroll, layout = overlay._make_scroll_container()
    layout.addWidget(make_label("Стиснений стрім-архів (.gmpk)", "Strong"))
    layout.addWidget(
        make_label(
            "Пакує всі data.win, зовнішню музику mus/, audiogroup та ресурси у єдиний "
            "сильно стиснений файл із SHA-256 дедуплікацією та незалежними 64 КіБ чанками "
            "для потокового читання прямо з диску без забивання RAM.",
            "MutedText",
            wrap=True,
        )
    )

    in_edit = QLineEdit()
    in_edit.setPlaceholderText("Папка гри (DELTARUNE/)")
    btn_in = make_button("…", lambda: overlay._browse_dir_into(in_edit, "Обрати папку ресурсів гри"))

    out_edit = QLineEdit()
    out_edit.setPlaceholderText("Опційно: вихідний .gmpk файл")
    btn_out = make_button(
        "…",
        lambda: overlay._browse_save_into(out_edit, "Зберегти .gmpk архів", "GMVM Stream Pack (*.gmpk)"),
    )

    codec_cb = QComboBox()
    codec_cb.addItems([
        "Авто — LZMA2-9e + розумний Store для .ogg (рекомендовано)",
        "Максимальне — LZMA2-9e для всіх файлів",
        "Xbox 360 / Швидкий стрім — Deflate-9 (pure Rust)",
    ])

    chunk_cb = QComboBox()
    chunk_cb.addItems(["32 КіБ", "64 КіБ (баланс RAM/стиснення)", "128 КіБ", "256 КіБ"])
    chunk_cb.setCurrentIndex(1)

    layout.addLayout(
        make_form([
            ("Ресурси", make_row(in_edit, btn_in)),
            ("Вихід", make_row(out_edit, btn_out)),
            ("Стиснення", codec_cb),
            ("Чанк стріму", chunk_cb),
        ])
    )

    progress_bar = QProgressBar()
    progress_bar.setRange(0, 1000)
    progress_bar.setValue(0)
    layout.addWidget(progress_bar)

    btn_pack = make_button("Стиснути в .gmpk", lambda: None, "PrimaryBtn")
    btn_inspect = make_button("Інспекція / Перевірка .gmpk", lambda: None)
    layout.addLayout(make_row(btn_pack, btn_inspect))

    log_box = make_log("Обери папку з ресурсами DELTARUNE та натисни «Стиснути в .gmpk»…")
    layout.addWidget(log_box, 1)

    worker_holder: list[Optional[_PackWorker]] = [None]

    def start_pack():
        if worker_holder[0] is not None and worker_holder[0].isRunning():
            worker_holder[0].cancel()
            log_box.appendPlainText("[Скасування…]")
            return
        raw_dir = in_edit.text().strip()
        if not raw_dir:
            log_box.setPlainText("Спочатку обери папку з ресурсами гри (наприклад DELTARUNE/).")
            return
        in_path = Path(raw_dir)
        raw_out = out_edit.text().strip()
        out_path = Path(raw_out) if raw_out else in_path.with_suffix(".gmpk")
        if not raw_out:
            out_edit.setText(str(out_path))

        codec_map = {0: "auto", 1: "lzma", 2: "deflate"}
        chunk_map = {0: 32768, 1: 65536, 2: 131072, 3: 262144}
        codec = codec_map[codec_cb.currentIndex()]
        csize = chunk_map[chunk_cb.currentIndex()]

        log_box.setPlainText(
            f"Пакую {in_path} -> {out_path}\n"
            f"Режим: {codec}, чанк: {csize // 1024} КіБ…\n"
        )
        progress_bar.setValue(0)
        btn_pack.setText("Скасувати")

        worker = _PackWorker(in_path, out_path, codec, csize)
        worker_holder[0] = worker

        def on_prog(cur: int, tot: int, name: str):
            pct = int((cur / max(tot, 1)) * 1000)
            progress_bar.setValue(min(1000, pct))
            btn_pack.setToolTip(name)

        def on_ok(rep: GmpkPackReport):
            progress_bar.setValue(1000)
            btn_pack.setText("Стиснути в .gmpk")
            log_box.appendPlainText(
                f"\nГОТОВО за {rep.elapsed_sec:.2f} с!\n"
                f"  Файл:        {rep.output_path}\n"
                f"  Файлів:      {rep.files_packed} запаковано ({rep.files_skipped} пропущено)\n"
                f"  Чанків:      {rep.unique_chunks} унікальних (дедупліковано {rep.dedup_chunks_saved})\n"
                f"  До:          {format_bytes(rep.raw_bytes)}\n"
                f"  Після:       {format_bytes(rep.packed_bytes)} (економія {rep.saved_percent:.1f}%)\n"
                f"  Кодеки:      LZMA2={rep.codec_counts.get(CODEC_LZMA2, 0)}, "
                f"Deflate={rep.codec_counts.get(CODEC_DEFLATE, 0)}, "
                f"Store={rep.codec_counts.get(CODEC_STORE, 0)}"
            )

        def on_err(msg: str):
            btn_pack.setText("Стиснути в .gmpk")
            log_box.appendPlainText(f"\n[Помилка] {msg}")

        worker.progress.connect(on_prog)
        worker.finished_ok.connect(on_ok)
        worker.failed.connect(on_err)
        worker.start()

    def run_inspect():
        target = out_edit.text().strip()
        if not target or not Path(target).is_file():
            overlay._browse_file_into(out_edit, "Обрати .gmpk архів", "GMVM Stream Pack (*.gmpk);;Усі (*)")
            target = out_edit.text().strip()
        if not target or not Path(target).is_file():
            return
        try:
            with GmpkStreamReader(Path(target)) as rd:
                count, total_raw = rd.verify_all()
                packed_sz = Path(target).stat().st_size
                saved = (1.0 - packed_sz / max(total_raw, 1)) * 100.0
                lines = [
                    f"GMPK OK: {target}",
                    f"  Файлів: {count}, унікальних чанків: {len(rd.chunk_offsets)}, чанк: {rd.chunk_size // 1024} КіБ",
                    f"  Розмір: {format_bytes(total_raw)} -> {format_bytes(packed_sz)} (-{saved:.1f}%)",
                    "  Перші файли:",
                ]
                for ent in rd.entries[:15]:
                    lines.append(f"    {ent.path} ({format_bytes(ent.uncompressed_size)}, {ent.chunk_count} чанків)")
                if len(rd.entries) > 15:
                    lines.append(f"    … та ще {len(rd.entries) - 15} файлів")
                log_box.setPlainText("\n".join(lines))
        except Exception as exc:
            log_box.setPlainText(f"[Помилка перевірки GMPK] {exc}")

    btn_pack.clicked.connect(start_pack)
    btn_inspect.clicked.connect(run_inspect)
    return scroll


def _cli_main() -> int:
    parser = argparse.ArgumentParser(
        description="gmvm-rs Streamable Ultra-Compressed Archive Packer (.gmpk)"
    )
    sub = parser.add_subparsers(dest="cmd", required=True)

    p_pack = sub.add_parser("pack", help="Pack a game directory into a deduplicated seekable .gmpk archive")
    p_pack.add_argument("input_dir", type=Path, help="Game directory (e.g. DELTARUNE/)")
    p_pack.add_argument("-o", "--output", type=Path, default=None, help="Output .gmpk file path")
    p_pack.add_argument(
        "--codec",
        choices=("auto", "lzma", "deflate", "store"),
        default="auto",
        help="Compression codec (default: auto)",
    )
    p_pack.add_argument(
        "--chunk-kb",
        type=int,
        choices=(16, 32, 64, 128, 256),
        default=64,
        help="Seekable chunk size in KiB (default: 64)",
    )

    p_insp = sub.add_parser("inspect", help="Inspect entries inside a .gmpk archive")
    p_insp.add_argument("archive", type=Path)

    p_ver = sub.add_parser("verify", help="Stream-decompress and verify CRC-32 of every file")
    p_ver.add_argument("archive", type=Path)

    args = parser.parse_args()
    if args.cmd == "pack":
        out = args.output or args.input_dir.with_suffix(".gmpk")
        rep = pack_gmpk_archive(
            args.input_dir,
            out,
            codec_mode=args.codec,
            chunk_size=args.chunk_kb * 1024,
        )
        print(
            f"[GMPK] Packed {rep.files_packed} files ({rep.files_skipped} skipped, "
            f"{rep.unique_chunks} unique chunks, {rep.dedup_chunks_saved} deduped) "
            f"in {rep.elapsed_sec:.2f}s\n"
            f"       {format_bytes(rep.raw_bytes)} -> {format_bytes(rep.packed_bytes)} "
            f"(saved {rep.saved_percent:.1f}%)\n"
            f"       Output: {rep.output_path}"
        )
        return 0
    if args.cmd == "inspect":
        with GmpkStreamReader(args.archive) as rd:
            print(
                f"[GMPK] {args.archive} — {len(rd.entries)} files, "
                f"{len(rd.chunk_offsets)} unique chunks, chunk={rd.chunk_size // 1024} KiB"
            )
            for ent in rd.entries:
                print(f"  {ent.path:45s}  {format_bytes(ent.uncompressed_size):>12s}  ({ent.chunk_count} chunks)")
        return 0
    if args.cmd == "verify":
        with GmpkStreamReader(args.archive) as rd:
            n, total = rd.verify_all()
            print(f"[GMPK] VERIFIED OK: {n} files, {format_bytes(total)} uncompressed, all CRC-32 match!")
        return 0
    return 1


if __name__ == "__main__":
    sys.exit(_cli_main())
