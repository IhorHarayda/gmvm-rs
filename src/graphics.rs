#[cfg(target_os = "none")]
#[allow(unused_imports)]
use crate::{float_ext::FloatMath as _, std};
#[cfg(target_os = "none")]
#[allow(unused_imports)]
use alloc::{borrow::ToOwned, boxed::Box, format, string::{String, ToString}, vec, vec::Vec};
use crate::archive::Archive;
use crate::program::GameInfo;
use crate::raster::{
    Projection, RasterState, blend_dest_alpha_swar, blend_over_2x2, blend_over_swar,
    blend_over_u32, div255, rgba_to_lanes,
};
use crate::render_state::{PrimitiveVertex, TextureRef};
use crate::shaders::{LUT512_TABLES, PreparedShader, ShadeInput};
use crate::value::FxHashMap;
use crate::{Error, Result};
use std::cell::RefCell;
use crate::std::sync::{Arc, Mutex, OnceLock};
use crate::std::io::{Read, Write};

const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
const LUT512_CACHE_LEN: usize = 8192;

struct Lut512Cache {
    sig: (usize, usize, u32, u64),
    keys: Box<[u32; LUT512_CACHE_LEN]>,
    vals: Box<[u32; LUT512_CACHE_LEN]>,
}

impl Lut512Cache {
    fn new() -> Self {
        Self {
            sig: (0, 0, u32::MAX, 0),
            keys: vec![u32::MAX; LUT512_CACHE_LEN]
                .into_boxed_slice()
                .try_into()
                .unwrap(),
            vals: vec![0u32; LUT512_CACHE_LEN]
                .into_boxed_slice()
                .try_into()
                .unwrap(),
        }
    }

    #[inline]
    fn prepare(&mut self, lut_rgba: &[u8], s256: u32) {
        let sig = (
            lut_rgba.as_ptr() as usize,
            lut_rgba.len(),
            s256,
            lut_fingerprint(lut_rgba),
        );
        if self.sig != sig {
            self.keys.fill(u32::MAX);
            self.sig = sig;
        }
    }
}

#[inline]
fn lut_fingerprint(lut_rgba: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let len = lut_rgba.len();
    if len >= 8 {
        let step = (len / 32).max(8) & !7;
        let mut off = 0usize;
        while off + 8 <= len {
            let w = u64::from_le_bytes(lut_rgba[off..off + 8].try_into().unwrap());
            h = (h ^ w).wrapping_mul(0x1000_0000_01b3);
            off += step;
        }
        let tail = u64::from_le_bytes(lut_rgba[len - 8..len].try_into().unwrap());
        h = (h ^ tail).wrapping_mul(0x1000_0000_01b3);
    }
    h
}

#[cfg(not(target_os = "none"))]
thread_local! {
    static LUT512_CACHE: RefCell<Lut512Cache> = RefCell::new(Lut512Cache::new());
}

#[cfg(target_os = "none")]
static LUT512_CACHE_STATIC: OnceLock<Mutex<Lut512Cache>> = OnceLock::new();

#[cfg(target_os = "none")]
struct StaticLut512Handle;
#[cfg(target_os = "none")]
impl StaticLut512Handle {
    fn with<R>(&self, f: impl FnOnce(&RefCell<Lut512Cache>) -> R) -> R {
        let mtx = LUT512_CACHE_STATIC.get_or_init(|| Mutex::new(Lut512Cache::new()));
        let mut guard = mtx.lock().unwrap();
        let cell = RefCell::new(core::mem::replace(&mut *guard, Lut512Cache::new()));
        let res = f(&cell);
        *guard = cell.into_inner();
        res
    }
}
#[cfg(target_os = "none")]
static LUT512_CACHE: StaticLut512Handle = StaticLut512Handle;

#[cfg(not(any(target_arch = "wasm32", target_os = "none")))]
mod parallel_pool {
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Condvar, Mutex, OnceLock};
    use std::thread;

    type JobFn = unsafe fn(*const (), usize, usize);

    struct Job {
        generation: usize,
        func: Option<JobFn>,
        ctx: *const (),
        total: usize,
        chunks: usize,
    }
    // SAFETY: `ctx` points to a `Sync` closure on the calling thread's stack, and
    // `parallel_for` never returns until every participating worker finishes.
    unsafe impl Send for Job {}

    struct Pool {
        workers: usize,
        dispatch_lock: Mutex<()>,
        state: Mutex<Job>,
        work_cv: Condvar,
        remaining: AtomicUsize,
        done_mu: Mutex<()>,
        done_cv: Condvar,
    }

    impl Pool {
        fn global() -> &'static Self {
            static POOL: OnceLock<&'static Pool> = OnceLock::new();
            POOL.get_or_init(|| {
                let threads = thread::available_parallelism()
                    .map(|n| n.get())
                    .unwrap_or(1)
                    .clamp(1, 6);
                let workers = threads.saturating_sub(1);
                let pool: &'static Pool = Box::leak(Box::new(Pool {
                    workers,
                    dispatch_lock: Mutex::new(()),
                    state: Mutex::new(Job {
                        generation: 0,
                        func: None,
                        ctx: std::ptr::null(),
                        total: 0,
                        chunks: 1,
                    }),
                    work_cv: Condvar::new(),
                    remaining: AtomicUsize::new(0),
                    done_mu: Mutex::new(()),
                    done_cv: Condvar::new(),
                }));
                for wid in 1..=workers {
                    let _ = thread::Builder::new()
                        .name(format!("gmvm-gfx-{wid}"))
                        .spawn(move || {
                            let mut seen_gen = 0usize;
                            loop {
                                let (func, ctx, total, chunks) = {
                                    let mut st = pool.state.lock().unwrap();
                                    while st.generation == seen_gen {
                                        st = pool.work_cv.wait(st).unwrap();
                                    }
                                    seen_gen = st.generation;
                                    (st.func, st.ctx, st.total, st.chunks)
                                };
                                if wid < chunks {
                                    let base = total / chunks;
                                    let rem = total % chunks;
                                    let start = wid * base + wid.min(rem);
                                    let end = start + base + usize::from(wid < rem);
                                    if let Some(f) = func {
                                        let _ = catch_unwind(AssertUnwindSafe(|| unsafe {
                                            f(ctx, start, end);
                                        }));
                                    }
                                    if pool.remaining.fetch_sub(1, Ordering::AcqRel) == 1 {
                                        let _g = pool.done_mu.lock().unwrap();
                                        pool.done_cv.notify_one();
                                    }
                                }
                            }
                        });
                }
                pool
            })
        }
    }

    pub(crate) fn parallel_for<F>(total: usize, min_chunk: usize, f: &F)
    where
        F: Fn(usize, usize) + Sync,
    {
        if total <= min_chunk || min_chunk == 0 {
            f(0, total);
            return;
        }
        let pool = Pool::global();
        if pool.workers == 0 {
            f(0, total);
            return;
        }
        let chunks = (total / min_chunk).clamp(1, pool.workers + 1);
        if chunks <= 1 {
            f(0, total);
            return;
        }

        unsafe fn trampoline<F: Fn(usize, usize) + Sync>(ctx: *const (), start: usize, end: usize) {
            let f = unsafe { &*(ctx as *const F) };
            f(start, end);
        }

        let _dispatch_guard = pool.dispatch_lock.lock().unwrap();
        pool.remaining.store(chunks - 1, Ordering::Release);
        {
            let mut st = pool.state.lock().unwrap();
            st.func = Some(trampoline::<F>);
            st.ctx = (f as *const F) as *const ();
            st.total = total;
            st.chunks = chunks;
            st.generation = st.generation.wrapping_add(1);
        }
        pool.work_cv.notify_all();

        let base = total / chunks;
        let rem = total % chunks;
        let end0 = base + usize::from(rem > 0);
        f(0, end0);

        for _ in 0..256 {
            if pool.remaining.load(Ordering::Acquire) == 0 {
                return;
            }
            std::hint::spin_loop();
        }
        let mut g = pool.done_mu.lock().unwrap();
        while pool.remaining.load(Ordering::Acquire) != 0 {
            g = pool.done_cv.wait(g).unwrap();
        }
    }
}

#[cfg(any(target_arch = "wasm32", target_os = "none"))]
mod parallel_pool {
    #[inline]
    pub(crate) fn parallel_for<F>(total: usize, _min_chunk: usize, f: &F)
    where
        F: Fn(usize, usize) + Sync,
    {
        f(0, total);
    }
}

struct SendMutPixels {
    ptr: *mut u8,
    len: usize,
}
// SAFETY: Used only when worker threads access strictly disjoint row ranges.
unsafe impl Sync for SendMutPixels {}

impl SendMutPixels {
    #[inline(always)]
    unsafe fn row_slice_mut(&self, offset: usize, len: usize) -> &mut [u8] {
        debug_assert!(offset + len <= self.len);
        unsafe { std::slice::from_raw_parts_mut(self.ptr.add(offset), len) }
    }
}

#[inline(always)]
fn lookup_lut_u32(
    key: u32,
    lut_rgba: &[u8],
    s256: u32,
    inv_s256: u32,
    full_strength: bool,
    cache_key: &mut [u32; LUT512_CACHE_LEN],
    cache_val: &mut [u32; LUT512_CACHE_LEN],
    prev_key: &mut u32,
    prev_val: &mut u32,
) -> u32 {
    if key == *prev_key {
        return *prev_val;
    }
    let slot = (key.wrapping_mul(0x9E37_79B1) >> 19) as usize;
    let out = if cache_key[slot] == key {
        cache_val[slot]
    } else {
        let r = key as u8;
        let g = (key >> 8) as u8;
        let b = (key >> 16) as u8;
        let l = LUT512_TABLES.sample_rgb(lut_rgba, r, g, b);
        let m = if full_strength {
            l
        } else {
            [
                ((u32::from(r) * inv_s256 + u32::from(l[0]) * s256 + 128) >> 8) as u8,
                ((u32::from(g) * inv_s256 + u32::from(l[1]) * s256 + 128) >> 8) as u8,
                ((u32::from(b) * inv_s256 + u32::from(l[2]) * s256 + 128) >> 8) as u8,
            ]
        };
        let packed = u32::from(m[0]) | (u32::from(m[1]) << 8) | (u32::from(m[2]) << 16);
        cache_key[slot] = key;
        cache_val[slot] = packed;
        packed
    };
    *prev_key = key;
    *prev_val = out;
    out
}

#[derive(Clone, Copy, Debug)]
pub struct Color(pub u32);

impl Color {
    pub const WHITE: Self = Self(0xff_ff_ff);
    pub const BLACK: Self = Self(0);

    #[inline(always)]
    pub(crate) fn rgba(self, alpha: f64) -> [u8; 4] {
        [
            self.0 as u8,
            (self.0 >> 8) as u8,
            (self.0 >> 16) as u8,
            (255.0 * alpha.clamp(0.0, 1.0)).round() as u8,
        ]
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Gradient {
    pub colors: [Color; 4],
    pub rect: [f64; 4],
}

impl Gradient {
    #[inline]
    fn rgba(self, point: [f64; 2], alpha: u8) -> [u8; 4] {
        let [x, y, w, h] = self.rect;
        let u = ((point[0] - x) / w.max(f64::EPSILON)).clamp(0.0, 1.0);
        let v = ((point[1] - y) / h.max(f64::EPSILON)).clamp(0.0, 1.0);
        let weights = [
            (1.0 - u) * (1.0 - v),
            u * (1.0 - v),
            u * v,
            (1.0 - u) * v,
        ];
        let mut result = weighted_color(&self.colors.map(|c| c.rgba(1.0)), weights);
        result[3] = alpha;
        result
    }
}

#[derive(Clone, Copy)]
pub(crate) struct CanvasProjectionState {
    projection: Projection,
    matrix_mvp: Option<[f64; 16]>,
    viewport_rect: [f64; 4],
    clip: [i32; 4],
}

pub struct Canvas {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    depth_buffer: Vec<f32>,
    projection: Projection,
    matrix_mvp: Option<[f64; 16]>,
    viewport_rect: [f64; 4],
    clip: [i32; 4],
    pub(crate) raster: RasterState,
}

impl Canvas {
    pub fn new(width: u32, height: u32) -> Result<Self> {
        let count = pixel_count(width, height)?;
        Ok(Self {
            width,
            height,
            pixels: vec![0; count * 4],
            depth_buffer: Vec::new(),
            projection: Projection::default(),
            matrix_mvp: None,
            viewport_rect: [0.0, 0.0, f64::from(width), f64::from(height)],
            clip: [0, 0, width as i32, height as i32],
            raster: RasterState::default(),
        })
    }

    #[inline(always)]
    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    #[inline(always)]
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    pub(crate) fn clear_depth(&mut self) {
        if !self.depth_buffer.is_empty() {
            self.depth_buffer.fill(1.0);
        }
    }

    #[inline]
    fn ensure_depth_buffer(&mut self) {
        let len = (self.width as usize) * (self.height as usize);
        if self.depth_buffer.len() != len {
            self.depth_buffer.resize(len, 1.0);
        }
    }

    pub(crate) fn set_matrices_3d(
        &mut self,
        world: [f64; 16],
        view: [f64; 16],
        proj: [f64; 16],
        viewport: [f64; 4],
    ) {
        let wv = mul_mat4_f64(view, world);
        self.matrix_mvp = Some(mul_mat4_f64(proj, wv));
        self.viewport_rect = viewport;
    }

    pub(crate) fn clear_matrices_3d(&mut self) {
        self.matrix_mvp = None;
    }

    #[inline(always)]
    pub(crate) fn has_matrices_3d(&self) -> bool {
        self.matrix_mvp.is_some()
    }

    #[inline(always)]
    pub(crate) fn projection_forward(&self) -> [f64; 6] {
        self.projection.forward_matrix()
    }

    #[inline(always)]
    pub(crate) fn clip_rect(&self) -> [i32; 4] {
        self.clip
    }

    #[inline]
    pub(crate) fn project_3d(&self, pos: [f64; 3]) -> Option<[f64; 3]> {
        if let Some(m) = self.matrix_mvp {
            let cx = m[0] * pos[0] + m[4] * pos[1] + m[8] * pos[2] + m[12];
            let cy = m[1] * pos[0] + m[5] * pos[1] + m[9] * pos[2] + m[13];
            let cz = m[2] * pos[0] + m[6] * pos[1] + m[10] * pos[2] + m[14];
            let cw = m[3] * pos[0] + m[7] * pos[1] + m[11] * pos[2] + m[15];
            if !cw.is_finite() || cw <= 1e-6 {
                return None;
            }
            let inv_w = 1.0 / cw;
            let ndc_x = cx * inv_w;
            let ndc_y = cy * inv_w;
            let ndc_z = cz * inv_w;
            let [vx, vy, vw, vh] = self.viewport_rect;
            let sx = vx + (ndc_x * 0.5 + 0.5) * vw;
            let sy = vy + (0.5 - ndc_y * 0.5) * vh;
            let sz = (ndc_z * 0.5 + 0.5).clamp(0.0, 1.0);
            Some([sx, sy, sz])
        } else {
            let p = self.projection.to_device([pos[0], pos[1]]);
            let sz = (pos[2] / 32000.0 + 0.5).clamp(0.0, 1.0);
            Some([p[0], p[1], sz])
        }
    }

    #[inline(always)]
    pub fn pixels_mut(&mut self) -> &mut [u8] {
        &mut self.pixels
    }

    #[inline]
    pub(crate) fn pixel(&self, x: i32, y: i32) -> [u8; 4] {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return [0; 4];
        }
        let at = (y as usize * self.width as usize + x as usize) * 4;
        self.pixels[at..at + 4].try_into().unwrap()
    }

    pub(crate) fn crop(
        &self,
        [x, y, width, height]: [i32; 4],
        remove_background: bool,
        smooth: bool,
    ) -> Result<Self> {
        let mut image = Self::new(width.max(0) as u32, height.max(0) as u32)?;
        let background = self.pixel(x, y.saturating_add(height - 1));
        for dy in 0..height {
            for dx in 0..width {
                let mut pixel = self.pixel(x.saturating_add(dx), y.saturating_add(dy));
                if remove_background && pixel[..3] == background[..3] {
                    pixel[3] = 0;
                }
                let at = (dy as usize * width as usize + dx as usize) * 4;
                image.pixels[at..at + 4].copy_from_slice(&pixel);
            }
        }
        if smooth && remove_background {
            let mut softened = image.pixels.clone();
            for y in 0..height {
                for x in 0..width {
                    if image.pixel(x, y)[3] == 0 {
                        continue;
                    }
                    let count = [(-1, 0), (1, 0), (0, -1), (0, 1)]
                        .into_iter()
                        .filter(|(dx, dy)| image.pixel(x + dx, y + dy)[3] != 0)
                        .count();
                    let at = (y as usize * width as usize + x as usize) * 4 + 3;
                    softened[at] = (usize::from(softened[at]) * (4 + count) / 8) as u8;
                }
            }
            image.pixels = softened;
        }
        Ok(image)
    }

    #[cfg(not(target_os = "none"))]
    pub fn write_png(&self, writer: impl Write) -> Result<()> {
        let mut encoder = png::Encoder::new(std::io::BufWriter::new(writer), self.width, self.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|err| Error::new(err.to_string()))?;
        writer
            .write_image_data(&self.pixels)
            .map_err(|err| Error::new(err.to_string()))
    }

    #[cfg(target_os = "none")]
    pub fn write_png(&self, mut writer: impl Write) -> Result<()> {
        fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
            out.extend_from_slice(&(data.len() as u32).to_be_bytes());
            out.extend_from_slice(kind);
            out.extend_from_slice(data);
            let mut crc = 0xFFFF_FFFFu32;
            for &b in kind.iter().chain(data.iter()) {
                crc ^= b as u32;
                for _ in 0..8 {
                    crc = (crc >> 1) ^ (0xEDB8_8320 & (0u32.wrapping_sub(crc & 1)));
                }
            }
            out.extend_from_slice(&(!crc).to_be_bytes());
        }
        let mut out = Vec::new();
        out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        let mut ihdr = [0u8; 13];
        ihdr[0..4].copy_from_slice(&self.width.to_be_bytes());
        ihdr[4..8].copy_from_slice(&self.height.to_be_bytes());
        ihdr[8] = 8;
        ihdr[9] = 6;
        chunk(&mut out, b"IHDR", &ihdr);
        let stride = self.width as usize * 4;
        let mut raw = Vec::with_capacity(self.height as usize * (stride + 1));
        for y in 0..self.height as usize {
            raw.push(0);
            raw.extend_from_slice(&self.pixels[y * stride..(y + 1) * stride]);
        }
        let mut zlib = Vec::with_capacity(raw.len() + 64);
        zlib.extend_from_slice(&[0x78, 0x01]);
        let mut pos = 0usize;
        while pos < raw.len() {
            let n = (raw.len() - pos).min(65535);
            zlib.push(if pos + n == raw.len() { 1 } else { 0 });
            zlib.extend_from_slice(&(n as u16).to_le_bytes());
            zlib.extend_from_slice(&(!(n as u16)).to_le_bytes());
            zlib.extend_from_slice(&raw[pos..pos + n]);
            pos += n;
        }
        let (mut s1, mut s2) = (1u32, 0u32);
        for &b in &raw {
            s1 = (s1 + b as u32) % 65521;
            s2 = (s2 + s1) % 65521;
        }
        zlib.extend_from_slice(&((s2 << 16) | s1).to_be_bytes());
        chunk(&mut out, b"IDAT", &zlib);
        chunk(&mut out, b"IEND", &[]);
        writer.write_all(&out)?;
        Ok(())
    }

    #[inline]
    pub(crate) fn clear(&mut self, color: Color, alpha: f64) {
        self.clear_depth();
        let t = crate::profile::start();
        let rgba = color.rgba(alpha);
        fill_rgba(&mut self.pixels, rgba);
        crate::profile::record(t, "gfx.clear", (self.pixels.len() / 4) as u64);
    }

    pub(crate) fn copy_from(&mut self, source: &Self) {
        if self.dimensions() == source.dimensions() {
            self.pixels.copy_from_slice(&source.pixels);
        } else {
            let w = self.width as usize;
            let sw = source.width as usize;
            let sh = source.height as usize;
            let sx_lut: Vec<usize> = (0..w)
                .map(|x| ((2 * x + 1) * sw / (2 * w)) * 4)
                .collect();
            for y in 0..self.height as usize {
                let srow = ((2 * y + 1) * sh / (2 * self.height as usize)) * sw * 4;
                let drow = y * w * 4;
                let dst_line = &mut self.pixels[drow..drow + w * 4];
                for (dst_px, &sx_off) in dst_line.chunks_exact_mut(4).zip(&sx_lut) {
                    dst_px.copy_from_slice(&source.pixels[srow + sx_off..srow + sx_off + 4]);
                }
            }
        }
    }

    pub(crate) fn blit_fit(&mut self, source: &Self) {
        if self.dimensions() == source.dimensions() {
            self.pixels.copy_from_slice(&source.pixels);
            return;
        }
        let dw = self.width as usize;
        let dh = self.height as usize;
        let sw = source.width as usize;
        let sh = source.height as usize;
        if dw == 0 || dh == 0 || sw == 0 || sh == 0 {
            return;
        }
        let scale = (dw as f64 / sw as f64).min(dh as f64 / sh as f64);
        let fit_w = ((sw as f64 * scale).round() as usize).clamp(1, dw);
        let fit_h = ((sh as f64 * scale).round() as usize).clamp(1, dh);
        let ox = (dw - fit_w) / 2;
        let oy = (dh - fit_h) / 2;
        if fit_w == sw && fit_h == sh {
            for y in 0..fit_h {
                let srow = y * sw * 4;
                let drow = ((oy + y) * dw + ox) * 4;
                self.pixels[drow..drow + fit_w * 4]
                    .copy_from_slice(&source.pixels[srow..srow + fit_w * 4]);
            }
            return;
        }
        let sx_lut: Vec<usize> = (0..fit_w)
            .map(|x| ((2 * x + 1) * sw / (2 * fit_w)).min(sw - 1) * 4)
            .collect();
        for y in 0..fit_h {
            let sy = ((2 * y + 1) * sh / (2 * fit_h)).min(sh - 1);
            let srow = sy * sw * 4;
            let drow = ((oy + y) * dw + ox) * 4;
            let dst_line = &mut self.pixels[drow..drow + fit_w * 4];
            let src_line = &source.pixels[srow..srow + sw * 4];
            for (dst_px, &sx_off) in dst_line.chunks_exact_mut(4).zip(&sx_lut) {
                dst_px.copy_from_slice(&src_line[sx_off..sx_off + 4]);
            }
        }
    }

    pub(crate) fn save_projection_state(&self) -> CanvasProjectionState {
        CanvasProjectionState {
            projection: self.projection,
            matrix_mvp: self.matrix_mvp,
            viewport_rect: self.viewport_rect,
            clip: self.clip,
        }
    }

    pub(crate) fn restore_projection_state(&mut self, state: CanvasProjectionState) {
        self.projection = state.projection;
        self.matrix_mvp = state.matrix_mvp;
        self.viewport_rect = state.viewport_rect;
        self.clip = state.clip;
    }

    pub(crate) fn reset_projection(&mut self) {
        self.projection = Projection::default();
        self.matrix_mvp = None;
        self.viewport_rect = [0.0, 0.0, f64::from(self.width), f64::from(self.height)];
        self.clip = [0, 0, self.width as i32, self.height as i32];
    }

    pub(crate) fn set_projection(&mut self, projection: Projection, [x, y, w, h]: [f64; 4]) {
        self.projection = projection;
        let limit = [f64::from(self.width), f64::from(self.height)];
        let edges = [x, y, x + w, y + h];
        self.clip = std::array::from_fn(|i| edges[i].round().clamp(0.0, limit[i % 2]) as i32);
    }

    pub(crate) fn clear_view(&mut self, color: Color) {
        let [left, top, right, bottom] = self.clip.map(|v| v as usize);
        let rgba = color.rgba(1.0);
        if left == 0 && top == 0 && right == self.width as usize && bottom == self.height as usize {
            fill_rgba(&mut self.pixels, rgba);
            return;
        }
        let stride = self.width as usize;
        for y in top..bottom {
            let row = y * stride;
            fill_rgba(&mut self.pixels[(row + left) * 4..(row + right) * 4], rgba);
        }
    }

    pub(crate) fn fill_clip(&mut self, color: Color, alpha: f64) {
        if alpha <= 0.0 {
            return;
        }
        let [left, top, right, bottom] = self.clip;
        if left >= right || top >= bottom {
            return;
        }
        let default_overwrite = self.raster.color_mask == [true; 4]
            && !self.raster.alpha_test
            && self.raster.fog.is_none()
            && (!self.raster.blend
                || (self.raster.factors == [5, 6, 5, 6] && self.raster.equations == [1, 1]));
        if alpha >= 1.0 && default_overwrite {
            self.clear_view(color);
            return;
        }
        let rgba = color.rgba(alpha);
        let stride = self.width as usize;
        for y in top as usize..bottom as usize {
            let row = y * stride;
            for x in left as usize..right as usize {
                let off = (row + x) * 4;
                self.raster.write(&mut self.pixels[off..off + 4], rgba);
            }
        }
    }

    #[inline]
    pub(crate) fn make_opaque(&mut self) {
        const MASK: u64 = 0xFF00_0000_FF00_0000;
        let mut chunks32 = self.pixels.chunks_exact_mut(32);
        for c in &mut chunks32 {
            let v0 = u64::from_le_bytes(c[0..8].try_into().unwrap()) | MASK;
            let v1 = u64::from_le_bytes(c[8..16].try_into().unwrap()) | MASK;
            let v2 = u64::from_le_bytes(c[16..24].try_into().unwrap()) | MASK;
            let v3 = u64::from_le_bytes(c[24..32].try_into().unwrap()) | MASK;
            c[0..8].copy_from_slice(&v0.to_le_bytes());
            c[8..16].copy_from_slice(&v1.to_le_bytes());
            c[16..24].copy_from_slice(&v2.to_le_bytes());
            c[24..32].copy_from_slice(&v3.to_le_bytes());
        }
        for px in chunks32.into_remainder().chunks_exact_mut(4) {
            px[3] = 255;
        }
    }

    pub(crate) fn visible_rect(&self) -> [f64; 4] {
        let [l, t, r, b] = self.clip.map(f64::from);
        let points = [[l, t], [r, t], [l, b], [r, b]].map(|p| self.projection.to_world(p));
        let ([left, top], [right, bottom]) = bounds(points);
        [left, top, right - left, bottom - top]
    }

    fn device_rect(&self, [x, y, w, h]: [f64; 4]) -> [std::ops::Range<i32>; 2] {
        let points =
            [[x, y], [x + w, y], [x, y + h], [x + w, y + h]].map(|p| self.projection.to_device(p));
        self.device_bounds(points)
    }

    fn device_bounds(&self, points: [[f64; 2]; 4]) -> [std::ops::Range<i32>; 2] {
        let (lo, hi) = bounds(points);
        std::array::from_fn(|axis| {
            let start = (lo[axis].floor() as i32).max(self.clip[axis]);
            let end = (hi[axis].ceil() as i32).min(self.clip[axis + 2]);
            start..end
        })
    }

    #[inline(always)]
    pub(crate) fn plot(&mut self, x: i32, y: i32, rgba: [u8; 4]) {
        let [left, top, right, bottom] = self.clip;
        if x < left || y < top || x >= right || y >= bottom {
            return;
        }
        let offset = (y as usize * self.width as usize + x as usize) * 4;
        self.raster
            .write(&mut self.pixels[offset..offset + 4], rgba);
    }

    pub(crate) fn line(&mut self, from: [f64; 2], to: [f64; 2], color: Color, alpha: f64) {
        self.line_color(from, to, [color.rgba(alpha); 2]);
    }

    pub(crate) fn line_color(&mut self, from: [f64; 2], to: [f64; 2], colors: [[u8; 4]; 2]) {
        let from = self.projection.to_device(from);
        let to = self.projection.to_device(to);
        let delta = [to[0] - from[0], to[1] - from[1]];
        let mut near: f64 = 0.0;
        let mut far: f64 = 1.0;
        for axis in 0..2 {
            let min = f64::from(self.clip[axis]);
            let max = f64::from(self.clip[axis + 2] - 1);
            if delta[axis] == 0.0 {
                if !(min..=max).contains(&from[axis]) {
                    return;
                }
            } else {
                let a = (min - from[axis]) / delta[axis];
                let b = (max - from[axis]) / delta[axis];
                near = near.max(a.min(b));
                far = far.min(a.max(b));
            }
        }
        if far < near || !delta.iter().all(|n| n.is_finite()) {
            return;
        }
        let length = ((far - near) * delta[0].abs().max(delta[1].abs())).ceil() as i32;
        let uniform = colors[0] == colors[1];
        for n in 0..=length {
            let t = near + (far - near) * f64::from(n) / f64::from(length.max(1));
            let c = if uniform {
                colors[0]
            } else {
                weighted_color(&colors, [1.0 - t, t])
            };
            self.plot(
                (from[0] + t * delta[0]).round() as i32,
                (from[1] + t * delta[1]).round() as i32,
                c,
            );
        }
    }

    pub(crate) fn polygon<const N: usize>(
        &mut self,
        vertices: [[f64; 2]; N],
        colors: [[u8; 4]; N],
        outline: bool,
    ) {
        if outline {
            for i in 0..N {
                let next = (i + 1) % N;
                self.line_color(vertices[i], vertices[next], [colors[i], colors[next]]);
            }
        } else {
            for i in 1..N - 1 {
                self.triangle(
                    [vertices[0], vertices[i], vertices[i + 1]],
                    [colors[0], colors[i], colors[i + 1]],
                );
            }
        }
    }

    fn triangle(&mut self, vertices: [[f64; 2]; 3], mut colors: [[u8; 4]; 3]) {
        let mut points = vertices.map(|point| self.projection.to_device(point));
        let area = edge(points[0], points[1], points[2]);
        if !area.is_finite() || area == 0.0 {
            return;
        }
        if area < 0.0 {
            points.swap(1, 2);
            colors.swap(1, 2);
        }
        let inv_area = 1.0 / area.abs();
        let [xs, ys] = self.device_bounds([points[0], points[1], points[2], points[2]]);
        if xs.start >= xs.end || ys.start >= ys.end {
            return;
        }
        let sides = [
            (points[1], points[2]),
            (points[2], points[0]),
            (points[0], points[1]),
        ];
        let includes_edge = sides.map(|(a, b)| b[1] < a[1] || (a[1] == b[1] && b[0] > a[0]));
        let uniform = colors[0] == colors[1] && colors[1] == colors[2];
        // edge(a, b, [x, y]) = (bx - ax) * (y - ay) - (by - ay) * (x - ax)
        // d/dx = -(by - ay), d/dy = (bx - ax)
        let dw_dx = sides.map(|(a, b)| -(b[1] - a[1]));
        let dw_dy = sides.map(|(a, b)| b[0] - a[0]);
        let start_pt = [f64::from(xs.start) + 0.5, f64::from(ys.start) + 0.5];
        let mut row_w = sides.map(|(a, b)| edge(a, b, start_pt));
        let stride = self.width as usize;
        let raster = self.raster;
        let normal_blend = raster.blend && raster.is_normal_blend();
        let add_blend = raster.blend && raster.is_add_blend();
        if uniform && (normal_blend || add_blend) && colors[0][3] == 0 {
            return;
        }
        let fast_uniform = uniform
            && !raster.alpha_test
            && raster.fog.is_none()
            && raster.color_mask == [true; 4]
            && (normal_blend || add_blend || !raster.blend);
        let c0 = colors[0];
        let c0_a64 = u64::from(c0[3]);
        let c0_sp = rgba_to_lanes(c0) * c0_a64;
        let c0_inv = 255 - c0_a64;
        let c0_add = [
            div255(u32::from(c0[0]) * u32::from(c0[3])),
            div255(u32::from(c0[1]) * u32::from(c0[3])),
            div255(u32::from(c0[2]) * u32::from(c0[3])),
            div255(u32::from(c0[3]) * u32::from(c0[3])),
        ];
        let count = (xs.end - xs.start) as usize;
        let x_start = xs.start as usize;
        for y in ys {
            if let Some((lo, hi)) = clip_triangle_span(row_w, dw_dx, includes_edge, count) {
                let f_lo = lo as f64;
                let mut w = [
                    row_w[0] + f_lo * dw_dx[0],
                    row_w[1] + f_lo * dw_dx[1],
                    row_w[2] + f_lo * dw_dx[2],
                ];
                let row_start = (y as usize * stride + x_start + lo) * 4;
                let dst_slice = &mut self.pixels[row_start..row_start + (hi - lo) * 4];
                if fast_uniform {
                    if !raster.blend || (normal_blend && c0[3] == 255) {
                        for d in dst_slice.chunks_exact_mut(4) {
                            if (w[0] > 0.0 || (includes_edge[0] && w[0] == 0.0))
                                && (w[1] > 0.0 || (includes_edge[1] && w[1] == 0.0))
                                && (w[2] > 0.0 || (includes_edge[2] && w[2] == 0.0))
                            {
                                d.copy_from_slice(&c0);
                            }
                            w[0] += dw_dx[0];
                            w[1] += dw_dx[1];
                            w[2] += dw_dx[2];
                        }
                    } else if normal_blend {
                        for d in dst_slice.chunks_exact_mut(4) {
                            if (w[0] > 0.0 || (includes_edge[0] && w[0] == 0.0))
                                && (w[1] > 0.0 || (includes_edge[1] && w[1] == 0.0))
                                && (w[2] > 0.0 || (includes_edge[2] && w[2] == 0.0))
                            {
                                blend_over_swar(d, c0_sp, c0_inv);
                            }
                            w[0] += dw_dx[0];
                            w[1] += dw_dx[1];
                            w[2] += dw_dx[2];
                        }
                    } else {
                        for d in dst_slice.chunks_exact_mut(4) {
                            if (w[0] > 0.0 || (includes_edge[0] && w[0] == 0.0))
                                && (w[1] > 0.0 || (includes_edge[1] && w[1] == 0.0))
                                && (w[2] > 0.0 || (includes_edge[2] && w[2] == 0.0))
                            {
                                d[0] = d[0].saturating_add(c0_add[0]);
                                d[1] = d[1].saturating_add(c0_add[1]);
                                d[2] = d[2].saturating_add(c0_add[2]);
                                d[3] = d[3].saturating_add(c0_add[3]);
                            }
                            w[0] += dw_dx[0];
                            w[1] += dw_dx[1];
                            w[2] += dw_dx[2];
                        }
                    }
                } else if !uniform
                    && !raster.alpha_test
                    && raster.fog.is_none()
                    && raster.color_mask == [true; 4]
                    && (normal_blend || add_blend || !raster.blend)
                {
                    let mut cf = [0.0f32; 4];
                    let mut dcf = [0.0f32; 4];
                    for ch in 0..4 {
                        let v0 = f64::from(colors[0][ch]);
                        let v1 = f64::from(colors[1][ch]);
                        let v2 = f64::from(colors[2][ch]);
                        cf[ch] = ((w[0] * v0 + w[1] * v1 + w[2] * v2) * inv_area) as f32;
                        dcf[ch] = ((dw_dx[0] * v0 + dw_dx[1] * v1 + dw_dx[2] * v2) * inv_area) as f32;
                    }
                    if !raster.blend {
                        for d in dst_slice.chunks_exact_mut(4) {
                            if (w[0] > 0.0 || (includes_edge[0] && w[0] == 0.0))
                                && (w[1] > 0.0 || (includes_edge[1] && w[1] == 0.0))
                                && (w[2] > 0.0 || (includes_edge[2] && w[2] == 0.0))
                            {
                                d[0] = cf[0].clamp(0.0, 255.0).round() as u8;
                                d[1] = cf[1].clamp(0.0, 255.0).round() as u8;
                                d[2] = cf[2].clamp(0.0, 255.0).round() as u8;
                                d[3] = cf[3].clamp(0.0, 255.0).round() as u8;
                            }
                            w[0] += dw_dx[0]; w[1] += dw_dx[1]; w[2] += dw_dx[2];
                            cf[0] += dcf[0]; cf[1] += dcf[1]; cf[2] += dcf[2]; cf[3] += dcf[3];
                        }
                    } else if add_blend {
                        for d in dst_slice.chunks_exact_mut(4) {
                            if (w[0] > 0.0 || (includes_edge[0] && w[0] == 0.0))
                                && (w[1] > 0.0 || (includes_edge[1] && w[1] == 0.0))
                                && (w[2] > 0.0 || (includes_edge[2] && w[2] == 0.0))
                            {
                                let a = cf[3].clamp(0.0, 255.0).round() as u32;
                                if a != 0 {
                                    let r = cf[0].clamp(0.0, 255.0).round() as u32;
                                    let g = cf[1].clamp(0.0, 255.0).round() as u32;
                                    let b = cf[2].clamp(0.0, 255.0).round() as u32;
                                    d[0] = d[0].saturating_add(div255(r * a));
                                    d[1] = d[1].saturating_add(div255(g * a));
                                    d[2] = d[2].saturating_add(div255(b * a));
                                    d[3] = d[3].saturating_add(div255(a * a));
                                }
                            }
                            w[0] += dw_dx[0]; w[1] += dw_dx[1]; w[2] += dw_dx[2];
                            cf[0] += dcf[0]; cf[1] += dcf[1]; cf[2] += dcf[2]; cf[3] += dcf[3];
                        }
                    } else {
                        for d in dst_slice.chunks_exact_mut(4) {
                            if (w[0] > 0.0 || (includes_edge[0] && w[0] == 0.0))
                                && (w[1] > 0.0 || (includes_edge[1] && w[1] == 0.0))
                                && (w[2] > 0.0 || (includes_edge[2] && w[2] == 0.0))
                            {
                                let a = cf[3].clamp(0.0, 255.0).round() as u8;
                                if a != 0 {
                                    let c = [
                                        cf[0].clamp(0.0, 255.0).round() as u8,
                                        cf[1].clamp(0.0, 255.0).round() as u8,
                                        cf[2].clamp(0.0, 255.0).round() as u8,
                                        a,
                                    ];
                                    if a == 255 {
                                        d.copy_from_slice(&c);
                                    } else {
                                        let a64 = u64::from(a);
                                        blend_over_swar(d, rgba_to_lanes(c) * a64, 255 - a64);
                                    }
                                }
                            }
                            w[0] += dw_dx[0]; w[1] += dw_dx[1]; w[2] += dw_dx[2];
                            cf[0] += dcf[0]; cf[1] += dcf[1]; cf[2] += dcf[2]; cf[3] += dcf[3];
                        }
                    }
                } else {
                    for d in dst_slice.chunks_exact_mut(4) {
                        if (w[0] > 0.0 || (includes_edge[0] && w[0] == 0.0))
                            && (w[1] > 0.0 || (includes_edge[1] && w[1] == 0.0))
                            && (w[2] > 0.0 || (includes_edge[2] && w[2] == 0.0))
                        {
                            let c = if uniform {
                                c0
                            } else {
                                weighted_color(
                                    &colors,
                                    [w[0] * inv_area, w[1] * inv_area, w[2] * inv_area],
                                )
                            };
                            raster.write(d, c);
                        }
                        w[0] += dw_dx[0];
                        w[1] += dw_dx[1];
                        w[2] += dw_dx[2];
                    }
                }
            }
            row_w[0] += dw_dy[0];
            row_w[1] += dw_dy[1];
            row_w[2] += dw_dy[2];
        }
    }

    pub(crate) fn rectangle(
        &mut self,
        a: [f64; 2],
        b: [f64; 2],
        outline: bool,
        color: Color,
        alpha: f64,
    ) {
        if outline {
            let c = [a[0], b[1]];
            let d = [b[0], a[1]];
            for (from, to) in [(a, c), (c, b), (b, d), (d, a)] {
                self.line(from, to, color, alpha);
            }
            return;
        }
        let rgba = color.rgba(alpha);
        if self.raster.alpha_test && rgba[3] <= self.raster.alpha_ref {
            return;
        }
        let ([l, t], [r, bot]) = bounds([a, b, a, b]);
        let [xs, ys] = self.device_rect([l, t, r - l, bot - t]);
        if xs.start >= xs.end || ys.start >= ys.end {
            return;
        }
        let normal_blend = self.raster.blend && self.raster.is_normal_blend();
        let add_blend = self.raster.blend && self.raster.is_add_blend();
        let dest_alpha_blend = self.raster.blend && self.raster.is_dest_alpha_blend();
        if (normal_blend || add_blend) && rgba[3] == 0 {
            return;
        }
        let full_mask = self.raster.color_mask == [true; 4];
        let alpha_only_mask = self.raster.color_mask == [false, false, false, true];
        if self.raster.fog.is_none()
            && ((full_mask
                && (!self.raster.blend || normal_blend || add_blend || dest_alpha_blend))
                || (alpha_only_mask && !self.raster.blend))
        {
            if let Some([inv_a, inv_d, inv_tx, inv_ty]) = self.projection.axis_aligned_inverse() {
                let x_start = xs.clone().find(|&x| {
                    let u = inv_a * (f64::from(x) + 0.5) + inv_tx;
                    (l..r).contains(&u)
                });
                let x_end = xs.clone().rev().find(|&x| {
                    let u = inv_a * (f64::from(x) + 0.5) + inv_tx;
                    (l..r).contains(&u)
                });
                if let (Some(x0), Some(x1)) = (x_start, x_end) {
                    let stride = self.width as usize;
                    let count = (x1 - x0 + 1) as usize;
                    let opaque = !self.raster.blend || (normal_blend && rgba[3] == 255);
                    let a_u8 = rgba[3];
                    let a_val = u32::from(a_u8);
                    let a64 = u64::from(a_u8);
                    let inv64 = 255 - a64;
                    let s_lanes = rgba_to_lanes(rgba);
                    let s_premul = s_lanes * a64;
                    let add_r = div255(u32::from(rgba[0]) * a_val);
                    let add_g = div255(u32::from(rgba[1]) * a_val);
                    let add_b = div255(u32::from(rgba[2]) * a_val);
                    let add_a = div255(a_val * a_val);
                    const ALPHA_MASK: u64 = 0xFF00_0000_FF00_0000;
                    let px32 = u32::from_ne_bytes(rgba) as u64;
                    let px16 = {
                        let p64 = (px32 | (px32 << 32)).to_ne_bytes();
                        let mut out = [0u8; 16];
                        out[0..8].copy_from_slice(&p64);
                        out[8..16].copy_from_slice(&p64);
                        out
                    };
                    for y in ys {
                        let v = inv_d * (f64::from(y) + 0.5) + inv_ty;
                        if !(t..bot).contains(&v) {
                            continue;
                        }
                        let row = (y as usize * stride + x0 as usize) * 4;
                        let slice = &mut self.pixels[row..row + count * 4];
                        if alpha_only_mask {
                            for px in slice.chunks_exact_mut(4) {
                                px[3] = a_u8;
                            }
                        } else if opaque {
                            fill_rgba(slice, rgba);
                        } else if dest_alpha_blend {
                            let mut chunks = slice.chunks_exact_mut(16);
                            for d16 in &mut chunks {
                                let lo = u64::from_ne_bytes(d16[0..8].try_into().unwrap());
                                let hi = u64::from_ne_bytes(d16[8..16].try_into().unwrap());
                                if ((lo | hi) & ALPHA_MASK) == 0 {
                                    continue;
                                }
                                if ((lo & hi) & ALPHA_MASK) == ALPHA_MASK {
                                    d16.copy_from_slice(&px16);
                                    continue;
                                }
                                for i in 0..4 {
                                    blend_dest_alpha_swar(
                                        &mut d16[i * 4..i * 4 + 4],
                                        s_lanes,
                                        rgba,
                                    );
                                }
                            }
                            for px in chunks.into_remainder().chunks_exact_mut(4) {
                                blend_dest_alpha_swar(px, s_lanes, rgba);
                            }
                        } else if add_blend {
                            for px in slice.chunks_exact_mut(4) {
                                px[0] = px[0].saturating_add(add_r);
                                px[1] = px[1].saturating_add(add_g);
                                px[2] = px[2].saturating_add(add_b);
                                px[3] = px[3].saturating_add(add_a);
                            }
                        } else {
                            for px in slice.chunks_exact_mut(4) {
                                blend_over_swar(px, s_premul, inv64);
                            }
                        }
                    }
                    return;
                }
            }
        }
        for y in ys {
            for x in xs.clone() {
                let [u, v] = self
                    .projection
                    .to_world([f64::from(x) + 0.5, f64::from(y) + 0.5]);
                if (l..r).contains(&u) && (t..bot).contains(&v) {
                    self.plot(x, y, rgba);
                }
            }
        }
    }

    pub(crate) fn rectangle_color(
        &mut self,
        a: [f64; 2],
        b: [f64; 2],
        colors: [[u8; 4]; 4],
        outline: bool,
    ) {
        let ([l, t], [r, bot]) = bounds([a, b, a, b]);
        if !outline && self.raster.fog.is_none() && self.raster.color_mask == [true; 4] {
            let normal_blend = self.raster.blend && self.raster.is_normal_blend();
            let add_blend = self.raster.blend && self.raster.is_add_blend();
            let dest_alpha_blend = self.raster.blend && self.raster.is_dest_alpha_blend();
            let subtract_blend = self.raster.blend && self.raster.is_subtract_blend();
            let vertical_grad = colors[0] == colors[1] && colors[3] == colors[2];
            let horizontal_grad = !vertical_grad && colors[0] == colors[3] && colors[1] == colors[2];
            if (vertical_grad || horizontal_grad)
                && (!self.raster.blend || normal_blend || add_blend || dest_alpha_blend || subtract_blend)
                && self.projection.axis_aligned_inverse().is_some()
            {
                let p0 = self.projection.to_device([l, t]);
                let p1 = self.projection.to_device([r, bot]);
                if p0[0].is_finite()
                    && p0[1].is_finite()
                    && p1[0].is_finite()
                    && p1[1].is_finite()
                    && p1[0] > p0[0]
                    && p1[1] > p0[1]
                {
                    let [xs, ys] = self.device_bounds([p0, [p1[0], p0[1]], p1, [p0[0], p1[1]]]);
                    let x0 = xs.clone().find(|&x| {
                        let fx = f64::from(x) + 0.5;
                        fx >= p0[0] && fx < p1[0]
                    });
                    let x1 = xs.clone().rev().find(|&x| {
                        let fx = f64::from(x) + 0.5;
                        fx >= p0[0] && fx < p1[0]
                    });
                    if let (Some(x0), Some(x1)) = (x0, x1) {
                        let stride = self.width as usize;
                        let count = (x1 - x0 + 1) as usize;
                        let alpha_test = self.raster.alpha_test;
                        let alpha_ref = self.raster.alpha_ref;
                        const ALPHA_MASK: u64 = 0xFF00_0000_FF00_0000;
                        if vertical_grad {
                            let uniform = colors[0] == colors[3];
                            let inv_h = 1.0 / (p1[1] - p0[1]);
                            for y in ys {
                                let fy = f64::from(y) + 0.5;
                                if fy < p0[1] || fy >= p1[1] {
                                    continue;
                                }
                                let rgba = if uniform {
                                    colors[0]
                                } else {
                                    let frac = (fy - p0[1]) * inv_h;
                                    weighted_color(&[colors[0], colors[3]], [1.0 - frac, frac])
                                };
                                if alpha_test && rgba[3] <= alpha_ref {
                                    continue;
                                }
                                if (normal_blend || add_blend) && rgba[3] == 0 {
                                    continue;
                                }
                                let row = (y as usize * stride + x0 as usize) * 4;
                                let slice = &mut self.pixels[row..row + count * 4];
                                if !self.raster.blend || (normal_blend && rgba[3] == 255) {
                                    fill_rgba(slice, rgba);
                                } else if dest_alpha_blend {
                                    let s_lanes = rgba_to_lanes(rgba);
                                    let px32 = u32::from_ne_bytes(rgba) as u64;
                                    let p64 = (px32 | (px32 << 32)).to_ne_bytes();
                                    let mut px16 = [0u8; 16];
                                    px16[0..8].copy_from_slice(&p64);
                                    px16[8..16].copy_from_slice(&p64);
                                    let mut chunks = slice.chunks_exact_mut(16);
                                    for d16 in &mut chunks {
                                        let lo = u64::from_ne_bytes(d16[0..8].try_into().unwrap());
                                        let hi = u64::from_ne_bytes(d16[8..16].try_into().unwrap());
                                        if ((lo | hi) & ALPHA_MASK) == 0 {
                                            continue;
                                        }
                                        if ((lo & hi) & ALPHA_MASK) == ALPHA_MASK {
                                            d16.copy_from_slice(&px16);
                                            continue;
                                        }
                                        for i in 0..4 {
                                            blend_dest_alpha_swar(
                                                &mut d16[i * 4..i * 4 + 4],
                                                s_lanes,
                                                rgba,
                                            );
                                        }
                                    }
                                    for px in chunks.into_remainder().chunks_exact_mut(4) {
                                        blend_dest_alpha_swar(px, s_lanes, rgba);
                                    }
                                } else if subtract_blend {
                                    let ir = 255 - u32::from(rgba[0]);
                                    let ig = 255 - u32::from(rgba[1]);
                                    let ib = 255 - u32::from(rgba[2]);
                                    let ia = 255 - u32::from(rgba[3]);
                                    for px in slice.chunks_exact_mut(4) {
                                        px[0] = div255(u32::from(px[0]) * ir);
                                        px[1] = div255(u32::from(px[1]) * ig);
                                        px[2] = div255(u32::from(px[2]) * ib);
                                        px[3] = div255(u32::from(px[3]) * ia);
                                    }
                                } else if add_blend {
                                    let a_val = u32::from(rgba[3]);
                                    let add_r = div255(u32::from(rgba[0]) * a_val);
                                    let add_g = div255(u32::from(rgba[1]) * a_val);
                                    let add_b = div255(u32::from(rgba[2]) * a_val);
                                    let add_a = div255(a_val * a_val);
                                    for px in slice.chunks_exact_mut(4) {
                                        px[0] = px[0].saturating_add(add_r);
                                        px[1] = px[1].saturating_add(add_g);
                                        px[2] = px[2].saturating_add(add_b);
                                        px[3] = px[3].saturating_add(add_a);
                                    }
                                } else {
                                    let a64 = u64::from(rgba[3]);
                                    let inv64 = 255 - a64;
                                    let s_premul = rgba_to_lanes(rgba) * a64;
                                    for px in slice.chunks_exact_mut(4) {
                                        blend_over_swar(px, s_premul, inv64);
                                    }
                                }
                            }
                            return;
                        } else {
                            // Horizontal gradient: precompute one row of colors.
                            let inv_w = 1.0 / (p1[0] - p0[0]);
                            let mut row_cols: Vec<[u8; 4]> = Vec::with_capacity(count);
                            for x in x0..=x1 {
                                let frac = (f64::from(x) + 0.5 - p0[0]) * inv_w;
                                row_cols.push(weighted_color(
                                    &[colors[0], colors[1]],
                                    [1.0 - frac, frac],
                                ));
                            }
                            let all_opaque = !self.raster.blend
                                || (normal_blend && colors[0][3] == 255 && colors[1][3] == 255);
                            let row_bytes: Vec<u8> = if all_opaque && !alpha_test {
                                row_cols.iter().flat_map(|c| *c).collect()
                            } else {
                                Vec::new()
                            };
                            for y in ys {
                                let fy = f64::from(y) + 0.5;
                                if fy < p0[1] || fy >= p1[1] {
                                    continue;
                                }
                                let row = (y as usize * stride + x0 as usize) * 4;
                                let slice = &mut self.pixels[row..row + count * 4];
                                if !row_bytes.is_empty() {
                                    slice.copy_from_slice(&row_bytes);
                                } else {
                                    for (&rgba, px) in row_cols.iter().zip(slice.chunks_exact_mut(4)) {
                                        if alpha_test && rgba[3] <= alpha_ref {
                                            continue;
                                        }
                                        if !self.raster.blend
                                            || (normal_blend && rgba[3] == 255)
                                        {
                                            px.copy_from_slice(&rgba);
                                        } else if dest_alpha_blend {
                                            blend_dest_alpha_swar(px, rgba_to_lanes(rgba), rgba);
                                        } else if subtract_blend {
                                            px[0] = div255(u32::from(px[0]) * (255 - u32::from(rgba[0])));
                                            px[1] = div255(u32::from(px[1]) * (255 - u32::from(rgba[1])));
                                            px[2] = div255(u32::from(px[2]) * (255 - u32::from(rgba[2])));
                                            px[3] = div255(u32::from(px[3]) * (255 - u32::from(rgba[3])));
                                        } else if add_blend {
                                            if rgba[3] != 0 {
                                                let a_val = u32::from(rgba[3]);
                                                px[0] = px[0]
                                                    .saturating_add(div255(u32::from(rgba[0]) * a_val));
                                                px[1] = px[1]
                                                    .saturating_add(div255(u32::from(rgba[1]) * a_val));
                                                px[2] = px[2]
                                                    .saturating_add(div255(u32::from(rgba[2]) * a_val));
                                                px[3] =
                                                    px[3].saturating_add(div255(a_val * a_val));
                                            }
                                        } else if rgba[3] != 0 {
                                            let a64 = u64::from(rgba[3]);
                                            blend_over_swar(px, rgba_to_lanes(rgba) * a64, 255 - a64);
                                        }
                                    }
                                }
                            }
                            return;
                        }
                    }
                    return;
                }
            }
        }
        self.polygon([[l, t], [r, t], [r, bot], [l, bot]], colors, outline);
    }

    pub(crate) fn rectangle_shaded(
        &mut self,
        a: [f64; 2],
        b: [f64; 2],
        outline: bool,
        color: Color,
        alpha: f64,
        shader: &PreparedShader<'_>,
    ) {
        if outline {
            self.rectangle(a, b, true, color, alpha);
            return;
        }
        let rgba = color.rgba(alpha);
        let ([l, t], [r, bot]) = bounds([a, b, a, b]);
        let [xs, ys] = self.device_rect([l, t, r - l, bot - t]);
        if xs.start >= xs.end || ys.start >= ys.end {
            return;
        }
        let t_sh = crate::profile::start();
        let area_px = ((xs.end - xs.start) as u64) * ((ys.end - ys.start) as u64);
        let stride = self.width as usize;
        let raster = self.raster;
        let normal_or_add = raster.blend && (raster.is_normal_blend() || raster.is_add_blend());
        let sep_one_zero = raster.blend
            && raster.factors == [2, 1, 5, 6]
            && raster.equations == [1, 1]
            && raster.color_mask == [true; 4]
            && raster.fog.is_none()
            && !raster.alpha_test;

        if let PreparedShader::Ripple {
            center,
            rad,
            banding,
            fading,
        } = shader
        {
            if let Some([inv_a, inv_d, inv_tx, inv_ty]) = self.projection.axis_aligned_inverse() {
                let x_start = xs.clone().find(|&x| {
                    let u = inv_a * (f64::from(x) + 0.5) + inv_tx;
                    (l..r).contains(&u)
                });
                let x_end = xs.clone().rev().find(|&x| {
                    let u = inv_a * (f64::from(x) + 0.5) + inv_tx;
                    (l..r).contains(&u)
                });
                if let (Some(x0), Some(x1)) = (x_start, x_end) {
                    let count = (x1 - x0 + 1) as usize;
                    let r_cur = rad[0];
                    let r_thick = rad[2];
                    let yratio = rad[3];
                    let outer_sq = if r_cur > 0.0 { r_cur * r_cur } else { -1.0 };
                    let inner = (r_cur - r_thick).max(0.0);
                    let inner_sq = inner * inner;
                    let inv_r = if r_cur > 0.0 { 1.0 / r_cur } else { 0.0 };
                    let rim = r_thick / 3.0;
                    let rim2 = rim * 2.0;
                    let fade_mul = if *fading {
                        let fade_start = rad[1] / 3.0;
                        let denom = (rad[1] - fade_start).max(1e-6);
                        (1.0 - (r_cur - fade_start) / denom).clamp(0.0, 1.0)
                    } else {
                        1.0
                    };
                    let band_mode = *banding;
                    let cx = center[0];
                    let cy = center[1];
                    for y in ys {
                        let fy = f64::from(y) + 0.5;
                        let wy = inv_d * fy + inv_ty;
                        if !(t..bot).contains(&wy) {
                            continue;
                        }
                        let dy = (fy - cy) * yratio;
                        let dy_sq = dy * dy;
                        let row_off = (y as usize * stride + x0 as usize) * 4;
                        let dst_row = &mut self.pixels[row_off..row_off + count * 4];
                        if (dy_sq > outer_sq || fade_mul <= 0.0) && normal_or_add {
                            continue;
                        }
                        for (i, d) in dst_row.chunks_exact_mut(4).enumerate() {
                            let fx = f64::from(x0 + i as i32) + 0.5;
                            let dx = fx - cx;
                            let dist_sq = dx * dx + dy_sq;
                            if fade_mul <= 0.0 || dist_sq > outer_sq || dist_sq <= inner_sq {
                                if normal_or_add {
                                    continue;
                                }
                                if sep_one_zero {
                                    if d[3] != 0 {
                                        d[0] = rgba[0];
                                        d[1] = rgba[1];
                                        d[2] = rgba[2];
                                    }
                                    continue;
                                }
                                raster.write(d, [rgba[0], rgba[1], rgba[2], 0]);
                                continue;
                            }
                            let dist = dist_sq.sqrt();
                            let edge = (dist - (r_cur - r_thick)).max(0.0);
                            let perc = dist * inv_r;
                            let mut alph = 1.0f64;
                            if band_mode == 1 {
                                alph = perc;
                            } else if band_mode == 0 {
                                if edge > 0.0 {
                                    alph = 0.6;
                                }
                                if edge > rim {
                                    alph = 0.8;
                                }
                                if edge > rim2 {
                                    alph = 1.0;
                                }
                            } else if band_mode == 2 && edge > r_thick {
                                alph = 0.0;
                            }
                            let a_val = edge.min(1.0) * alph * fade_mul;
                            let out_a = (a_val.clamp(0.0, 1.0) * 255.0).round() as u8;
                            if sep_one_zero {
                                if out_a == 0 {
                                    if d[3] != 0 {
                                        d[0] = rgba[0];
                                        d[1] = rgba[1];
                                        d[2] = rgba[2];
                                    }
                                } else {
                                    let a32 = u32::from(out_a);
                                    d[0] = rgba[0];
                                    d[1] = rgba[1];
                                    d[2] = rgba[2];
                                    d[3] = div255(a32 * a32 + u32::from(d[3]) * (255 - a32));
                                }
                            } else {
                                raster.write(d, [rgba[0], rgba[1], rgba[2], out_a]);
                            }
                        }
                    }
                    crate::profile::record(t_sh, "gfx.rect_shaded.Ripple_fast", area_px);
                    return;
                }
            }
        }

        let inv_w = if (r - l).abs() > 1e-9 { 1.0 / (r - l) } else { 0.0 };
        let inv_h = if (bot - t).abs() > 1e-9 { 1.0 / (bot - t) } else { 0.0 };
        for y in ys {
            let fy = f64::from(y) + 0.5;
            for x in xs.clone() {
                let fx = f64::from(x) + 0.5;
                let [wx, wy] = self.projection.to_world([fx, fy]);
                if (l..r).contains(&wx) && (t..bot).contains(&wy) {
                    let base_alpha_test = raster.alpha_test && shader.alpha_tests_base();
                    if !(base_alpha_test && 255 <= raster.alpha_ref) {
                        if let Some(out) = shader.shade_pixel(ShadeInput {
                            base: [255, 255, 255, 255],
                            tint: rgba,
                            atlas_uv: [(wx - l) * inv_w, (wy - t) * inv_h],
                            frag_coord: [fx, fy],
                            world_pos: [wx, wy],
                            normal: [0.0, 0.0, 1.0],
                            base_img: None,
                            linear: raster.linear,
                        }) {
                            let off = (y as usize * stride + x as usize) * 4;
                            let mut write_raster = raster;
                            if base_alpha_test {
                                write_raster.alpha_test = false;
                            }
                            write_raster.write(&mut self.pixels[off..off + 4], out);
                        }
                    }
                }
            }
        }
        crate::profile::record(t_sh, "gfx.rect_shaded.gen", area_px);
    }

    pub(crate) fn circle(
        &mut self,
        center: [f64; 2],
        radius: f64,
        outline: bool,
        color: Color,
        alpha: f64,
    ) {
        self.circle_color(center, radius, outline, [color.rgba(alpha); 2]);
    }

    pub(crate) fn circle_color(
        &mut self,
        center: [f64; 2],
        radius: f64,
        outline: bool,
        colors: [[u8; 4]; 2],
    ) {
        if !radius.is_finite() || radius < 0.0 {
            return;
        }
        let outer = radius * radius;
        let inner = (radius - 1.0).max(0.0).powi(2);
        let [xs, ys] = self.device_rect([
            center[0] - radius,
            center[1] - radius,
            2.0 * radius,
            2.0 * radius,
        ]);
        let uniform = colors[0] == colors[1];
        let raster = self.raster;
        let normal_blend = raster.blend && raster.is_normal_blend();
        let add_blend = raster.blend && raster.is_add_blend();
        let multiply_blend =
            raster.blend && raster.factors == [1, 3, 1, 3] && raster.equations == [1, 1];
        let subtract_blend = raster.blend && raster.is_subtract_blend();
        let replace_blend =
            raster.blend && raster.factors == [2, 1, 2, 1] && raster.equations == [1, 1];
        if uniform && (normal_blend || add_blend) && colors[0][3] == 0 {
            return;
        }
        let full_mask = raster.color_mask == [true; 4];
        let rgb_only_mask = raster.color_mask == [true, true, true, false];
        if !outline
            && !raster.alpha_test
            && raster.fog.is_none()
            && (full_mask || rgb_only_mask)
            && (normal_blend || add_blend || multiply_blend || subtract_blend || replace_blend || !raster.blend)
        {
            if let Some([ia, id, itx, ity]) = self.projection.axis_aligned_inverse() {
                if ia != 0.0 && xs.start < xs.end && ys.start < ys.end {
                    let c0 = colors[0];
                    let c1 = colors[1];
                    let c0_a64 = u64::from(c0[3]);
                    let c0_sp = rgba_to_lanes(c0) * c0_a64;
                    let c0_inv = 255 - c0_a64;
                    let c0_add = [
                        div255(u32::from(c0[0]) * u32::from(c0[3])),
                        div255(u32::from(c0[1]) * u32::from(c0[3])),
                        div255(u32::from(c0[2]) * u32::from(c0[3])),
                        div255(u32::from(c0[3]) * u32::from(c0[3])),
                    ];
                    let stride = self.width as usize;
                    let inv_ia = 1.0 / ia;
                    let inv_r = (1.0 / radius.max(f64::EPSILON)) as f32;
                    let c0_f = [
                        f32::from(c0[0]),
                        f32::from(c0[1]),
                        f32::from(c0[2]),
                        f32::from(c0[3]),
                    ];
                    let dc_f = [
                        f32::from(c1[0]) - c0_f[0],
                        f32::from(c1[1]) - c0_f[1],
                        f32::from(c1[2]) - c0_f[2],
                        f32::from(c1[3]) - c0_f[3],
                    ];
                    let y_start = ys.start;
                    let ys_len = (ys.end - ys.start) as usize;
                    let circle_area = ((xs.end - xs.start) as usize).saturating_mul(ys_len);
                    let dst_raw = SendMutPixels {
                        ptr: self.pixels.as_mut_ptr(),
                        len: self.pixels.len(),
                    };
                    let process_rows = |r_start: usize, r_end: usize| {
                        for ri in r_start..r_end {
                        let y = y_start + ri as i32;
                        let v = (f64::from(y) + 0.5) * id + ity;
                        let dy2 = (v - center[1]).powi(2);
                        if dy2 > outer {
                            continue;
                        }
                        let half_dx = (outer - dy2).sqrt();
                        let x_a = (center[0] - half_dx - itx) * inv_ia - 0.5;
                        let x_b = (center[0] + half_dx - itx) * inv_ia - 0.5;
                        let (xf_lo, xf_hi) = if x_a <= x_b { (x_a, x_b) } else { (x_b, x_a) };
                        let mut x0 = (xf_lo.floor() as i32 - 1).max(xs.start);
                        let mut x1 = (xf_hi.ceil() as i32 + 2).min(xs.end);
                        while x0 < x1 {
                            let u = (f64::from(x0) + 0.5) * ia + itx;
                            if (u - center[0]).powi(2) + dy2 <= outer {
                                break;
                            }
                            x0 += 1;
                        }
                        while x1 > x0 {
                            let u = (f64::from(x1 - 1) + 0.5) * ia + itx;
                            if (u - center[0]).powi(2) + dy2 <= outer {
                                break;
                            }
                            x1 -= 1;
                        }
                        if x0 >= x1 {
                            continue;
                        }
                        let row_start = (y as usize * stride + x0 as usize) * 4;
                        // SAFETY: Every `ri` maps to a strictly distinct `y` row.
                        let dst = unsafe { dst_raw.row_slice_mut(row_start, (x1 - x0) as usize * 4) };
                        if uniform {
                            if !raster.blend || replace_blend || (normal_blend && c0[3] == 255) {
                                if full_mask {
                                    fill_rgba(dst, c0);
                                } else {
                                    for d in dst.chunks_exact_mut(4) {
                                        d[0] = c0[0];
                                        d[1] = c0[1];
                                        d[2] = c0[2];
                                    }
                                }
                            } else if normal_blend {
                                for d in dst.chunks_exact_mut(4) {
                                    let old_a = d[3];
                                    blend_over_swar(d, c0_sp, c0_inv);
                                    if rgb_only_mask {
                                        d[3] = old_a;
                                    }
                                }
                            } else if multiply_blend || subtract_blend {
                                let mr = if subtract_blend { 255 - u32::from(c0[0]) } else { u32::from(c0[0]) };
                                let mg = if subtract_blend { 255 - u32::from(c0[1]) } else { u32::from(c0[1]) };
                                let mb = if subtract_blend { 255 - u32::from(c0[2]) } else { u32::from(c0[2]) };
                                let ma = if subtract_blend { 255 - u32::from(c0[3]) } else { u32::from(c0[3]) };
                                if mr == 0 && mg == 0 && mb == 0 && (!full_mask || ma == 0) {
                                    if full_mask {
                                        dst.fill(0);
                                    } else {
                                        for d in dst.chunks_exact_mut(4) {
                                            d[0] = 0; d[1] = 0; d[2] = 0;
                                        }
                                    }
                                } else {
                                    for d in dst.chunks_exact_mut(4) {
                                        if d == [0, 0, 0, 0] {
                                            continue;
                                        }
                                        d[0] = div255(u32::from(d[0]) * mr);
                                        d[1] = div255(u32::from(d[1]) * mg);
                                        d[2] = div255(u32::from(d[2]) * mb);
                                        if full_mask {
                                            d[3] = div255(u32::from(d[3]) * ma);
                                        }
                                    }
                                }
                            } else {
                                for d in dst.chunks_exact_mut(4) {
                                    d[0] = d[0].saturating_add(c0_add[0]);
                                    d[1] = d[1].saturating_add(c0_add[1]);
                                    d[2] = d[2].saturating_add(c0_add[2]);
                                    if full_mask {
                                        d[3] = d[3].saturating_add(c0_add[3]);
                                    }
                                }
                            }
                        } else {
                            let dy2_f = dy2 as f32;
                            let mut du = ((f64::from(x0) + 0.5) * ia + itx - center[0]) as f32;
                            let du_step = ia as f32;
                            if multiply_blend || subtract_blend {
                                let (c0r0, c0g0, c0b0, c0a0) = if subtract_blend {
                                    (255.0 - c0_f[0], 255.0 - c0_f[1], 255.0 - c0_f[2], 255.0 - c0_f[3])
                                } else {
                                    (c0_f[0], c0_f[1], c0_f[2], c0_f[3])
                                };
                                let (dcr0, dcg0, dcb0, dca0) = if subtract_blend {
                                    (-dc_f[0], -dc_f[1], -dc_f[2], -dc_f[3])
                                } else {
                                    (dc_f[0], dc_f[1], dc_f[2], dc_f[3])
                                };
                                let mul_a = full_mask && !(c0[3] == c1[3] && ((subtract_blend && c0[3] == 0) || (!subtract_blend && c0[3] == 255)));
                                if c0[0] == c0[1] && c0[1] == c0[2] && c1[0] == c1[1] && c1[1] == c1[2] && !mul_a {
                                    for d in dst.chunks_exact_mut(4) {
                                        if (d[0] | d[1] | d[2]) != 0 {
                                            let t = (du * du + dy2_f).sqrt() * inv_r;
                                            let m = ((c0r0 + dcr0 * t).clamp(0.0, 255.0) + 0.5) as u32;
                                            d[0] = div255(u32::from(d[0]) * m);
                                            d[1] = div255(u32::from(d[1]) * m);
                                            d[2] = div255(u32::from(d[2]) * m);
                                        }
                                        du += du_step;
                                    }
                                } else if !mul_a {
                                    for d in dst.chunks_exact_mut(4) {
                                        if (d[0] | d[1] | d[2]) != 0 {
                                            let t = (du * du + dy2_f).sqrt() * inv_r;
                                            let r = ((c0r0 + dcr0 * t).clamp(0.0, 255.0) + 0.5) as u32;
                                            let g = ((c0g0 + dcg0 * t).clamp(0.0, 255.0) + 0.5) as u32;
                                            let b = ((c0b0 + dcb0 * t).clamp(0.0, 255.0) + 0.5) as u32;
                                            d[0] = div255(u32::from(d[0]) * r);
                                            d[1] = div255(u32::from(d[1]) * g);
                                            d[2] = div255(u32::from(d[2]) * b);
                                        }
                                        du += du_step;
                                    }
                                } else {
                                    for d in dst.chunks_exact_mut(4) {
                                        if (d[0] | d[1] | d[2] | d[3]) != 0 {
                                            let t = (du * du + dy2_f).sqrt() * inv_r;
                                            let r = ((c0r0 + dcr0 * t).clamp(0.0, 255.0) + 0.5) as u32;
                                            let g = ((c0g0 + dcg0 * t).clamp(0.0, 255.0) + 0.5) as u32;
                                            let b = ((c0b0 + dcb0 * t).clamp(0.0, 255.0) + 0.5) as u32;
                                            let a = ((c0a0 + dca0 * t).clamp(0.0, 255.0) + 0.5) as u32;
                                            d[0] = div255(u32::from(d[0]) * r);
                                            d[1] = div255(u32::from(d[1]) * g);
                                            d[2] = div255(u32::from(d[2]) * b);
                                            d[3] = div255(u32::from(d[3]) * a);
                                        }
                                        du += du_step;
                                    }
                                }
                                continue;
                            }
                            for d in dst.chunks_exact_mut(4) {
                                let t = (du * du + dy2_f).sqrt() * inv_r;
                                let r = ((c0_f[0] + dc_f[0] * t).clamp(0.0, 255.0) + 0.5) as u8;
                                let g = ((c0_f[1] + dc_f[1] * t).clamp(0.0, 255.0) + 0.5) as u8;
                                let b = ((c0_f[2] + dc_f[2] * t).clamp(0.0, 255.0) + 0.5) as u8;
                                let a = ((c0_f[3] + dc_f[3] * t).clamp(0.0, 255.0) + 0.5) as u8;
                                if !raster.blend || (normal_blend && a == 255) {
                                    d[0] = r;
                                    d[1] = g;
                                    d[2] = b;
                                    if full_mask {
                                        d[3] = a;
                                    }
                                } else if normal_blend {
                                    if a != 0 {
                                        let old_a = d[3];
                                        let a64 = u64::from(a);
                                        blend_over_swar(
                                            d,
                                            rgba_to_lanes([r, g, b, a]) * a64,
                                            255 - a64,
                                        );
                                        if rgb_only_mask {
                                            d[3] = old_a;
                                        }
                                    }
                                } else if a != 0 {
                                    let a32 = u32::from(a);
                                    d[0] = d[0].saturating_add(div255(u32::from(r) * a32));
                                    d[1] = d[1].saturating_add(div255(u32::from(g) * a32));
                                    d[2] = d[2].saturating_add(div255(u32::from(b) * a32));
                                    if full_mask {
                                        d[3] = d[3].saturating_add(div255(a32 * a32));
                                    }
                                }
                                du += du_step;
                            }
                        }
                        }
                    };
                    if circle_area >= 65_536 && ys_len >= 48 {
                        parallel_pool::parallel_for(ys_len, 24, &process_rows);
                    } else {
                        process_rows(0, ys_len);
                    }
                    return;
                }
            }
        }
        for y in ys {
            for x in xs.clone() {
                let [u, v] = self
                    .projection
                    .to_world([f64::from(x) + 0.5, f64::from(y) + 0.5]);
                let distance = (u - center[0]).powi(2) + (v - center[1]).powi(2);
                if distance <= outer && (!outline || distance >= inner) {
                    let rgba = if uniform {
                        colors[0]
                    } else {
                        let t = if outline {
                            1.0
                        } else {
                            distance.sqrt() / radius.max(f64::EPSILON)
                        };
                        weighted_color(&colors, [1.0 - t, t])
                    };
                    self.plot(x, y, rgba);
                }
            }
        }
    }

    pub(crate) fn ellipse_color(
        &mut self,
        a: [f64; 2],
        b: [f64; 2],
        outline: bool,
        colors: [[u8; 4]; 2],
    ) {
        let ([l, t], [r, bot]) = bounds([a, b, a, b]);
        let rx = (r - l) * 0.5;
        let ry = (bot - t) * 0.5;
        if !rx.is_finite() || !ry.is_finite() || rx <= 0.0 || ry <= 0.0 {
            return;
        }
        let cx = (l + r) * 0.5;
        let cy = (t + bot) * 0.5;
        let [xs, ys] = self.device_rect([l, t, r - l, bot - t]);
        let inv_rx = 1.0 / rx;
        let inv_ry = 1.0 / ry;
        let irx = (rx - 1.0).max(0.0);
        let iry = (ry - 1.0).max(0.0);
        let uniform = colors[0] == colors[1];
        for y in ys {
            for x in xs.clone() {
                let [u, v] = self
                    .projection
                    .to_world([f64::from(x) + 0.5, f64::from(y) + 0.5]);
                let dx = u - cx;
                let dy = v - cy;
                let d2 = (dx * inv_rx).powi(2) + (dy * inv_ry).powi(2);
                if d2 <= 1.0 {
                    let inside_inner = irx > 0.0
                        && iry > 0.0
                        && (dx / irx).powi(2) + (dy / iry).powi(2) < 1.0;
                    if !outline || !inside_inner {
                        let rgba = if uniform {
                            colors[0]
                        } else {
                            let factor = if outline { 1.0 } else { d2.sqrt().min(1.0) };
                            weighted_color(&colors, [1.0 - factor, factor])
                        };
                        self.plot(x, y, rgba);
                    }
                }
            }
        }
    }

    pub(crate) fn roundrect_color(
        &mut self,
        a: [f64; 2],
        b: [f64; 2],
        rx: f64,
        ry: f64,
        outline: bool,
        colors: [[u8; 4]; 2],
    ) {
        let ([l, t], [r, bot]) = bounds([a, b, a, b]);
        let w = r - l;
        let h = bot - t;
        if !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 {
            return;
        }
        let rx = rx.abs().min(w * 0.5);
        let ry = ry.abs().min(h * 0.5);
        let cx = (l + r) * 0.5;
        let cy = (t + bot) * 0.5;
        let [xs, ys] = self.device_rect([l, t, w, h]);
        let uniform = colors[0] == colors[1];
        let inside_rr = |u: f64, v: f64, inset: f64| -> bool {
            let il = l + inset;
            let it = t + inset;
            let ir = r - inset;
            let ib = bot - inset;
            if u < il || u > ir || v < it || v > ib {
                return false;
            }
            let crx = (rx - inset).max(0.0);
            let cry = (ry - inset).max(0.0);
            if crx <= 0.0 || cry <= 0.0 {
                return true;
            }
            let dx = if u < il + crx {
                (il + crx) - u
            } else if u > ir - crx {
                u - (ir - crx)
            } else {
                0.0
            };
            let dy = if v < it + cry {
                (it + cry) - v
            } else if v > ib - cry {
                v - (ib - cry)
            } else {
                0.0
            };
            (dx / crx).powi(2) + (dy / cry).powi(2) <= 1.0
        };
        for y in ys {
            for x in xs.clone() {
                let [u, v] = self
                    .projection
                    .to_world([f64::from(x) + 0.5, f64::from(y) + 0.5]);
                if inside_rr(u, v, 0.0) && (!outline || !inside_rr(u, v, 1.0)) {
                    let rgba = if uniform {
                        colors[0]
                    } else {
                        let tx = ((u - cx).abs() / (w * 0.5).max(f64::EPSILON)).min(1.0);
                        let ty = ((v - cy).abs() / (h * 0.5).max(f64::EPSILON)).min(1.0);
                        let factor = if outline { 1.0 } else { tx.max(ty) };
                        weighted_color(&colors, [1.0 - factor, factor])
                    };
                    self.plot(x, y, rgba);
                }
            }
        }
    }

    pub(crate) fn draw_primitives_shaded(
        &mut self,
        kind: i32,
        vertices: &[PrimitiveVertex],
        texture: Option<(ImageView<'_>, [f64; 4])>,
        shader: Option<&PreparedShader<'_>>,
    ) {
        match kind {
            1 => {
                for v in vertices {
                    let Some(p3) = self.project_3d(v.position) else {
                        continue;
                    };
                    let p = [p3[0], p3[1]];
                    let color = if let Some(sh) = shader {
                        let Some(c) = sh.shade_pixel(crate::shaders::ShadeInput {
                            base: [255, 255, 255, 255],
                            tint: v.color,
                            atlas_uv: v.uv,
                            frag_coord: p,
                            world_pos: [v.position[0], v.position[1]],
                            normal: v.normal,
                            base_img: texture.map(|(img, _)| img),
                            linear: self.raster.linear,
                        }) else {
                            continue;
                        };
                        c
                    } else {
                        v.color
                    };
                    self.plot(p[0].round() as i32, p[1].round() as i32, color);
                }
            }
            2 => {
                for pair in vertices.chunks_exact(2) {
                    self.line_color(
                        [pair[0].position[0], pair[0].position[1]],
                        [pair[1].position[0], pair[1].position[1]],
                        [pair[0].color, pair[1].color],
                    );
                }
            }
            3 => {
                for pair in vertices.windows(2) {
                    self.line_color(
                        [pair[0].position[0], pair[0].position[1]],
                        [pair[1].position[0], pair[1].position[1]],
                        [pair[0].color, pair[1].color],
                    );
                }
            }
            4 => {
                for tri in vertices.chunks_exact(3) {
                    self.draw_prim_triangle_shaded([tri[0], tri[1], tri[2]], texture, shader);
                }
            }
            5 => {
                for (i, tri) in vertices.windows(3).enumerate() {
                    let ordered = if i % 2 == 0 {
                        [tri[0], tri[1], tri[2]]
                    } else {
                        [tri[1], tri[0], tri[2]]
                    };
                    self.draw_prim_triangle_shaded(ordered, texture, shader);
                }
            }
            6 => {
                if vertices.len() >= 3 {
                    let first = vertices[0];
                    for pair in vertices[1..].windows(2) {
                        self.draw_prim_triangle_shaded([first, pair[0], pair[1]], texture, shader);
                    }
                }
            }
            _ => {}
        }
    }

    fn draw_prim_triangle_shaded(
        &mut self,
        mut verts: [PrimitiveVertex; 3],
        texture: Option<(ImageView<'_>, [f64; 4])>,
        shader: Option<&PreparedShader<'_>>,
    ) {
        if shader.is_none() {
            self.draw_prim_triangle(verts, texture);
            return;
        }
        let sh = shader.unwrap();
        let (Some(p0), Some(p1), Some(p2)) = (
            self.project_3d(verts[0].position),
            self.project_3d(verts[1].position),
            self.project_3d(verts[2].position),
        ) else {
            return;
        };
        let mut points = [[p0[0], p0[1]], [p1[0], p1[1]], [p2[0], p2[1]]];
        let mut zs = [p0[2], p1[2], p2[2]];
        let area = edge(points[0], points[1], points[2]);
        if !area.is_finite() || area == 0.0 {
            return;
        }
        if (self.raster.cullmode == 1 && area > 0.0) || (self.raster.cullmode == 2 && area < 0.0) {
            return;
        }
        if area < 0.0 {
            points.swap(1, 2);
            zs.swap(1, 2);
            verts.swap(1, 2);
        }
        if self.raster.ztest || self.raster.zwrite {
            self.ensure_depth_buffer();
        }
        let _ = zs;
        let inv_area = 1.0 / area.abs();
        let [xs, ys] = self.device_bounds([points[0], points[1], points[2], points[2]]);
        if xs.start >= xs.end || ys.start >= ys.end {
            return;
        }
        let t_tri = crate::profile::start();
        let area_px = ((xs.end - xs.start) as u64) * ((ys.end - ys.start) as u64);
        let sides = [
            (points[1], points[2]),
            (points[2], points[0]),
            (points[0], points[1]),
        ];
        let includes_edge = sides.map(|(a, b)| b[1] < a[1] || (a[1] == b[1] && b[0] > a[0]));
        let colors = verts.map(|v| v.color);
        let uniform = colors[0] == colors[1] && colors[1] == colors[2];
        let repeat = self.raster.repeat;
        let linear = self.raster.linear;
        let normal_blend = self.raster.blend && self.raster.is_normal_blend();
        let skip_transparent = normal_blend && !sh.needs_transparent_pixels();
        let dw_dx = sides.map(|(a, b)| -(b[1] - a[1]));
        let dw_dy = sides.map(|(a, b)| b[0] - a[0]);
        let start_pt = [f64::from(xs.start) + 0.5, f64::from(ys.start) + 0.5];
        let mut row_w = sides.map(|(a, b)| edge(a, b, start_pt));
        let stride = self.width as usize;
        let raster = self.raster;
        let inv_img = texture.map(|(img, _)| {
            (
                1.0 / (img.width.max(1) as f64),
                1.0 / (img.height.max(1) as f64),
            )
        });
        let count = (xs.end - xs.start) as usize;
        let x0 = xs.start;
        for y in ys {
            if let Some((lo, hi)) = clip_triangle_span(row_w, dw_dx, includes_edge, count) {
                let fy = f64::from(y) + 0.5;
                let f_lo = lo as f64;
                let mut adj = [
                    row_w[0] + f_lo * dw_dx[0],
                    row_w[1] + f_lo * dw_dx[1],
                    row_w[2] + f_lo * dw_dx[2],
                ];
                let row_base = y as usize * stride;
                for x in (x0 + lo as i32)..(x0 + hi as i32) {
                    if (adj[0] > 0.0 || (includes_edge[0] && adj[0] == 0.0))
                        && (adj[1] > 0.0 || (includes_edge[1] && adj[1] == 0.0))
                        && (adj[2] > 0.0 || (includes_edge[2] && adj[2] == 0.0))
                    {
                        let w = [adj[0] * inv_area, adj[1] * inv_area, adj[2] * inv_area];
                        let tint = if uniform {
                            colors[0]
                        } else {
                            weighted_color(&colors, w)
                        };
                        let world_pos = [
                            verts[0].position[0] * w[0]
                                + verts[1].position[0] * w[1]
                                + verts[2].position[0] * w[2],
                            verts[0].position[1] * w[0]
                                + verts[1].position[1] * w[1]
                                + verts[2].position[1] * w[2],
                        ];
                        let normal = [
                            verts[0].normal[0] * w[0]
                                + verts[1].normal[0] * w[1]
                                + verts[2].normal[0] * w[2],
                            verts[0].normal[1] * w[0]
                                + verts[1].normal[1] * w[1]
                                + verts[2].normal[1] * w[2],
                            verts[0].normal[2] * w[0]
                                + verts[1].normal[2] * w[1]
                                + verts[2].normal[2] * w[2],
                        ];
                        let (sample, atlas_uv, base_img) = if let Some((image, region)) = texture {
                            let [rx, ry, rw, rh] = region;
                            let mut u = verts[0].uv[0] * w[0]
                                + verts[1].uv[0] * w[1]
                                + verts[2].uv[0] * w[2];
                            let mut v = verts[0].uv[1] * w[0]
                                + verts[1].uv[1] * w[1]
                                + verts[2].uv[1] * w[2];
                            if repeat {
                                u = u.rem_euclid(1.0);
                                v = v.rem_euclid(1.0);
                            } else {
                                u = u.clamp(0.0, 1.0 - f64::EPSILON);
                                v = v.clamp(0.0, 1.0 - f64::EPSILON);
                            }
                            let sx = rx + u * rw;
                            let sy = ry + v * rh;
                            let Some(sample) = image.sample([sx, sy], region, linear) else {
                                adj[0] += dw_dx[0];
                                adj[1] += dw_dx[1];
                                adj[2] += dw_dx[2];
                                continue;
                            };
                            let (inv_w, inv_h) = inv_img.unwrap();
                            (sample, [sx * inv_w, sy * inv_h], Some(image))
                        } else {
                            let u = verts[0].uv[0] * w[0]
                                + verts[1].uv[0] * w[1]
                                + verts[2].uv[0] * w[2];
                            let v = verts[0].uv[1] * w[0]
                                + verts[1].uv[1] * w[1]
                                + verts[2].uv[1] * w[2];
                            ([255, 255, 255, 255], [u, v], None)
                        };
                        let base_alpha_test = raster.alpha_test && sh.alpha_tests_base();
                        if !(skip_transparent && sample[3] == 0)
                            && !(base_alpha_test && sample[3] <= raster.alpha_ref)
                        {
                            if let Some(rgba) = sh.shade_pixel(ShadeInput {
                                base: sample,
                                tint,
                                atlas_uv,
                                frag_coord: [f64::from(x) + 0.5, fy],
                                world_pos,
                                normal,
                                base_img,
                                linear,
                            }) {
                                let offset = (row_base + x as usize) * 4;
                                let mut write_raster = raster;
                                if base_alpha_test {
                                    write_raster.alpha_test = false;
                                }
                                write_raster.write(&mut self.pixels[offset..offset + 4], rgba);
                            }
                        }
                    }
                    adj[0] += dw_dx[0];
                    adj[1] += dw_dx[1];
                    adj[2] += dw_dx[2];
                }
            }
            row_w[0] += dw_dy[0];
            row_w[1] += dw_dy[1];
            row_w[2] += dw_dy[2];
        }
        crate::profile::record(t_tri, "gfx.prim_tri_shaded", area_px);
    }

    fn draw_prim_triangle(
        &mut self,
        mut verts: [PrimitiveVertex; 3],
        texture: Option<(ImageView<'_>, [f64; 4])>,
    ) {
        if texture.is_none() && self.matrix_mvp.is_none() && !self.raster.ztest && !self.raster.zwrite && self.raster.cullmode == 0 {
            self.triangle(
                verts.map(|v| [v.position[0], v.position[1]]),
                verts.map(|v| v.color),
            );
            return;
        }
        let (Some(p0), Some(p1), Some(p2)) = (
            self.project_3d(verts[0].position),
            self.project_3d(verts[1].position),
            self.project_3d(verts[2].position),
        ) else {
            return;
        };
        let mut points = [[p0[0], p0[1]], [p1[0], p1[1]], [p2[0], p2[1]]];
        let mut zs = [p0[2], p1[2], p2[2]];
        let area = edge(points[0], points[1], points[2]);
        if !area.is_finite() || area == 0.0 {
            return;
        }
        if (self.raster.cullmode == 1 && area > 0.0) || (self.raster.cullmode == 2 && area < 0.0) {
            return;
        }
        if area < 0.0 {
            points.swap(1, 2);
            zs.swap(1, 2);
            verts.swap(1, 2);
        }
        if self.raster.ztest || self.raster.zwrite {
            self.ensure_depth_buffer();
        }
        let Some((image, region)) = texture else {
            let inv_area = 1.0 / area.abs();
            let [xs, ys] = self.device_bounds([points[0], points[1], points[2], points[2]]);
            if xs.start >= xs.end || ys.start >= ys.end {
                return;
            }
            let sides = [
                (points[1], points[2]),
                (points[2], points[0]),
                (points[0], points[1]),
            ];
            let includes_edge = sides.map(|(a, b)| b[1] < a[1] || (a[1] == b[1] && b[0] > a[0]));
            let dw_dx = sides.map(|(a, b)| -(b[1] - a[1]));
            let dw_dy = sides.map(|(a, b)| b[0] - a[0]);
            let start_pt = [f64::from(xs.start) + 0.5, f64::from(ys.start) + 0.5];
            let mut row_w = sides.map(|(a, b)| edge(a, b, start_pt));
            let stride = self.width as usize;
            let raster = self.raster;
            let count = (xs.end - xs.start) as usize;
            let x0 = xs.start;
            for y in ys {
                if let Some((lo, hi)) = clip_triangle_span(row_w, dw_dx, includes_edge, count) {
                    let f_lo = lo as f64;
                    let mut adj = [
                        row_w[0] + f_lo * dw_dx[0],
                        row_w[1] + f_lo * dw_dx[1],
                        row_w[2] + f_lo * dw_dx[2],
                    ];
                    let row_base = y as usize * stride;
                    for x in (x0 + lo as i32)..(x0 + hi as i32) {
                        if (adj[0] > 0.0 || (includes_edge[0] && adj[0] == 0.0))
                            && (adj[1] > 0.0 || (includes_edge[1] && adj[1] == 0.0))
                            && (adj[2] > 0.0 || (includes_edge[2] && adj[2] == 0.0))
                        {
                            let w = [adj[0] * inv_area, adj[1] * inv_area, adj[2] * inv_area];
                            let idx = row_base + x as usize;
                            let z = (zs[0] * w[0] + zs[1] * w[1] + zs[2] * w[2]) as f32;
                            if raster.ztest && idx < self.depth_buffer.len() && z > self.depth_buffer[idx] {
                                adj[0] += dw_dx[0];
                                adj[1] += dw_dx[1];
                                adj[2] += dw_dx[2];
                                continue;
                            }
                            if raster.zwrite && idx < self.depth_buffer.len() {
                                self.depth_buffer[idx] = z;
                            }
                            let c = [
                                (f64::from(verts[0].color[0]) * w[0] + f64::from(verts[1].color[0]) * w[1] + f64::from(verts[2].color[0]) * w[2]).round().clamp(0.0, 255.0) as u8,
                                (f64::from(verts[0].color[1]) * w[0] + f64::from(verts[1].color[1]) * w[1] + f64::from(verts[2].color[1]) * w[2]).round().clamp(0.0, 255.0) as u8,
                                (f64::from(verts[0].color[2]) * w[0] + f64::from(verts[1].color[2]) * w[1] + f64::from(verts[2].color[2]) * w[2]).round().clamp(0.0, 255.0) as u8,
                                (f64::from(verts[0].color[3]) * w[0] + f64::from(verts[1].color[3]) * w[1] + f64::from(verts[2].color[3]) * w[2]).round().clamp(0.0, 255.0) as u8,
                            ];
                            let off = idx * 4;
                            raster.write(&mut self.pixels[off..off + 4], c);
                        }
                        adj[0] += dw_dx[0];
                        adj[1] += dw_dx[1];
                        adj[2] += dw_dx[2];
                    }
                }
                row_w[0] += dw_dy[0];
                row_w[1] += dw_dy[1];
                row_w[2] += dw_dy[2];
            }
            return;
        };
        let inv_area = 1.0 / area.abs();
        let [xs, ys] = self.device_bounds([points[0], points[1], points[2], points[2]]);
        if xs.start >= xs.end || ys.start >= ys.end {
            return;
        }
        let t_tri = crate::profile::start();
        let area_px = ((xs.end - xs.start) as u64) * ((ys.end - ys.start) as u64);
        let sides = [
            (points[1], points[2]),
            (points[2], points[0]),
            (points[0], points[1]),
        ];
        let includes_edge = sides.map(|(a, b)| b[1] < a[1] || (a[1] == b[1] && b[0] > a[0]));
        let colors = verts.map(|v| v.color);
        let uniform = colors[0] == colors[1] && colors[1] == colors[2];
        let untinted = uniform && colors[0] == [255, 255, 255, 255];
        let repeat = self.raster.repeat;
        let linear = self.raster.linear;
        let [rx, ry, rw, rh] = region;
        let dw_dx = sides.map(|(a, b)| -(b[1] - a[1]));
        let dw_dy = sides.map(|(a, b)| b[0] - a[0]);
        let start_pt = [f64::from(xs.start) + 0.5, f64::from(ys.start) + 0.5];
        let mut row_w = sides.map(|(a, b)| edge(a, b, start_pt));
        let stride = self.width as usize;
        let raster = self.raster;
        let normal_blend = raster.blend && raster.is_normal_blend();
        let img_w_f = image.width as f64;
        let img_h_f = image.height as f64;
        let x_min = rx.floor().max(0.0) as usize;
        let x_max = ((rx + rw).ceil() as usize)
            .saturating_sub(1)
            .min(image.width.saturating_sub(1));
        let y_min = ry.floor().max(0.0) as usize;
        let y_max = ((ry + rh).ceil() as usize)
            .saturating_sub(1)
            .min(image.height.saturating_sub(1));
        let nearest_valid =
            !linear && image.width > 0 && image.height > 0 && x_min <= x_max && y_min <= y_max;
        let count = (xs.end - xs.start) as usize;
        let x0 = xs.start;
        for y in ys {
            if let Some((lo, hi)) = clip_triangle_span(row_w, dw_dx, includes_edge, count) {
                let f_lo = lo as f64;
                let mut adj = [
                    row_w[0] + f_lo * dw_dx[0],
                    row_w[1] + f_lo * dw_dx[1],
                    row_w[2] + f_lo * dw_dx[2],
                ];
                let row_base = y as usize * stride;
                for x in (x0 + lo as i32)..(x0 + hi as i32) {
                    if (adj[0] > 0.0 || (includes_edge[0] && adj[0] == 0.0))
                        && (adj[1] > 0.0 || (includes_edge[1] && adj[1] == 0.0))
                        && (adj[2] > 0.0 || (includes_edge[2] && adj[2] == 0.0))
                    {
                        let w = [adj[0] * inv_area, adj[1] * inv_area, adj[2] * inv_area];
                        let px_idx = row_base + x as usize;
                        if raster.ztest || raster.zwrite {
                            let z = (zs[0] * w[0] + zs[1] * w[1] + zs[2] * w[2]) as f32;
                            if raster.ztest && px_idx < self.depth_buffer.len() && z > self.depth_buffer[px_idx] {
                                adj[0] += dw_dx[0];
                                adj[1] += dw_dx[1];
                                adj[2] += dw_dx[2];
                                continue;
                            }
                            if raster.zwrite && px_idx < self.depth_buffer.len() {
                                self.depth_buffer[px_idx] = z;
                            }
                        }
                        let mut u =
                            verts[0].uv[0] * w[0] + verts[1].uv[0] * w[1] + verts[2].uv[0] * w[2];
                        let mut v =
                            verts[0].uv[1] * w[0] + verts[1].uv[1] * w[1] + verts[2].uv[1] * w[2];
                        if repeat {
                            u = u.rem_euclid(1.0);
                            v = v.rem_euclid(1.0);
                        } else {
                            u = u.clamp(0.0, 1.0 - f64::EPSILON);
                            v = v.clamp(0.0, 1.0 - f64::EPSILON);
                        }
                        let sx_p = rx + u * rw;
                        let sy_p = ry + v * rh;
                        let sample_opt = if nearest_valid {
                            if sx_p >= 0.0 && sy_p >= 0.0 && sx_p < img_w_f && sy_p < img_h_f {
                                Some(image.pixel(
                                    (sx_p as usize).clamp(x_min, x_max),
                                    (sy_p as usize).clamp(y_min, y_max),
                                ))
                            } else {
                                None
                            }
                        } else {
                            image.sample([sx_p, sy_p], region, linear)
                        };
                        if let Some(sample) = sample_opt {
                            if !(normal_blend && sample[3] == 0) {
                                let rgba = if untinted {
                                    sample
                                } else {
                                    let tint = if uniform {
                                        colors[0]
                                    } else {
                                        weighted_color(&colors, w)
                                    };
                                    [
                                        div255(u32::from(sample[0]) * u32::from(tint[0])),
                                        div255(u32::from(sample[1]) * u32::from(tint[1])),
                                        div255(u32::from(sample[2]) * u32::from(tint[2])),
                                        div255(u32::from(sample[3]) * u32::from(tint[3])),
                                    ]
                                };
                                let offset = (row_base + x as usize) * 4;
                                raster.write(&mut self.pixels[offset..offset + 4], rgba);
                            }
                        }
                    }
                    adj[0] += dw_dx[0];
                    adj[1] += dw_dx[1];
                    adj[2] += dw_dx[2];
                }
            }
            row_w[0] += dw_dy[0];
            row_w[1] += dw_dy[1];
            row_w[2] += dw_dy[2];
        }
        crate::profile::record(t_tri, "gfx.prim_tri_unshaded", area_px);
    }

    pub(crate) fn draw_canvas_shaded(
        &mut self,
        source: &Canvas,
        style: &SpriteDraw,
        shader: Option<&PreparedShader<'_>>,
    ) {
        self.draw_canvas_at_shaded(source, style, [0.0, 0.0], shader);
    }

    pub(crate) fn draw_canvas_at_shaded(
        &mut self,
        source: &Canvas,
        style: &SpriteDraw,
        origin: [f64; 2],
        shader: Option<&PreparedShader<'_>>,
    ) {
        let rectangle = [0.0, 0.0, f64::from(source.width), f64::from(source.height)];
        let page = PageItem {
            source: rectangle,
            target: rectangle,
            texture: 0,
        };
        self.draw_canvas_item_shaded(source, &page, style, origin, shader);
    }

    pub(crate) fn draw_canvas_part_shaded(
        &mut self,
        source: &Canvas,
        region: [f64; 4],
        style: &SpriteDraw,
        shader: Option<&PreparedShader<'_>>,
    ) {
        let rectangle = [0.0, 0.0, f64::from(source.width), f64::from(source.height)];
        let page = PageItem {
            source: rectangle,
            target: rectangle,
            texture: 0,
        };
        if let Some(part) = page_region(&page, region) {
            self.draw_canvas_item_shaded(source, &part, style, [0.0; 2], shader);
        }
    }

    fn draw_canvas_item_shaded(
        &mut self,
        source: &Canvas,
        page: &PageItem,
        style: &SpriteDraw,
        origin: [f64; 2],
        shader: Option<&PreparedShader<'_>>,
    ) {
        let image = ImageView {
            width: source.width as usize,
            height: source.height as usize,
            rgba: &source.pixels,
        };
        self.blit_with_shader(image, page, style, origin, shader);
    }

    #[inline]
    pub(crate) fn blit_with_shader(
        &mut self,
        image: ImageView<'_>,
        page: &PageItem,
        style: &SpriteDraw,
        origin: [f64; 2],
        shader: Option<&PreparedShader<'_>>,
    ) {
        let Some(shader) = shader else {
            self.blit(image, page, style, origin);
            return;
        };
        self.blit_shaded(image, page, style, origin, shader);
    }

    fn blit_shaded(
        &mut self,
        image: ImageView<'_>,
        page: &PageItem,
        style: &SpriteDraw,
        origin: [f64; 2],
        shader: &PreparedShader<'_>,
    ) {
        if style.scale.contains(&0.0) || !style.scale.iter().all(|n| n.is_finite()) {
            return;
        }
        let [dx, dy, dw, dh] = page.target;
        if dw == 0.0 || dh == 0.0 {
            return;
        }
        let blend = style.blend.rgba(style.alpha);
        let normal_blend = self.raster.blend && self.raster.is_normal_blend();
        let add_blend = self.raster.blend && self.raster.is_add_blend();
        let ignores_tint_alpha = matches!(
            shader,
            PreparedShader::Grayscale
                | PreparedShader::Tone { .. }
                | PreparedShader::Chromakey { .. }
        );
        if (normal_blend || add_blend) && blend[3] == 0 && !ignores_tint_alpha {
            return;
        }
        let (sin, cos) = if style.angle == 0.0 {
            (0.0, 1.0)
        } else {
            style.angle.to_radians().sin_cos()
        };
        let local_x = dx - origin[0];
        let local_y = dy - origin[1];
        let corners = [(0.0, 0.0), (dw, 0.0), (0.0, dh), (dw, dh)].map(|(x, y)| {
            let x = (x + local_x) * style.scale[0];
            let y = (y + local_y) * style.scale[1];
            self.projection.to_device([
                style.position[0] + x * cos + y * sin,
                style.position[1] - x * sin + y * cos,
            ])
        });
        let [xs, ys] = self.device_bounds(corners);
        if xs.start >= xs.end || ys.start >= ys.end {
            return;
        }
        let t_sh = crate::profile::start();
        let area_px = ((xs.end - xs.start) as u64) * ((ys.end - ys.start) as u64);
        let [sx, sy, sw, sh] = page.source;

        // Specialized fast axis-aligned paths for the hottest per-frame fullscreen shaders:
        // shd_shadowblend, shd_forcefullalpha, shd_lut, shd_tower, and shd_castlereflect_layerblend.
        let add_blend = self.raster.blend && self.raster.is_add_blend();
        if style.angle == 0.0
            && style.gradient.is_none()
            && self.raster.fog.is_none()
            && !self.raster.alpha_test
            && self.raster.color_mask == [true; 4]
            && (normal_blend || add_blend || !self.raster.blend)
        {
            if let Some([ia, id, itx, ity]) = self.projection.axis_aligned_inverse() {
                let qx = style.position[0] + local_x * style.scale[0];
                let qy = style.position[1] + local_y * style.scale[1];
                let rel_tx = itx - qx;
                let rel_ty = ity - qy;
                let dlx_dx = ia / style.scale[0];
                let dly_dy = id / style.scale[1];
                let same_u = sw == dw;
                let same_v = sh == dh;
                let scale_u = sw / dw;
                let scale_v = sh / dh;
                let step_x = if same_u { dlx_dx } else { dlx_dx * scale_u };
                let step_y = if same_v { dly_dy } else { dly_dy * scale_v };
                let is_1to1 = (step_x - 1.0).abs() < 1e-6 && (step_y - 1.0).abs() < 1e-6;
                let can_nearest = !self.raster.linear || is_1to1;
                if can_nearest {
                    let src_w = image.width as i64;
                    let src_h = image.height as i64;
                    let sx_min = sx.floor().max(0.0) as i64;
                    let sx_max = ((sx + sw).ceil() as i64).min(src_w) - 1;
                    let sy_min = sy.floor().max(0.0) as i64;
                    let sy_max = ((sy + sh).ceil() as i64).min(src_h) - 1;
                    let lx_at =
                        |x: i32| (rel_tx + (f64::from(x) + 0.5) * ia) / style.scale[0];
                    let tx_from_lx =
                        |lx: f64| if same_u { sx + lx } else { sx + lx * scale_u };
                    let lx_start = lx_at(xs.start);
                    let lx_end = lx_at(xs.end - 1);
                    let (mut x_start, mut x_end) = (xs.start, xs.end);
                    if dlx_dx > 0.0 {
                        if lx_start < 0.0 {
                            x_start += ((-lx_start / dlx_dx).floor() as i32 - 1).max(0);
                        }
                        if lx_end >= dw {
                            x_end -= (((lx_end - dw) / dlx_dx).floor() as i32 - 1).max(0);
                        }
                    } else if dlx_dx < 0.0 {
                        if lx_start >= dw {
                            x_start += (((lx_start - dw) / (-dlx_dx)).floor() as i32 - 1).max(0);
                        }
                        if lx_end < 0.0 {
                            x_end -= ((lx_end / dlx_dx).floor() as i32 - 1).max(0);
                        }
                    }
                    x_start = x_start.max(xs.start);
                    x_end = x_end.min(xs.end);
                    while x_start < x_end {
                        let lx = lx_at(x_start);
                        let px = tx_from_lx(lx).floor() as i64;
                        if (0.0..dw).contains(&lx) && px >= sx_min && px <= sx_max {
                            break;
                        }
                        x_start += 1;
                    }
                    while x_end > x_start {
                        let lx = lx_at(x_end - 1);
                        let px = tx_from_lx(lx).floor() as i64;
                        if (0.0..dw).contains(&lx) && px >= sx_min && px <= sx_max {
                            break;
                        }
                        x_end -= 1;
                    }
                    if sx_min <= sx_max && sy_min <= sy_max && x_start < x_end {
                        let dst_stride = self.width as usize;
                        let src_stride = image.width;
                        let src_rgba = image.rgba;
                        let dx0 = x_start as usize;
                        let count = (x_end - x_start) as usize;
                        let px_start_f = tx_from_lx(lx_at(x_start));
                        let px_start_fp = (px_start_f * 65536.0).floor() as i64;
                        let dpx_dx = (step_x * 65536.0).round() as i64;
                        let row_py = |y: i32| -> Option<usize> {
                            let ly = (rel_ty + (f64::from(y) + 0.5) * id) / style.scale[1];
                            if !(0.0..dh).contains(&ly) {
                                return None;
                            }
                            let ty = if same_v { sy + ly } else { sy + ly * scale_v };
                            let py = ty.floor() as i64;
                            if py < 0 || py >= src_h {
                                return None;
                            }
                            Some(py.clamp(sy_min, sy_max) as usize)
                        };
                        let blend_enabled = self.raster.blend;
                        let ba = u32::from(blend[3]);
                        let ba_u8 = blend[3];
                        let is_1to1_h = dpx_dx == 65536
                            && (px_start_fp >> 16) >= sx_min
                            && ((px_start_fp >> 16) + count as i64 - 1) <= sx_max;

                        match shader {
                            PreparedShader::ShadowBlend { col } if !add_blend => {
                                const ALPHA_MASK: u64 = 0xFF00_0000_FF00_0000;
                                let sc = *col;
                                let sc_a = sc[3];
                                let eff_full_a = ba_u8.min(sc_a);
                                let const_sp =
                                    rgba_to_lanes([sc[0], sc[1], sc[2], eff_full_a])
                                        * u64::from(eff_full_a);
                                let const_inv = 255 - u64::from(eff_full_a);
                                let sc_full = [sc[0], sc[1], sc[2], eff_full_a];
                                let sc_zero = [sc[0], sc[1], sc[2], 0];

                                #[inline(always)]
                                fn apply_shadow_px(
                                    d: &mut [u8],
                                    s3: u8,
                                    sc: [u8; 4],
                                    sc_zero: [u8; 4],
                                    sc_full: [u8; 4],
                                    eff_full_a: u8,
                                    const_sp: u64,
                                    const_inv: u64,
                                    ba: u32,
                                    ba_u8: u8,
                                    blend_enabled: bool,
                                ) {
                                    if s3 == 0 {
                                        if !blend_enabled {
                                            d.copy_from_slice(&sc_zero);
                                        }
                                        return;
                                    }
                                    if s3 == 255 {
                                        if !blend_enabled || eff_full_a == 255 {
                                            d.copy_from_slice(&sc_full);
                                        } else if eff_full_a > 0 {
                                            blend_over_swar(d, const_sp, const_inv);
                                        }
                                        return;
                                    }
                                    let sa = if ba_u8 == 255 {
                                        s3.min(sc[3])
                                    } else {
                                        let a = div255(u32::from(s3) * ba);
                                        if a == 0 {
                                            if !blend_enabled {
                                                d.copy_from_slice(&sc_zero);
                                            }
                                            return;
                                        }
                                        a.min(sc[3])
                                    };
                                    if !blend_enabled || sa == 255 {
                                        d[0] = sc[0];
                                        d[1] = sc[1];
                                        d[2] = sc[2];
                                        d[3] = sa;
                                    } else if sa > 0 {
                                        let a64 = u64::from(sa);
                                        let p = [sc[0], sc[1], sc[2], sa];
                                        blend_over_swar(d, rgba_to_lanes(p) * a64, 255 - a64);
                                    }
                                }

                                // Fast 2x horizontal + paired-row path (e.g., 320x240 shadow surface -> 640x480 view)
                                let lead_2x = usize::from((px_start_fp & 0xFFFF) >= 32768);
                                let pairs_2x = count.saturating_sub(lead_2x) / 2;
                                let sx0_2x = (px_start_fp + (lead_2x as i64) * 32768) >> 16;
                                let is_2x_h = dpx_dx == 32768
                                    && blend_enabled
                                    && pairs_2x > 0
                                    && (px_start_fp >> 16) >= sx_min
                                    && sx0_2x + pairs_2x as i64 <= sx_max + 1;

                                if is_1to1_h && blend_enabled {
                                    let sx0 = (px_start_fp >> 16) as usize;
                                    for y in ys {
                                        let Some(py) = row_py(y) else {
                                            continue;
                                        };
                                        let s_start = (py * src_stride + sx0) * 4;
                                        let d_start = (y as usize * dst_stride + dx0) * 4;
                                        let src_row = &src_rgba[s_start..s_start + count * 4];
                                        let dst_row =
                                            &mut self.pixels[d_start..d_start + count * 4];
                                        let mut s_chunks = src_row.chunks_exact(16);
                                        let mut d_chunks = dst_row.chunks_exact_mut(16);
                                        for (s16, d16) in (&mut s_chunks).zip(&mut d_chunks) {
                                            let lo =
                                                u64::from_le_bytes(s16[0..8].try_into().unwrap());
                                            let hi =
                                                u64::from_le_bytes(s16[8..16].try_into().unwrap());
                                            if ((lo | hi) & ALPHA_MASK) == 0 {
                                                continue;
                                            }
                                            if (lo & hi & ALPHA_MASK) == ALPHA_MASK {
                                                if eff_full_a == 255 {
                                                    let p32 = u32::from_le_bytes(sc_full) as u64;
                                                    let p64 = (p32 | (p32 << 32)).to_le_bytes();
                                                    d16[0..8].copy_from_slice(&p64);
                                                    d16[8..16].copy_from_slice(&p64);
                                                } else if eff_full_a > 0 {
                                                    blend_over_swar(&mut d16[0..4], const_sp, const_inv);
                                                    blend_over_swar(&mut d16[4..8], const_sp, const_inv);
                                                    blend_over_swar(&mut d16[8..12], const_sp, const_inv);
                                                    blend_over_swar(&mut d16[12..16], const_sp, const_inv);
                                                }
                                                continue;
                                            }
                                            for i in 0..4 {
                                                let off = i * 4;
                                                apply_shadow_px(
                                                    &mut d16[off..off + 4],
                                                    s16[off + 3],
                                                    sc,
                                                    sc_zero,
                                                    sc_full,
                                                    eff_full_a,
                                                    const_sp,
                                                    const_inv,
                                                    ba,
                                                    ba_u8,
                                                    true,
                                                );
                                            }
                                        }
                                        for (s, d) in s_chunks
                                            .remainder()
                                            .chunks_exact(4)
                                            .zip(d_chunks.into_remainder().chunks_exact_mut(4))
                                        {
                                            apply_shadow_px(
                                                d,
                                                s[3],
                                                sc,
                                                sc_zero,
                                                sc_full,
                                                eff_full_a,
                                                const_sp,
                                                const_inv,
                                                ba,
                                                ba_u8,
                                                true,
                                            );
                                        }
                                    }
                                } else if is_2x_h {
                                    let sx0 = sx0_2x as usize;
                                    let lead_px = (px_start_fp >> 16).clamp(sx_min, sx_max) as usize;
                                    let tail_start = lead_2x + pairs_2x * 2;
                                    let has_tail = tail_start < count;
                                    let tail_px = if has_tail {
                                        (px_start_fp + (tail_start as i64) * 32768) >> 16
                                    } else {
                                        0
                                    }
                                    .clamp(sx_min, sx_max) as usize;
                                    let sc_full_pair = {
                                        let p32 = u32::from_le_bytes(sc_full) as u64;
                                        (p32 | (p32 << 32)).to_le_bytes()
                                    };
                                    let mut prev_dst_key: u32 = u32::MAX;
                                    let mut prev_dst_valid = false;
                                    let mut prev_dst_out = [0u8; 8];
                                    #[inline(always)]
                                    fn blend_const_shadow_2x2(
                                        d0p: &mut [u8],
                                        d1p: &mut [u8],
                                        const_sp: u64,
                                        const_inv: u64,
                                        prev_key: &mut u32,
                                        prev_valid: &mut bool,
                                        prev_out: &mut [u8; 8],
                                    ) {
                                        let a = u64::from_le_bytes(d0p.try_into().unwrap());
                                        let b = u64::from_le_bytes(d1p.try_into().unwrap());
                                        let a0 = a as u32;
                                        if a == b && a0 == (a >> 32) as u32 {
                                            if !*prev_valid || a0 != *prev_key {
                                                let r = blend_over_u32(a0, const_sp, const_inv) as u64;
                                                *prev_key = a0;
                                                *prev_valid = true;
                                                *prev_out = (r | (r << 32)).to_le_bytes();
                                            }
                                            d0p.copy_from_slice(prev_out);
                                            d1p.copy_from_slice(prev_out);
                                        } else {
                                            blend_over_swar(&mut d0p[0..4], const_sp, const_inv);
                                            blend_over_swar(&mut d0p[4..8], const_sp, const_inv);
                                            blend_over_swar(&mut d1p[0..4], const_sp, const_inv);
                                            blend_over_swar(&mut d1p[4..8], const_sp, const_inv);
                                        }
                                    }
                                    let mut y = ys.start;
                                    while y < ys.end {
                                        let Some(py) = row_py(y) else {
                                            y += 1;
                                            continue;
                                        };
                                        let srow_start = py * src_stride * 4;
                                        let src_row =
                                            &src_rgba[srow_start..srow_start + src_stride * 4];
                                        let paired = y + 1 < ys.end && row_py(y + 1) == Some(py);
                                        if paired {
                                            let d0_start = (y as usize * dst_stride + dx0) * 4;
                                            let split_at = (y as usize + 1) * dst_stride * 4;
                                            let (top, bot) = self.pixels.split_at_mut(split_at);
                                            let dst0 = &mut top[d0_start..d0_start + count * 4];
                                            let dst1 = &mut bot[dx0 * 4..dx0 * 4 + count * 4];
                                            if lead_2x == 1 {
                                                let s3 = src_row[lead_px * 4 + 3];
                                                if s3 != 0 {
                                                    apply_shadow_px(&mut dst0[0..4], s3, sc, sc_zero, sc_full, eff_full_a, const_sp, const_inv, ba, ba_u8, true);
                                                    apply_shadow_px(&mut dst1[0..4], s3, sc, sc_zero, sc_full, eff_full_a, const_sp, const_inv, ba, ba_u8, true);
                                                }
                                            }
                                            let src_mid = &src_row[sx0 * 4..(sx0 + pairs_2x) * 4];
                                            let d0_mid = &mut dst0[lead_2x * 4..(lead_2x + pairs_2x * 2) * 4];
                                            let d1_mid = &mut dst1[lead_2x * 4..(lead_2x + pairs_2x * 2) * 4];
                                            let mut s_chunks = src_mid.chunks_exact(16);
                                            let mut d0_chunks = d0_mid.chunks_exact_mut(32);
                                            let mut d1_chunks = d1_mid.chunks_exact_mut(32);
                                            for (s16, (d0_32, d1_32)) in (&mut s_chunks)
                                                .zip((&mut d0_chunks).zip(&mut d1_chunks))
                                            {
                                                let lo = u64::from_le_bytes(s16[0..8].try_into().unwrap());
                                                let hi = u64::from_le_bytes(s16[8..16].try_into().unwrap());
                                                if ((lo | hi) & ALPHA_MASK) == 0 {
                                                    continue;
                                                }
                                                if (lo & hi & ALPHA_MASK) == ALPHA_MASK {
                                                    if eff_full_a == 255 {
                                                        for c in d0_32.chunks_exact_mut(8) {
                                                            c.copy_from_slice(&sc_full_pair);
                                                        }
                                                        for c in d1_32.chunks_exact_mut(8) {
                                                            c.copy_from_slice(&sc_full_pair);
                                                        }
                                                    } else if eff_full_a > 0 {
                                                        for i in 0..4 {
                                                            let o = i * 8;
                                                            blend_const_shadow_2x2(
                                                                &mut d0_32[o..o + 8],
                                                                &mut d1_32[o..o + 8],
                                                                const_sp,
                                                                const_inv,
                                                                &mut prev_dst_key,
                                                                &mut prev_dst_valid,
                                                                &mut prev_dst_out,
                                                            );
                                                        }
                                                    }
                                                    continue;
                                                }
                                                for i in 0..4 {
                                                    let s3 = s16[i * 4 + 3];
                                                    if s3 == 0 {
                                                        continue;
                                                    }
                                                    let o = i * 8;
                                                    if s3 == 255 {
                                                        if eff_full_a == 255 {
                                                            d0_32[o..o + 8].copy_from_slice(&sc_full_pair);
                                                            d1_32[o..o + 8].copy_from_slice(&sc_full_pair);
                                                        } else if eff_full_a > 0 {
                                                            blend_const_shadow_2x2(
                                                                &mut d0_32[o..o + 8],
                                                                &mut d1_32[o..o + 8],
                                                                const_sp,
                                                                const_inv,
                                                                &mut prev_dst_key,
                                                                &mut prev_dst_valid,
                                                                &mut prev_dst_out,
                                                            );
                                                        }
                                                    } else {
                                                        let sa = if ba_u8 == 255 {
                                                            s3.min(sc_a)
                                                        } else {
                                                            div255(u32::from(s3) * ba).min(sc_a)
                                                        };
                                                        if sa == 255 {
                                                            let p32 = u32::from_le_bytes([sc[0], sc[1], sc[2], 255]) as u64;
                                                            let p64 = (p32 | (p32 << 32)).to_le_bytes();
                                                            d0_32[o..o + 8].copy_from_slice(&p64);
                                                            d1_32[o..o + 8].copy_from_slice(&p64);
                                                        } else if sa > 0 {
                                                            let a64 = u64::from(sa);
                                                            let sp = rgba_to_lanes([sc[0], sc[1], sc[2], sa]) * a64;
                                                            blend_over_2x2(&mut d0_32[o..o + 8], &mut d1_32[o..o + 8], sp, 255 - a64);
                                                        }
                                                    }
                                                }
                                            }
                                            for (s, (d0p, d1p)) in s_chunks.remainder().chunks_exact(4).zip(
                                                d0_chunks
                                                    .into_remainder()
                                                    .chunks_exact_mut(8)
                                                    .zip(d1_chunks.into_remainder().chunks_exact_mut(8)),
                                            ) {
                                                let s3 = s[3];
                                                if s3 == 0 {
                                                    continue;
                                                }
                                                if s3 == 255 {
                                                    if eff_full_a == 255 {
                                                        d0p.copy_from_slice(&sc_full_pair);
                                                        d1p.copy_from_slice(&sc_full_pair);
                                                    } else if eff_full_a > 0 {
                                                        blend_const_shadow_2x2(
                                                            d0p,
                                                            d1p,
                                                            const_sp,
                                                            const_inv,
                                                            &mut prev_dst_key,
                                                            &mut prev_dst_valid,
                                                            &mut prev_dst_out,
                                                        );
                                                    }
                                                } else {
                                                    let sa = if ba_u8 == 255 {
                                                        s3.min(sc_a)
                                                    } else {
                                                        div255(u32::from(s3) * ba).min(sc_a)
                                                    };
                                                    if sa == 255 {
                                                        let p32 = u32::from_le_bytes([sc[0], sc[1], sc[2], 255]) as u64;
                                                        let p64 = (p32 | (p32 << 32)).to_le_bytes();
                                                        d0p.copy_from_slice(&p64);
                                                        d1p.copy_from_slice(&p64);
                                                    } else if sa > 0 {
                                                        let a64 = u64::from(sa);
                                                        let sp = rgba_to_lanes([sc[0], sc[1], sc[2], sa]) * a64;
                                                        blend_over_2x2(d0p, d1p, sp, 255 - a64);
                                                    }
                                                }
                                            }
                                            if has_tail {
                                                let s3 = src_row[tail_px * 4 + 3];
                                                if s3 != 0 {
                                                    let off = tail_start * 4;
                                                    apply_shadow_px(&mut dst0[off..off + 4], s3, sc, sc_zero, sc_full, eff_full_a, const_sp, const_inv, ba, ba_u8, true);
                                                    apply_shadow_px(&mut dst1[off..off + 4], s3, sc, sc_zero, sc_full, eff_full_a, const_sp, const_inv, ba, ba_u8, true);
                                                }
                                            }
                                            y += 2;
                                        } else {
                                            let drow_start = (y as usize * dst_stride + dx0) * 4;
                                            let dst_row = &mut self.pixels[drow_start..drow_start + count * 4];
                                            let mut px_fp = px_start_fp;
                                            for d in dst_row.chunks_exact_mut(4) {
                                                let px = (px_fp >> 16).clamp(sx_min, sx_max) as usize * 4;
                                                px_fp += dpx_dx;
                                                apply_shadow_px(d, src_row[px + 3], sc, sc_zero, sc_full, eff_full_a, const_sp, const_inv, ba, ba_u8, true);
                                            }
                                            y += 1;
                                        }
                                    }
                                } else {
                                    for y in ys {
                                        let Some(py) = row_py(y) else {
                                            continue;
                                        };
                                        let srow_start = py * src_stride * 4;
                                        let src_row =
                                            &src_rgba[srow_start..srow_start + src_stride * 4];
                                        let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                                        let dst_row =
                                            &mut self.pixels[drow_start..drow_start + count * 4];
                                        let mut px_fp = px_start_fp;
                                        for d in dst_row.chunks_exact_mut(4) {
                                            let px =
                                                (px_fp >> 16).clamp(sx_min, sx_max) as usize * 4;
                                            px_fp += dpx_dx;
                                            apply_shadow_px(
                                                d,
                                                src_row[px + 3],
                                                sc,
                                                sc_zero,
                                                sc_full,
                                                eff_full_a,
                                                const_sp,
                                                const_inv,
                                                ba,
                                                ba_u8,
                                                blend_enabled,
                                            );
                                        }
                                    }
                                }
                                crate::profile::record(t_sh, "gfx.blit_shaded.ShadowBlend_fast", area_px);
                                return;
                            }
                            PreparedShader::ForceFullAlpha if !add_blend => {
                                let br = u32::from(blend[0]);
                                let bg = u32::from(blend[1]);
                                let bb = u32::from(blend[2]);
                                let untinted = blend == [255, 255, 255, 255];
                                for y in ys {
                                    let Some(py) = row_py(y) else {
                                        continue;
                                    };
                                    let srow_start = py * src_stride * 4;
                                    let src_row = &src_rgba[srow_start..srow_start + src_stride * 4];
                                    let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                                    let dst_row = &mut self.pixels[drow_start..drow_start + count * 4];
                                    let mut px_fp = px_start_fp;
                                    for d in dst_row.chunks_exact_mut(4) {
                                        let px = (px_fp >> 16).clamp(sx_min, sx_max) as usize * 4;
                                        px_fp += dpx_dx;
                                        let s = &src_row[px..px + 4];
                                        let sa = if ba_u8 == 255 {
                                            s[3]
                                        } else {
                                            div255(u32::from(s[3]) * ba)
                                        };
                                        if sa == 0 {
                                            if !blend_enabled {
                                                d.copy_from_slice(&[0, 0, 0, 0]);
                                            }
                                            continue;
                                        }
                                        if untinted {
                                            d[0] = s[0];
                                            d[1] = s[1];
                                            d[2] = s[2];
                                            d[3] = 255;
                                        } else {
                                            d[0] = div255(u32::from(s[0]) * br);
                                            d[1] = div255(u32::from(s[1]) * bg);
                                            d[2] = div255(u32::from(s[2]) * bb);
                                            d[3] = 255;
                                        }
                                    }
                                }
                                crate::profile::record(t_sh, "gfx.blit_shaded.ForceFullAlpha_fast", area_px);
                                return;
                            }
                            PreparedShader::ForceColour { rgb } => {
                                let fc = *rgb;
                                let c_full = [fc[0], fc[1], fc[2], ba_u8];
                                let ba64 = u64::from(ba_u8);
                                let const_sp = rgba_to_lanes(c_full) * ba64;
                                let const_inv = 255 - ba64;
                                let add_full = [
                                    div255(u32::from(fc[0]) * ba),
                                    div255(u32::from(fc[1]) * ba),
                                    div255(u32::from(fc[2]) * ba),
                                    div255(ba * ba),
                                ];
                                for y in ys {
                                    let Some(py) = row_py(y) else {
                                        continue;
                                    };
                                    let srow_start = py * src_stride * 4;
                                    let src_row = &src_rgba[srow_start..srow_start + src_stride * 4];
                                    let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                                    let dst_row = &mut self.pixels[drow_start..drow_start + count * 4];
                                    let mut px_fp = px_start_fp;
                                    if add_blend {
                                        for d in dst_row.chunks_exact_mut(4) {
                                            let px = (px_fp >> 16).clamp(sx_min, sx_max) as usize * 4;
                                            px_fp += dpx_dx;
                                            let s3 = src_row[px + 3];
                                            if s3 == 0 {
                                                continue;
                                            }
                                            if s3 == 255 {
                                                if ba_u8 > 0 {
                                                    d[0] = d[0].saturating_add(add_full[0]);
                                                    d[1] = d[1].saturating_add(add_full[1]);
                                                    d[2] = d[2].saturating_add(add_full[2]);
                                                    d[3] = d[3].saturating_add(add_full[3]);
                                                }
                                            } else {
                                                let a = u32::from(s3);
                                                let oa = if ba_u8 == 255 {
                                                    a
                                                } else {
                                                    u32::from(div255(a * ba))
                                                };
                                                if oa > 0 {
                                                    let pr = u32::from(div255(u32::from(fc[0]) * a));
                                                    let pg = u32::from(div255(u32::from(fc[1]) * a));
                                                    let pb = u32::from(div255(u32::from(fc[2]) * a));
                                                    d[0] = d[0].saturating_add(div255(pr * oa));
                                                    d[1] = d[1].saturating_add(div255(pg * oa));
                                                    d[2] = d[2].saturating_add(div255(pb * oa));
                                                    d[3] = d[3].saturating_add(div255(oa * oa));
                                                }
                                            }
                                        }
                                    } else {
                                        for d in dst_row.chunks_exact_mut(4) {
                                            let px = (px_fp >> 16).clamp(sx_min, sx_max) as usize * 4;
                                            px_fp += dpx_dx;
                                            let s3 = src_row[px + 3];
                                            if s3 == 0 {
                                                if !blend_enabled {
                                                    d.copy_from_slice(&[0, 0, 0, 0]);
                                                }
                                                continue;
                                            }
                                            if s3 == 255 {
                                                if !blend_enabled || ba_u8 == 255 {
                                                    d.copy_from_slice(&c_full);
                                                } else if ba_u8 > 0 {
                                                    blend_over_swar(d, const_sp, const_inv);
                                                }
                                            } else {
                                                let a = u32::from(s3);
                                                let oa = if ba_u8 == 255 {
                                                    s3
                                                } else {
                                                    div255(a * ba)
                                                };
                                                let pr = div255(u32::from(fc[0]) * a);
                                                let pg = div255(u32::from(fc[1]) * a);
                                                let pb = div255(u32::from(fc[2]) * a);
                                                if !blend_enabled || oa == 255 {
                                                    d[0] = pr;
                                                    d[1] = pg;
                                                    d[2] = pb;
                                                    d[3] = oa;
                                                } else if oa > 0 {
                                                    let a64 = u64::from(oa);
                                                    let sp = rgba_to_lanes([pr, pg, pb, oa]) * a64;
                                                    blend_over_swar(d, sp, 255 - a64);
                                                }
                                            }
                                        }
                                    }
                                }
                                crate::profile::record(t_sh, "gfx.blit_shaded.ForceColour_fast", area_px);
                                return;
                            }
                            PreparedShader::PalSwapper { entries } if !add_blend => {
                                let untinted = blend == [255, 255, 255, 255];
                                let [br, bg, bb] = [
                                    u32::from(blend[0]),
                                    u32::from(blend[1]),
                                    u32::from(blend[2]),
                                ];
                                let mut prev_raw: u32 = 0;
                                let mut prev_mapped = [0u8; 4];
                                for y in ys {
                                    let Some(py) = row_py(y) else {
                                        continue;
                                    };
                                    let srow_start = py * src_stride * 4;
                                    let src_row = &src_rgba[srow_start..srow_start + src_stride * 4];
                                    let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                                    let dst_row = &mut self.pixels[drow_start..drow_start + count * 4];
                                    let mut px_fp = px_start_fp;
                                    for d in dst_row.chunks_exact_mut(4) {
                                        let px = (px_fp >> 16).clamp(sx_min, sx_max) as usize * 4;
                                        px_fp += dpx_dx;
                                        let s = &src_row[px..px + 4];
                                        if s[3] == 0 {
                                            if !blend_enabled {
                                                d.copy_from_slice(&[0, 0, 0, 0]);
                                            }
                                            continue;
                                        }
                                        let raw = u32::from_le_bytes([s[0], s[1], s[2], s[3]]);
                                        let out = if raw == prev_raw {
                                            prev_mapped
                                        } else {
                                            let mut col = [s[0], s[1], s[2], s[3]];
                                            for &(src_c, dst_c) in entries {
                                                let dr = i32::from(col[0]) - i32::from(src_c[0]);
                                                let dg = i32::from(col[1]) - i32::from(src_c[1]);
                                                let db = i32::from(col[2]) - i32::from(src_c[2]);
                                                let da = i32::from(col[3]) - i32::from(src_c[3]);
                                                if dr * dr + dg * dg + db * db + da * da <= 1 {
                                                    col = dst_c;
                                                    break;
                                                }
                                            }
                                            let res = if untinted {
                                                col
                                            } else {
                                                [
                                                    div255(u32::from(col[0]) * br),
                                                    div255(u32::from(col[1]) * bg),
                                                    div255(u32::from(col[2]) * bb),
                                                    div255(u32::from(col[3]) * ba),
                                                ]
                                            };
                                            prev_raw = raw;
                                            prev_mapped = res;
                                            res
                                        };
                                        let oa = out[3];
                                        if !blend_enabled || oa == 255 {
                                            d.copy_from_slice(&out);
                                        } else if oa > 0 {
                                            let a64 = u64::from(oa);
                                            let sp = rgba_to_lanes(out) * a64;
                                            blend_over_swar(d, sp, 255 - a64);
                                        }
                                    }
                                }
                                crate::profile::record(t_sh, "gfx.blit_shaded.PalSwapper_fast", area_px);
                                return;
                            }
                            PreparedShader::PaletteMapper {
                                entries,
                                blend: pm_blend,
                                simple,
                            } if !add_blend => {
                                const ALPHA_MASK: u64 = 0xFF00_0000_FF00_0000;
                                let rgb_white = blend[0] == 255 && blend[1] == 255 && blend[2] == 255;
                                let [br, bg, bb] = [
                                    u32::from(blend[0]),
                                    u32::from(blend[1]),
                                    u32::from(blend[2]),
                                ];
                                let pm_t = *pm_blend;
                                let pm_inv = 1.0 - pm_t;
                                let is_simple = *simple;
                                let mut prev_key = u32::MAX;
                                let mut prev_rgb = [0u8; 3];
                                let mut cache_key = [u32::MAX; 256];
                                let mut cache_val = [[0u8; 3]; 256];

                                #[inline(always)]
                                fn lookup_pm(
                                    r: u8,
                                    g: u8,
                                    b: u8,
                                    entries: &[([u8; 3], [u8; 3])],
                                    is_simple: bool,
                                    pm_t: f32,
                                    pm_inv: f32,
                                    rgb_white: bool,
                                    br: u32,
                                    bg: u32,
                                    bb: u32,
                                    prev_key: &mut u32,
                                    prev_rgb: &mut [u8; 3],
                                    cache_key: &mut [u32; 256],
                                    cache_val: &mut [[u8; 3]; 256],
                                ) -> [u8; 3] {
                                    let key =
                                        u32::from(r) | (u32::from(g) << 8) | (u32::from(b) << 16);
                                    if key == *prev_key {
                                        return *prev_rgb;
                                    }
                                    let slot = (key.wrapping_mul(0x9E37_79B1) >> 24) as usize;
                                    let out = if cache_key[slot] == key {
                                        cache_val[slot]
                                    } else {
                                        let mut rgb = [r, g, b];
                                        let mut matched = false;
                                        for &(src_rgb, mapped_rgb) in entries {
                                            if r.abs_diff(src_rgb[0]) <= 1
                                                && g.abs_diff(src_rgb[1]) <= 1
                                                && b.abs_diff(src_rgb[2]) <= 1
                                            {
                                                rgb = if is_simple {
                                                    [
                                                        (f32::from(mapped_rgb[0]) * pm_inv
                                                            + f32::from(r) * pm_t)
                                                            .round()
                                                            .clamp(0.0, 255.0)
                                                            as u8,
                                                        (f32::from(mapped_rgb[1]) * pm_inv
                                                            + f32::from(g) * pm_t)
                                                            .round()
                                                            .clamp(0.0, 255.0)
                                                            as u8,
                                                        (f32::from(mapped_rgb[2]) * pm_inv
                                                            + f32::from(b) * pm_t)
                                                            .round()
                                                            .clamp(0.0, 255.0)
                                                            as u8,
                                                    ]
                                                } else {
                                                    mapped_rgb
                                                };
                                                matched = true;
                                                break;
                                            }
                                        }
                                        if !matched && !is_simple {
                                            rgb = [
                                                (f32::from(r) * pm_t)
                                                    .round()
                                                    .clamp(0.0, 255.0)
                                                    as u8,
                                                (f32::from(g) * pm_t)
                                                    .round()
                                                    .clamp(0.0, 255.0)
                                                    as u8,
                                                (f32::from(b) * pm_t)
                                                    .round()
                                                    .clamp(0.0, 255.0)
                                                    as u8,
                                            ];
                                        }
                                        let tinted = if rgb_white {
                                            rgb
                                        } else {
                                            [
                                                div255(u32::from(rgb[0]) * br),
                                                div255(u32::from(rgb[1]) * bg),
                                                div255(u32::from(rgb[2]) * bb),
                                            ]
                                        };
                                        cache_key[slot] = key;
                                        cache_val[slot] = tinted;
                                        tinted
                                    };
                                    *prev_key = key;
                                    *prev_rgb = out;
                                    out
                                }

                                #[inline(always)]
                                fn write_pm_px(
                                    d: &mut [u8],
                                    rgb: [u8; 3],
                                    s3: u8,
                                    ba: u32,
                                    ba_u8: u8,
                                    blend_enabled: bool,
                                ) {
                                    let oa = if ba_u8 == 255 {
                                        s3
                                    } else if s3 == 255 {
                                        ba_u8
                                    } else {
                                        div255(u32::from(s3) * ba)
                                    };
                                    if !blend_enabled || oa == 255 {
                                        d[0] = rgb[0];
                                        d[1] = rgb[1];
                                        d[2] = rgb[2];
                                        d[3] = oa;
                                    } else if oa > 0 {
                                        let a64 = u64::from(oa);
                                        let sp = rgba_to_lanes([rgb[0], rgb[1], rgb[2], oa]) * a64;
                                        blend_over_swar(d, sp, 255 - a64);
                                    }
                                }

                                let lead_2x = usize::from((px_start_fp & 0xFFFF) >= 32768);
                                let pairs_2x = count.saturating_sub(lead_2x) / 2;
                                let sx0_2x = (px_start_fp + (lead_2x as i64) * 32768) >> 16;
                                let is_2x_h = dpx_dx == 32768
                                    && pairs_2x > 0
                                    && (px_start_fp >> 16) >= sx_min
                                    && sx0_2x + pairs_2x as i64 <= sx_max + 1;

                                if is_1to1_h {
                                    let sx0 = (px_start_fp >> 16) as usize;
                                    for y in ys {
                                        let Some(py) = row_py(y) else {
                                            continue;
                                        };
                                        let s_start = (py * src_stride + sx0) * 4;
                                        let d_start = ((y as usize) * dst_stride + dx0) * 4;
                                        let src_row = &src_rgba[s_start..s_start + count * 4];
                                        let dst_row =
                                            &mut self.pixels[d_start..d_start + count * 4];
                                        let mut sc = src_row.chunks_exact(16);
                                        let mut dc = dst_row.chunks_exact_mut(16);
                                        for (s16, d16) in (&mut sc).zip(&mut dc) {
                                            let lo = u64::from_le_bytes(
                                                s16[0..8].try_into().unwrap(),
                                            );
                                            let hi = u64::from_le_bytes(
                                                s16[8..16].try_into().unwrap(),
                                            );
                                            if ((lo | hi) & ALPHA_MASK) == 0 {
                                                continue;
                                            }
                                            for i in 0..4 {
                                                let o = i * 4;
                                                let s3 = s16[o + 3];
                                                if s3 < 3 {
                                                    continue;
                                                }
                                                let rgb = lookup_pm(
                                                    s16[o],
                                                    s16[o + 1],
                                                    s16[o + 2],
                                                    entries,
                                                    is_simple,
                                                    pm_t,
                                                    pm_inv,
                                                    rgb_white,
                                                    br,
                                                    bg,
                                                    bb,
                                                    &mut prev_key,
                                                    &mut prev_rgb,
                                                    &mut cache_key,
                                                    &mut cache_val,
                                                );
                                                write_pm_px(
                                                    &mut d16[o..o + 4],
                                                    rgb,
                                                    s3,
                                                    ba,
                                                    ba_u8,
                                                    blend_enabled,
                                                );
                                            }
                                        }
                                        for (s, d) in sc
                                            .remainder()
                                            .chunks_exact(4)
                                            .zip(dc.into_remainder().chunks_exact_mut(4))
                                        {
                                            if s[3] < 3 {
                                                continue;
                                            }
                                            let rgb = lookup_pm(
                                                s[0],
                                                s[1],
                                                s[2],
                                                entries,
                                                is_simple,
                                                pm_t,
                                                pm_inv,
                                                rgb_white,
                                                br,
                                                bg,
                                                bb,
                                                &mut prev_key,
                                                &mut prev_rgb,
                                                &mut cache_key,
                                                &mut cache_val,
                                            );
                                            write_pm_px(d, rgb, s[3], ba, ba_u8, blend_enabled);
                                        }
                                    }
                                } else if is_2x_h {
                                    let sx0 = sx0_2x as usize;
                                    let lead_px = (px_start_fp >> 16).clamp(sx_min, sx_max) as usize;
                                    let tail_start = lead_2x + pairs_2x * 2;
                                    let has_tail = tail_start < count;
                                    let tail_px = if has_tail {
                                        ((px_start_fp + (tail_start as i64) * 32768) >> 16)
                                            .clamp(sx_min, sx_max)
                                            as usize
                                    } else {
                                        0
                                    };
                                    let mut y = ys.start;
                                    while y < ys.end {
                                        let Some(py) = row_py(y) else {
                                            y += 1;
                                            continue;
                                        };
                                        let srow_start = py * src_stride * 4;
                                        let src_row =
                                            &src_rgba[srow_start..srow_start + src_stride * 4];
                                        let src_mid = &src_row[sx0 * 4..(sx0 + pairs_2x) * 4];
                                        if y + 1 < ys.end && row_py(y + 1) == Some(py) {
                                            let d0_start = ((y as usize) * dst_stride + dx0) * 4;
                                            let split_at = ((y + 1) as usize) * dst_stride * 4;
                                            let (top, bot) = self.pixels.split_at_mut(split_at);
                                            let dst0 = &mut top[d0_start..d0_start + count * 4];
                                            let dst1 = &mut bot[dx0 * 4..dx0 * 4 + count * 4];
                                            if lead_2x == 1 {
                                                let s = &src_row[lead_px * 4..lead_px * 4 + 4];
                                                if s[3] >= 3 {
                                                    let rgb = lookup_pm(
                                                        s[0], s[1], s[2], entries, is_simple, pm_t,
                                                        pm_inv, rgb_white, br, bg, bb, &mut prev_key,
                                                        &mut prev_rgb, &mut cache_key, &mut cache_val,
                                                    );
                                                    write_pm_px(&mut dst0[0..4], rgb, s[3], ba, ba_u8, blend_enabled);
                                                    write_pm_px(&mut dst1[0..4], rgb, s[3], ba, ba_u8, blend_enabled);
                                                }
                                            }
                                            let d0_mid =
                                                &mut dst0[lead_2x * 4..tail_start * 4];
                                            let d1_mid =
                                                &mut dst1[lead_2x * 4..tail_start * 4];
                                            for (s, (dp0, dp1)) in src_mid.chunks_exact(4).zip(
                                                d0_mid
                                                    .chunks_exact_mut(8)
                                                    .zip(d1_mid.chunks_exact_mut(8)),
                                            ) {
                                                let s3 = s[3];
                                                if s3 < 3 {
                                                    continue;
                                                }
                                                let rgb = lookup_pm(
                                                    s[0], s[1], s[2], entries, is_simple, pm_t,
                                                    pm_inv, rgb_white, br, bg, bb, &mut prev_key,
                                                    &mut prev_rgb, &mut cache_key, &mut cache_val,
                                                );
                                                let oa = if ba_u8 == 255 {
                                                    s3
                                                } else if s3 == 255 {
                                                    ba_u8
                                                } else {
                                                    div255(u32::from(s3) * ba)
                                                };
                                                if !blend_enabled || oa == 255 {
                                                    let p32 = u32::from_ne_bytes([
                                                        rgb[0], rgb[1], rgb[2], oa,
                                                    ])
                                                        as u64;
                                                    let p64 = (p32 | (p32 << 32)).to_ne_bytes();
                                                    dp0.copy_from_slice(&p64);
                                                    dp1.copy_from_slice(&p64);
                                                } else if oa > 0 {
                                                    let a64 = u64::from(oa);
                                                    let sp =
                                                        rgba_to_lanes([rgb[0], rgb[1], rgb[2], oa])
                                                            * a64;
                                                    let inv = 255 - a64;
                                                    blend_over_2x2(dp0, dp1, sp, inv);
                                                }
                                            }
                                            if has_tail {
                                                let s = &src_row[tail_px * 4..tail_px * 4 + 4];
                                                if s[3] >= 3 {
                                                    let rgb = lookup_pm(
                                                        s[0], s[1], s[2], entries, is_simple, pm_t,
                                                        pm_inv, rgb_white, br, bg, bb, &mut prev_key,
                                                        &mut prev_rgb, &mut cache_key, &mut cache_val,
                                                    );
                                                    let o = tail_start * 4;
                                                    write_pm_px(&mut dst0[o..o + 4], rgb, s[3], ba, ba_u8, blend_enabled);
                                                    write_pm_px(&mut dst1[o..o + 4], rgb, s[3], ba, ba_u8, blend_enabled);
                                                }
                                            }
                                            y += 2;
                                        } else {
                                            let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                                            let dst_row =
                                                &mut self.pixels[drow_start..drow_start + count * 4];
                                            if lead_2x == 1 {
                                                let s = &src_row[lead_px * 4..lead_px * 4 + 4];
                                                if s[3] >= 3 {
                                                    let rgb = lookup_pm(
                                                        s[0], s[1], s[2], entries, is_simple, pm_t,
                                                        pm_inv, rgb_white, br, bg, bb, &mut prev_key,
                                                        &mut prev_rgb, &mut cache_key, &mut cache_val,
                                                    );
                                                    write_pm_px(&mut dst_row[0..4], rgb, s[3], ba, ba_u8, blend_enabled);
                                                }
                                            }
                                            let d_mid =
                                                &mut dst_row[lead_2x * 4..tail_start * 4];
                                            for (s, dp) in
                                                src_mid.chunks_exact(4).zip(d_mid.chunks_exact_mut(8))
                                            {
                                                let s3 = s[3];
                                                if s3 < 3 {
                                                    continue;
                                                }
                                                let rgb = lookup_pm(
                                                    s[0], s[1], s[2], entries, is_simple, pm_t,
                                                    pm_inv, rgb_white, br, bg, bb, &mut prev_key,
                                                    &mut prev_rgb, &mut cache_key, &mut cache_val,
                                                );
                                                let oa = if ba_u8 == 255 {
                                                    s3
                                                } else if s3 == 255 {
                                                    ba_u8
                                                } else {
                                                    div255(u32::from(s3) * ba)
                                                };
                                                if !blend_enabled || oa == 255 {
                                                    let p32 = u32::from_ne_bytes([
                                                        rgb[0], rgb[1], rgb[2], oa,
                                                    ])
                                                        as u64;
                                                    dp.copy_from_slice(
                                                        &(p32 | (p32 << 32)).to_ne_bytes(),
                                                    );
                                                } else if oa > 0 {
                                                    let a64 = u64::from(oa);
                                                    let sp =
                                                        rgba_to_lanes([rgb[0], rgb[1], rgb[2], oa])
                                                            * a64;
                                                    let inv = 255 - a64;
                                                    blend_over_swar(&mut dp[0..4], sp, inv);
                                                    blend_over_swar(&mut dp[4..8], sp, inv);
                                                }
                                            }
                                            if has_tail {
                                                let s = &src_row[tail_px * 4..tail_px * 4 + 4];
                                                if s[3] >= 3 {
                                                    let rgb = lookup_pm(
                                                        s[0], s[1], s[2], entries, is_simple, pm_t,
                                                        pm_inv, rgb_white, br, bg, bb, &mut prev_key,
                                                        &mut prev_rgb, &mut cache_key, &mut cache_val,
                                                    );
                                                    let o = tail_start * 4;
                                                    write_pm_px(&mut dst_row[o..o + 4], rgb, s[3], ba, ba_u8, blend_enabled);
                                                }
                                            }
                                            y += 1;
                                        }
                                    }
                                } else {
                                    for y in ys {
                                        let Some(py) = row_py(y) else {
                                            continue;
                                        };
                                        let srow_start = py * src_stride * 4;
                                        let src_row =
                                            &src_rgba[srow_start..srow_start + src_stride * 4];
                                        let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                                        let dst_row =
                                            &mut self.pixels[drow_start..drow_start + count * 4];
                                        let mut px_fp = px_start_fp;
                                        for d in dst_row.chunks_exact_mut(4) {
                                            let px =
                                                (px_fp >> 16).clamp(sx_min, sx_max) as usize * 4;
                                            px_fp += dpx_dx;
                                            let s3 = src_row[px + 3];
                                            if s3 < 3 {
                                                continue;
                                            }
                                            let rgb = lookup_pm(
                                                src_row[px],
                                                src_row[px + 1],
                                                src_row[px + 2],
                                                entries,
                                                is_simple,
                                                pm_t,
                                                pm_inv,
                                                rgb_white,
                                                br,
                                                bg,
                                                bb,
                                                &mut prev_key,
                                                &mut prev_rgb,
                                                &mut cache_key,
                                                &mut cache_val,
                                            );
                                            write_pm_px(d, rgb, s3, ba, ba_u8, blend_enabled);
                                        }
                                    }
                                }
                                crate::profile::record(
                                    t_sh,
                                    "gfx.blit_shaded.PaletteMapper_fast",
                                    area_px,
                                );
                                return;
                            }
                            PreparedShader::Lut {
                                strength,
                                tex,
                                region,
                            } if !add_blend => {
                                let lut_v = tex.as_view();
                                if lut_v.width == 512
                                    && lut_v.height == 512
                                    && *region == [0.0, 0.0, 512.0, 512.0]
                                {
                                    const ALPHA_MASK: u64 = 0xFF00_0000_FF00_0000;
                                    let s256 = (strength.clamp(0.0, 1.0) * 256.0).round() as u32;
                                    let inv_s256 = 256 - s256;
                                    let full_strength = s256 >= 256;
                                    let zero_strength = s256 == 0;
                                    let untinted = blend == [255, 255, 255, 255];
                                    let br = u32::from(blend[0]);
                                    let bg = u32::from(blend[1]);
                                    let bb = u32::from(blend[2]);
                                    let lut_rgba = lut_v.rgba;

                                    // Persistent cross-frame 8192-entry RGB LUT cache + 2-pixel pair & duplicate-row
                                    // fast paths: 100% bit-exact to full trilinear LUT sampling.
                                    LUT512_CACHE.with(|cell| {
                                        let mut cache = cell.borrow_mut();
                                        if !zero_strength {
                                            cache.prepare(lut_rgba, s256);
                                        }
                                        let Lut512Cache {
                                            keys: cache_key,
                                            vals: cache_val,
                                            ..
                                        } = &mut *cache;
                                        let mut prev_key = u32::MAX;
                                        let mut prev_val = 0u32;

                                        if is_1to1_h && untinted {
                                            let sx0 = (px_start_fp >> 16) as usize;
                                            let row_bytes = count * 4;
                                            let mut prev_opaque_row: Option<(usize, usize)> = None;
                                            for y in ys {
                                                let Some(py) = row_py(y) else {
                                                    continue;
                                                };
                                                let s_start = (py * src_stride + sx0) * 4;
                                                let d_start = (y as usize * dst_stride + dx0) * 4;
                                                if zero_strength {
                                                    let src_row = &src_rgba[s_start..s_start + row_bytes];
                                                    let dst_row =
                                                        &mut self.pixels[d_start..d_start + row_bytes];
                                                    if !blend_enabled {
                                                        dst_row.copy_from_slice(src_row);
                                                    } else {
                                                        let mut sc = src_row.chunks_exact(16);
                                                        let mut dc = dst_row.chunks_exact_mut(16);
                                                        for (s16, d16) in (&mut sc).zip(&mut dc) {
                                                            let lo = u64::from_le_bytes(s16[0..8].try_into().unwrap());
                                                            let hi = u64::from_le_bytes(s16[8..16].try_into().unwrap());
                                                            if (lo & hi & ALPHA_MASK) == ALPHA_MASK {
                                                                d16.copy_from_slice(s16);
                                                                continue;
                                                            }
                                                            if ((lo | hi) & ALPHA_MASK) == 0 {
                                                                continue;
                                                            }
                                                            for i in 0..4 {
                                                                let off = i * 4;
                                                                let s = &s16[off..off + 4];
                                                                let s3 = s[3];
                                                                if s3 == 255 {
                                                                    d16[off..off + 4].copy_from_slice(s);
                                                                } else if s3 > 0 {
                                                                    let a64 = u64::from(s3);
                                                                    let sp = rgba_to_lanes([s[0], s[1], s[2], s3]) * a64;
                                                                    blend_over_swar(&mut d16[off..off + 4], sp, 255 - a64);
                                                                }
                                                            }
                                                        }
                                                        for (s, d) in sc
                                                            .remainder()
                                                            .chunks_exact(4)
                                                            .zip(dc.into_remainder().chunks_exact_mut(4))
                                                        {
                                                            let s3 = s[3];
                                                            if s3 == 255 {
                                                                d.copy_from_slice(s);
                                                            } else if s3 > 0 {
                                                                let a64 = u64::from(s3);
                                                                let sp = rgba_to_lanes([s[0], s[1], s[2], s3]) * a64;
                                                                blend_over_swar(d, sp, 255 - a64);
                                                            }
                                                        }
                                                    }
                                                    continue;
                                                }
                                                if let Some((ps, pd)) = prev_opaque_row {
                                                    if s_start == ps
                                                        || src_rgba[s_start..s_start + row_bytes]
                                                            == src_rgba[ps..ps + row_bytes]
                                                    {
                                                        self.pixels.copy_within(pd..pd + row_bytes, d_start);
                                                        continue;
                                                    }
                                                }
                                                let src_row = &src_rgba[s_start..s_start + row_bytes];
                                                let dst_row =
                                                    &mut self.pixels[d_start..d_start + row_bytes];
                                                let mut alpha_and = ALPHA_MASK;
                                                let mut s_pairs = src_row.chunks_exact(8);
                                                let mut d_pairs = dst_row.chunks_exact_mut(8);
                                                for (s8, d8) in (&mut s_pairs).zip(&mut d_pairs) {
                                                    let pair = u64::from_le_bytes(s8.try_into().unwrap());
                                                    alpha_and &= pair;
                                                    let p0 = pair as u32;
                                                    let p1 = (pair >> 32) as u32;
                                                    if p0 == p1 {
                                                        let a = (p0 >> 24) as u8;
                                                        if blend_enabled && a == 0 {
                                                            continue;
                                                        }
                                                        let out_rgb = lookup_lut_u32(
                                                            p0 & 0x00FF_FFFF,
                                                            lut_rgba,
                                                            s256,
                                                            inv_s256,
                                                            full_strength,
                                                            cache_key,
                                                            cache_val,
                                                            &mut prev_key,
                                                            &mut prev_val,
                                                        );
                                                        if !blend_enabled || a == 255 {
                                                            let out32 = (out_rgb | (u32::from(a) << 24)) as u64;
                                                            d8.copy_from_slice(&(out32 | (out32 << 32)).to_le_bytes());
                                                        } else {
                                                            let a64 = u64::from(a);
                                                            let sp = rgba_to_lanes([
                                                                out_rgb as u8,
                                                                (out_rgb >> 8) as u8,
                                                                (out_rgb >> 16) as u8,
                                                                a,
                                                            ]) * a64;
                                                            let inv = 255 - a64;
                                                            blend_over_swar(&mut d8[0..4], sp, inv);
                                                            blend_over_swar(&mut d8[4..8], sp, inv);
                                                        }
                                                    } else if !blend_enabled || (pair & ALPHA_MASK) == ALPHA_MASK {
                                                        let o0 = lookup_lut_u32(
                                                            p0 & 0x00FF_FFFF,
                                                            lut_rgba,
                                                            s256,
                                                            inv_s256,
                                                            full_strength,
                                                            cache_key,
                                                            cache_val,
                                                            &mut prev_key,
                                                            &mut prev_val,
                                                        ) | (p0 & 0xFF00_0000);
                                                        let o1 = lookup_lut_u32(
                                                            p1 & 0x00FF_FFFF,
                                                            lut_rgba,
                                                            s256,
                                                            inv_s256,
                                                            full_strength,
                                                            cache_key,
                                                            cache_val,
                                                            &mut prev_key,
                                                            &mut prev_val,
                                                        ) | (p1 & 0xFF00_0000);
                                                        d8.copy_from_slice(&((o0 as u64) | ((o1 as u64) << 32)).to_le_bytes());
                                                    } else {
                                                        let a0 = (p0 >> 24) as u8;
                                                        if a0 != 0 {
                                                            let o0 = lookup_lut_u32(
                                                                p0 & 0x00FF_FFFF,
                                                                lut_rgba,
                                                                s256,
                                                                inv_s256,
                                                                full_strength,
                                                                cache_key,
                                                                cache_val,
                                                                &mut prev_key,
                                                                &mut prev_val,
                                                            );
                                                            if a0 == 255 {
                                                                d8[0..4].copy_from_slice(&(o0 | 0xFF00_0000).to_le_bytes());
                                                            } else {
                                                                let a64 = u64::from(a0);
                                                                let sp = rgba_to_lanes([
                                                                    o0 as u8,
                                                                    (o0 >> 8) as u8,
                                                                    (o0 >> 16) as u8,
                                                                    a0,
                                                                ]) * a64;
                                                                blend_over_swar(&mut d8[0..4], sp, 255 - a64);
                                                            }
                                                        }
                                                        let a1 = (p1 >> 24) as u8;
                                                        if a1 != 0 {
                                                            let o1 = lookup_lut_u32(
                                                                p1 & 0x00FF_FFFF,
                                                                lut_rgba,
                                                                s256,
                                                                inv_s256,
                                                                full_strength,
                                                                cache_key,
                                                                cache_val,
                                                                &mut prev_key,
                                                                &mut prev_val,
                                                            );
                                                            if a1 == 255 {
                                                                d8[4..8].copy_from_slice(&(o1 | 0xFF00_0000).to_le_bytes());
                                                            } else {
                                                                let a64 = u64::from(a1);
                                                                let sp = rgba_to_lanes([
                                                                    o1 as u8,
                                                                    (o1 >> 8) as u8,
                                                                    (o1 >> 16) as u8,
                                                                    a1,
                                                                ]) * a64;
                                                                blend_over_swar(&mut d8[4..8], sp, 255 - a64);
                                                            }
                                                        }
                                                    }
                                                }
                                                let s_rem = s_pairs.remainder();
                                                let d_rem = d_pairs.into_remainder();
                                                if s_rem.len() == 4 {
                                                    let p = u32::from_le_bytes(s_rem.try_into().unwrap());
                                                    let a = (p >> 24) as u8;
                                                    if a != 255 {
                                                        alpha_and = 0;
                                                    }
                                                    if !(blend_enabled && a == 0) {
                                                        let o = lookup_lut_u32(
                                                            p & 0x00FF_FFFF,
                                                            lut_rgba,
                                                            s256,
                                                            inv_s256,
                                                            full_strength,
                                                            cache_key,
                                                            cache_val,
                                                            &mut prev_key,
                                                            &mut prev_val,
                                                        );
                                                        if !blend_enabled || a == 255 {
                                                            d_rem.copy_from_slice(
                                                                &(o | (u32::from(a) << 24)).to_le_bytes(),
                                                            );
                                                        } else {
                                                            let a64 = u64::from(a);
                                                            let sp = rgba_to_lanes([
                                                                o as u8,
                                                                (o >> 8) as u8,
                                                                (o >> 16) as u8,
                                                                a,
                                                            ]) * a64;
                                                            blend_over_swar(d_rem, sp, 255 - a64);
                                                        }
                                                    }
                                                }
                                                prev_opaque_row = if !blend_enabled || alpha_and == ALPHA_MASK {
                                                    Some((s_start, d_start))
                                                } else {
                                                    None
                                                };
                                            }
                                        } else {
                                            for y in ys {
                                                let Some(py) = row_py(y) else {
                                                    continue;
                                                };
                                                let srow_start = py * src_stride * 4;
                                                let src_row =
                                                    &src_rgba[srow_start..srow_start + src_stride * 4];
                                                let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                                                let dst_row =
                                                    &mut self.pixels[drow_start..drow_start + count * 4];
                                                let mut px_fp = px_start_fp;
                                                for d in dst_row.chunks_exact_mut(4) {
                                                    let px = (px_fp >> 16).clamp(sx_min, sx_max)
                                                        as usize
                                                        * 4;
                                                    px_fp += dpx_dx;
                                                    let s = &src_row[px..px + 4];
                                                    let s3 = s[3];
                                                    if blend_enabled && s3 == 0 {
                                                        continue;
                                                    }
                                                    let [r, g, b] = if zero_strength {
                                                        [s[0], s[1], s[2]]
                                                    } else {
                                                        let key = u32::from(s[0])
                                                            | (u32::from(s[1]) << 8)
                                                            | (u32::from(s[2]) << 16);
                                                        let o = lookup_lut_u32(
                                                            key,
                                                            lut_rgba,
                                                            s256,
                                                            inv_s256,
                                                            full_strength,
                                                            cache_key,
                                                            cache_val,
                                                            &mut prev_key,
                                                            &mut prev_val,
                                                        );
                                                        [o as u8, (o >> 8) as u8, (o >> 16) as u8]
                                                    };
                                                    let (or, og, ob, oa) = if untinted {
                                                        (r, g, b, s3)
                                                    } else {
                                                        (
                                                            div255(u32::from(r) * br),
                                                            div255(u32::from(g) * bg),
                                                            div255(u32::from(b) * bb),
                                                            div255(u32::from(s3) * ba),
                                                        )
                                                    };
                                                    if !blend_enabled || oa == 255 {
                                                        d[0] = or;
                                                        d[1] = og;
                                                        d[2] = ob;
                                                        d[3] = oa;
                                                    } else if oa > 0 {
                                                        let a64 = u64::from(oa);
                                                        let sp =
                                                            rgba_to_lanes([or, og, ob, oa]) * a64;
                                                        blend_over_swar(d, sp, 255 - a64);
                                                    }
                                                }
                                            }
                                        }
                                    });
                                    crate::profile::record(t_sh, "gfx.blit_shaded.Lut512_fast", area_px);
                                    return;
                                }
                            }
                            PreparedShader::Tower {
                                rotation,
                                height,
                                scale,
                                texel_x,
                                face,
                                blend_col,
                            } if !add_blend
                                && !self.raster.linear
                                && image.width > 0
                                && image.height > 0 =>
                            {
                                #[derive(Clone, Copy)]
                                struct TowerCol {
                                    cu_off: u32,
                                    k_rgb: [u16; 3],
                                    add_rgb: [u16; 3],
                                    edge_idx: u16,
                                }
                                const NO_EDGE: u16 = u16::MAX;
                                let img_w_f = image.width as f64;
                                let img_h_f = image.height as f64;
                                let inv_img_w = 1.0 / img_w_f;
                                let inv_img_h = 1.0 / img_h_f;
                                let max_x = image.width - 1;
                                let max_y = image.height - 1;
                                let u_to_off = |u: f64| -> usize {
                                    ((u.rem_euclid(1.0) * img_w_f).floor() as i64)
                                        .clamp(0, max_x as i64) as usize
                                        * 4
                                };
                                let tint_r = f32::from(blend[0]) / 255.0;
                                let tint_g = f32::from(blend[1]) / 255.0;
                                let tint_b = f32::from(blend[2]) / 255.0;
                                let mut cols = Vec::with_capacity(count);
                                let mut edges: Vec<[usize; 6]> = Vec::new();
                                let mut zero_rgbs: Vec<[u8; 3]> = if !blend_enabled {
                                    Vec::with_capacity(count)
                                } else {
                                    Vec::new()
                                };
                                for i in 0..count {
                                    let sample_x = tx_from_lx(lx_at(x_start + i as i32));
                                    let uu = ((sample_x * inv_img_w * 2.0 - 1.0) * *scale)
                                        .clamp(-1.0, 1.0);
                                    let cosine = (-uu).acos() / std::f64::consts::PI;
                                    let cu = (cosine * 0.5 - 0.5 + *rotation).rem_euclid(1.0);
                                    let cu_off = u_to_off(cu) as u32;
                                    let edge_idx =
                                        if uu.abs() >= 0.985 && edges.len() < u16::MAX as usize {
                                            let uoff = if uu > 0.0 { 0.0 } else { -0.5 };
                                            let tx = if uu > 0.0 {
                                                -1.0 / *texel_x
                                            } else {
                                                1.0 / *texel_x
                                            };
                                            let idx = edges.len() as u16;
                                            edges.push([
                                                u_to_off(*rotation + uoff + tx * 2.0),
                                                u_to_off(*rotation + uoff),
                                                u_to_off(*rotation + uoff + tx * 1.0),
                                                u_to_off(*rotation + uoff + tx * 2.0),
                                                u_to_off(*rotation + uoff + tx * 4.0),
                                                u_to_off(*rotation + uoff + tx * 6.0),
                                            ]);
                                            idx
                                        } else {
                                            NO_EDGE
                                        };
                                    let cb = ((uu.abs().powi(3) * 0.5) * 10.0).floor() / 10.0;
                                    let cb_f = cb as f32;
                                    let bf = if *face < 1 {
                                        (cb * 2.0 + (1.0 - cb * 2.0) * uu.abs()) as f32
                                    } else {
                                        1.0
                                    };
                                    let add_norm = [
                                        blend_col[0] * cb_f * bf,
                                        blend_col[1] * cb_f * bf,
                                        blend_col[2] * cb_f * bf,
                                    ];
                                    if !blend_enabled {
                                        zero_rgbs.push([
                                            (add_norm[0].clamp(0.0, 1.0) * 255.0).round() as u8,
                                            (add_norm[1].clamp(0.0, 1.0) * 255.0).round() as u8,
                                            (add_norm[2].clamp(0.0, 1.0) * 255.0).round() as u8,
                                        ]);
                                    }
                                    let base_k = ((1.0 - cb_f) * bf * 256.0).max(0.0);
                                    cols.push(TowerCol {
                                        cu_off,
                                        k_rgb: [
                                            ((base_k * tint_r).round() as u32)
                                                .min(u16::MAX as u32) as u16,
                                            ((base_k * tint_g).round() as u32)
                                                .min(u16::MAX as u32) as u16,
                                            ((base_k * tint_b).round() as u32)
                                                .min(u16::MAX as u32) as u16,
                                        ],
                                        add_rgb: [
                                            ((add_norm[0].max(0.0) * 255.0 * 256.0 + 128.0) as u32)
                                                .min(u16::MAX as u32) as u16,
                                            ((add_norm[1].max(0.0) * 255.0 * 256.0 + 128.0) as u32)
                                                .min(u16::MAX as u32) as u16,
                                            ((add_norm[2].max(0.0) * 255.0 * 256.0 + 128.0) as u32)
                                                .min(u16::MAX as u32) as u16,
                                        ],
                                        edge_idx,
                                    });
                                }
                                let face_val = *face;

                                let row_cv = |y: i32| -> Option<usize> {
                                    let ly = (rel_ty + (f64::from(y) + 0.5) * id) / style.scale[1];
                                    if !(0.0..dh).contains(&ly) {
                                        return None;
                                    }
                                    let ty = if same_v { sy + ly } else { sy + ly * scale_v };
                                    let py_i = ty.floor() as i64;
                                    if py_i < sy_min || py_i > sy_max {
                                        return None;
                                    }
                                    let cv = (ty * inv_img_h - *height).rem_euclid(1.0);
                                    Some(
                                        ((cv * img_h_f).floor() as i64)
                                            .clamp(0, max_y as i64) as usize,
                                    )
                                };

                                #[inline(always)]
                                fn eval_edge_sample(
                                    src_row: &[u8],
                                    eo: &[usize; 6],
                                    face_val: i32,
                                ) -> [u8; 4] {
                                    let e0 = &src_row[eo[0]..eo[0] + 4];
                                    let mut cur = [
                                        f32::from(e0[0]) / 255.0,
                                        f32::from(e0[1]) / 255.0,
                                        f32::from(e0[2]) / 255.0,
                                        f32::from(e0[3]) / 255.0,
                                    ];
                                    for &off in &eo[1..6] {
                                        let en = &src_row[off..off + 4];
                                        let nxt = [
                                            f32::from(en[0]) / 255.0,
                                            f32::from(en[1]) / 255.0,
                                            f32::from(en[2]) / 255.0,
                                            f32::from(en[3]) / 255.0,
                                        ];
                                        let m = if face_val == 1 { nxt[3] } else { cur[3] };
                                        let inv = 1.0 - m;
                                        for c in 0..4 {
                                            cur[c] = cur[c] * inv + nxt[c] * m;
                                        }
                                    }
                                    [
                                        (cur[0].clamp(0.0, 1.0) * 255.0).round() as u8,
                                        (cur[1].clamp(0.0, 1.0) * 255.0).round() as u8,
                                        (cur[2].clamp(0.0, 1.0) * 255.0).round() as u8,
                                        (cur[3].clamp(0.0, 1.0) * 255.0).round() as u8,
                                    ]
                                }

                                // Build contiguous runs of destination rows sharing the same source row.
                                let mut runs: Vec<(i32, i32, usize)> =
                                    Vec::with_capacity((ys.end - ys.start) as usize);
                                for y in ys {
                                    let Some(cv_px) = row_cv(y) else {
                                        continue;
                                    };
                                    if let Some(last) = runs.last_mut() {
                                        if last.1 == y && last.2 == cv_px {
                                            last.1 = y + 1;
                                            continue;
                                        }
                                    }
                                    runs.push((y, y + 1, cv_px));
                                }

                                let first_inner = cols
                                    .iter()
                                    .position(|c| c.edge_idx == NO_EDGE)
                                    .unwrap_or(count);
                                let last_inner = cols
                                    .iter()
                                    .rposition(|c| c.edge_idx == NO_EDGE)
                                    .map_or(first_inner, |p| p + 1);
                                let split_edges = first_inner <= last_inner
                                    && cols[first_inner..last_inner]
                                        .iter()
                                        .all(|c| c.edge_idx == NO_EDGE);

                                let dst_raw = SendMutPixels {
                                    ptr: self.pixels.as_mut_ptr(),
                                    len: self.pixels.len(),
                                };
                                let row_bytes = count * 4;
                                let src_row_bytes = src_stride * 4;
                                let cols_ref = cols.as_slice();
                                let edges_ref = edges.as_slice();
                                let zero_ref = zero_rgbs.as_slice();
                                let runs_ref = runs.as_slice();
                                let full_alpha_tint = ba_u8 == 255;

                                let process_runs = |r_start: usize, r_end: usize| {
                                    for &(y0, y1, cv_px) in &runs_ref[r_start..r_end] {
                                        let srow_start = cv_px * src_row_bytes;
                                        let src_row =
                                            &src_rgba[srow_start..srow_start + src_row_bytes];
                                        if blend_enabled && full_alpha_tint && y1 - y0 == 2 && split_edges {
                                            let d0_off = ((y0 as usize) * dst_stride + dx0) * 4;
                                            let d1_off = (((y0 + 1) as usize) * dst_stride + dx0) * 4;
                                            // SAFETY: Every run has strictly disjoint y ranges,
                                            // and y0 != y0 + 1 so dst0 and dst1 never alias.
                                            let dst0 = unsafe { dst_raw.row_slice_mut(d0_off, row_bytes) };
                                            let dst1 = unsafe { dst_raw.row_slice_mut(d1_off, row_bytes) };

                                            let inner_cols = &cols_ref[first_inner..last_inner];
                                            let d0_in = &mut dst0[first_inner * 4..last_inner * 4];
                                            let d1_in = &mut dst1[first_inner * 4..last_inner * 4];
                                            for (col, (d0, d1)) in inner_cols.iter().zip(
                                                d0_in
                                                    .chunks_exact_mut(4)
                                                    .zip(d1_in.chunks_exact_mut(4)),
                                            ) {
                                                let off = col.cu_off as usize;
                                                let sa = src_row[off + 3];
                                                if sa == 0 {
                                                    continue;
                                                }
                                                let r = ((u32::from(src_row[off])
                                                    * u32::from(col.k_rgb[0])
                                                    + u32::from(col.add_rgb[0]))
                                                    >> 8)
                                                    .min(255)
                                                    as u8;
                                                let g = ((u32::from(src_row[off + 1])
                                                    * u32::from(col.k_rgb[1])
                                                    + u32::from(col.add_rgb[1]))
                                                    >> 8)
                                                    .min(255)
                                                    as u8;
                                                let b = ((u32::from(src_row[off + 2])
                                                    * u32::from(col.k_rgb[2])
                                                    + u32::from(col.add_rgb[2]))
                                                    >> 8)
                                                    .min(255)
                                                    as u8;
                                                if sa == 255 {
                                                    let px = [r, g, b, 255];
                                                    d0.copy_from_slice(&px);
                                                    d1.copy_from_slice(&px);
                                                } else {
                                                    let a64 = u64::from(sa);
                                                    let sp = rgba_to_lanes([r, g, b, sa]) * a64;
                                                    let inv = 255 - a64;
                                                    blend_over_swar(d0, sp, inv);
                                                    blend_over_swar(d1, sp, inv);
                                                }
                                            }
                                            for range in [0..first_inner, last_inner..count] {
                                                for i in range {
                                                    let col = cols_ref[i];
                                                    let off = col.cu_off as usize;
                                                    let mut alb = [
                                                        src_row[off],
                                                        src_row[off + 1],
                                                        src_row[off + 2],
                                                        src_row[off + 3],
                                                    ];
                                                    if alb[3] == 0 {
                                                        if col.edge_idx != NO_EDGE {
                                                            alb = eval_edge_sample(
                                                                src_row,
                                                                &edges_ref[col.edge_idx as usize],
                                                                face_val,
                                                            );
                                                        }
                                                        if alb[3] == 0 {
                                                            continue;
                                                        }
                                                    }
                                                    let r = ((u32::from(alb[0])
                                                        * u32::from(col.k_rgb[0])
                                                        + u32::from(col.add_rgb[0]))
                                                        >> 8)
                                                        .min(255)
                                                        as u8;
                                                    let g = ((u32::from(alb[1])
                                                        * u32::from(col.k_rgb[1])
                                                        + u32::from(col.add_rgb[1]))
                                                        >> 8)
                                                        .min(255)
                                                        as u8;
                                                    let b = ((u32::from(alb[2])
                                                        * u32::from(col.k_rgb[2])
                                                        + u32::from(col.add_rgb[2]))
                                                        >> 8)
                                                        .min(255)
                                                        as u8;
                                                    let oa = alb[3];
                                                    let o = i * 4;
                                                    if oa == 255 {
                                                        let px = [r, g, b, 255];
                                                        dst0[o..o + 4].copy_from_slice(&px);
                                                        dst1[o..o + 4].copy_from_slice(&px);
                                                    } else {
                                                        let a64 = u64::from(oa);
                                                        let sp = rgba_to_lanes([r, g, b, oa]) * a64;
                                                        let inv = 255 - a64;
                                                        blend_over_swar(&mut dst0[o..o + 4], sp, inv);
                                                        blend_over_swar(&mut dst1[o..o + 4], sp, inv);
                                                    }
                                                }
                                            }
                                        } else if !blend_enabled {
                                            let d0_off = ((y0 as usize) * dst_stride + dx0) * 4;
                                            let dst0 = unsafe { dst_raw.row_slice_mut(d0_off, row_bytes) };
                                            for (idx, (col, d)) in cols_ref
                                                .iter()
                                                .zip(dst0.chunks_exact_mut(4))
                                                .enumerate()
                                            {
                                                let off = col.cu_off as usize;
                                                let mut alb = [
                                                    src_row[off],
                                                    src_row[off + 1],
                                                    src_row[off + 2],
                                                    src_row[off + 3],
                                                ];
                                                let mut oa = if full_alpha_tint {
                                                    alb[3]
                                                } else {
                                                    div255(u32::from(alb[3]) * ba)
                                                };
                                                if oa == 0 {
                                                    if col.edge_idx != NO_EDGE {
                                                        alb = eval_edge_sample(
                                                            src_row,
                                                            &edges_ref[col.edge_idx as usize],
                                                            face_val,
                                                        );
                                                        oa = if full_alpha_tint {
                                                            alb[3]
                                                        } else {
                                                            div255(u32::from(alb[3]) * ba)
                                                        };
                                                    }
                                                    if oa == 0 {
                                                        let z = zero_ref[idx];
                                                        d[0] = z[0];
                                                        d[1] = z[1];
                                                        d[2] = z[2];
                                                        d[3] = 0;
                                                        continue;
                                                    }
                                                }
                                                d[0] = ((u32::from(alb[0])
                                                    * u32::from(col.k_rgb[0])
                                                    + u32::from(col.add_rgb[0]))
                                                    >> 8)
                                                    .min(255)
                                                    as u8;
                                                d[1] = ((u32::from(alb[1])
                                                    * u32::from(col.k_rgb[1])
                                                    + u32::from(col.add_rgb[1]))
                                                    >> 8)
                                                    .min(255)
                                                    as u8;
                                                d[2] = ((u32::from(alb[2])
                                                    * u32::from(col.k_rgb[2])
                                                    + u32::from(col.add_rgb[2]))
                                                    >> 8)
                                                    .min(255)
                                                    as u8;
                                                d[3] = oa;
                                            }
                                            for yy in (y0 + 1)..y1 {
                                                let doff = ((yy as usize) * dst_stride + dx0) * 4;
                                                let dst_y = unsafe { dst_raw.row_slice_mut(doff, row_bytes) };
                                                dst_y.copy_from_slice(dst0);
                                            }
                                        } else {
                                            for yy in y0..y1 {
                                                let doff = ((yy as usize) * dst_stride + dx0) * 4;
                                                let dst_row = unsafe { dst_raw.row_slice_mut(doff, row_bytes) };
                                                for (col, d) in
                                                    cols_ref.iter().zip(dst_row.chunks_exact_mut(4))
                                                {
                                                    let off = col.cu_off as usize;
                                                    let mut alb = [
                                                        src_row[off],
                                                        src_row[off + 1],
                                                        src_row[off + 2],
                                                        src_row[off + 3],
                                                    ];
                                                    let mut oa = if full_alpha_tint {
                                                        alb[3]
                                                    } else {
                                                        div255(u32::from(alb[3]) * ba)
                                                    };
                                                    if oa == 0 {
                                                        if col.edge_idx != NO_EDGE {
                                                            alb = eval_edge_sample(
                                                                src_row,
                                                                &edges_ref[col.edge_idx as usize],
                                                                face_val,
                                                            );
                                                            oa = if full_alpha_tint {
                                                                alb[3]
                                                            } else {
                                                                div255(u32::from(alb[3]) * ba)
                                                            };
                                                        }
                                                        if oa == 0 {
                                                            continue;
                                                        }
                                                    }
                                                    let r = ((u32::from(alb[0])
                                                        * u32::from(col.k_rgb[0])
                                                        + u32::from(col.add_rgb[0]))
                                                        >> 8)
                                                        .min(255)
                                                        as u8;
                                                    let g = ((u32::from(alb[1])
                                                        * u32::from(col.k_rgb[1])
                                                        + u32::from(col.add_rgb[1]))
                                                        >> 8)
                                                        .min(255)
                                                        as u8;
                                                    let b = ((u32::from(alb[2])
                                                        * u32::from(col.k_rgb[2])
                                                        + u32::from(col.add_rgb[2]))
                                                        >> 8)
                                                        .min(255)
                                                        as u8;
                                                    if oa == 255 {
                                                        d.copy_from_slice(&[r, g, b, 255]);
                                                    } else {
                                                        let a64 = u64::from(oa);
                                                        let sp = rgba_to_lanes([r, g, b, oa]) * a64;
                                                        blend_over_swar(d, sp, 255 - a64);
                                                    }
                                                }
                                            }
                                        }
                                    }
                                };

                                if area_px >= 32_768 && runs_ref.len() >= 24 {
                                    parallel_pool::parallel_for(runs_ref.len(), 24, &process_runs);
                                } else {
                                    process_runs(0, runs_ref.len());
                                }
                                crate::profile::record(t_sh, "gfx.blit_shaded.Tower_fast", area_px);
                                return;
                            }
                            PreparedShader::CastleReflectLayerBlend {
                                obj_tex,
                                mask_tex,
                                obj_uvs,
                                tile_uvs,
                                mask_uvs,
                                bounds,
                            } if !self.raster.linear && image.width > 0 && image.height > 0 => {
                                let img_w = image.width;
                                let img_h = image.height;
                                let inv_img_w = 1.0 / img_w as f64;
                                let inv_img_h = 1.0 / img_h as f64;
                                let obj_view = obj_tex
                                    .as_ref()
                                    .map(|t| t.as_view())
                                    .filter(|v| v.width > 0 && v.height > 0);
                                let mask_view = mask_tex
                                    .as_ref()
                                    .map(|t| t.as_view())
                                    .filter(|v| v.width > 0 && v.height > 0);
                                let clamp_coord = |u: f64, dim: usize| -> usize {
                                    ((u.clamp(0.0, 1.0 - 1e-7) * dim as f64).floor() as i64)
                                        .clamp(0, (dim - 1) as i64) as usize
                                };
                                let mut tile_xs = Vec::with_capacity(count);
                                let mut obj_xs = Vec::with_capacity(count);
                                let mut mask_xs = Vec::with_capacity(count);
                                for i in 0..count {
                                    let x = x_start + i as i32;
                                    let fx = f64::from(x) + 0.5;
                                    let rx = fx / 640.0;
                                    let sx_i = tx_from_lx(lx_at(x));
                                    let tu = tile_uvs[0] + (sx_i * inv_img_w) * tile_uvs[2];
                                    tile_xs.push(clamp_coord(tu, img_w) * 4);
                                    if let Some(ov) = obj_view {
                                        obj_xs.push(
                                            clamp_coord(obj_uvs[0] + obj_uvs[2] * rx, ov.width) * 4,
                                        );
                                    }
                                    if let Some(mv) = mask_view {
                                        let mx = rx * bounds[2] + bounds[0];
                                        mask_xs.push(
                                            clamp_coord(mask_uvs[0] + mask_uvs[2] * mx, mv.width)
                                                * 4,
                                        );
                                    }
                                }
                                let va = u32::from(blend[3]);
                                for y in ys {
                                    let ly = (rel_ty + (f64::from(y) + 0.5) * id) / style.scale[1];
                                    if !(0.0..dh).contains(&ly) {
                                        continue;
                                    }
                                    let ty = if same_v { sy + ly } else { sy + ly * scale_v };
                                    let py_i = ty.floor() as i64;
                                    if py_i < sy_min || py_i > sy_max {
                                        continue;
                                    }
                                    let fy = f64::from(y) + 0.5;
                                    let ry = fy / 480.0;
                                    let tv = tile_uvs[1] + (ty * inv_img_h) * tile_uvs[3];
                                    let tile_y = clamp_coord(tv, img_h);
                                    let tile_row = &src_rgba
                                        [tile_y * src_stride * 4..(tile_y + 1) * src_stride * 4];
                                    let obj_row = obj_view.map(|ov| {
                                        let oy =
                                            clamp_coord(obj_uvs[1] + obj_uvs[3] * ry, ov.height);
                                        &ov.rgba[oy * ov.width * 4..(oy + 1) * ov.width * 4]
                                    });
                                    let mask_row = mask_view.map(|mv| {
                                        let my = ry * bounds[3] + bounds[1];
                                        let my_i =
                                            clamp_coord(mask_uvs[1] + mask_uvs[3] * my, mv.height);
                                        &mv.rgba[my_i * mv.width * 4..(my_i + 1) * mv.width * 4]
                                    });
                                    let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                                    let dst_row =
                                        &mut self.pixels[drow_start..drow_start + count * 4];
                                    for (i, d) in dst_row.chunks_exact_mut(4).enumerate() {
                                        let inv_ma = if let Some(mr) = mask_row {
                                            255 - u32::from(mr[mask_xs[i] + 3])
                                        } else {
                                            255
                                        };
                                        if inv_ma == 0 {
                                            if !blend_enabled {
                                                d.copy_from_slice(&[0, 0, 0, 0]);
                                            }
                                            continue;
                                        }
                                        let obj_px = if let Some(or) = obj_row {
                                            let o = obj_xs[i];
                                            [or[o], or[o + 1], or[o + 2], or[o + 3]]
                                        } else {
                                            [0; 4]
                                        };
                                        let (r0, g0, b0, a0) = if obj_px[3] > 0 {
                                            let t_a = tile_row[tile_xs[i] + 3];
                                            (
                                                u32::from(obj_px[0]),
                                                u32::from(obj_px[1]),
                                                u32::from(obj_px[2]),
                                                (u32::from(obj_px[3]) + u32::from(t_a)).min(255),
                                            )
                                        } else {
                                            let t = tile_xs[i];
                                            let ta = tile_row[t + 3];
                                            if ta == 0 && blend_enabled {
                                                continue;
                                            }
                                            (
                                                u32::from(tile_row[t]),
                                                u32::from(tile_row[t + 1]),
                                                u32::from(tile_row[t + 2]),
                                                u32::from(ta),
                                            )
                                        };
                                        let scale_a = if inv_ma == 255 {
                                            va
                                        } else {
                                            u32::from(div255(va * inv_ma))
                                        };
                                        let (r, g, b, oa) = if scale_a == 255 {
                                            (r0 as u8, g0 as u8, b0 as u8, a0 as u8)
                                        } else {
                                            (
                                                div255(r0 * scale_a),
                                                div255(g0 * scale_a),
                                                div255(b0 * scale_a),
                                                div255(a0 * scale_a),
                                            )
                                        };
                                        if add_blend {
                                            if oa > 0 {
                                                let a32 = u32::from(oa);
                                                d[0] = d[0].saturating_add(div255(u32::from(r) * a32));
                                                d[1] = d[1].saturating_add(div255(u32::from(g) * a32));
                                                d[2] = d[2].saturating_add(div255(u32::from(b) * a32));
                                                d[3] = d[3].saturating_add(div255(a32 * a32));
                                            }
                                        } else if !blend_enabled || oa == 255 {
                                            d[0] = r;
                                            d[1] = g;
                                            d[2] = b;
                                            d[3] = oa;
                                        } else if oa > 0 {
                                            let a64 = u64::from(oa);
                                            let sp = rgba_to_lanes([r, g, b, oa]) * a64;
                                            blend_over_swar(d, sp, 255 - a64);
                                        }
                                    }
                                }
                                crate::profile::record(
                                    t_sh,
                                    "gfx.blit_shaded.CastleReflectLB_fast",
                                    area_px,
                                );
                                return;
                            }
                            PreparedShader::CastleReflect {
                                shadowheight,
                                pos_y,
                            } if !add_blend => {
                                let br = u32::from(blend[0]);
                                let bg = u32::from(blend[1]);
                                let bb = u32::from(blend[2]);
                                for y in ys {
                                    let Some(py) = row_py(y) else {
                                        continue;
                                    };
                                    let fy = f64::from(y) + 0.5;
                                    let t = (((fy - *pos_y) / *shadowheight) * 2.0).clamp(0.65, 1.0);
                                    let ca_row = ((0.6 * (1.0 - t)) * 255.0).round().clamp(0.0, 255.0) as u32;
                                    let srow_start = py * src_stride * 4;
                                    let src_row = &src_rgba[srow_start..srow_start + src_stride * 4];
                                    let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                                    let dst_row = &mut self.pixels[drow_start..drow_start + count * 4];
                                    let mut px_fp = px_start_fp;
                                    for d in dst_row.chunks_exact_mut(4) {
                                        let px = (px_fp >> 16).clamp(sx_min, sx_max) as usize * 4;
                                        px_fp += dpx_dx;
                                        let s = &src_row[px..px + 4];
                                        if s[3] == 0 {
                                            if !blend_enabled {
                                                d.copy_from_slice(&[0, 0, 0, 0]);
                                            }
                                            continue;
                                        }
                                        let ca = u32::from(div255(u32::from(s[3]) * ca_row));
                                        let r = div255(u32::from(div255(u32::from(s[0]) * br)) * ca);
                                        let g = div255(u32::from(div255(u32::from(s[1]) * bg)) * ca);
                                        let b = div255(u32::from(div255(u32::from(s[2]) * bb)) * ca);
                                        d[0] = r;
                                        d[1] = g;
                                        d[2] = b;
                                        d[3] = 255;
                                    }
                                }
                                crate::profile::record(t_sh, "gfx.blit_shaded.CastleReflect_fast", area_px);
                                return;
                            }
                            PreparedShader::Crt1 {
                                texel,
                                vig_scale,
                                vig_int,
                                chroma,
                                filter_amt,
                                time,
                            } if !self.raster.linear && !add_blend => {
                                let img_w_f = image.width.max(1) as f64;
                                let img_h_f = image.height.max(1) as f64;
                                let inv_img_w = 1.0 / img_w_f;
                                let inv_img_h = 1.0 / img_h_f;
                                let max_x = image.width.saturating_sub(1) as i64;
                                let max_y = image.height.saturating_sub(1) as i64;
                                let vig_s = *vig_scale;
                                let vig_i = *vig_int;
                                let chr = *chroma;
                                let has_chroma = chr != 0.0;
                                let chr_sgn = chr.signum();
                                let texel_x = texel[0];
                                let fa = *filter_amt;
                                let inv_fa_255 = (1.0 - fa) * (1.0 / 255.0);
                                let rgb_add = [
                                    [fa, 0.0f32, 0.0f32],
                                    [0.0f32, 0.5 * fa, 0.0f32],
                                    [0.0f32, 0.0f32, fa],
                                ];
                                let untinted = blend == [255, 255, 255, 255];
                                let [br, bg, bb] = [
                                    u32::from(blend[0]),
                                    u32::from(blend[1]),
                                    u32::from(blend[2]),
                                ];
                                let mut px_off = Vec::with_capacity(count);
                                let mut col_u = Vec::with_capacity(count);
                                let mut col_dx2 = Vec::with_capacity(count);
                                let mut col_bri = Vec::with_capacity(count);
                                for i in 0..count {
                                    let sx_f = tx_from_lx(lx_at(x_start + i as i32));
                                    let px = (sx_f.floor() as i64).clamp(sx_min, sx_max) as usize * 4;
                                    let u = sx_f * inv_img_w;
                                    let u32_f = u as f32;
                                    let du = u - 0.5;
                                    px_off.push(px);
                                    col_u.push(u);
                                    col_dx2.push(du * du);
                                    col_bri.push(if vig_s == 0.0 {
                                        1.0f32
                                    } else {
                                        (u32_f * (1.0 - u32_f)).max(0.0).powf(vig_s)
                                    });
                                }
                                let fx0 = f64::from(x_start) + 0.5;
                                let src_row_bytes = src_stride * 4;
                                for y in ys {
                                    let ly = (rel_ty + (f64::from(y) + 0.5) * id) / style.scale[1];
                                    if !(0.0..dh).contains(&ly) {
                                        continue;
                                    }
                                    let ty = if same_v { sy + ly } else { sy + ly * scale_v };
                                    let py_i = ty.floor() as i64;
                                    if py_i < 0 || py_i >= src_h {
                                        continue;
                                    }
                                    let py = py_i.clamp(sy_min, sy_max) as usize;
                                    let srow_start = py * src_row_bytes;
                                    let src_row = &src_rgba[srow_start..srow_start + src_row_bytes];
                                    let v = ty * inv_img_h;
                                    let v32 = v as f32;
                                    let row_bri = if vig_s == 0.0 {
                                        1.0f32
                                    } else {
                                        (v32 * (1.0 - v32) * vig_i).max(0.0).powf(vig_s)
                                    };
                                    let chroma_row = if has_chroma {
                                        let v_clamped = v.clamp(0.0, 1.0 - 1e-7);
                                        let cy = ((v_clamped * img_h_f).floor() as i64)
                                            .clamp(0, max_y)
                                            as usize;
                                        let cstart = cy * src_row_bytes;
                                        &src_rgba[cstart..cstart + src_row_bytes]
                                    } else {
                                        src_row
                                    };
                                    let dy = v - 0.5;
                                    let dy2 = dy * dy;
                                    let fy = f64::from(y) + 0.5;
                                    let mut phase =
                                        ((fx0 + fy - *time).rem_euclid(3.0).floor() as usize) % 3;
                                    let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                                    let dst_row =
                                        &mut self.pixels[drow_start..drow_start + count * 4];
                                    for (i, d) in dst_row.chunks_exact_mut(4).enumerate() {
                                        let off = px_off[i];
                                        let sa = src_row[off + 3];
                                        let ph = phase;
                                        phase = if phase == 2 { 0 } else { phase + 1 };
                                        if blend_enabled && sa == 0 {
                                            continue;
                                        }
                                        let (r_f, g_f, b_f) = if has_chroma {
                                            let u = col_u[i];
                                            let dist = (col_dx2[i] + dy2).sqrt() * chr;
                                            let shift = texel_x * (chr_sgn + dist);
                                            let ru = (u + shift).clamp(0.0, 1.0 - 1e-7);
                                            let bu = (u - shift).clamp(0.0, 1.0 - 1e-7);
                                            let rx = ((ru * img_w_f).floor() as i64)
                                                .clamp(0, max_x)
                                                as usize
                                                * 4;
                                            let bx = ((bu * img_w_f).floor() as i64)
                                                .clamp(0, max_x)
                                                as usize
                                                * 4;
                                            (
                                                f32::from(chroma_row[rx]) * (1.0 / 255.0),
                                                f32::from(src_row[off + 1]) * inv_fa_255
                                                    + rgb_add[ph][1],
                                                f32::from(chroma_row[bx + 2]) * (1.0 / 255.0),
                                            )
                                        } else {
                                            (
                                                f32::from(src_row[off]) * inv_fa_255
                                                    + rgb_add[ph][0],
                                                f32::from(src_row[off + 1]) * inv_fa_255
                                                    + rgb_add[ph][1],
                                                f32::from(src_row[off + 2]) * inv_fa_255
                                                    + rgb_add[ph][2],
                                            )
                                        };
                                        let bri = row_bri * col_bri[i];
                                        let rr = (r_f * bri).clamp(0.0, 1.0) * 255.0;
                                        let gg = (g_f * bri).clamp(0.0, 1.0) * 255.0;
                                        let bb_f = (b_f * bri).clamp(0.0, 1.0) * 255.0;
                                        let (r, g, b, out_a) = if untinted {
                                            (
                                                rr.round() as u8,
                                                gg.round() as u8,
                                                bb_f.round() as u8,
                                                sa,
                                            )
                                        } else {
                                            (
                                                div255(u32::from(rr.round() as u8) * br),
                                                div255(u32::from(gg.round() as u8) * bg),
                                                div255(u32::from(bb_f.round() as u8) * bb),
                                                div255(u32::from(sa) * ba),
                                            )
                                        };
                                        if !blend_enabled || out_a == 255 {
                                            d[0] = r;
                                            d[1] = g;
                                            d[2] = b;
                                            d[3] = out_a;
                                        } else if out_a != 0 {
                                            let a64 = u64::from(out_a);
                                            blend_over_swar(
                                                d,
                                                rgba_to_lanes([r, g, b, out_a]) * a64,
                                                255 - a64,
                                            );
                                        }
                                    }
                                }
                                crate::profile::record(t_sh, "gfx.blit_shaded.Crt1_fast", area_px);
                                return;
                            }
                            PreparedShader::LuminosityToTransparency if !add_blend => {
                                let ba = u32::from(blend[3]);
                                let ba_255 = blend[3] == 255;
                                let blend_enabled = self.raster.blend;
                                let src_rgba = image.rgba;
                                let src_stride = image.width;
                                let dst_stride = self.width as usize;
                                let dx0 = xs.start as usize;
                                let is_1to1_lt = dpx_dx == 65536
                                    && (px_start_fp >> 16) >= sx_min
                                    && ((px_start_fp >> 16) + count as i64 - 1) <= sx_max;
                                let sx0 = (px_start_fp >> 16).max(0) as usize;
                                for y in ys {
                                    let fy = f64::from(y) + 0.5;
                                    let ly = (fy * id + rel_ty) / style.scale[1];
                                    if ly < 0.0 || ly >= dh {
                                        continue;
                                    }
                                    let sample_y = if same_v { sy + ly } else { sy + ly * scale_v };
                                    if sample_y < 0.0 || sample_y >= image.height as f64 {
                                        continue;
                                    }
                                    let py = (sample_y as i64).clamp(sy_min, sy_max) as usize;
                                    let srow = &src_rgba[py * src_stride * 4..(py + 1) * src_stride * 4];
                                    let d_start = (y as usize * dst_stride + dx0) * 4;
                                    let dst_row = &mut self.pixels[d_start..d_start + count * 4];
                                    if is_1to1_lt {
                                        let src_slice = &srow[sx0 * 4..(sx0 + count) * 4];
                                        for (s, d) in src_slice.chunks_exact(4).zip(dst_row.chunks_exact_mut(4)) {
                                            let out_a = if ba_255 { u32::from(s[3]) } else { u32::from(div255(u32::from(s[3]) * ba)) };
                                            let lum_inv = 765u32 - (u32::from(s[0]) + u32::from(s[1]) + u32::from(s[2]));
                                            let a = ((lum_inv * out_a + 382) / 765) as u8;
                                            if !blend_enabled {
                                                d[0] = 0; d[1] = 0; d[2] = 0; d[3] = a;
                                            } else if a == 255 {
                                                d[0] = 0; d[1] = 0; d[2] = 0; d[3] = 255;
                                            } else if a != 0 {
                                                let inv = 255 - u32::from(a);
                                                d[0] = div255(u32::from(d[0]) * inv);
                                                d[1] = div255(u32::from(d[1]) * inv);
                                                d[2] = div255(u32::from(d[2]) * inv);
                                                d[3] = div255(u32::from(a) * u32::from(a) + u32::from(d[3]) * inv);
                                            }
                                        }
                                    } else {
                                        let mut px_fp = px_start_fp;
                                        for d in dst_row.chunks_exact_mut(4) {
                                            let px = (px_fp >> 16).clamp(sx_min, sx_max) as usize * 4;
                                            px_fp += dpx_dx;
                                            let out_a = if ba_255 { u32::from(srow[px + 3]) } else { u32::from(div255(u32::from(srow[px + 3]) * ba)) };
                                            let lum_inv = 765u32 - (u32::from(srow[px]) + u32::from(srow[px + 1]) + u32::from(srow[px + 2]));
                                            let a = ((lum_inv * out_a + 382) / 765) as u8;
                                            if !blend_enabled {
                                                d[0] = 0; d[1] = 0; d[2] = 0; d[3] = a;
                                            } else if a == 255 {
                                                d[0] = 0; d[1] = 0; d[2] = 0; d[3] = 255;
                                            } else if a != 0 {
                                                let inv = 255 - u32::from(a);
                                                d[0] = div255(u32::from(d[0]) * inv);
                                                d[1] = div255(u32::from(d[1]) * inv);
                                                d[2] = div255(u32::from(d[2]) * inv);
                                                d[3] = div255(u32::from(a) * u32::from(a) + u32::from(d[3]) * inv);
                                            }
                                        }
                                    }
                                }
                                crate::profile::record(t_sh, "gfx.blit_shaded.LumToTrans_fast", area_px);
                                return;
                            }
                            PreparedShader::Rainbow { u0, inv_du, offset } if !add_blend => {
                                let inv_img_w = 1.0 / (image.width.max(1) as f64);
                                let [br, bg, bb] = [
                                    u32::from(blend[0]),
                                    u32::from(blend[1]),
                                    u32::from(blend[2]),
                                ];
                                let untinted_rgb =
                                    blend[0] == 255 && blend[1] == 255 && blend[2] == 255;
                                let mut px_off = Vec::with_capacity(count);
                                let mut col_rgb = Vec::with_capacity(count);
                                for i in 0..count {
                                    let sx_f = tx_from_lx(lx_at(x_start + i as i32));
                                    let px = (sx_f.floor() as i64).clamp(sx_min, sx_max) as usize * 4;
                                    let u = (sx_f * inv_img_w) as f32;
                                    let h = (*offset + (u - *u0) * *inv_du).rem_euclid(1.0);
                                    let r = ((((h + 1.0).rem_euclid(1.0) * 6.0 - 3.0).abs() - 1.0)
                                        .clamp(0.0, 1.0)
                                        * 255.0)
                                        .round() as u8;
                                    let g = ((((h + 2.0 / 3.0).rem_euclid(1.0) * 6.0 - 3.0).abs()
                                        - 1.0)
                                        .clamp(0.0, 1.0)
                                        * 255.0)
                                        .round() as u8;
                                    let b = ((((h + 1.0 / 3.0).rem_euclid(1.0) * 6.0 - 3.0).abs()
                                        - 1.0)
                                        .clamp(0.0, 1.0)
                                        * 255.0)
                                        .round() as u8;
                                    let rgb = if untinted_rgb {
                                        [r, g, b]
                                    } else {
                                        [
                                            div255(u32::from(r) * br),
                                            div255(u32::from(g) * bg),
                                            div255(u32::from(b) * bb),
                                        ]
                                    };
                                    px_off.push(px);
                                    col_rgb.push(rgb);
                                }
                                let src_row_bytes = src_stride * 4;
                                for y in ys {
                                    let Some(py) = row_py(y) else {
                                        continue;
                                    };
                                    let srow_start = py * src_row_bytes;
                                    let src_row = &src_rgba[srow_start..srow_start + src_row_bytes];
                                    let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                                    let dst_row =
                                        &mut self.pixels[drow_start..drow_start + count * 4];
                                    for (i, d) in dst_row.chunks_exact_mut(4).enumerate() {
                                        let sa = src_row[px_off[i] + 3];
                                        if blend_enabled && sa == 0 {
                                            continue;
                                        }
                                        let out_a = if ba_u8 == 255 {
                                            sa
                                        } else {
                                            div255(u32::from(sa) * ba)
                                        };
                                        let rgb = col_rgb[i];
                                        if !blend_enabled || out_a == 255 {
                                            d[0] = rgb[0];
                                            d[1] = rgb[1];
                                            d[2] = rgb[2];
                                            d[3] = out_a;
                                        } else if out_a != 0 {
                                            let a64 = u64::from(out_a);
                                            blend_over_swar(
                                                d,
                                                rgba_to_lanes([rgb[0], rgb[1], rgb[2], out_a])
                                                    * a64,
                                                255 - a64,
                                            );
                                        }
                                    }
                                }
                                crate::profile::record(t_sh, "gfx.blit_shaded.Rainbow_fast", area_px);
                                return;
                            }
                            PreparedShader::BoxBlur { step, start, end }
                                if !self.raster.linear
                                    && *start <= *end
                                    && ((step[1] == 0.0
                                        && (step[0] * (image.width as f64) - 1.0).abs() < 1e-6)
                                        || (step[0] == 0.0
                                            && (step[1] * (image.height as f64) - 1.0).abs()
                                                < 1e-6)) =>
                            {
                                let taps = (*end - *start + 1) as u32;
                                let taps_usize = taps as usize;
                                let q = u64::from(taps) * 2;
                                let recip_m = ((1u64 << 32) + q - 1) / q;
                                let [br, bg, bb] = [
                                    u32::from(blend[0]),
                                    u32::from(blend[1]),
                                    u32::from(blend[2]),
                                ];
                                let untinted_rgb =
                                    blend[0] == 255 && blend[1] == 255 && blend[2] == 255;
                                let untinted_all = untinted_rgb && ba_u8 == 255;
                                let img_w = image.width;
                                let img_h = image.height;
                                let img_w_f = img_w as f64;
                                let img_h_f = img_h as f64;
                                let inv_img_w = 1.0 / img_w_f;
                                let inv_img_h = 1.0 / img_h_f;
                                let max_x = src_w - 1;
                                let max_y = src_h - 1;
                                let src_row_bytes = src_stride * 4;

                                let write_sum = |d: &mut [u8], sum: [u32; 4]| {
                                    let mut r =
                                        (((u64::from(sum[0] * 2 + taps)) * recip_m) >> 32) as u8;
                                    let mut g =
                                        (((u64::from(sum[1] * 2 + taps)) * recip_m) >> 32) as u8;
                                    let mut b =
                                        (((u64::from(sum[2] * 2 + taps)) * recip_m) >> 32) as u8;
                                    let mut a =
                                        (((u64::from(sum[3] * 2 + taps)) * recip_m) >> 32) as u8;
                                    if !untinted_all {
                                        if !untinted_rgb {
                                            r = div255(u32::from(r) * br);
                                            g = div255(u32::from(g) * bg);
                                            b = div255(u32::from(b) * bb);
                                        }
                                        if ba_u8 != 255 {
                                            a = div255(u32::from(a) * ba);
                                        }
                                    }
                                    if !blend_enabled {
                                        d[0] = r;
                                        d[1] = g;
                                        d[2] = b;
                                        d[3] = a;
                                    } else if add_blend {
                                        if a != 0 {
                                            let a32 = u32::from(a);
                                            d[0] = d[0].saturating_add(div255(u32::from(r) * a32));
                                            d[1] = d[1].saturating_add(div255(u32::from(g) * a32));
                                            d[2] = d[2].saturating_add(div255(u32::from(b) * a32));
                                            d[3] = d[3].saturating_add(div255(u32::from(a) * a32));
                                        }
                                    } else if a == 255 {
                                        d[0] = r;
                                        d[1] = g;
                                        d[2] = b;
                                        d[3] = 255;
                                    } else if a != 0 {
                                        let a64 = u64::from(a);
                                        blend_over_swar(
                                            d,
                                            rgba_to_lanes([r, g, b, a]) * a64,
                                            255 - a64,
                                        );
                                    }
                                };

                                if step[1] == 0.0 {
                                    // Horizontal O(1)-per-pixel box blur via padded row prefix sums.
                                    let pad_l = (-*start).max(0) as usize;
                                    let pad_r = (*end).max(0) as usize;
                                    let padded_len = pad_l + img_w + pad_r;
                                    let mut prefix = vec![[0u32; 4]; padded_len + 1];
                                    let mut col_lo = Vec::with_capacity(count);
                                    let start_shift = *start as isize + pad_l as isize;
                                    for i in 0..count {
                                        let sx_f = tx_from_lx(lx_at(x_start + i as i32));
                                        let u_clamped = (sx_f * inv_img_w).clamp(0.0, 1.0 - 1e-7);
                                        let cx = ((u_clamped * img_w_f).floor() as i64)
                                            .clamp(0, max_x) as isize;
                                        col_lo.push((cx + start_shift) as usize);
                                    }
                                    let consecutive = count > 0
                                        && col_lo.windows(2).all(|w| w[1] == w[0] + 1);
                                    let mut last_py: Option<usize> = None;
                                    for y in ys {
                                        let ly = (rel_ty + (f64::from(y) + 0.5) * id)
                                            / style.scale[1];
                                        if !(0.0..dh).contains(&ly) {
                                            continue;
                                        }
                                        let ty = if same_v { sy + ly } else { sy + ly * scale_v };
                                        if ty < 0.0 || ty >= img_h_f {
                                            continue;
                                        }
                                        let v_clamped = (ty * inv_img_h).clamp(0.0, 1.0 - 1e-7);
                                        let py = ((v_clamped * img_h_f).floor() as i64)
                                            .clamp(0, max_y) as usize;
                                        if last_py != Some(py) {
                                            last_py = Some(py);
                                            let srow_start = py * src_row_bytes;
                                            let src_row =
                                                &src_rgba[srow_start..srow_start + src_row_bytes];
                                            let mut s0 = 0u32;
                                            let mut s1 = 0u32;
                                            let mut s2 = 0u32;
                                            let mut s3 = 0u32;
                                            prefix[0] = [0; 4];
                                            let mut idx = 1usize;
                                            let first = [
                                                u32::from(src_row[0]),
                                                u32::from(src_row[1]),
                                                u32::from(src_row[2]),
                                                u32::from(src_row[3]),
                                            ];
                                            for _ in 0..pad_l {
                                                s0 += first[0];
                                                s1 += first[1];
                                                s2 += first[2];
                                                s3 += first[3];
                                                prefix[idx] = [s0, s1, s2, s3];
                                                idx += 1;
                                            }
                                            for p in src_row.chunks_exact(4) {
                                                s0 += u32::from(p[0]);
                                                s1 += u32::from(p[1]);
                                                s2 += u32::from(p[2]);
                                                s3 += u32::from(p[3]);
                                                prefix[idx] = [s0, s1, s2, s3];
                                                idx += 1;
                                            }
                                            let last_off = (img_w - 1) * 4;
                                            let last = [
                                                u32::from(src_row[last_off]),
                                                u32::from(src_row[last_off + 1]),
                                                u32::from(src_row[last_off + 2]),
                                                u32::from(src_row[last_off + 3]),
                                            ];
                                            for _ in 0..pad_r {
                                                s0 += last[0];
                                                s1 += last[1];
                                                s2 += last[2];
                                                s3 += last[3];
                                                prefix[idx] = [s0, s1, s2, s3];
                                                idx += 1;
                                            }
                                        }
                                        let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                                        let dst_row =
                                            &mut self.pixels[drow_start..drow_start + count * 4];
                                        if consecutive {
                                            let lo0 = col_lo[0];
                                            let hi0 = lo0 + taps_usize;
                                            let p_lo = &prefix[lo0..lo0 + count];
                                            let p_hi = &prefix[hi0..hi0 + count];
                                            for ((d, a), b) in dst_row
                                                .chunks_exact_mut(4)
                                                .zip(p_hi.iter())
                                                .zip(p_lo.iter())
                                            {
                                                write_sum(
                                                    d,
                                                    [
                                                        a[0] - b[0],
                                                        a[1] - b[1],
                                                        a[2] - b[2],
                                                        a[3] - b[3],
                                                    ],
                                                );
                                            }
                                        } else {
                                            for (i, d) in dst_row.chunks_exact_mut(4).enumerate() {
                                                let lo = col_lo[i];
                                                let a = prefix[lo + taps_usize];
                                                let b = prefix[lo];
                                                write_sum(
                                                    d,
                                                    [
                                                        a[0] - b[0],
                                                        a[1] - b[1],
                                                        a[2] - b[2],
                                                        a[3] - b[3],
                                                    ],
                                                );
                                            }
                                        }
                                    }
                                } else {
                                    // Vertical O(1)-per-pixel box blur via sliding column sums.
                                    let mut px_off = Vec::with_capacity(count);
                                    for i in 0..count {
                                        let sx_f = tx_from_lx(lx_at(x_start + i as i32));
                                        let u_clamped = (sx_f * inv_img_w).clamp(0.0, 1.0 - 1e-7);
                                        let cx = ((u_clamped * img_w_f).floor() as i64)
                                            .clamp(0, max_x) as usize;
                                        px_off.push(cx * 4);
                                    }
                                    let mut col_sum = vec![[0u32; 4]; count];
                                    let mut prev_py: Option<i64> = None;
                                    for y in ys {
                                        let ly = (rel_ty + (f64::from(y) + 0.5) * id)
                                            / style.scale[1];
                                        if !(0.0..dh).contains(&ly) {
                                            continue;
                                        }
                                        let ty = if same_v { sy + ly } else { sy + ly * scale_v };
                                        if ty < 0.0 || ty >= img_h_f {
                                            continue;
                                        }
                                        let v_clamped = (ty * inv_img_h).clamp(0.0, 1.0 - 1e-7);
                                        let py = ((v_clamped * img_h_f).floor() as i64)
                                            .clamp(0, max_y);
                                        if prev_py == Some(py) {
                                            // Reuse column sums for repeated vertical rows.
                                        } else if prev_py == Some(py - 1) {
                                            let sub_y = (py - 1 + i64::from(*start))
                                                .clamp(0, max_y) as usize;
                                            let add_y = (py + i64::from(*end))
                                                .clamp(0, max_y) as usize;
                                            if sub_y != add_y {
                                                let sub_row = &src_rgba[sub_y * src_row_bytes
                                                    ..sub_y * src_row_bytes + src_row_bytes];
                                                let add_row = &src_rgba[add_y * src_row_bytes
                                                    ..add_y * src_row_bytes + src_row_bytes];
                                                for (sum, &off) in
                                                    col_sum.iter_mut().zip(px_off.iter())
                                                {
                                                    sum[0] = sum[0] + u32::from(add_row[off])
                                                        - u32::from(sub_row[off]);
                                                    sum[1] = sum[1] + u32::from(add_row[off + 1])
                                                        - u32::from(sub_row[off + 1]);
                                                    sum[2] = sum[2] + u32::from(add_row[off + 2])
                                                        - u32::from(sub_row[off + 2]);
                                                    sum[3] = sum[3] + u32::from(add_row[off + 3])
                                                        - u32::from(sub_row[off + 3]);
                                                }
                                            }
                                        } else {
                                            col_sum.fill([0; 4]);
                                            for k in *start..=*end {
                                                let ky = (py + i64::from(k)).clamp(0, max_y)
                                                    as usize;
                                                let srow = &src_rgba[ky * src_row_bytes
                                                    ..ky * src_row_bytes + src_row_bytes];
                                                for (sum, &off) in
                                                    col_sum.iter_mut().zip(px_off.iter())
                                                {
                                                    sum[0] += u32::from(srow[off]);
                                                    sum[1] += u32::from(srow[off + 1]);
                                                    sum[2] += u32::from(srow[off + 2]);
                                                    sum[3] += u32::from(srow[off + 3]);
                                                }
                                            }
                                        }
                                        prev_py = Some(py);
                                        let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                                        let dst_row =
                                            &mut self.pixels[drow_start..drow_start + count * 4];
                                        for (d, &sum) in
                                            dst_row.chunks_exact_mut(4).zip(col_sum.iter())
                                        {
                                            write_sum(d, sum);
                                        }
                                    }
                                }
                                crate::profile::record(t_sh, "gfx.blit_shaded.BoxBlur_fast", area_px);
                                return;
                            }
                            PreparedShader::FakeDepth { extents, center_x }
                                if !self.raster.linear =>
                            {
                                let img_w = image.width;
                                let img_h = image.height;
                                let img_w_f = img_w as f64;
                                let img_h_f = img_h as f64;
                                let inv_img_w = 1.0 / img_w_f;
                                let src_row_bytes = src_stride * 4;
                                let ext0 = extents[0];
                                let ext1 = extents[1];
                                let hi_ext = ext1.max(-ext0);
                                let cx = *center_x;
                                let [br, bg, bb, _] = blend.map(u32::from);
                                let untinted_rgb =
                                    blend[0] == 255 && blend[1] == 255 && blend[2] == 255;

                                // Precompute per-column sampling & depth math (depends only on x).
                                // Entry: (src_x_byte, adj_x_byte, ds_scale, two_dist)
                                let mut cols: Vec<(usize, usize, f32, f32)> =
                                    Vec::with_capacity(count);
                                for i in 0..count {
                                    let sx_f = tx_from_lx(lx_at(x_start + i as i32));
                                    let px = (sx_f.floor() as i64).clamp(sx_min, sx_max) as usize;
                                    let atlas_u = sx_f * inv_img_w;
                                    let dx_c = atlas_u - cx;
                                    let adj_u = (dx_c * 1.05).clamp(-ext0, hi_ext) + cx;
                                    let adj_px = ((adj_u.clamp(0.0, 1.0 - 1e-7) * img_w_f) as usize)
                                        .min(img_w - 1);
                                    let sgn = (dx_c.abs() - ext1).signum();
                                    let ds_scale = (1.0 - sgn) as f32;
                                    let two_dist = (2.0 * (adj_u - atlas_u).abs()) as f32;
                                    cols.push((px * 4, adj_px * 4, ds_scale, two_dist));
                                }

                                let mut rows: Vec<(i32, usize)> =
                                    Vec::with_capacity((ys.end - ys.start) as usize);
                                for y in ys {
                                    let ly =
                                        (rel_ty + (f64::from(y) + 0.5) * id) / style.scale[1];
                                    if !(0.0..dh).contains(&ly) {
                                        continue;
                                    }
                                    let ty = if same_v { sy + ly } else { sy + ly * scale_v };
                                    if ty < 0.0 || ty >= img_h_f {
                                        continue;
                                    }
                                    let py = (ty.floor() as i64).clamp(sy_min, sy_max) as usize;
                                    rows.push((y, py * src_row_bytes));
                                }

                                let dst_raw = SendMutPixels { ptr: self.pixels.as_mut_ptr(), len: self.pixels.len() };
                                let process_rows = |start: usize, end: usize| {
                                    for &(y, srow) in &rows[start..end] {
                                        let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                                        // SAFETY: distinct `y` per row.
                                        let dst_row = unsafe {
                                            dst_raw.row_slice_mut(drow_start, count * 4)
                                        };
                                        for (d, &(src_xb, adj_xb, ds_scale, two_dist)) in
                                            dst_row.chunks_exact_mut(4).zip(cols.iter())
                                        {
                                            let base_a = src_rgba[srow + src_xb + 3];
                                            let adj_a = if ds_scale != 0.0 {
                                                src_rgba[srow + adj_xb + 3]
                                            } else {
                                                0
                                            };
                                            if base_a == 0 && adj_a == 0 {
                                                if !blend_enabled {
                                                    d.copy_from_slice(&[0, 0, 0, 0]);
                                                }
                                                continue;
                                            }
                                            let ds =
                                                (f32::from(adj_a) * (1.0 / 255.0)) * ds_scale;
                                            let c2a_u8 = if ba_u8 == 255 {
                                                base_a
                                            } else if base_a == 255 {
                                                ba_u8
                                            } else {
                                                div255(u32::from(base_a) * ba)
                                            };
                                            let c2a = f32::from(c2a_u8) * (1.0 / 255.0);
                                            let out_a =
                                                ((ds - two_dist).max(0.0) + c2a).clamp(0.0, 1.0);
                                            let out_a_u8 = (out_a * 255.0).round() as u8;
                                            if blend_enabled && out_a_u8 == 0 {
                                                continue;
                                            }
                                            let shade = ds * (0.08 - two_dist);
                                            let sh_term = shade * (1.0 - c2a);
                                            let (c2r, c2g, c2b) = if c2a_u8 == 0 {
                                                (0u8, 0u8, 0u8)
                                            } else if untinted_rgb {
                                                (
                                                    src_rgba[srow + src_xb],
                                                    src_rgba[srow + src_xb + 1],
                                                    src_rgba[srow + src_xb + 2],
                                                )
                                            } else {
                                                (
                                                    div255(u32::from(src_rgba[srow + src_xb]) * br),
                                                    div255(
                                                        u32::from(src_rgba[srow + src_xb + 1]) * bg,
                                                    ),
                                                    div255(
                                                        u32::from(src_rgba[srow + src_xb + 2]) * bb,
                                                    ),
                                                )
                                            };
                                            let c2_k = c2a * (1.0 / 255.0);
                                            let r = ((sh_term + f32::from(c2r) * c2_k)
                                                .clamp(0.0, 1.0)
                                                * 255.0)
                                                .round() as u8;
                                            let g = ((sh_term + f32::from(c2g) * c2_k)
                                                .clamp(0.0, 1.0)
                                                * 255.0)
                                                .round() as u8;
                                            let b = ((sh_term + f32::from(c2b) * c2_k)
                                                .clamp(0.0, 1.0)
                                                * 255.0)
                                                .round() as u8;
                                            let rgba = [r, g, b, out_a_u8];
                                            if !blend_enabled {
                                                d.copy_from_slice(&rgba);
                                            } else if add_blend {
                                                let a32 = u32::from(out_a_u8);
                                                d[0] = d[0].saturating_add(div255(u32::from(r) * a32));
                                                d[1] = d[1].saturating_add(div255(u32::from(g) * a32));
                                                d[2] = d[2].saturating_add(div255(u32::from(b) * a32));
                                                d[3] = d[3].saturating_add(div255(a32 * a32));
                                            } else if out_a_u8 == 255 {
                                                d.copy_from_slice(&rgba);
                                            } else {
                                                let a64 = u64::from(out_a_u8);
                                                blend_over_swar(
                                                    d,
                                                    rgba_to_lanes(rgba) * a64,
                                                    255 - a64,
                                                );
                                            }
                                        }
                                    }
                                };
                                if area_px >= 32_768 && rows.len() >= 24 {
                                    parallel_pool::parallel_for(rows.len(), 24, &process_rows);
                                } else {
                                    process_rows(0, rows.len());
                                }
                                crate::profile::record(
                                    t_sh,
                                    "gfx.blit_shaded.FakeDepth_fast",
                                    area_px,
                                );
                                return;
                            }
                            PreparedShader::Prophecy {
                                s1,
                                s2,
                                time,
                                opacity,
                                col,
                            } if !self.raster.linear => {
                                let op_val = *opacity;
                                if blend_enabled && (op_val <= 0.0 || ba_u8 == 0) {
                                    crate::profile::record(
                                        t_sh,
                                        "gfx.blit_shaded.Prophecy_fast",
                                        area_px,
                                    );
                                    return;
                                }
                                let t_val = *time;
                                let pulse = (0.4 * (1.0 + (t_val * 0.1).sin())) as f32;
                                let col_f = *col;
                                let col_255 = [
                                    col_f[0] * (1.0 / 255.0),
                                    col_f[1] * (1.0 / 255.0),
                                    col_f[2] * (1.0 / 255.0),
                                ];
                                let col_pulse_255 = [
                                    col_255[0] * pulse,
                                    col_255[1] * pulse,
                                    col_255[2] * pulse,
                                ];
                                let s1_view = s1.as_ref().map(|t| t.as_view());
                                let s2_view = s2.as_ref().map(|t| t.as_view());
                                let s1_w = s1_view.map_or(1, |v| v.width);
                                let s1_h = s1_view.map_or(1, |v| v.height);
                                let s2_w = s2_view.map_or(1, |v| v.width);
                                let s2_h = s2_view.map_or(1, |v| v.height);
                                let s1_wf = s1_w as f64;
                                let s1_hf = s1_h as f64;
                                let s2_wf = s2_w as f64;
                                let s2_hf = s2_h as f64;
                                let src_row_bytes = src_stride * 4;
                                let a_scale = op_val * (f32::from(ba_u8) / 255.0);

                                // Precompute per-column byte offsets: (src_x_b, s1_x_b, s2_x_b)
                                let mut cols: Vec<(usize, usize, usize)> =
                                    Vec::with_capacity(count);
                                for i in 0..count {
                                    let x = x_start + i as i32;
                                    let sx_f = tx_from_lx(lx_at(x));
                                    let px = (sx_f.floor() as i64).clamp(sx_min, sx_max) as usize;
                                    let wx = itx + (f64::from(x) + 0.5) * ia;
                                    let u = (wx * 0.5 + t_val).rem_euclid(256.0) * (1.0 / 256.0);
                                    let x1 = ((u * s1_wf) as usize).min(s1_w - 1) * 4;
                                    let x2 = ((u * s2_wf) as usize).min(s2_w - 1) * 4;
                                    cols.push((px * 4, x1, x2));
                                }

                                // Precompute per-row byte offsets: (y, src_row, s1_row, s2_row)
                                let mut rows: Vec<(i32, usize, usize, usize)> =
                                    Vec::with_capacity((ys.end - ys.start) as usize);
                                for y in ys {
                                    let Some(py) = row_py(y) else {
                                        continue;
                                    };
                                    let wy = ity + (f64::from(y) + 0.5) * id;
                                    let v = (wy * 0.5 + t_val).rem_euclid(256.0) * (1.0 / 256.0);
                                    let y1 = ((v * s1_hf) as usize).min(s1_h - 1) * s1_w * 4;
                                    let y2 = ((v * s2_hf) as usize).min(s2_h - 1) * s2_w * 4;
                                    rows.push((y, py * src_row_bytes, y1, y2));
                                }

                                let s1_rgba = s1_view.map(|v| v.rgba);
                                let s2_rgba = s2_view.map(|v| v.rgba);
                                let dst_raw = SendMutPixels { ptr: self.pixels.as_mut_ptr(), len: self.pixels.len() };
                                let process_rows = |start: usize, end: usize| {
                                    for &(y, srow, r1, r2) in &rows[start..end] {
                                        let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                                        // SAFETY: distinct `y` per row.
                                        let dst_row = unsafe {
                                            dst_raw.row_slice_mut(drow_start, count * 4)
                                        };
                                        for (d, &(src_xb, x1, x2)) in
                                            dst_row.chunks_exact_mut(4).zip(cols.iter())
                                        {
                                            let sa = src_rgba[srow + src_xb + 3];
                                            if sa == 0 {
                                                if !blend_enabled {
                                                    d.copy_from_slice(&[0, 0, 0, 0]);
                                                }
                                                continue;
                                            }
                                            let out_a_u8 = ((f32::from(sa) * a_scale)
                                                .clamp(0.0, 255.0))
                                                .round() as u8;
                                            if blend_enabled && out_a_u8 == 0 {
                                                continue;
                                            }
                                            let (mut r_f, mut g_f, mut b_f) =
                                                if let Some(t1) = s1_rgba {
                                                    let o1 = r1 + x1;
                                                    (
                                                        f32::from(t1[o1]) * col_255[0],
                                                        f32::from(t1[o1 + 1]) * col_255[1],
                                                        f32::from(t1[o1 + 2]) * col_255[2],
                                                    )
                                                } else {
                                                    (col_f[0], col_f[1], col_f[2])
                                                };
                                            if let Some(t2) = s2_rgba {
                                                let o2 = r2 + x2;
                                                r_f += f32::from(t2[o2]) * col_pulse_255[0];
                                                g_f += f32::from(t2[o2 + 1]) * col_pulse_255[1];
                                                b_f += f32::from(t2[o2 + 2]) * col_pulse_255[2];
                                            }
                                            let r = (r_f.clamp(0.0, 1.0) * 255.0).round() as u8;
                                            let g = (g_f.clamp(0.0, 1.0) * 255.0).round() as u8;
                                            let b = (b_f.clamp(0.0, 1.0) * 255.0).round() as u8;
                                            let rgba = [r, g, b, out_a_u8];
                                            if !blend_enabled {
                                                d.copy_from_slice(&rgba);
                                            } else if add_blend {
                                                let a32 = u32::from(out_a_u8);
                                                d[0] = d[0].saturating_add(div255(u32::from(r) * a32));
                                                d[1] = d[1].saturating_add(div255(u32::from(g) * a32));
                                                d[2] = d[2].saturating_add(div255(u32::from(b) * a32));
                                                d[3] = d[3].saturating_add(div255(a32 * a32));
                                            } else if out_a_u8 == 255 {
                                                d.copy_from_slice(&rgba);
                                            } else {
                                                let a64 = u64::from(out_a_u8);
                                                blend_over_swar(
                                                    d,
                                                    rgba_to_lanes(rgba) * a64,
                                                    255 - a64,
                                                );
                                            }
                                        }
                                    }
                                };
                                if area_px >= 32_768 && rows.len() >= 24 {
                                    parallel_pool::parallel_for(rows.len(), 24, &process_rows);
                                } else {
                                    process_rows(0, rows.len());
                                }
                                crate::profile::record(
                                    t_sh,
                                    "gfx.blit_shaded.Prophecy_fast",
                                    area_px,
                                );
                                return;
                            }
                            PreparedShader::FountainEffect {
                                time,
                                fall,
                                pos_offset,
                                res,
                                uvs,
                                alt,
                            } if !self.raster.linear && uvs[2] != 0.0 && uvs[3] != 0.0 => {
                                let img_w = image.width;
                                let img_h = image.height;
                                let img_w_f = img_w as f64;
                                let img_h_f = img_h as f64;
                                let inv_img_w = 1.0 / img_w_f;
                                let inv_img_h = 1.0 / img_h_f;
                                let tr = f32::from(blend[0]) / 255.0;
                                let tg = f32::from(blend[1]) / 255.0;
                                let tb = f32::from(blend[2]) / 255.0;
                                let tr2 = tr * tr;
                                let tg2 = tg * tg;
                                let tb2 = tb * tb;
                                let uvs_val = *uvs;
                                let pos_off = *pos_offset;
                                let res_val = *res;
                                let time_val = *time;
                                let fall_val = *fall;
                                let is_alt = *alt;
                                let src_row_bytes = src_stride * 4;

                                // Separable X precomputation: (u, x1_byte, x2_byte, kr, kg, kb)
                                let mut cols: Vec<(f64, usize, usize, f32, f32, f32)> =
                                    Vec::with_capacity(count);
                                for i in 0..count {
                                    let sx_f = tx_from_lx(lx_at(x_start + i as i32));
                                    let atlas_u = sx_f * inv_img_w;
                                    let u = (atlas_u - uvs_val[0]) / uvs_val[2];
                                    let (u1, u2) = if is_alt {
                                        (
                                            ((pos_off[0] + time_val * 0.008 + u) * res_val[0])
                                                .rem_euclid(1.0),
                                            ((pos_off[0] - time_val * 0.009 + u) * res_val[0])
                                                .rem_euclid(1.0),
                                        )
                                    } else {
                                        (
                                            (pos_off[0] + time_val * 0.008 + u).rem_euclid(1.0),
                                            (pos_off[0] - time_val * 0.009 + u).rem_euclid(1.0),
                                        )
                                    };
                                    let su1 = (u1 * uvs_val[2] + uvs_val[0]).clamp(0.0, 1.0 - 1e-7);
                                    let su2 = (u2 * uvs_val[2] + uvs_val[0]).clamp(0.0, 1.0 - 1e-7);
                                    let x1 = ((su1 * img_w_f) as usize).min(img_w - 1) * 4;
                                    let x2 = ((su2 * img_w_f) as usize).min(img_w - 1) * 4;
                                    let falloff = (1.0 - (u - 0.5).abs() * 0.75) as f32;
                                    cols.push((
                                        u,
                                        x1,
                                        x2,
                                        tr2 * falloff,
                                        tg2 * falloff,
                                        tb2 * falloff,
                                    ));
                                }

                                // Separable Y precomputation: (y, row1_byte, row2_byte, u_lo, u_hi)
                                let mut rows: Vec<(i32, usize, usize, f64, f64)> =
                                    Vec::with_capacity((ys.end - ys.start) as usize);
                                for y in ys {
                                    let ly =
                                        (rel_ty + (f64::from(y) + 0.5) * id) / style.scale[1];
                                    if !(0.0..dh).contains(&ly) {
                                        continue;
                                    }
                                    let ty = if same_v { sy + ly } else { sy + ly * scale_v };
                                    if ty < 0.0 || ty >= img_h_f {
                                        continue;
                                    }
                                    let atlas_v = ty * inv_img_h;
                                    let v = (atlas_v - uvs_val[1]) / uvs_val[3];
                                    let (v1, v2) = if is_alt {
                                        (
                                            ((pos_off[1] + (time_val + fall_val) * 0.005 + v)
                                                * res_val[1])
                                                .rem_euclid(1.0),
                                            ((pos_off[1] + (time_val + fall_val) * 0.007 + v)
                                                * res_val[1])
                                                .rem_euclid(1.0),
                                        )
                                    } else {
                                        (
                                            (pos_off[1] + time_val * 0.005 + v).rem_euclid(1.0),
                                            (pos_off[1] + time_val * 0.007 + v).rem_euclid(1.0),
                                        )
                                    };
                                    let sv1 = (v1 * uvs_val[3] + uvs_val[1]).clamp(0.0, 1.0 - 1e-7);
                                    let sv2 = (v2 * uvs_val[3] + uvs_val[1]).clamp(0.0, 1.0 - 1e-7);
                                    let r1 =
                                        ((sv1 * img_h_f) as usize).min(img_h - 1) * src_row_bytes;
                                    let r2 =
                                        ((sv2 * img_h_f) as usize).min(img_h - 1) * src_row_bytes;
                                    let wave = (time_val + v * 6.0).sin() * 0.005 + 0.005;
                                    rows.push((y, r1, r2, wave, 1.0 - wave));
                                }

                                let dst_raw = SendMutPixels {
                                    ptr: self.pixels.as_mut_ptr(),
                                    len: self.pixels.len(),
                                };
                                let cols_ref = cols.as_slice();
                                let rows_ref = rows.as_slice();
                                let row_bytes = count * 4;
                                let process_rows = |r_start: usize, r_end: usize| {
                                    for &(y, r1, r2, u_lo, u_hi) in &rows_ref[r_start..r_end] {
                                        let srow1 = &src_rgba[r1..r1 + src_row_bytes];
                                        let srow2 = &src_rgba[r2..r2 + src_row_bytes];
                                        let d_off = ((y as usize) * dst_stride + dx0) * 4;
                                        // SAFETY: Every row entry has a strictly distinct `y`.
                                        let dst_row =
                                            unsafe { dst_raw.row_slice_mut(d_off, row_bytes) };
                                        if !blend_enabled {
                                            for (d, &(u, x1, x2, kr, kg, kb)) in
                                                dst_row.chunks_exact_mut(4).zip(cols_ref.iter())
                                            {
                                                let r = (f32::from(
                                                    u16::from(srow1[x1]) + u16::from(srow2[x2]),
                                                ) * kr)
                                                    .clamp(0.0, 255.0)
                                                    .round()
                                                    as u8;
                                                let g = (f32::from(
                                                    u16::from(srow1[x1 + 1])
                                                        + u16::from(srow2[x2 + 1]),
                                                ) * kg)
                                                    .clamp(0.0, 255.0)
                                                    .round()
                                                    as u8;
                                                let b = (f32::from(
                                                    u16::from(srow1[x1 + 2])
                                                        + u16::from(srow2[x2 + 2]),
                                                ) * kb)
                                                    .clamp(0.0, 255.0)
                                                    .round()
                                                    as u8;
                                                let a = if u > u_lo && u < u_hi { 255 } else { 0 };
                                                d[0] = r;
                                                d[1] = g;
                                                d[2] = b;
                                                d[3] = a;
                                            }
                                        } else if add_blend {
                                            for (d, &(u, x1, x2, kr, kg, kb)) in
                                                dst_row.chunks_exact_mut(4).zip(cols_ref.iter())
                                            {
                                                if u > u_lo && u < u_hi {
                                                    let r = (f32::from(
                                                        u16::from(srow1[x1]) + u16::from(srow2[x2]),
                                                    ) * kr)
                                                        .clamp(0.0, 255.0)
                                                        .round()
                                                        as u8;
                                                    let g = (f32::from(
                                                        u16::from(srow1[x1 + 1])
                                                            + u16::from(srow2[x2 + 1]),
                                                    ) * kg)
                                                        .clamp(0.0, 255.0)
                                                        .round()
                                                        as u8;
                                                    let b = (f32::from(
                                                        u16::from(srow1[x1 + 2])
                                                            + u16::from(srow2[x2 + 2]),
                                                    ) * kb)
                                                        .clamp(0.0, 255.0)
                                                        .round()
                                                        as u8;
                                                    d[0] = d[0].saturating_add(r);
                                                    d[1] = d[1].saturating_add(g);
                                                    d[2] = d[2].saturating_add(b);
                                                    d[3] = 255;
                                                }
                                            }
                                        } else {
                                            for (d, &(u, x1, x2, kr, kg, kb)) in
                                                dst_row.chunks_exact_mut(4).zip(cols_ref.iter())
                                            {
                                                if u > u_lo && u < u_hi {
                                                    let r = (f32::from(
                                                        u16::from(srow1[x1]) + u16::from(srow2[x2]),
                                                    ) * kr)
                                                        .clamp(0.0, 255.0)
                                                        .round()
                                                        as u8;
                                                    let g = (f32::from(
                                                        u16::from(srow1[x1 + 1])
                                                            + u16::from(srow2[x2 + 1]),
                                                    ) * kg)
                                                        .clamp(0.0, 255.0)
                                                        .round()
                                                        as u8;
                                                    let b = (f32::from(
                                                        u16::from(srow1[x1 + 2])
                                                            + u16::from(srow2[x2 + 2]),
                                                    ) * kb)
                                                        .clamp(0.0, 255.0)
                                                        .round()
                                                        as u8;
                                                    d[0] = r;
                                                    d[1] = g;
                                                    d[2] = b;
                                                    d[3] = 255;
                                                }
                                            }
                                        }
                                    }
                                };
                                if area_px >= 32_768 && rows_ref.len() >= 24 {
                                    parallel_pool::parallel_for(rows_ref.len(), 24, &process_rows);
                                } else {
                                    process_rows(0, rows_ref.len());
                                }
                                crate::profile::record(
                                    t_sh,
                                    "gfx.blit_shaded.FountainEffect_fast",
                                    area_px,
                                );
                                return;
                            }
                            PreparedShader::Outline { col, step } if !self.raster.linear => {
                                let img_w = image.width;
                                let img_h = image.height;
                                let img_w_f = img_w as f64;
                                let img_h_f = img_h as f64;
                                let inv_img_w = 1.0 / img_w_f;
                                let inv_img_h = 1.0 / img_h_f;
                                let src_row_bytes = src_stride * 4;
                                let [br, bg, bb] = [
                                    u32::from(blend[0]),
                                    u32::from(blend[1]),
                                    u32::from(blend[2]),
                                ];
                                let untinted_rgb =
                                    blend[0] == 255 && blend[1] == 255 && blend[2] == 255;
                                let out_col = *col;
                                let [step_u, step_v] = *step;
                                let sx_min_u = sx_min as usize;
                                let sx_max_u = sx_max as usize;
                                let sy_min_u = sy_min as usize;
                                let sy_max_u = sy_max as usize;

                                let mut cols: Vec<(usize, usize, usize)> =
                                    Vec::with_capacity(count);
                                for i in 0..count {
                                    let sx_f = tx_from_lx(lx_at(x_start + i as i32));
                                    let cx = (sx_f as usize).clamp(sx_min_u, sx_max_u) * 4;
                                    let au = sx_f * inv_img_w;
                                    let xp = (((au + step_u).clamp(0.0, 1.0 - 1e-7) * img_w_f)
                                        as usize)
                                        .min(img_w - 1)
                                        * 4;
                                    let xm = (((au - step_u).clamp(0.0, 1.0 - 1e-7) * img_w_f)
                                        as usize)
                                        .min(img_w - 1)
                                        * 4;
                                    cols.push((cx, xp, xm));
                                }

                                let mut rows: Vec<(i32, usize, usize, usize)> =
                                    Vec::with_capacity((ys.end - ys.start) as usize);
                                for y in ys {
                                    let ly =
                                        (rel_ty + (f64::from(y) + 0.5) * id) / style.scale[1];
                                    if !(0.0..dh).contains(&ly) {
                                        continue;
                                    }
                                    let ty = if same_v { sy + ly } else { sy + ly * scale_v };
                                    if ty < 0.0 || ty >= img_h_f {
                                        continue;
                                    }
                                    let cy = (ty as usize).clamp(sy_min_u, sy_max_u) * src_row_bytes;
                                    let av = ty * inv_img_h;
                                    let yp = (((av + step_v).clamp(0.0, 1.0 - 1e-7) * img_h_f)
                                        as usize)
                                        .min(img_h - 1)
                                        * src_row_bytes;
                                    let ym = (((av - step_v).clamp(0.0, 1.0 - 1e-7) * img_h_f)
                                        as usize)
                                        .min(img_h - 1)
                                        * src_row_bytes;
                                    rows.push((y, cy, yp, ym));
                                }

                                let dst_raw = SendMutPixels {
                                    ptr: self.pixels.as_mut_ptr(),
                                    len: self.pixels.len(),
                                };
                                let cols_ref = cols.as_slice();
                                let rows_ref = rows.as_slice();
                                let row_bytes = count * 4;
                                let process_rows = |r_start: usize, r_end: usize| {
                                    for &(y, r0, rp, rm) in &rows_ref[r_start..r_end] {
                                        let d_off = ((y as usize) * dst_stride + dx0) * 4;
                                        // SAFETY: Every row entry has a strictly distinct `y`.
                                        let dst_row =
                                            unsafe { dst_raw.row_slice_mut(d_off, row_bytes) };
                                        for (d, &(cx, xp, xm)) in
                                            dst_row.chunks_exact_mut(4).zip(cols_ref.iter())
                                        {
                                            let bo = r0 + cx;
                                            let sa = src_rgba[bo + 3];
                                            let oa = if ba_u8 == 255 {
                                                sa
                                            } else {
                                                div255(u32::from(sa) * ba)
                                            };
                                            let rgba = if oa != 0 {
                                                let (r, g, b) = if untinted_rgb {
                                                    (
                                                        src_rgba[bo],
                                                        src_rgba[bo + 1],
                                                        src_rgba[bo + 2],
                                                    )
                                                } else {
                                                    (
                                                        div255(u32::from(src_rgba[bo]) * br),
                                                        div255(u32::from(src_rgba[bo + 1]) * bg),
                                                        div255(u32::from(src_rgba[bo + 2]) * bb),
                                                    )
                                                };
                                                [r, g, b, oa]
                                            } else {
                                                let mut max_a = src_rgba[r0 + xp + 3]
                                                    .max(src_rgba[r0 + xm + 3])
                                                    .max(src_rgba[rp + cx + 3])
                                                    .max(src_rgba[rm + cx + 3]);
                                                if max_a != 255 {
                                                    max_a = max_a
                                                        .max(src_rgba[rp + xp + 3])
                                                        .max(src_rgba[rm + xp + 3])
                                                        .max(src_rgba[rp + xm + 3])
                                                        .max(src_rgba[rm + xm + 3]);
                                                }
                                                if max_a == 0 {
                                                    if !blend_enabled {
                                                        d.copy_from_slice(&[0, 0, 0, 0]);
                                                    }
                                                    continue;
                                                }
                                                [out_col[0], out_col[1], out_col[2], max_a]
                                            };
                                            if !blend_enabled {
                                                d.copy_from_slice(&rgba);
                                            } else if add_blend {
                                                let a32 = u32::from(rgba[3]);
                                                d[0] = d[0]
                                                    .saturating_add(div255(u32::from(rgba[0]) * a32));
                                                d[1] = d[1]
                                                    .saturating_add(div255(u32::from(rgba[1]) * a32));
                                                d[2] = d[2]
                                                    .saturating_add(div255(u32::from(rgba[2]) * a32));
                                                d[3] = d[3]
                                                    .saturating_add(div255(u32::from(rgba[3]) * a32));
                                            } else if rgba[3] == 255 {
                                                d.copy_from_slice(&rgba);
                                            } else {
                                                let a64 = u64::from(rgba[3]);
                                                blend_over_swar(
                                                    d,
                                                    rgba_to_lanes(rgba) * a64,
                                                    255 - a64,
                                                );
                                            }
                                        }
                                    }
                                };
                                if area_px >= 32_768 && rows_ref.len() >= 24 {
                                    parallel_pool::parallel_for(rows_ref.len(), 24, &process_rows);
                                } else {
                                    process_rows(0, rows_ref.len());
                                }
                                crate::profile::record(
                                    t_sh,
                                    "gfx.blit_shaded.Outline_fast",
                                    area_px,
                                );
                                return;
                            }
                            _ => {}
                        }
                    }
                }
            }
        }

        // General shaded path with scanline-clipped incremental affine stepping & parallel rows
        let [ia, ib, ic, id, itx, ity] = self.projection.inverse_matrix();
        let inv_sx = 1.0 / style.scale[0];
        let inv_sy = 1.0 / style.scale[1];
        let dlx_dx = (ia * cos - ic * sin) * inv_sx;
        let dlx_dy = (ib * cos - id * sin) * inv_sx;
        let dly_dx = (ia * sin + ic * cos) * inv_sy;
        let dly_dy = (ib * sin + id * cos) * inv_sy;

        let x0_f = f64::from(xs.start) + 0.5;
        let y0_f = f64::from(ys.start) + 0.5;
        let row_wx0 = ia * x0_f + ib * y0_f + itx;
        let row_wy0 = ic * x0_f + id * y0_f + ity;
        let rx0 = row_wx0 - style.position[0];
        let ry0 = row_wy0 - style.position[1];
        let row_lx0 = (rx0 * cos - ry0 * sin) * inv_sx - local_x;
        let row_ly0 = (rx0 * sin + ry0 * cos) * inv_sy - local_y;
        let same_u = sw == dw;
        let same_v = sh == dh;
        let scale_u = sw / dw;
        let scale_v = sh / dh;

        let skip_transparent = normal_blend && !shader.needs_transparent_pixels();
        let linear = self.raster.linear;
        let mut raster = self.raster;
        let base_alpha_test = raster.alpha_test && shader.alpha_tests_base();
        let base_alpha_ref = raster.alpha_ref;
        if base_alpha_test {
            raster.alpha_test = false;
        }
        let has_grad = style.gradient.is_some();
        let stride = self.width as usize;
        let dx0 = xs.start as usize;
        let count = (xs.end - xs.start) as usize;
        let img_w_f = image.width as f64;
        let img_h_f = image.height as f64;
        let inv_img_w = 1.0 / (image.width.max(1) as f64);
        let inv_img_h = 1.0 / (image.height.max(1) as f64);
        let sx_min_u = sx.floor().max(0.0) as usize;
        let sx_max_u = ((sx + sw).ceil() as usize)
            .saturating_sub(1)
            .min(image.width.saturating_sub(1));
        let sy_min_u = sy.floor().max(0.0) as usize;
        let sy_max_u = ((sy + sh).ceil() as usize)
            .saturating_sub(1)
            .min(image.height.saturating_sub(1));
        let nearest_valid = !linear
            && image.width > 0
            && image.height > 0
            && sx_min_u <= sx_max_u
            && sy_min_u <= sy_max_u;

        let y_start = ys.start;
        let ys_len = (ys.end - ys.start) as usize;
        let dst_raw = SendMutPixels {
            ptr: self.pixels.as_mut_ptr(),
            len: self.pixels.len(),
        };
        let process_rows = |r_start: usize, r_end: usize| {
            for ri in r_start..r_end {
                let y = y_start + ri as i32;
                let f_ri = ri as f64;
                let r_lx = row_lx0 + f_ri * dlx_dy;
                let r_ly = row_ly0 + f_ri * dly_dy;
                let Some((lo, hi)) = clip_affine_span(r_lx, dlx_dx, dw, r_ly, dly_dx, dh, count)
                else {
                    continue;
                };
                let f_lo = lo as f64;
                let fy = f64::from(y) + 0.5;
                let mut lx = r_lx + f_lo * dlx_dx;
                let mut ly = r_ly + f_lo * dly_dx;
                let mut wx = row_wx0 + f_ri * ib + f_lo * ia;
                let mut wy = row_wy0 + f_ri * id + f_lo * ic;
                let mut fx = x0_f + f_lo;
                let row_start = (y as usize * stride + dx0 + lo) * 4;
                // SAFETY: Every `ri` corresponds to a strictly distinct `y`.
                let dst_row = unsafe { dst_raw.row_slice_mut(row_start, (hi - lo) * 4) };
                for d in dst_row.chunks_exact_mut(4) {
                    if lx >= 0.0 && lx < dw && ly >= 0.0 && ly < dh {
                        let sample_x = if same_u { sx + lx } else { sx + lx * scale_u };
                        let sample_y = if same_v { sy + ly } else { sy + ly * scale_v };
                        let sample_opt = if nearest_valid {
                            if sample_x >= 0.0
                                && sample_y >= 0.0
                                && sample_x < img_w_f
                                && sample_y < img_h_f
                            {
                                Some(image.pixel(
                                    (sample_x as usize).clamp(sx_min_u, sx_max_u),
                                    (sample_y as usize).clamp(sy_min_u, sy_max_u),
                                ))
                            } else {
                                None
                            }
                        } else {
                            image.sample([sample_x, sample_y], page.source, linear)
                        };
                        if let Some(sample) = sample_opt {
                            if !(skip_transparent && sample[3] == 0)
                                && !(base_alpha_test && sample[3] <= base_alpha_ref)
                            {
                                let tint = if has_grad {
                                    style
                                        .gradient
                                        .unwrap()
                                        .rgba([dx + lx, dy + ly], blend[3])
                                } else {
                                    blend
                                };
                                if let Some(rgba) = shader.shade_pixel(ShadeInput {
                                    base: sample,
                                    tint,
                                    atlas_uv: [sample_x * inv_img_w, sample_y * inv_img_h],
                                    frag_coord: [fx, fy],
                                    world_pos: [wx, wy],
                                    normal: [0.0, 0.0, 1.0],
                                    base_img: Some(image),
                                    linear,
                                }) {
                                    raster.write(d, rgba);
                                }
                            }
                        }
                    }
                    lx += dlx_dx;
                    ly += dly_dx;
                    wx += ia;
                    wy += ic;
                    fx += 1.0;
                }
            }
        };
        if area_px >= 32_768 && ys_len >= 24 {
            parallel_pool::parallel_for(ys_len, 24, &process_rows);
        } else {
            process_rows(0, ys_len);
        }
        if t_sh.is_some() {
            let label = match shader {
                PreparedShader::Shoujo { .. } => "gfx.blit_shaded.gen.Shoujo",
                PreparedShader::ShadowBlend { .. } => "gfx.blit_shaded.gen.ShadowBlend",
                PreparedShader::ShadowBlendEvening { .. } => "gfx.blit_shaded.gen.ShadowEvening",
                PreparedShader::ForceFullAlpha => "gfx.blit_shaded.gen.ForceFullAlpha",
                PreparedShader::ForceColour { .. } => "gfx.blit_shaded.gen.ForceColour",
                PreparedShader::Lut { .. } => "gfx.blit_shaded.gen.Lut",
                PreparedShader::PalSwapper { .. } => "gfx.blit_shaded.gen.PalSwapper",
                PreparedShader::PaletteMapper { .. } => "gfx.blit_shaded.gen.PaletteMapper",
                PreparedShader::Tower { .. } => "gfx.blit_shaded.gen.Tower",
                PreparedShader::CastleReflect { .. } => "gfx.blit_shaded.gen.CastleReflect",
                PreparedShader::CastleReflectLayerBlend { .. } => "gfx.blit_shaded.gen.CastleReflectLB",
                PreparedShader::ChromaticReflection { .. } => "gfx.blit_shaded.gen.ChromaticReflect",
                PreparedShader::DepthMap { .. } => "gfx.blit_shaded.gen.DepthMap",
                PreparedShader::FakeDepth { .. } => "gfx.blit_shaded.gen.FakeDepth",
                PreparedShader::FakeDepthTower { .. } => "gfx.blit_shaded.gen.FakeDepthTower",
                PreparedShader::Crt1 { .. } => "gfx.blit_shaded.gen.Crt1",
                PreparedShader::Rainbow { .. } => "gfx.blit_shaded.gen.Rainbow",
                PreparedShader::BoxBlur { .. } => "gfx.blit_shaded.gen.BoxBlur",
                PreparedShader::FountainEffect { .. } => "gfx.blit_shaded.gen.FountainEffect",
                PreparedShader::Outline { .. } => "gfx.blit_shaded.gen.Outline",
                PreparedShader::BlurRadial { .. } => "gfx.blit_shaded.gen.BlurRadial",
                PreparedShader::BlurDirectional { .. } => "gfx.blit_shaded.gen.BlurDirectional",
                PreparedShader::Gaussian9 { .. } => "gfx.blit_shaded.gen.Gaussian9",
                PreparedShader::MotionBlur { .. } => "gfx.blit_shaded.gen.MotionBlur",
                PreparedShader::MotionBlurAngle { .. } => "gfx.blit_shaded.gen.MotionBlurAngle",
                PreparedShader::DistortionDonut { .. } => "gfx.blit_shaded.gen.DistortionDonut",
                PreparedShader::Prophecy { .. } => "gfx.blit_shaded.gen.Prophecy",
                PreparedShader::ProphecyLegend { .. } => "gfx.blit_shaded.gen.ProphecyLegend",
                PreparedShader::TintFilter { .. } => "gfx.blit_shaded.gen.TintFilter",
                PreparedShader::Steam { .. } => "gfx.blit_shaded.gen.Steam",
                PreparedShader::Tunnel { .. } => "gfx.blit_shaded.gen.Tunnel",
                PreparedShader::ChannelChange { .. } => "gfx.blit_shaded.gen.ChannelChange",
                PreparedShader::Ripple { .. } => "gfx.blit_shaded.gen.Ripple",
                PreparedShader::LinearAlpha => "gfx.blit_shaded.gen.LinearAlpha",
                PreparedShader::LinearAlphaMask => "gfx.blit_shaded.gen.LinearAlphaMask",
                PreparedShader::Fade { .. } => "gfx.blit_shaded.gen.Fade",
                PreparedShader::LevelCorrection { .. } => "gfx.blit_shaded.gen.LevelCorrection",
                PreparedShader::HueYiq { .. } => "gfx.blit_shaded.gen.HueYiq",
                PreparedShader::HslYiq { .. } => "gfx.blit_shaded.gen.HslYiq",
                PreparedShader::HsvTransform { .. } => "gfx.blit_shaded.gen.HsvTransform",
                PreparedShader::Dissolve { .. } => "gfx.blit_shaded.gen.Dissolve",
                PreparedShader::TexScroll { .. } => "gfx.blit_shaded.gen.TexScroll",
                _ => "gfx.blit_shaded.gen.Other",
            };
            crate::profile::record(t_sh, label, area_px);
        }
    }

    pub(crate) fn blit(
        &mut self,
        image: ImageView<'_>,
        page: &PageItem,
        style: &SpriteDraw,
        origin: [f64; 2],
    ) {
        if style.scale.contains(&0.0) || !style.scale.iter().all(|n| n.is_finite()) {
            return;
        }
        let [dx, dy, dw, dh] = page.target;
        if dw == 0.0 || dh == 0.0 {
            return;
        }
        let blend = style.blend.rgba(style.alpha);
        let normal_blend = self.raster.blend && self.raster.is_normal_blend();
        let add_blend = self.raster.blend && self.raster.is_add_blend();
        let subtract_blend = self.raster.blend && self.raster.is_subtract_blend();
        let dest_alpha_blend = self.raster.blend && self.raster.is_dest_alpha_blend();
        let replace_blend = self.raster.blend
            && self.raster.factors == [2, 1, 2, 1]
            && self.raster.equations == [1, 1];
        if (normal_blend || add_blend || replace_blend) && blend[3] == 0 {
            return;
        }
        if self.raster.alpha_test && blend[3] <= self.raster.alpha_ref {
            return;
        }
        let full_mask = self.raster.color_mask == [true; 4];
        let alpha_only_mask = self.raster.color_mask == [false, false, false, true];
        let rgb_only_mask = self.raster.color_mask == [true, true, true, false];
        let multiply_blend = self.raster.blend
            && self.raster.factors == [1, 3, 1, 3]
            && self.raster.equations == [1, 1];
        let (sin, cos) = if style.angle == 0.0 {
            (0.0, 1.0)
        } else {
            style.angle.to_radians().sin_cos()
        };
        let local_x = dx - origin[0];
        let local_y = dy - origin[1];
        let corners = [(0.0, 0.0), (dw, 0.0), (0.0, dh), (dw, dh)].map(|(x, y)| {
            let x = (x + local_x) * style.scale[0];
            let y = (y + local_y) * style.scale[1];
            self.projection.to_device([
                style.position[0] + x * cos + y * sin,
                style.position[1] - x * sin + y * cos,
            ])
        });
        let [xs, ys] = self.device_bounds(corners);
        if xs.start >= xs.end || ys.start >= ys.end {
            return;
        }
        let t_sh = crate::profile::start();
        let area_px = ((xs.end - xs.start) as u64) * ((ys.end - ys.start) as u64);
        let [sx, sy, sw, sh] = page.source;

        // Ultra-fast axis-aligned nearest-neighbor path
        let solid_fog = matches!(self.raster.fog, Some((_, 255)))
            && full_mask
            && (normal_blend || !self.raster.blend);
        let alpha_write_fast = alpha_only_mask && !self.raster.blend && self.raster.fog.is_none();
        let alpha_blend_mask_fast = alpha_only_mask
            && !self.raster.alpha_test
            && self.raster.fog.is_none()
            && (normal_blend || add_blend);
        let dest_alpha_fast = full_mask && dest_alpha_blend && self.raster.fog.is_none();
        let multiply_fast = (full_mask || rgb_only_mask)
            && multiply_blend
            && !self.raster.alpha_test
            && self.raster.fog.is_none();
        let rgb_mask_fast = rgb_only_mask
            && !self.raster.alpha_test
            && self.raster.fog.is_none()
            && (normal_blend || add_blend || !self.raster.blend);
        let sepalpha_cone_add = full_mask
            && self.raster.blend
            && self.raster.factors == [5, 2, 7, 1]
            && self.raster.equations == [1, 1]
            && self.raster.fog.is_none();
        let sepalpha_cone_normal = full_mask
            && self.raster.blend
            && self.raster.factors == [5, 6, 7, 1]
            && self.raster.equations == [1, 1]
            && self.raster.fog.is_none();
        let sepalpha_over = full_mask
            && self.raster.blend
            && self.raster.factors == [5, 6, 2, 6]
            && self.raster.equations == [1, 1]
            && self.raster.fog.is_none();
        let sepalpha_cone_fast = sepalpha_cone_add || sepalpha_cone_normal || sepalpha_over;
        let subtract_fast =
            (full_mask || alpha_only_mask) && subtract_blend && self.raster.fog.is_none();
        if style.angle == 0.0
            && style.gradient.is_none()
            && !self.raster.linear
            && (self.raster.fog.is_none() || solid_fog)
            && ((!self.raster.alpha_test
                && full_mask
                && (normal_blend || add_blend || !self.raster.blend))
                || subtract_fast
                || alpha_write_fast
                || alpha_blend_mask_fast
                || dest_alpha_fast
                || multiply_fast
                || rgb_mask_fast
                || sepalpha_cone_fast)
        {
            if let Some([inv_a, inv_d, inv_tx, inv_ty]) = self.projection.axis_aligned_inverse() {
                let qx = style.position[0] + local_x * style.scale[0];
                let qy = style.position[1] + local_y * style.scale[1];
                let rel_tx = inv_tx - qx;
                let rel_ty = inv_ty - qy;
                let dlx_dx = inv_a / style.scale[0];
                let same_u = sw == dw;
                let same_v = sh == dh;
                let scale_u = sw / dw;
                let scale_v = sh / dh;
                let step_x = if same_u { dlx_dx } else { dlx_dx * scale_u };
                let untinted = blend == [255, 255, 255, 255];
                let dst_stride = self.width as usize;
                let src_stride = image.width;
                let src_w = image.width as i64;
                let src_h = image.height as i64;
                let blend_enabled = self.raster.blend;
                let sx_min = sx.floor().max(0.0) as i64;
                let sx_max = ((sx + sw).ceil() as i64).min(src_w) - 1;
                let sy_min = sy.floor().max(0.0) as i64;
                let sy_max = ((sy + sh).ceil() as i64).min(src_h) - 1;
                if sx_min > sx_max || sy_min > sy_max {
                    return;
                }
                let dpx_dx = (step_x * 65536.0).round() as i64;
                let lx_at =
                    |x: i32| (rel_tx + (f64::from(x) + 0.5) * inv_a) / style.scale[0];
                let tx_from_lx = |lx: f64| if same_u { sx + lx } else { sx + lx * scale_u };
                // O(1) horizontal clipping before exact boundary trim
                let lx_start = lx_at(xs.start);
                let lx_end = lx_at(xs.end - 1);
                let (mut x_start, mut x_end) = (xs.start, xs.end);
                if dlx_dx > 0.0 {
                    if lx_start < 0.0 {
                        x_start += ((-lx_start / dlx_dx).floor() as i32 - 1).max(0);
                    }
                    if lx_end >= dw {
                        x_end -= (((lx_end - dw) / dlx_dx).floor() as i32 - 1).max(0);
                    }
                } else if dlx_dx < 0.0 {
                    if lx_start >= dw {
                        x_start += (((lx_start - dw) / (-dlx_dx)).floor() as i32 - 1).max(0);
                    }
                    if lx_end < 0.0 {
                        x_end -= ((lx_end / dlx_dx).floor() as i32 - 1).max(0);
                    }
                }
                x_start = x_start.max(xs.start);
                x_end = x_end.min(xs.end);
                while x_start < x_end {
                    let lx = lx_at(x_start);
                    let px = tx_from_lx(lx).floor() as i64;
                    if (0.0..dw).contains(&lx) && px >= sx_min && px <= sx_max {
                        break;
                    }
                    x_start += 1;
                }
                while x_end > x_start {
                    let lx = lx_at(x_end - 1);
                    let px = tx_from_lx(lx).floor() as i64;
                    if (0.0..dw).contains(&lx) && px >= sx_min && px <= sx_max {
                        break;
                    }
                    x_end -= 1;
                }
                if x_start >= x_end {
                    return;
                }
                let count = (x_end - x_start) as usize;
                let px_start_fp = (tx_from_lx(lx_at(x_start)) * 65536.0).floor() as i64;
                let row_py = |y: i32| -> Option<usize> {
                    let ly = (rel_ty + (f64::from(y) + 0.5) * inv_d) / style.scale[1];
                    if !(0.0..dh).contains(&ly) {
                        return None;
                    }
                    let ty = if same_v { sy + ly } else { sy + ly * scale_v };
                    let py = ty.floor() as i64;
                    if py < 0 || py >= src_h {
                        return None;
                    }
                    Some(py.clamp(sy_min, sy_max) as usize)
                };
                let src_rgba = image.rgba;
                let [br, bg, bb, ba] = blend.map(u32::from);
                let rgb_white = blend[0] == 255 && blend[1] == 255 && blend[2] == 255;
                let ba_u8 = blend[3];
                let ba64 = u64::from(ba_u8);
                let inv_ba64 = 255 - ba64;
                let dx0 = x_start as usize;

                // Dedicated multiplicative blend fast path: gpu_set_blendmode_ext(bm_zero/bm_add(1), bm_src_color(3))
                // Used heavily by Deltarune Ch3 obj_knight_roaring2.
                if multiply_fast {
                    let is_1to1_m = dpx_dx == 65536
                        && (px_start_fp >> 16) >= sx_min
                        && ((px_start_fp >> 16) + count as i64 - 1) <= sx_max;
                    for y in ys {
                        let Some(py) = row_py(y) else {
                            continue;
                        };
                        let srow_start = py * src_stride * 4;
                        let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                        let dst_row = &mut self.pixels[drow_start..drow_start + count * 4];
                        if is_1to1_m {
                            let sx0 = (px_start_fp >> 16) as usize;
                            let src_row = &src_rgba[srow_start + sx0 * 4..srow_start + (sx0 + count) * 4];
                            for (d, s) in dst_row.chunks_exact_mut(4).zip(src_row.chunks_exact(4)) {
                                let (sr, sg, sb, sa) = if untinted {
                                    (u32::from(s[0]), u32::from(s[1]), u32::from(s[2]), u32::from(s[3]))
                                } else {
                                    (
                                        u32::from(div255(u32::from(s[0]) * br)),
                                        u32::from(div255(u32::from(s[1]) * bg)),
                                        u32::from(div255(u32::from(s[2]) * bb)),
                                        u32::from(div255(u32::from(s[3]) * ba)),
                                    )
                                };
                                d[0] = div255(u32::from(d[0]) * sr);
                                d[1] = div255(u32::from(d[1]) * sg);
                                d[2] = div255(u32::from(d[2]) * sb);
                                if full_mask {
                                    d[3] = div255(u32::from(d[3]) * sa);
                                }
                            }
                        } else {
                            let mut px_fp = px_start_fp;
                            for d in dst_row.chunks_exact_mut(4) {
                                let px = (px_fp >> 16).clamp(sx_min, sx_max) as usize;
                                px_fp += dpx_dx;
                                let off = srow_start + px * 4;
                                let (sr, sg, sb, sa) = if untinted {
                                    (
                                        u32::from(src_rgba[off]),
                                        u32::from(src_rgba[off + 1]),
                                        u32::from(src_rgba[off + 2]),
                                        u32::from(src_rgba[off + 3]),
                                    )
                                } else {
                                    (
                                        u32::from(div255(u32::from(src_rgba[off]) * br)),
                                        u32::from(div255(u32::from(src_rgba[off + 1]) * bg)),
                                        u32::from(div255(u32::from(src_rgba[off + 2]) * bb)),
                                        u32::from(div255(u32::from(src_rgba[off + 3]) * ba)),
                                    )
                                };
                                d[0] = div255(u32::from(d[0]) * sr);
                                d[1] = div255(u32::from(d[1]) * sg);
                                d[2] = div255(u32::from(d[2]) * sb);
                                if full_mask {
                                    d[3] = div255(u32::from(d[3]) * sa);
                                }
                            }
                        }
                    }
                    crate::profile::record(t_sh, "gfx.blit.multiply", area_px);
                    return;
                }

                // Dedicated RGB-only color mask fast path: gpu_set_colorwriteenable(true, true, true, false)
                if rgb_mask_fast {
                    for y in ys {
                        let Some(py) = row_py(y) else {
                            continue;
                        };
                        let srow_start = py * src_stride * 4;
                        let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                        let dst_row = &mut self.pixels[drow_start..drow_start + count * 4];
                        let mut px_fp = px_start_fp;
                        for d in dst_row.chunks_exact_mut(4) {
                            let px = (px_fp >> 16).clamp(sx_min, sx_max) as usize;
                            px_fp += dpx_dx;
                            let off = srow_start + px * 4;
                            let s3 = src_rgba[off + 3];
                            if blend_enabled && s3 == 0 {
                                continue;
                            }
                            let sa = if ba_u8 == 255 {
                                s3
                            } else if s3 == 255 {
                                ba_u8
                            } else {
                                div255(u32::from(s3) * ba)
                            };
                            if blend_enabled && sa == 0 {
                                continue;
                            }
                            let (sr, sg, sb) = if rgb_white {
                                (src_rgba[off], src_rgba[off + 1], src_rgba[off + 2])
                            } else {
                                (
                                    div255(u32::from(src_rgba[off]) * br),
                                    div255(u32::from(src_rgba[off + 1]) * bg),
                                    div255(u32::from(src_rgba[off + 2]) * bb),
                                )
                            };
                            if !blend_enabled || (normal_blend && sa == 255) {
                                d[0] = sr;
                                d[1] = sg;
                                d[2] = sb;
                            } else if add_blend {
                                let a32 = u32::from(sa);
                                d[0] = d[0].saturating_add(div255(u32::from(sr) * a32));
                                d[1] = d[1].saturating_add(div255(u32::from(sg) * a32));
                                d[2] = d[2].saturating_add(div255(u32::from(sb) * a32));
                            } else {
                                let old_a = d[3];
                                let a64 = u64::from(sa);
                                blend_over_swar(d, rgba_to_lanes([sr, sg, sb, sa]) * a64, 255 - a64);
                                d[3] = old_a;
                            }
                        }
                    }
                    crate::profile::record(t_sh, "gfx.blit.rgb_mask", area_px);
                    return;
                }

                // Dedicated alpha-only color mask with normal/add blend:
                // gpu_set_colorwriteenable(false, false, false, true) (e.g. Ch4 obj_texturescroller_prophecy)
                if alpha_blend_mask_fast {
                    for y in ys {
                        let Some(py) = row_py(y) else {
                            continue;
                        };
                        let srow_start = py * src_stride * 4;
                        let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                        let dst_row = &mut self.pixels[drow_start..drow_start + count * 4];
                        let mut px_fp = px_start_fp;
                        for d in dst_row.chunks_exact_mut(4) {
                            let px = (px_fp >> 16).clamp(sx_min, sx_max) as usize;
                            px_fp += dpx_dx;
                            let s3 = src_rgba[srow_start + px * 4 + 3];
                            if s3 == 0 {
                                continue;
                            }
                            let sa = if ba_u8 == 255 {
                                s3
                            } else if s3 == 255 {
                                ba_u8
                            } else {
                                div255(u32::from(s3) * ba)
                            };
                            if sa == 0 {
                                continue;
                            }
                            if add_blend {
                                let a32 = u32::from(sa);
                                d[3] = d[3].saturating_add(div255(a32 * a32));
                            } else if sa == 255 {
                                d[3] = 255;
                            } else {
                                let a32 = u32::from(sa);
                                d[3] = div255(a32 * a32 + u32::from(d[3]) * (255 - a32));
                            }
                        }
                    }
                    crate::profile::record(t_sh, "gfx.blit.alpha_blend_mask", area_px);
                    return;
                }

                // Dedicated solid-fog fast path (d3d_set_fog / gpu_set_fog with full fog amount 255).
                if let Some((fc, 255)) = self.raster.fog {
                    const ALPHA_MASK: u64 = 0xFF00_0000_FF00_0000;
                    let fc_full = [fc[0], fc[1], fc[2], ba_u8];
                    let fc_zero = [fc[0], fc[1], fc[2], 0];
                    let fc_full_32 = u32::from_ne_bytes(fc_full) as u64;
                    let fc_full_64 = (fc_full_32 | (fc_full_32 << 32)).to_ne_bytes();
                    let const_sp = rgba_to_lanes(fc_full) * ba64;
                    let is_1to1_fog = dpx_dx == 65536
                        && (px_start_fp >> 16) >= sx_min
                        && ((px_start_fp >> 16) + count as i64 - 1) <= sx_max;
                    let is_flip1_fog = dpx_dx == -65536
                        && (px_start_fp >> 16) <= sx_max
                        && ((px_start_fp >> 16) - (count as i64 - 1)) >= sx_min;

                    #[inline(always)]
                    fn apply_fog_px(
                        d: &mut [u8],
                        s3: u8,
                        fc: [u8; 4],
                        fc_full: [u8; 4],
                        fc_zero: [u8; 4],
                        const_sp: u64,
                        inv_ba64: u64,
                        ba: u32,
                        ba_u8: u8,
                        blend_enabled: bool,
                    ) {
                        if s3 == 0 {
                            if !blend_enabled {
                                d.copy_from_slice(&fc_zero);
                            }
                            return;
                        }
                        if s3 == 255 {
                            if !blend_enabled || ba_u8 == 255 {
                                d.copy_from_slice(&fc_full);
                            } else if ba_u8 > 0 {
                                blend_over_swar(d, const_sp, inv_ba64);
                            }
                            return;
                        }
                        let sa = if ba_u8 == 255 {
                            s3
                        } else {
                            div255(u32::from(s3) * ba)
                        };
                        if !blend_enabled || sa == 255 {
                            d[0] = fc[0];
                            d[1] = fc[1];
                            d[2] = fc[2];
                            d[3] = sa;
                        } else if sa > 0 {
                            let a64 = u64::from(sa);
                            let sp = rgba_to_lanes([fc[0], fc[1], fc[2], sa]) * a64;
                            blend_over_swar(d, sp, 255 - a64);
                        }
                    }

                    for y in ys {
                        let Some(py) = row_py(y) else {
                            continue;
                        };
                        let srow_start = py * src_stride * 4;
                        let src_row = &src_rgba[srow_start..srow_start + src_stride * 4];
                        let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                        let dst_row = &mut self.pixels[drow_start..drow_start + count * 4];
                        if is_1to1_fog {
                            let sx0 = (px_start_fp >> 16) as usize;
                            let s_slice = &src_row[sx0 * 4..(sx0 + count) * 4];
                            let mut sc = s_slice.chunks_exact(16);
                            let mut dc = dst_row.chunks_exact_mut(16);
                            for (s16, d16) in (&mut sc).zip(&mut dc) {
                                let lo = u64::from_le_bytes(s16[0..8].try_into().unwrap());
                                let hi = u64::from_le_bytes(s16[8..16].try_into().unwrap());
                                if blend_enabled && ((lo | hi) & ALPHA_MASK) == 0 {
                                    continue;
                                }
                                if (lo & hi & ALPHA_MASK) == ALPHA_MASK {
                                    if !blend_enabled || ba_u8 == 255 {
                                        d16[0..8].copy_from_slice(&fc_full_64);
                                        d16[8..16].copy_from_slice(&fc_full_64);
                                    } else if ba_u8 > 0 {
                                        blend_over_swar(&mut d16[0..4], const_sp, inv_ba64);
                                        blend_over_swar(&mut d16[4..8], const_sp, inv_ba64);
                                        blend_over_swar(&mut d16[8..12], const_sp, inv_ba64);
                                        blend_over_swar(&mut d16[12..16], const_sp, inv_ba64);
                                    }
                                    continue;
                                }
                                for i in 0..4 {
                                    let o = i * 4;
                                    apply_fog_px(
                                        &mut d16[o..o + 4],
                                        s16[o + 3],
                                        fc,
                                        fc_full,
                                        fc_zero,
                                        const_sp,
                                        inv_ba64,
                                        ba,
                                        ba_u8,
                                        blend_enabled,
                                    );
                                }
                            }
                            for (s, d) in sc
                                .remainder()
                                .chunks_exact(4)
                                .zip(dc.into_remainder().chunks_exact_mut(4))
                            {
                                apply_fog_px(
                                    d,
                                    s[3],
                                    fc,
                                    fc_full,
                                    fc_zero,
                                    const_sp,
                                    inv_ba64,
                                    ba,
                                    ba_u8,
                                    blend_enabled,
                                );
                            }
                        } else if is_flip1_fog {
                            let mut sp = ((px_start_fp >> 16) as usize) * 4;
                            for d in dst_row.chunks_exact_mut(4) {
                                apply_fog_px(
                                    d,
                                    src_row[sp + 3],
                                    fc,
                                    fc_full,
                                    fc_zero,
                                    const_sp,
                                    inv_ba64,
                                    ba,
                                    ba_u8,
                                    blend_enabled,
                                );
                                sp = sp.wrapping_sub(4);
                            }
                        } else {
                            let mut px_fp = px_start_fp;
                            for d in dst_row.chunks_exact_mut(4) {
                                let px = (px_fp >> 16).clamp(sx_min, sx_max) as usize * 4;
                                px_fp += dpx_dx;
                                apply_fog_px(
                                    d,
                                    src_row[px + 3],
                                    fc,
                                    fc_full,
                                    fc_zero,
                                    const_sp,
                                    inv_ba64,
                                    ba,
                                    ba_u8,
                                    blend_enabled,
                                );
                            }
                        }
                    }
                    crate::profile::record(t_sh, "gfx.blit.solid_fog", area_px);
                    return;
                }

                // Dedicated bm_subtract fast path (zero, inv_src_color), supporting full mask, alpha-only mask, and alpha_test.
                if subtract_blend {
                    let alpha_test = self.raster.alpha_test;
                    let alpha_ref = self.raster.alpha_ref;
                    let is_1to1_sub = dpx_dx == 65536
                        && (px_start_fp >> 16) >= sx_min
                        && ((px_start_fp >> 16) + count as i64 - 1) <= sx_max;
                    #[inline(always)]
                    fn sub_px_full(
                        d: &mut [u8],
                        s: &[u8],
                        untinted: bool,
                        br: u32,
                        bg: u32,
                        bb: u32,
                        ba: u32,
                        alpha_test: bool,
                        alpha_ref: u8,
                    ) {
                        let raw = u32::from_ne_bytes([s[0], s[1], s[2], s[3]]);
                        if raw == 0 {
                            return;
                        }
                        if untinted {
                            if alpha_test && s[3] <= alpha_ref {
                                return;
                            }
                            if raw == u32::MAX {
                                d.copy_from_slice(&[0, 0, 0, 0]);
                                return;
                            }
                            if s[0] != 0 {
                                d[0] = div255(u32::from(d[0]) * u32::from(255 - s[0]));
                            }
                            if s[1] != 0 {
                                d[1] = div255(u32::from(d[1]) * u32::from(255 - s[1]));
                            }
                            if s[2] != 0 {
                                d[2] = div255(u32::from(d[2]) * u32::from(255 - s[2]));
                            }
                            if s[3] != 0 {
                                d[3] = div255(u32::from(d[3]) * u32::from(255 - s[3]));
                            }
                        } else {
                            let sa = div255(u32::from(s[3]) * ba);
                            if alpha_test && sa <= alpha_ref {
                                return;
                            }
                            let sr = div255(u32::from(s[0]) * br);
                            let sg = div255(u32::from(s[1]) * bg);
                            let sb = div255(u32::from(s[2]) * bb);
                            if sr != 0 {
                                d[0] = div255(u32::from(d[0]) * u32::from(255 - sr));
                            }
                            if sg != 0 {
                                d[1] = div255(u32::from(d[1]) * u32::from(255 - sg));
                            }
                            if sb != 0 {
                                d[2] = div255(u32::from(d[2]) * u32::from(255 - sb));
                            }
                            if sa != 0 {
                                d[3] = div255(u32::from(d[3]) * u32::from(255 - sa));
                            }
                        }
                    }
                    if is_1to1_sub {
                        let sx0 = (px_start_fp >> 16) as usize;
                        for y in ys {
                            let Some(py) = row_py(y) else {
                                continue;
                            };
                            let s_start = (py * src_stride + sx0) * 4;
                            let d_start = (y as usize * dst_stride + dx0) * 4;
                            let src_row = &src_rgba[s_start..s_start + count * 4];
                            let dst_row = &mut self.pixels[d_start..d_start + count * 4];
                            if alpha_only_mask {
                                for (s, d) in src_row.chunks_exact(4).zip(dst_row.chunks_exact_mut(4)) {
                                    let sa = if ba_u8 == 255 {
                                        s[3]
                                    } else {
                                        div255(u32::from(s[3]) * ba)
                                    };
                                    if alpha_test && sa <= alpha_ref {
                                        continue;
                                    }
                                    if sa == 255 {
                                        d[3] = 0;
                                    } else if sa != 0 {
                                        d[3] = div255(u32::from(d[3]) * u32::from(255 - sa));
                                    }
                                }
                            } else {
                                let mut s_chunks = src_row.chunks_exact(16);
                                let mut d_chunks = dst_row.chunks_exact_mut(16);
                                for (s16, d16) in (&mut s_chunks).zip(&mut d_chunks) {
                                    let lo = u64::from_ne_bytes(s16[0..8].try_into().unwrap());
                                    let hi = u64::from_ne_bytes(s16[8..16].try_into().unwrap());
                                    if (lo | hi) == 0 {
                                        continue;
                                    }
                                    if untinted && (lo & hi) == u64::MAX {
                                        d16.fill(0);
                                        continue;
                                    }
                                    for i in 0..4 {
                                        let off = i * 4;
                                        sub_px_full(
                                            &mut d16[off..off + 4],
                                            &s16[off..off + 4],
                                            untinted,
                                            br,
                                            bg,
                                            bb,
                                            ba,
                                            alpha_test,
                                            alpha_ref,
                                        );
                                    }
                                }
                                for (s, d) in s_chunks
                                    .remainder()
                                    .chunks_exact(4)
                                    .zip(d_chunks.into_remainder().chunks_exact_mut(4))
                                {
                                    sub_px_full(d, s, untinted, br, bg, bb, ba, alpha_test, alpha_ref);
                                }
                            }
                        }
                    } else {
                        for y in ys {
                            let Some(py) = row_py(y) else {
                                continue;
                            };
                            let srow_start = py * src_stride * 4;
                            let src_row = &src_rgba[srow_start..srow_start + src_stride * 4];
                            let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                            let dst_row = &mut self.pixels[drow_start..drow_start + count * 4];
                            let mut px_fp = px_start_fp;
                            if alpha_only_mask {
                                for d in dst_row.chunks_exact_mut(4) {
                                    let px = (px_fp >> 16).clamp(sx_min, sx_max) as usize * 4;
                                    px_fp += dpx_dx;
                                    let s3 = src_row[px + 3];
                                    if s3 == 0 {
                                        continue;
                                    }
                                    let sa = if ba_u8 == 255 {
                                        s3
                                    } else {
                                        div255(u32::from(s3) * ba)
                                    };
                                    if alpha_test && sa <= alpha_ref {
                                        continue;
                                    }
                                    if sa == 255 {
                                        d[3] = 0;
                                    } else if sa != 0 {
                                        d[3] = div255(u32::from(d[3]) * u32::from(255 - sa));
                                    }
                                }
                            } else {
                                for d in dst_row.chunks_exact_mut(4) {
                                    let px = (px_fp >> 16).clamp(sx_min, sx_max) as usize * 4;
                                    px_fp += dpx_dx;
                                    sub_px_full(
                                        d,
                                        &src_row[px..px + 4],
                                        untinted,
                                        br,
                                        bg,
                                        bb,
                                        ba,
                                        alpha_test,
                                        alpha_ref,
                                    );
                                }
                            }
                        }
                    }
                    crate::profile::record(t_sh, "gfx.blit.subtract", area_px);
                    return;
                }

                // Dedicated sepalpha cone mask fast paths:
                // gpu_set_blendmode_ext_sepalpha(bm_src_alpha, bm_one / bm_inv_src_alpha, bm_dest_alpha, bm_zero)
                // used by obj_knight_pointing_cone in Chapter 3.
                if sepalpha_cone_fast {
                    let alpha_test = self.raster.alpha_test;
                    let alpha_ref = self.raster.alpha_ref;
                    let is_1to1_sc = dpx_dx == 65536
                        && (px_start_fp >> 16) >= sx_min
                        && ((px_start_fp >> 16) + count as i64 - 1) <= sx_max;
                    let is_2x_sc = dpx_dx == 32768
                        && (px_start_fp >> 16) >= sx_min
                        && (((px_start_fp + (count as i64 - 1) * 32768) >> 16) <= sx_max);
                    #[inline(always)]
                    fn apply_sepalpha_cone_px(
                        d: &mut [u8],
                        s: &[u8],
                        untinted: bool,
                        rgb_white: bool,
                        br: u32,
                        bg: u32,
                        bb: u32,
                        ba: u32,
                        ba_u8: u8,
                        alpha_test: bool,
                        alpha_ref: u8,
                        mode: u8,
                    ) {
                        let sa_u8 = if ba_u8 == 255 {
                            s[3]
                        } else {
                            div255(u32::from(s[3]) * ba)
                        };
                        if alpha_test && sa_u8 <= alpha_ref {
                            return;
                        }
                        let (sr, sg, sb) = if untinted || rgb_white {
                            (u32::from(s[0]), u32::from(s[1]), u32::from(s[2]))
                        } else {
                            (
                                u32::from(div255(u32::from(s[0]) * br)),
                                u32::from(div255(u32::from(s[1]) * bg)),
                                u32::from(div255(u32::from(s[2]) * bb)),
                            )
                        };
                        let sa = u32::from(sa_u8);
                        if mode == 2 {
                            if sa == 0 {
                                return;
                            }
                            if sa == 255 {
                                d[0] = sr as u8;
                                d[1] = sg as u8;
                                d[2] = sb as u8;
                                d[3] = 255;
                            } else {
                                let inv = 255 - sa;
                                d[0] = div255(sr * sa + u32::from(d[0]) * inv);
                                d[1] = div255(sg * sa + u32::from(d[1]) * inv);
                                d[2] = div255(sb * sa + u32::from(d[2]) * inv);
                                d[3] = (sa + u32::from(div255(u32::from(d[3]) * inv))).min(255) as u8;
                            }
                        } else if mode == 1 {
                            if sa != 0 {
                                d[0] = d[0].saturating_add(div255(sr * sa));
                                d[1] = d[1].saturating_add(div255(sg * sa));
                                d[2] = d[2].saturating_add(div255(sb * sa));
                            }
                            d[3] = div255(sa * u32::from(d[3]));
                        } else {
                            if sa == 255 {
                                d[0] = sr as u8;
                                d[1] = sg as u8;
                                d[2] = sb as u8;
                                // sa == 255 -> div255(255 * d[3]) == d[3]
                            } else if sa == 0 {
                                d[3] = 0;
                            } else {
                                let inv = 255 - sa;
                                d[0] = div255(sr * sa + u32::from(d[0]) * inv);
                                d[1] = div255(sg * sa + u32::from(d[1]) * inv);
                                d[2] = div255(sb * sa + u32::from(d[2]) * inv);
                                d[3] = div255(sa * u32::from(d[3]));
                            }
                        }
                    }
                    if is_1to1_sc {
                        const ALPHA_MASK: u64 = 0xFF00_0000_FF00_0000;
                        let sx0 = (px_start_fp >> 16) as usize;
                        for y in ys {
                            let Some(py) = row_py(y) else {
                                continue;
                            };
                            let s_start = (py * src_stride + sx0) * 4;
                            let d_start = (y as usize * dst_stride + dx0) * 4;
                            let src_row = &src_rgba[s_start..s_start + count * 4];
                            let dst_row = &mut self.pixels[d_start..d_start + count * 4];
                            let mut s_chunks = src_row.chunks_exact(16);
                            let mut d_chunks = dst_row.chunks_exact_mut(16);
                            for (s16, d16) in (&mut s_chunks).zip(&mut d_chunks) {
                                if alpha_test {
                                    let slo = u64::from_ne_bytes(s16[0..8].try_into().unwrap());
                                    let shi = u64::from_ne_bytes(s16[8..16].try_into().unwrap());
                                    if ((slo | shi) & ALPHA_MASK) == 0 {
                                        continue;
                                    }
                                }
                                for i in 0..4 {
                                    let off = i * 4;
                                    apply_sepalpha_cone_px(
                                        &mut d16[off..off + 4],
                                        &s16[off..off + 4],
                                        untinted,
                                        rgb_white,
                                        br,
                                        bg,
                                        bb,
                                        ba,
                                        ba_u8,
                                        alpha_test,
                                        alpha_ref,
                                        if sepalpha_over { 2 } else if sepalpha_cone_add { 1 } else { 0 },
                                    );
                                }
                            }
                            for (s, d) in s_chunks
                                .remainder()
                                .chunks_exact(4)
                                .zip(d_chunks.into_remainder().chunks_exact_mut(4))
                            {
                                apply_sepalpha_cone_px(
                                    d,
                                    s,
                                    untinted,
                                    rgb_white,
                                    br,
                                    bg,
                                    bb,
                                    ba,
                                    ba_u8,
                                    alpha_test,
                                    alpha_ref,
                                    if sepalpha_over { 2 } else if sepalpha_cone_add { 1 } else { 0 },
                                );
                            }
                        }
                    } else if is_2x_sc {
                        for y in ys {
                            let Some(py) = row_py(y) else {
                                continue;
                            };
                            let srow_start = py * src_stride * 4;
                            let src_row = &src_rgba[srow_start..srow_start + src_stride * 4];
                            let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                            let dst_row = &mut self.pixels[drow_start..drow_start + count * 4];
                            let mut px_fp = px_start_fp;
                            for d in dst_row.chunks_exact_mut(4) {
                                let px = (px_fp >> 16) as usize * 4;
                                px_fp += 32768;
                                if alpha_test && src_row[px + 3] == 0 {
                                    continue;
                                }
                                apply_sepalpha_cone_px(
                                    d,
                                    &src_row[px..px + 4],
                                    untinted,
                                    rgb_white,
                                    br,
                                    bg,
                                    bb,
                                    ba,
                                    ba_u8,
                                    alpha_test,
                                    alpha_ref,
                                    if sepalpha_over { 2 } else if sepalpha_cone_add { 1 } else { 0 },
                                );
                            }
                        }
                    } else {
                        for y in ys {
                            let Some(py) = row_py(y) else {
                                continue;
                            };
                            let srow_start = py * src_stride * 4;
                            let src_row = &src_rgba[srow_start..srow_start + src_stride * 4];
                            let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                            let dst_row = &mut self.pixels[drow_start..drow_start + count * 4];
                            let mut px_fp = px_start_fp;
                            for d in dst_row.chunks_exact_mut(4) {
                                let px = (px_fp >> 16).clamp(sx_min, sx_max) as usize * 4;
                                px_fp += dpx_dx;
                                if alpha_test && src_row[px + 3] == 0 {
                                    continue;
                                }
                                apply_sepalpha_cone_px(
                                    d,
                                    &src_row[px..px + 4],
                                    untinted,
                                    rgb_white,
                                    br,
                                    bg,
                                    bb,
                                    ba,
                                    ba_u8,
                                    alpha_test,
                                    alpha_ref,
                                    if sepalpha_over { 2 } else if sepalpha_cone_add { 1 } else { 0 },
                                );
                            }
                        }
                    }
                    crate::profile::record(t_sh, "gfx.blit.sepalpha_cone", area_px);
                    return;
                }

                // Dedicated alpha-only mask write fast path (gpu_set_colorwriteenable(0,0,0,1) + !blend,
                // used by scr_draw_set_mask in Chapter 3).
                if alpha_write_fast {
                    let alpha_test = self.raster.alpha_test;
                    let alpha_ref = self.raster.alpha_ref;
                    let is_1to1_am = dpx_dx == 65536
                        && (px_start_fp >> 16) >= sx_min
                        && ((px_start_fp >> 16) + count as i64 - 1) <= sx_max;
                    if is_1to1_am {
                        let sx0 = (px_start_fp >> 16) as usize;
                        for y in ys {
                            let Some(py) = row_py(y) else {
                                continue;
                            };
                            let s_start = (py * src_stride + sx0) * 4;
                            let d_start = (y as usize * dst_stride + dx0) * 4;
                            let src_row = &src_rgba[s_start..s_start + count * 4];
                            let dst_row = &mut self.pixels[d_start..d_start + count * 4];
                            if !alpha_test && ba_u8 == 255 {
                                for (s, d) in
                                    src_row.chunks_exact(4).zip(dst_row.chunks_exact_mut(4))
                                {
                                    d[3] = s[3];
                                }
                            } else if !alpha_test {
                                for (s, d) in
                                    src_row.chunks_exact(4).zip(dst_row.chunks_exact_mut(4))
                                {
                                    d[3] = div255(u32::from(s[3]) * ba);
                                }
                            } else {
                                for (s, d) in
                                    src_row.chunks_exact(4).zip(dst_row.chunks_exact_mut(4))
                                {
                                    let out_a = if ba_u8 == 255 {
                                        s[3]
                                    } else {
                                        div255(u32::from(s[3]) * ba)
                                    };
                                    if out_a > alpha_ref {
                                        d[3] = out_a;
                                    }
                                }
                            }
                        }
                    } else {
                        for y in ys {
                            let Some(py) = row_py(y) else {
                                continue;
                            };
                            let srow_start = py * src_stride * 4;
                            let src_row = &src_rgba[srow_start..srow_start + src_stride * 4];
                            let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                            let dst_row = &mut self.pixels[drow_start..drow_start + count * 4];
                            let mut px_fp = px_start_fp;
                            if !alpha_test && ba_u8 == 255 {
                                for d in dst_row.chunks_exact_mut(4) {
                                    let px = (px_fp >> 16).clamp(sx_min, sx_max) as usize * 4;
                                    px_fp += dpx_dx;
                                    d[3] = src_row[px + 3];
                                }
                            } else if !alpha_test {
                                for d in dst_row.chunks_exact_mut(4) {
                                    let px = (px_fp >> 16).clamp(sx_min, sx_max) as usize * 4;
                                    px_fp += dpx_dx;
                                    d[3] = div255(u32::from(src_row[px + 3]) * ba);
                                }
                            } else {
                                for d in dst_row.chunks_exact_mut(4) {
                                    let px = (px_fp >> 16).clamp(sx_min, sx_max) as usize * 4;
                                    px_fp += dpx_dx;
                                    let out_a = if ba_u8 == 255 {
                                        src_row[px + 3]
                                    } else {
                                        div255(u32::from(src_row[px + 3]) * ba)
                                    };
                                    if out_a > alpha_ref {
                                        d[3] = out_a;
                                    }
                                }
                            }
                        }
                    }
                    crate::profile::record(t_sh, "gfx.blit.alpha_mask", area_px);
                    return;
                }

                // Dedicated bm_dest_alpha / bm_inv_dest_alpha fast path (used by scr_draw_in_mask_begin
                // in Chapter 3, typically with alpha_test enabled).
                if dest_alpha_fast {
                    const ALPHA_MASK: u64 = 0xFF00_0000_FF00_0000;
                    let alpha_test = self.raster.alpha_test;
                    let alpha_ref = self.raster.alpha_ref;
                    #[inline(always)]
                    fn apply_dest_alpha_px(
                        d: &mut [u8],
                        s: &[u8],
                        untinted: bool,
                        rgb_white: bool,
                        br: u32,
                        bg: u32,
                        bb: u32,
                        ba: u32,
                        ba_u8: u8,
                        alpha_test: bool,
                        alpha_ref: u8,
                    ) {
                        let da = d[3];
                        if da == 0 {
                            return;
                        }
                        let out_a = if ba_u8 == 255 {
                            s[3]
                        } else {
                            div255(u32::from(s[3]) * ba)
                        };
                        if alpha_test && out_a <= alpha_ref {
                            return;
                        }
                        let src = if untinted {
                            [s[0], s[1], s[2], s[3]]
                        } else if rgb_white {
                            [s[0], s[1], s[2], out_a]
                        } else {
                            [
                                div255(u32::from(s[0]) * br),
                                div255(u32::from(s[1]) * bg),
                                div255(u32::from(s[2]) * bb),
                                out_a,
                            ]
                        };
                        if da == 255 {
                            d.copy_from_slice(&src);
                        } else {
                            blend_dest_alpha_swar(d, rgba_to_lanes(src), src);
                        }
                    }

                    let is_1to1_da = dpx_dx == 65536
                        && (px_start_fp >> 16) >= sx_min
                        && ((px_start_fp >> 16) + count as i64 - 1) <= sx_max;
                    if is_1to1_da {
                        let sx0 = (px_start_fp >> 16) as usize;
                        for y in ys {
                            let Some(py) = row_py(y) else {
                                continue;
                            };
                            let s_start = (py * src_stride + sx0) * 4;
                            let d_start = (y as usize * dst_stride + dx0) * 4;
                            let src_row = &src_rgba[s_start..s_start + count * 4];
                            let dst_row = &mut self.pixels[d_start..d_start + count * 4];
                            let mut s_chunks = src_row.chunks_exact(16);
                            let mut d_chunks = dst_row.chunks_exact_mut(16);
                            for (s16, d16) in (&mut s_chunks).zip(&mut d_chunks) {
                                let dlo = u64::from_ne_bytes(d16[0..8].try_into().unwrap());
                                let dhi = u64::from_ne_bytes(d16[8..16].try_into().unwrap());
                                if ((dlo | dhi) & ALPHA_MASK) == 0 {
                                    continue;
                                }
                                if untinted && ((dlo & dhi) & ALPHA_MASK) == ALPHA_MASK {
                                    if !alpha_test {
                                        d16.copy_from_slice(s16);
                                        continue;
                                    }
                                    let slo = u64::from_ne_bytes(s16[0..8].try_into().unwrap());
                                    let shi = u64::from_ne_bytes(s16[8..16].try_into().unwrap());
                                    if ((slo | shi) & ALPHA_MASK) == 0 {
                                        continue;
                                    }
                                    if ((slo & shi) & ALPHA_MASK) == ALPHA_MASK && alpha_ref < 255 {
                                        d16.copy_from_slice(s16);
                                        continue;
                                    }
                                }
                                for i in 0..4 {
                                    let off = i * 4;
                                    apply_dest_alpha_px(
                                        &mut d16[off..off + 4],
                                        &s16[off..off + 4],
                                        untinted,
                                        rgb_white,
                                        br,
                                        bg,
                                        bb,
                                        ba,
                                        ba_u8,
                                        alpha_test,
                                        alpha_ref,
                                    );
                                }
                            }
                            for (s, d) in s_chunks
                                .remainder()
                                .chunks_exact(4)
                                .zip(d_chunks.into_remainder().chunks_exact_mut(4))
                            {
                                apply_dest_alpha_px(
                                    d, s, untinted, rgb_white, br, bg, bb, ba, ba_u8, alpha_test,
                                    alpha_ref,
                                );
                            }
                        }
                    } else {
                        for y in ys {
                            let Some(py) = row_py(y) else {
                                continue;
                            };
                            let srow_start = py * src_stride * 4;
                            let src_row = &src_rgba[srow_start..srow_start + src_stride * 4];
                            let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                            let dst_row = &mut self.pixels[drow_start..drow_start + count * 4];
                            let mut px_fp = px_start_fp;
                            let mut d_chunks = dst_row.chunks_exact_mut(16);
                            for d16 in &mut d_chunks {
                                let dlo = u64::from_ne_bytes(d16[0..8].try_into().unwrap());
                                let dhi = u64::from_ne_bytes(d16[8..16].try_into().unwrap());
                                if ((dlo | dhi) & ALPHA_MASK) == 0 {
                                    px_fp += dpx_dx * 4;
                                    continue;
                                }
                                for i in 0..4 {
                                    let px = (px_fp >> 16).clamp(sx_min, sx_max) as usize * 4;
                                    px_fp += dpx_dx;
                                    let off = i * 4;
                                    apply_dest_alpha_px(
                                        &mut d16[off..off + 4],
                                        &src_row[px..px + 4],
                                        untinted,
                                        rgb_white,
                                        br,
                                        bg,
                                        bb,
                                        ba,
                                        ba_u8,
                                        alpha_test,
                                        alpha_ref,
                                    );
                                }
                            }
                            for d in d_chunks.into_remainder().chunks_exact_mut(4) {
                                let px = (px_fp >> 16).clamp(sx_min, sx_max) as usize * 4;
                                px_fp += dpx_dx;
                                apply_dest_alpha_px(
                                    d,
                                    &src_row[px..px + 4],
                                    untinted,
                                    rgb_white,
                                    br,
                                    bg,
                                    bb,
                                    ba,
                                    ba_u8,
                                    alpha_test,
                                    alpha_ref,
                                );
                            }
                        }
                    }
                    crate::profile::record(t_sh, "gfx.blit.dest_alpha", area_px);
                    return;
                }

                // Dedicated 1:1 unscaled horizontal contiguous slice path
                let is_1to1 = dpx_dx == 65536
                    && (px_start_fp >> 16) >= sx_min
                    && ((px_start_fp >> 16) + count as i64 - 1) <= sx_max;
                if is_1to1 {
                    const ALPHA_MASK: u64 = 0xFF00_0000_FF00_0000;
                    let sx0 = (px_start_fp >> 16) as usize;
                    if add_blend {
                        let y_start = ys.start;
                        let ys_len = (ys.end - ys.start) as usize;
                        let dst_raw = SendMutPixels {
                            ptr: self.pixels.as_mut_ptr(),
                            len: self.pixels.len(),
                        };
                        let ba_sq = div255(ba * ba);
                        let process_add_rows = |r_start: usize, r_end: usize| {
                            for ri in r_start..r_end {
                                let y = y_start + ri as i32;
                                let Some(py) = row_py(y) else {
                                    continue;
                                };
                                let s_start = (py * src_stride + sx0) * 4;
                                let d_start = (y as usize * dst_stride + dx0) * 4;
                                let src_row = &src_rgba[s_start..s_start + count * 4];
                                // SAFETY: Every `ri` maps to a strictly distinct `y` row.
                                let dst_row = unsafe { dst_raw.row_slice_mut(d_start, count * 4) };
                                let mut s_chunks = src_row.chunks_exact(16);
                                let mut d_chunks = dst_row.chunks_exact_mut(16);
                                if rgb_white && ba_u8 == 255 {
                                    for (s16, d16) in (&mut s_chunks).zip(&mut d_chunks) {
                                        let lo = u64::from_le_bytes(s16[0..8].try_into().unwrap());
                                        let hi = u64::from_le_bytes(s16[8..16].try_into().unwrap());
                                        if ((lo | hi) & ALPHA_MASK) == 0 {
                                            continue;
                                        }
                                        if (lo & hi & ALPHA_MASK) == ALPHA_MASK {
                                            for i in 0..4 {
                                                let off = i * 4;
                                                d16[off] = d16[off].saturating_add(s16[off]);
                                                d16[off + 1] = d16[off + 1].saturating_add(s16[off + 1]);
                                                d16[off + 2] = d16[off + 2].saturating_add(s16[off + 2]);
                                                d16[off + 3] = 255;
                                            }
                                            continue;
                                        }
                                        for i in 0..4 {
                                            let off = i * 4;
                                            let s = &s16[off..off + 4];
                                            let sa = s[3];
                                            if sa == 0 {
                                                continue;
                                            }
                                            let d = &mut d16[off..off + 4];
                                            if sa == 255 {
                                                d[0] = d[0].saturating_add(s[0]);
                                                d[1] = d[1].saturating_add(s[1]);
                                                d[2] = d[2].saturating_add(s[2]);
                                                d[3] = 255;
                                            } else {
                                                let a = u32::from(sa);
                                                if (s[0] | s[1] | s[2]) != 0 {
                                                    d[0] = d[0].saturating_add(div255(u32::from(s[0]) * a));
                                                    d[1] = d[1].saturating_add(div255(u32::from(s[1]) * a));
                                                    d[2] = d[2].saturating_add(div255(u32::from(s[2]) * a));
                                                }
                                                d[3] = d[3].saturating_add(div255(a * a));
                                            }
                                        }
                                    }
                                    for (s, d) in s_chunks
                                        .remainder()
                                        .chunks_exact(4)
                                        .zip(d_chunks.into_remainder().chunks_exact_mut(4))
                                    {
                                        let sa = s[3];
                                        if sa == 0 {
                                            continue;
                                        }
                                        if sa == 255 {
                                            d[0] = d[0].saturating_add(s[0]);
                                            d[1] = d[1].saturating_add(s[1]);
                                            d[2] = d[2].saturating_add(s[2]);
                                            d[3] = 255;
                                        } else {
                                            let a = u32::from(sa);
                                            if (s[0] | s[1] | s[2]) != 0 {
                                                d[0] = d[0].saturating_add(div255(u32::from(s[0]) * a));
                                                d[1] = d[1].saturating_add(div255(u32::from(s[1]) * a));
                                                d[2] = d[2].saturating_add(div255(u32::from(s[2]) * a));
                                            }
                                            d[3] = d[3].saturating_add(div255(a * a));
                                        }
                                    }
                                } else {
                                    for (s16, d16) in (&mut s_chunks).zip(&mut d_chunks) {
                                        let lo = u64::from_le_bytes(s16[0..8].try_into().unwrap());
                                        let hi = u64::from_le_bytes(s16[8..16].try_into().unwrap());
                                        if ((lo | hi) & ALPHA_MASK) == 0 {
                                            continue;
                                        }
                                        for i in 0..4 {
                                            let off = i * 4;
                                            let s = &s16[off..off + 4];
                                            let s3 = s[3];
                                            if s3 == 0 {
                                                continue;
                                            }
                                            let sa = if ba_u8 == 255 {
                                                s3
                                            } else if s3 == 255 {
                                                ba_u8
                                            } else {
                                                div255(u32::from(s3) * ba)
                                            };
                                            if sa == 0 {
                                                continue;
                                            }
                                            let d = &mut d16[off..off + 4];
                                            let a = u32::from(sa);
                                            if (s[0] | s[1] | s[2]) != 0 {
                                                let (sr, sg, sb) = if rgb_white {
                                                    (u32::from(s[0]), u32::from(s[1]), u32::from(s[2]))
                                                } else {
                                                    (
                                                        u32::from(div255(u32::from(s[0]) * br)),
                                                        u32::from(div255(u32::from(s[1]) * bg)),
                                                        u32::from(div255(u32::from(s[2]) * bb)),
                                                    )
                                                };
                                                d[0] = d[0].saturating_add(div255(sr * a));
                                                d[1] = d[1].saturating_add(div255(sg * a));
                                                d[2] = d[2].saturating_add(div255(sb * a));
                                            }
                                            d[3] = d[3].saturating_add(if s3 == 255 { ba_sq } else { div255(a * a) });
                                        }
                                    }
                                    for (s, d) in s_chunks
                                        .remainder()
                                        .chunks_exact(4)
                                        .zip(d_chunks.into_remainder().chunks_exact_mut(4))
                                    {
                                        let s3 = s[3];
                                        if s3 == 0 {
                                            continue;
                                        }
                                        let sa = if ba_u8 == 255 {
                                            s3
                                        } else if s3 == 255 {
                                            ba_u8
                                        } else {
                                            div255(u32::from(s3) * ba)
                                        };
                                        if sa == 0 {
                                            continue;
                                        }
                                        let a = u32::from(sa);
                                        if (s[0] | s[1] | s[2]) != 0 {
                                            let (sr, sg, sb) = if rgb_white {
                                                (u32::from(s[0]), u32::from(s[1]), u32::from(s[2]))
                                            } else {
                                                (
                                                    u32::from(div255(u32::from(s[0]) * br)),
                                                    u32::from(div255(u32::from(s[1]) * bg)),
                                                    u32::from(div255(u32::from(s[2]) * bb)),
                                                )
                                            };
                                            d[0] = d[0].saturating_add(div255(sr * a));
                                            d[1] = d[1].saturating_add(div255(sg * a));
                                            d[2] = d[2].saturating_add(div255(sb * a));
                                        }
                                        d[3] = d[3].saturating_add(if s3 == 255 { ba_sq } else { div255(a * a) });
                                    }
                                }
                            }
                        };
                        if area_px >= 65_536 && ys_len >= 48 {
                            parallel_pool::parallel_for(ys_len, 24, &process_add_rows);
                        } else {
                            process_add_rows(0, ys_len);
                        }
                        crate::profile::record(t_sh, "gfx.blit.1to1", area_px);
                        return;
                    }
                    for y in ys {
                        let Some(py) = row_py(y) else {
                            continue;
                        };
                        let s_start = (py * src_stride + sx0) * 4;
                        let d_start = (y as usize * dst_stride + dx0) * 4;
                        let src_row = &src_rgba[s_start..s_start + count * 4];
                        let dst_row = &mut self.pixels[d_start..d_start + count * 4];
                        if !blend_enabled && untinted {
                            dst_row.copy_from_slice(src_row);
                        } else if untinted {
                            let mut s_chunks = src_row.chunks_exact(16);
                            let mut d_chunks = dst_row.chunks_exact_mut(16);
                            for (s16, d16) in (&mut s_chunks).zip(&mut d_chunks) {
                                let lo = u64::from_le_bytes(s16[0..8].try_into().unwrap());
                                let hi = u64::from_le_bytes(s16[8..16].try_into().unwrap());
                                if (lo & hi & ALPHA_MASK) == ALPHA_MASK {
                                    d16.copy_from_slice(s16);
                                    continue;
                                }
                                if ((lo | hi) & ALPHA_MASK) == 0 {
                                    continue;
                                }
                                for i in 0..4 {
                                    let off = i * 4;
                                    let s = &s16[off..off + 4];
                                    let sa = s[3];
                                    if sa == 0 {
                                        continue;
                                    }
                                    let d = &mut d16[off..off + 4];
                                    if sa == 255 {
                                        d.copy_from_slice(s);
                                    } else {
                                        let a64 = u64::from(sa);
                                        let sp = rgba_to_lanes([s[0], s[1], s[2], sa]) * a64;
                                        blend_over_swar(d, sp, 255 - a64);
                                    }
                                }
                            }
                            for (s, d) in s_chunks
                                .remainder()
                                .chunks_exact(4)
                                .zip(d_chunks.into_remainder().chunks_exact_mut(4))
                            {
                                let sa = s[3];
                                if sa == 0 {
                                    continue;
                                }
                                if sa == 255 {
                                    d.copy_from_slice(s);
                                } else {
                                    let a64 = u64::from(sa);
                                    let sp = rgba_to_lanes([s[0], s[1], s[2], sa]) * a64;
                                    blend_over_swar(d, sp, 255 - a64);
                                }
                            }
                        } else if rgb_white {
                            let mut s_chunks = src_row.chunks_exact(16);
                            let mut d_chunks = dst_row.chunks_exact_mut(16);
                            for (s16, d16) in (&mut s_chunks).zip(&mut d_chunks) {
                                let lo = u64::from_le_bytes(s16[0..8].try_into().unwrap());
                                let hi = u64::from_le_bytes(s16[8..16].try_into().unwrap());
                                if blend_enabled && ((lo | hi) & ALPHA_MASK) == 0 {
                                    continue;
                                }
                                if blend_enabled && ba_u8 < 255 && (lo & hi & ALPHA_MASK) == ALPHA_MASK {
                                    for i in 0..4 {
                                        let o = i * 4;
                                        let sp = rgba_to_lanes([s16[o], s16[o + 1], s16[o + 2], ba_u8]) * ba64;
                                        blend_over_swar(&mut d16[o..o + 4], sp, inv_ba64);
                                    }
                                    continue;
                                }
                                for i in 0..4 {
                                    let o = i * 4;
                                    let s = &s16[o..o + 4];
                                    if blend_enabled && s[3] == 0 {
                                        continue;
                                    }
                                    let sa = if s[3] == 255 {
                                        ba_u8
                                    } else {
                                        div255(u32::from(s[3]) * ba)
                                    };
                                    if blend_enabled && sa == 0 {
                                        continue;
                                    }
                                    let d = &mut d16[o..o + 4];
                                    if !blend_enabled || sa == 255 {
                                        d[0] = s[0];
                                        d[1] = s[1];
                                        d[2] = s[2];
                                        d[3] = sa;
                                    } else if s[3] == 255 {
                                        let sp = rgba_to_lanes([s[0], s[1], s[2], ba_u8]) * ba64;
                                        blend_over_swar(d, sp, inv_ba64);
                                    } else {
                                        let a64 = u64::from(sa);
                                        let sp = rgba_to_lanes([s[0], s[1], s[2], sa]) * a64;
                                        blend_over_swar(d, sp, 255 - a64);
                                    }
                                }
                            }
                            for (s, d) in s_chunks
                                .remainder()
                                .chunks_exact(4)
                                .zip(d_chunks.into_remainder().chunks_exact_mut(4))
                            {
                                if blend_enabled && s[3] == 0 {
                                    continue;
                                }
                                let sa = if s[3] == 255 {
                                    ba_u8
                                } else {
                                    div255(u32::from(s[3]) * ba)
                                };
                                if blend_enabled && sa == 0 {
                                    continue;
                                }
                                if !blend_enabled || sa == 255 {
                                    d[0] = s[0];
                                    d[1] = s[1];
                                    d[2] = s[2];
                                    d[3] = sa;
                                } else if s[3] == 255 {
                                    let sp = rgba_to_lanes([s[0], s[1], s[2], ba_u8]) * ba64;
                                    blend_over_swar(d, sp, inv_ba64);
                                } else {
                                    let a64 = u64::from(sa);
                                    let sp = rgba_to_lanes([s[0], s[1], s[2], sa]) * a64;
                                    blend_over_swar(d, sp, 255 - a64);
                                }
                            }
                        } else {
                            let mut s_chunks = src_row.chunks_exact(16);
                            let mut d_chunks = dst_row.chunks_exact_mut(16);
                            for (s16, d16) in (&mut s_chunks).zip(&mut d_chunks) {
                                if blend_enabled {
                                    let lo = u64::from_le_bytes(s16[0..8].try_into().unwrap());
                                    let hi = u64::from_le_bytes(s16[8..16].try_into().unwrap());
                                    if ((lo | hi) & ALPHA_MASK) == 0 {
                                        continue;
                                    }
                                }
                                for i in 0..4 {
                                    let o = i * 4;
                                    let s = &s16[o..o + 4];
                                    if blend_enabled && s[3] == 0 {
                                        continue;
                                    }
                                    let sa = if ba_u8 == 255 {
                                        s[3]
                                    } else if s[3] == 255 {
                                        ba_u8
                                    } else {
                                        div255(u32::from(s[3]) * ba)
                                    };
                                    if blend_enabled && sa == 0 {
                                        continue;
                                    }
                                    let sr = div255(u32::from(s[0]) * br);
                                    let sg = div255(u32::from(s[1]) * bg);
                                    let sb = div255(u32::from(s[2]) * bb);
                                    let d = &mut d16[o..o + 4];
                                    if !blend_enabled || sa == 255 {
                                        d[0] = sr;
                                        d[1] = sg;
                                        d[2] = sb;
                                        d[3] = sa;
                                    } else {
                                        let a64 = u64::from(sa);
                                        let sp = rgba_to_lanes([sr, sg, sb, sa]) * a64;
                                        blend_over_swar(d, sp, 255 - a64);
                                    }
                                }
                            }
                            for (s, d) in s_chunks
                                .remainder()
                                .chunks_exact(4)
                                .zip(d_chunks.into_remainder().chunks_exact_mut(4))
                            {
                                if blend_enabled && s[3] == 0 {
                                    continue;
                                }
                                let sa = if ba_u8 == 255 {
                                    s[3]
                                } else if s[3] == 255 {
                                    ba_u8
                                } else {
                                    div255(u32::from(s[3]) * ba)
                                };
                                if blend_enabled && sa == 0 {
                                    continue;
                                }
                                let sr = div255(u32::from(s[0]) * br);
                                let sg = div255(u32::from(s[1]) * bg);
                                let sb = div255(u32::from(s[2]) * bb);
                                if !blend_enabled || sa == 255 {
                                    d[0] = sr;
                                    d[1] = sg;
                                    d[2] = sb;
                                    d[3] = sa;
                                } else {
                                    let a64 = u64::from(sa);
                                    let sp = rgba_to_lanes([sr, sg, sb, sa]) * a64;
                                    blend_over_swar(d, sp, 255 - a64);
                                }
                            }
                        }
                    }
                    crate::profile::record(t_sh, "gfx.blit.1to1", area_px);
                    return;
                }

                // Dedicated exact 2x horizontal + paired 2x vertical path (320x240 -> 640x480 view).
                let lead_2x = usize::from((px_start_fp & 0xFFFF) >= 32768);
                let pairs_2x = count.saturating_sub(lead_2x) / 2;
                let sx0_2x = (px_start_fp + (lead_2x as i64) * 32768) >> 16;
                if dpx_dx == 32768
                    && pairs_2x > 0
                    && (px_start_fp >> 16) >= sx_min
                    && sx0_2x + pairs_2x as i64 <= sx_max + 1
                {
                    let sx0 = sx0_2x as usize;
                    let lead_px = (px_start_fp >> 16).clamp(sx_min, sx_max) as usize;
                    let tail_start = lead_2x + pairs_2x * 2;
                    let has_tail = tail_start < count;
                    let tail_px = if has_tail {
                        ((px_start_fp + (tail_start as i64) * 32768) >> 16)
                            .clamp(sx_min, sx_max) as usize
                    } else {
                        0
                    };
                    #[inline(always)]
                    fn blit_one_px(
                        d: &mut [u8],
                        s: &[u8],
                        blend_enabled: bool,
                        add_blend: bool,
                        untinted: bool,
                        rgb_white: bool,
                        br: u32,
                        bg: u32,
                        bb: u32,
                        ba: u32,
                        ba_u8: u8,
                        ba64: u64,
                        inv_ba64: u64,
                    ) {
                        if add_blend {
                            if s[3] == 0 {
                                return;
                            }
                            let sa = if ba_u8 == 255 {
                                s[3]
                            } else if s[3] == 255 {
                                ba_u8
                            } else {
                                div255(u32::from(s[3]) * ba)
                            };
                            if sa == 0 {
                                return;
                            }
                            let a = u32::from(sa);
                            let (sr, sg, sb) = if rgb_white {
                                (u32::from(s[0]), u32::from(s[1]), u32::from(s[2]))
                            } else {
                                (
                                    u32::from(div255(u32::from(s[0]) * br)),
                                    u32::from(div255(u32::from(s[1]) * bg)),
                                    u32::from(div255(u32::from(s[2]) * bb)),
                                )
                            };
                            d[0] = d[0].saturating_add(div255(sr * a));
                            d[1] = d[1].saturating_add(div255(sg * a));
                            d[2] = d[2].saturating_add(div255(sb * a));
                            d[3] = d[3].saturating_add(div255(a * a));
                        } else if untinted {
                            let sa = s[3];
                            if !blend_enabled || sa == 255 {
                                d.copy_from_slice(s);
                            } else if sa != 0 {
                                let a64 = u64::from(sa);
                                let sp = rgba_to_lanes([s[0], s[1], s[2], sa]) * a64;
                                blend_over_swar(d, sp, 255 - a64);
                            }
                        } else if rgb_white {
                            let s3 = s[3];
                            if !blend_enabled {
                                let sa = if s3 == 255 { ba_u8 } else { div255(u32::from(s3) * ba) };
                                d[0] = s[0];
                                d[1] = s[1];
                                d[2] = s[2];
                                d[3] = sa;
                            } else if s3 == 255 {
                                let sp = rgba_to_lanes([s[0], s[1], s[2], ba_u8]) * ba64;
                                blend_over_swar(d, sp, inv_ba64);
                            } else if s3 != 0 {
                                let sa = div255(u32::from(s3) * ba);
                                if sa != 0 {
                                    let a64 = u64::from(sa);
                                    let sp = rgba_to_lanes([s[0], s[1], s[2], sa]) * a64;
                                    blend_over_swar(d, sp, 255 - a64);
                                }
                            }
                        } else {
                            let s3 = s[3];
                            if blend_enabled && s3 == 0 {
                                return;
                            }
                            let sa = if ba_u8 == 255 {
                                s3
                            } else if s3 == 255 {
                                ba_u8
                            } else {
                                div255(u32::from(s3) * ba)
                            };
                            if !blend_enabled || sa == 255 {
                                d[0] = div255(u32::from(s[0]) * br);
                                d[1] = div255(u32::from(s[1]) * bg);
                                d[2] = div255(u32::from(s[2]) * bb);
                                d[3] = sa;
                            } else if sa != 0 {
                                let sr = div255(u32::from(s[0]) * br);
                                let sg = div255(u32::from(s[1]) * bg);
                                let sb = div255(u32::from(s[2]) * bb);
                                let a64 = u64::from(sa);
                                let sp = rgba_to_lanes([sr, sg, sb, sa]) * a64;
                                blend_over_swar(d, sp, 255 - a64);
                            }
                        }
                    }

                    let mut y = ys.start;
                    while y < ys.end {
                        let Some(py) = row_py(y) else {
                            y += 1;
                            continue;
                        };
                        let srow_start = py * src_stride * 4;
                        let src_row = &src_rgba[srow_start..srow_start + src_stride * 4];
                        let src_mid = &src_row[sx0 * 4..(sx0 + pairs_2x) * 4];
                        let paired = y + 1 < ys.end && row_py(y + 1) == Some(py);
                        if paired {
                            let d0_start = (y as usize * dst_stride + dx0) * 4;
                            let split_at = (y as usize + 1) * dst_stride * 4;
                            let (top, bot) = self.pixels.split_at_mut(split_at);
                            let dst0 = &mut top[d0_start..d0_start + count * 4];
                            let dst1 = &mut bot[dx0 * 4..dx0 * 4 + count * 4];
                            if lead_2x == 1 {
                                let s = &src_row[lead_px * 4..lead_px * 4 + 4];
                                blit_one_px(&mut dst0[0..4], s, blend_enabled, add_blend, untinted, rgb_white, br, bg, bb, ba, ba_u8, ba64, inv_ba64);
                                blit_one_px(&mut dst1[0..4], s, blend_enabled, add_blend, untinted, rgb_white, br, bg, bb, ba, ba_u8, ba64, inv_ba64);
                            }
                            const ALPHA_MASK: u64 = 0xFF00_0000_FF00_0000;
                            let d0_mid = &mut dst0[lead_2x * 4..(lead_2x + pairs_2x * 2) * 4];
                            let d1_mid = &mut dst1[lead_2x * 4..(lead_2x + pairs_2x * 2) * 4];
                            if untinted && !add_blend {
                                let mut s_chunks = src_mid.chunks_exact(16);
                                let mut d0_chunks = d0_mid.chunks_exact_mut(32);
                                let mut d1_chunks = d1_mid.chunks_exact_mut(32);
                                for (s16, (d0_32, d1_32)) in
                                    (&mut s_chunks).zip((&mut d0_chunks).zip(&mut d1_chunks))
                                {
                                    let lo = u64::from_le_bytes(s16[0..8].try_into().unwrap());
                                    let hi = u64::from_le_bytes(s16[8..16].try_into().unwrap());
                                    if blend_enabled && ((lo | hi) & ALPHA_MASK) == 0 {
                                        continue;
                                    }
                                    if !blend_enabled || (lo & hi & ALPHA_MASK) == ALPHA_MASK {
                                        let p0 = lo & 0xFFFF_FFFF;
                                        let p1 = lo >> 32;
                                        let p2 = hi & 0xFFFF_FFFF;
                                        let p3 = hi >> 32;
                                        let w0 = (p0 | (p0 << 32)).to_le_bytes();
                                        let w1 = (p1 | (p1 << 32)).to_le_bytes();
                                        let w2 = (p2 | (p2 << 32)).to_le_bytes();
                                        let w3 = (p3 | (p3 << 32)).to_le_bytes();
                                        d0_32[0..8].copy_from_slice(&w0);
                                        d0_32[8..16].copy_from_slice(&w1);
                                        d0_32[16..24].copy_from_slice(&w2);
                                        d0_32[24..32].copy_from_slice(&w3);
                                        d1_32[0..8].copy_from_slice(&w0);
                                        d1_32[8..16].copy_from_slice(&w1);
                                        d1_32[16..24].copy_from_slice(&w2);
                                        d1_32[24..32].copy_from_slice(&w3);
                                        continue;
                                    }
                                    for i in 0..4 {
                                        let s = &s16[i * 4..i * 4 + 4];
                                        let sa = s[3];
                                        let o = i * 8;
                                        if sa == 255 {
                                            let p32 = u32::from_le_bytes([s[0], s[1], s[2], 255]) as u64;
                                            let p64 = (p32 | (p32 << 32)).to_le_bytes();
                                            d0_32[o..o + 8].copy_from_slice(&p64);
                                            d1_32[o..o + 8].copy_from_slice(&p64);
                                        } else if sa != 0 {
                                            let a64 = u64::from(sa);
                                            let sp = rgba_to_lanes([s[0], s[1], s[2], sa]) * a64;
                                            blend_over_2x2(&mut d0_32[o..o + 8], &mut d1_32[o..o + 8], sp, 255 - a64);
                                        }
                                    }
                                }
                                for (s, (d0p, d1p)) in s_chunks.remainder().chunks_exact(4).zip(
                                    d0_chunks
                                        .into_remainder()
                                        .chunks_exact_mut(8)
                                        .zip(d1_chunks.into_remainder().chunks_exact_mut(8)),
                                ) {
                                    let sa = s[3];
                                    if !blend_enabled || sa == 255 {
                                        let p32 = u32::from_le_bytes([s[0], s[1], s[2], sa]) as u64;
                                        let p64 = (p32 | (p32 << 32)).to_le_bytes();
                                        d0p.copy_from_slice(&p64);
                                        d1p.copy_from_slice(&p64);
                                    } else if sa != 0 {
                                        let a64 = u64::from(sa);
                                        let sp = rgba_to_lanes([s[0], s[1], s[2], sa]) * a64;
                                        blend_over_2x2(d0p, d1p, sp, 255 - a64);
                                    }
                                }
                            } else if add_blend {
                                for (s, (d0p, d1p)) in src_mid.chunks_exact(4).zip(
                                    d0_mid.chunks_exact_mut(8).zip(d1_mid.chunks_exact_mut(8)),
                                ) {
                                    if s[3] == 0 {
                                        continue;
                                    }
                                    let sa = if ba_u8 == 255 {
                                        s[3]
                                    } else if s[3] == 255 {
                                        ba_u8
                                    } else {
                                        div255(u32::from(s[3]) * ba)
                                    };
                                    if sa == 0 {
                                        continue;
                                    }
                                    let a = u32::from(sa);
                                    let (sr, sg, sb) = if rgb_white {
                                        (u32::from(s[0]), u32::from(s[1]), u32::from(s[2]))
                                    } else {
                                        (
                                            u32::from(div255(u32::from(s[0]) * br)),
                                            u32::from(div255(u32::from(s[1]) * bg)),
                                            u32::from(div255(u32::from(s[2]) * bb)),
                                        )
                                    };
                                    let ar = div255(sr * a);
                                    let ag = div255(sg * a);
                                    let ab = div255(sb * a);
                                    let aa = div255(a * a);
                                    let (d0a, d0b) = d0p.split_at_mut(4);
                                    let (d1a, d1b) = d1p.split_at_mut(4);
                                    for d in [d0a, d0b, d1a, d1b] {
                                        d[0] = d[0].saturating_add(ar);
                                        d[1] = d[1].saturating_add(ag);
                                        d[2] = d[2].saturating_add(ab);
                                        d[3] = d[3].saturating_add(aa);
                                    }
                                }
                            } else if rgb_white {
                                for (s, (d0p, d1p)) in src_mid.chunks_exact(4).zip(
                                    d0_mid.chunks_exact_mut(8).zip(d1_mid.chunks_exact_mut(8)),
                                ) {
                                    let s3 = s[3];
                                    if !blend_enabled {
                                        let sa = if s3 == 255 { ba_u8 } else { div255(u32::from(s3) * ba) };
                                        let p32 = u32::from_le_bytes([s[0], s[1], s[2], sa]) as u64;
                                        let p64 = (p32 | (p32 << 32)).to_le_bytes();
                                        d0p.copy_from_slice(&p64);
                                        d1p.copy_from_slice(&p64);
                                    } else if s3 == 255 {
                                        let sp = rgba_to_lanes([s[0], s[1], s[2], ba_u8]) * ba64;
                                        blend_over_2x2(d0p, d1p, sp, inv_ba64);
                                    } else if s3 != 0 {
                                        let sa = div255(u32::from(s3) * ba);
                                        if sa != 0 {
                                            let a64 = u64::from(sa);
                                            let sp = rgba_to_lanes([s[0], s[1], s[2], sa]) * a64;
                                            blend_over_2x2(d0p, d1p, sp, 255 - a64);
                                        }
                                    }
                                }
                            } else {
                                for (s, (d0p, d1p)) in src_mid.chunks_exact(4).zip(
                                    d0_mid.chunks_exact_mut(8).zip(d1_mid.chunks_exact_mut(8)),
                                ) {
                                    let s3 = s[3];
                                    if blend_enabled && s3 == 0 {
                                        continue;
                                    }
                                    let sa = if ba_u8 == 255 {
                                        s3
                                    } else if s3 == 255 {
                                        ba_u8
                                    } else {
                                        div255(u32::from(s3) * ba)
                                    };
                                    if !blend_enabled || sa == 255 {
                                        let px = [
                                            div255(u32::from(s[0]) * br),
                                            div255(u32::from(s[1]) * bg),
                                            div255(u32::from(s[2]) * bb),
                                            sa,
                                        ];
                                        let p32 = u32::from_le_bytes(px) as u64;
                                        let p64 = (p32 | (p32 << 32)).to_le_bytes();
                                        d0p.copy_from_slice(&p64);
                                        d1p.copy_from_slice(&p64);
                                    } else if sa != 0 {
                                        let sr = div255(u32::from(s[0]) * br);
                                        let sg = div255(u32::from(s[1]) * bg);
                                        let sb = div255(u32::from(s[2]) * bb);
                                        let a64 = u64::from(sa);
                                        let sp = rgba_to_lanes([sr, sg, sb, sa]) * a64;
                                        blend_over_2x2(d0p, d1p, sp, 255 - a64);
                                    }
                                }
                            }
                            if has_tail {
                                let s = &src_row[tail_px * 4..tail_px * 4 + 4];
                                let off = tail_start * 4;
                                blit_one_px(&mut dst0[off..off + 4], s, blend_enabled, add_blend, untinted, rgb_white, br, bg, bb, ba, ba_u8, ba64, inv_ba64);
                                blit_one_px(&mut dst1[off..off + 4], s, blend_enabled, add_blend, untinted, rgb_white, br, bg, bb, ba, ba_u8, ba64, inv_ba64);
                            }
                            y += 2;
                        } else {
                            let drow_start = (y as usize * dst_stride + dx0) * 4;
                            let dst_row = &mut self.pixels[drow_start..drow_start + count * 4];
                            if lead_2x == 1 {
                                blit_one_px(&mut dst_row[0..4], &src_row[lead_px * 4..lead_px * 4 + 4], blend_enabled, add_blend, untinted, rgb_white, br, bg, bb, ba, ba_u8, ba64, inv_ba64);
                            }
                            let d_mid = &mut dst_row[lead_2x * 4..(lead_2x + pairs_2x * 2) * 4];
                            for (s, dp) in src_mid.chunks_exact(4).zip(d_mid.chunks_exact_mut(8)) {
                                if untinted && !add_blend {
                                    let sa = s[3];
                                    if !blend_enabled || sa == 255 {
                                        let p32 = u32::from_ne_bytes([s[0], s[1], s[2], sa]) as u64;
                                        dp.copy_from_slice(&(p32 | (p32 << 32)).to_ne_bytes());
                                    } else if sa != 0 {
                                        let a64 = u64::from(sa);
                                        let sp = rgba_to_lanes([s[0], s[1], s[2], sa]) * a64;
                                        let inv = 255 - a64;
                                        blend_over_swar(&mut dp[0..4], sp, inv);
                                        blend_over_swar(&mut dp[4..8], sp, inv);
                                    }
                                } else {
                                    blit_one_px(&mut dp[0..4], s, blend_enabled, add_blend, untinted, rgb_white, br, bg, bb, ba, ba_u8, ba64, inv_ba64);
                                    blit_one_px(&mut dp[4..8], s, blend_enabled, add_blend, untinted, rgb_white, br, bg, bb, ba, ba_u8, ba64, inv_ba64);
                                }
                            }
                            if has_tail {
                                let off = tail_start * 4;
                                blit_one_px(&mut dst_row[off..off + 4], &src_row[tail_px * 4..tail_px * 4 + 4], blend_enabled, add_blend, untinted, rgb_white, br, bg, bb, ba, ba_u8, ba64, inv_ba64);
                            }
                            y += 1;
                        }
                    }
                    crate::profile::record(t_sh, "gfx.blit.2x", area_px);
                    return;
                }

                // Upscaled horizontal run-length fast path (for scale > 2.0 where runs average >= 2px):
                // precompute (src_byte_offset, run_len) ONCE across all rows so transparent source pixels
                // skip entire spans and tint/premul is computed once per source pixel instead of per dst pixel.
                // Near-1x upscales (1.0 < scale <= 2.0, e.g. obj_afterimage_screen) fall through to the
                // direct fixed-point loop below to avoid RLE table + nested-slice overhead on 1px runs.
                if dpx_dx != 0 && dpx_dx.abs() < 32768 {
                    let mut stack_runs = [(0u32, 0u16); 1024];
                    let mut heap_runs: Vec<(u32, u16)> = Vec::new();
                    let mut run_count = 0usize;
                    let mut px_fp = px_start_fp;
                    let mut rem = count;
                    while rem > 0 {
                        let cur_px = (px_fp >> 16).clamp(sx_min, sx_max);
                        let mut span = 1usize;
                        px_fp += dpx_dx;
                        while span < rem && span < u16::MAX as usize {
                            let next_px = (px_fp >> 16).clamp(sx_min, sx_max);
                            if next_px != cur_px {
                                break;
                            }
                            span += 1;
                            px_fp += dpx_dx;
                        }
                        let entry = ((cur_px as u32) * 4, span as u16);
                        if heap_runs.is_empty() && run_count < stack_runs.len() {
                            stack_runs[run_count] = entry;
                            run_count += 1;
                        } else {
                            if heap_runs.is_empty() {
                                heap_runs.reserve(run_count + 256);
                                heap_runs.extend_from_slice(&stack_runs[..run_count]);
                            }
                            heap_runs.push(entry);
                        }
                        rem -= span;
                    }
                    let runs: &[(u32, u16)] = if heap_runs.is_empty() {
                        &stack_runs[..run_count]
                    } else {
                        &heap_runs
                    };
                    let y_start = ys.start;
                    let ys_len = (ys.end - ys.start) as usize;
                    let dst_raw = SendMutPixels {
                        ptr: self.pixels.as_mut_ptr(),
                        len: self.pixels.len(),
                    };
                    let process_upscaled_rows = |r_start: usize, r_end: usize| {
                        for ri in r_start..r_end {
                        let y = y_start + ri as i32;
                        let Some(py) = row_py(y) else {
                            continue;
                        };
                        let srow_start = py * src_stride * 4;
                        let src_row = &src_rgba[srow_start..srow_start + src_stride * 4];
                        let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                        // SAFETY: Every `ri` maps to a strictly distinct `y` row.
                        let dst_row = unsafe { dst_raw.row_slice_mut(drow_start, count * 4) };
                        let mut dpos = 0usize;
                        if add_blend {
                            for &(soff, rlen) in runs {
                                let byte_len = usize::from(rlen) * 4;
                                let s = &src_row[soff as usize..soff as usize + 4];
                                if s[3] != 0 {
                                    let sa = if ba_u8 == 255 {
                                        s[3]
                                    } else if s[3] == 255 {
                                        ba_u8
                                    } else {
                                        div255(u32::from(s[3]) * ba)
                                    };
                                    if sa != 0 {
                                        let a = u32::from(sa);
                                        let (sr, sg, sb) = if rgb_white {
                                            (u32::from(s[0]), u32::from(s[1]), u32::from(s[2]))
                                        } else {
                                            (
                                                u32::from(div255(u32::from(s[0]) * br)),
                                                u32::from(div255(u32::from(s[1]) * bg)),
                                                u32::from(div255(u32::from(s[2]) * bb)),
                                            )
                                        };
                                        let ar = div255(sr * a);
                                        let ag = div255(sg * a);
                                        let ab = div255(sb * a);
                                        let aa = div255(a * a);
                                        for d in dst_row[dpos..dpos + byte_len].chunks_exact_mut(4)
                                        {
                                            d[0] = d[0].saturating_add(ar);
                                            d[1] = d[1].saturating_add(ag);
                                            d[2] = d[2].saturating_add(ab);
                                            d[3] = d[3].saturating_add(aa);
                                        }
                                    }
                                }
                                dpos += byte_len;
                            }
                        } else if untinted {
                            for &(soff, rlen) in runs {
                                let byte_len = usize::from(rlen) * 4;
                                let s = &src_row[soff as usize..soff as usize + 4];
                                let sa = s[3];
                                if !blend_enabled || sa == 255 {
                                    fill_rgba(&mut dst_row[dpos..dpos + byte_len], [s[0], s[1], s[2], sa]);
                                } else if sa != 0 {
                                    let a64 = u64::from(sa);
                                    let sp = rgba_to_lanes([s[0], s[1], s[2], sa]) * a64;
                                    let inv = 255 - a64;
                                    for d in dst_row[dpos..dpos + byte_len].chunks_exact_mut(4) {
                                        blend_over_swar(d, sp, inv);
                                    }
                                }
                                dpos += byte_len;
                            }
                        } else if rgb_white {
                            for &(soff, rlen) in runs {
                                let byte_len = usize::from(rlen) * 4;
                                let s = &src_row[soff as usize..soff as usize + 4];
                                let s3 = s[3];
                                if !blend_enabled {
                                    let sa = if s3 == 255 {
                                        ba_u8
                                    } else {
                                        div255(u32::from(s3) * ba)
                                    };
                                    fill_rgba(&mut dst_row[dpos..dpos + byte_len], [s[0], s[1], s[2], sa]);
                                } else if s3 == 255 {
                                    let sp = rgba_to_lanes([s[0], s[1], s[2], ba_u8]) * ba64;
                                    for d in dst_row[dpos..dpos + byte_len].chunks_exact_mut(4) {
                                        blend_over_swar(d, sp, inv_ba64);
                                    }
                                } else if s3 != 0 {
                                    let sa = div255(u32::from(s3) * ba);
                                    if sa != 0 {
                                        let a64 = u64::from(sa);
                                        let sp = rgba_to_lanes([s[0], s[1], s[2], sa]) * a64;
                                        let inv = 255 - a64;
                                        for d in dst_row[dpos..dpos + byte_len].chunks_exact_mut(4)
                                        {
                                            blend_over_swar(d, sp, inv);
                                        }
                                    }
                                }
                                dpos += byte_len;
                            }
                        } else {
                            for &(soff, rlen) in runs {
                                let byte_len = usize::from(rlen) * 4;
                                let s = &src_row[soff as usize..soff as usize + 4];
                                let s3 = s[3];
                                if !(blend_enabled && s3 == 0) {
                                    let sa = if ba_u8 == 255 {
                                        s3
                                    } else if s3 == 255 {
                                        ba_u8
                                    } else {
                                        div255(u32::from(s3) * ba)
                                    };
                                    if !blend_enabled || sa == 255 {
                                        let px = [
                                            div255(u32::from(s[0]) * br),
                                            div255(u32::from(s[1]) * bg),
                                            div255(u32::from(s[2]) * bb),
                                            sa,
                                        ];
                                        fill_rgba(&mut dst_row[dpos..dpos + byte_len], px);
                                    } else if sa != 0 {
                                        let sr = div255(u32::from(s[0]) * br);
                                        let sg = div255(u32::from(s[1]) * bg);
                                        let sb = div255(u32::from(s[2]) * bb);
                                        let a64 = u64::from(sa);
                                        let sp = rgba_to_lanes([sr, sg, sb, sa]) * a64;
                                        let inv = 255 - a64;
                                        for d in dst_row[dpos..dpos + byte_len].chunks_exact_mut(4)
                                        {
                                            blend_over_swar(d, sp, inv);
                                        }
                                    }
                                }
                                dpos += byte_len;
                            }
                        }
                        }
                    };
                    if area_px >= 65_536 && ys_len >= 48 {
                        parallel_pool::parallel_for(ys_len, 24, &process_upscaled_rows);
                    } else {
                        process_upscaled_rows(0, ys_len);
                    }
                    crate::profile::record(t_sh, "gfx.blit.upscaled", area_px);
                    return;
                }

                // Direct fixed-point scaled / flipped horizontal axis-aligned path with SWAR blending
                // and parallel row dispatch for large blits (e.g. obj_afterimage_screen).
                let sx_end_px = (px_start_fp + dpx_dx * (count.saturating_sub(1) as i64)) >> 16;
                let sx_start_px = px_start_fp >> 16;
                let sx_in_bounds = sx_start_px >= sx_min
                    && sx_start_px <= sx_max
                    && sx_end_px >= sx_min
                    && sx_end_px <= sx_max;
                let y_start = ys.start;
                let ys_len = (ys.end - ys.start) as usize;
                let dst_raw = SendMutPixels {
                    ptr: self.pixels.as_mut_ptr(),
                    len: self.pixels.len(),
                };
                let process_scaled_rows = |r_start: usize, r_end: usize| {
                    for ri in r_start..r_end {
                    let y = y_start + ri as i32;
                    let Some(py) = row_py(y) else {
                        continue;
                    };
                    let srow_start = py * src_stride * 4;
                    let src_row = &src_rgba[srow_start..srow_start + src_stride * 4];
                    let drow_start = ((y as usize) * dst_stride + dx0) * 4;
                    // SAFETY: Every `ri` maps to a strictly distinct `y` row.
                    let dst_row = unsafe { dst_raw.row_slice_mut(drow_start, count * 4) };
                    let mut px_fp = px_start_fp;
                    if add_blend {
                        for d in dst_row.chunks_exact_mut(4) {
                            let px = (px_fp >> 16).clamp(sx_min, sx_max) as usize * 4;
                            px_fp += dpx_dx;
                            let s = &src_row[px..px + 4];
                            if s[3] == 0 {
                                continue;
                            }
                            let sa = if ba_u8 == 255 {
                                s[3]
                            } else if s[3] == 255 {
                                ba_u8
                            } else {
                                div255(u32::from(s[3]) * ba)
                            };
                            if sa == 0 {
                                continue;
                            }
                            let a = u32::from(sa);
                            let (sr, sg, sb) = if rgb_white {
                                (u32::from(s[0]), u32::from(s[1]), u32::from(s[2]))
                            } else {
                                (
                                    u32::from(div255(u32::from(s[0]) * br)),
                                    u32::from(div255(u32::from(s[1]) * bg)),
                                    u32::from(div255(u32::from(s[2]) * bb)),
                                )
                            };
                            d[0] = d[0].saturating_add(div255(sr * a));
                            d[1] = d[1].saturating_add(div255(sg * a));
                            d[2] = d[2].saturating_add(div255(sb * a));
                            d[3] = d[3].saturating_add(div255(a * a));
                        }
                    } else if untinted {
                        for d in dst_row.chunks_exact_mut(4) {
                            let px = (px_fp >> 16).clamp(sx_min, sx_max) as usize * 4;
                            px_fp += dpx_dx;
                            let s = &src_row[px..px + 4];
                            let sa = s[3];
                            if blend_enabled && sa == 0 {
                                continue;
                            }
                            if !blend_enabled || sa == 255 {
                                d.copy_from_slice(s);
                            } else {
                                let a64 = u64::from(sa);
                                let sp = rgba_to_lanes([s[0], s[1], s[2], sa]) * a64;
                                blend_over_swar(d, sp, 255 - a64);
                            }
                        }
                    } else if rgb_white {
                        if blend_enabled && sx_in_bounds {
                            for d in dst_row.chunks_exact_mut(4) {
                                let px = (px_fp >> 16) as usize * 4;
                                px_fp += dpx_dx;
                                let s = &src_row[px..px + 4];
                                let s3 = s[3];
                                if s3 == 255 {
                                    let sp = rgba_to_lanes([s[0], s[1], s[2], ba_u8]) * ba64;
                                    blend_over_swar(d, sp, inv_ba64);
                                } else if s3 != 0 {
                                    let sa = div255(u32::from(s3) * ba);
                                    if sa != 0 {
                                        let a64 = u64::from(sa);
                                        let sp = rgba_to_lanes([s[0], s[1], s[2], sa]) * a64;
                                        blend_over_swar(d, sp, 255 - a64);
                                    }
                                }
                            }
                        } else {
                            for d in dst_row.chunks_exact_mut(4) {
                                let px = (px_fp >> 16).clamp(sx_min, sx_max) as usize * 4;
                                px_fp += dpx_dx;
                                let s = &src_row[px..px + 4];
                                let s3 = s[3];
                                if blend_enabled && s3 == 0 {
                                    continue;
                                }
                                if !blend_enabled {
                                    let sa = if s3 == 255 {
                                        ba_u8
                                    } else {
                                        div255(u32::from(s3) * ba)
                                    };
                                    d[0] = s[0];
                                    d[1] = s[1];
                                    d[2] = s[2];
                                    d[3] = sa;
                                } else if s3 == 255 {
                                    let sp = rgba_to_lanes([s[0], s[1], s[2], ba_u8]) * ba64;
                                    blend_over_swar(d, sp, inv_ba64);
                                } else {
                                    let sa = div255(u32::from(s3) * ba);
                                    if sa != 0 {
                                        let a64 = u64::from(sa);
                                        let sp = rgba_to_lanes([s[0], s[1], s[2], sa]) * a64;
                                        blend_over_swar(d, sp, 255 - a64);
                                    }
                                }
                            }
                        }
                    } else {
                        for d in dst_row.chunks_exact_mut(4) {
                            let px = (px_fp >> 16).clamp(sx_min, sx_max) as usize * 4;
                            px_fp += dpx_dx;
                            let s = &src_row[px..px + 4];
                            if blend_enabled && s[3] == 0 {
                                continue;
                            }
                            let sa = if ba_u8 == 255 {
                                s[3]
                            } else if s[3] == 255 {
                                ba_u8
                            } else {
                                div255(u32::from(s[3]) * ba)
                            };
                            if blend_enabled && sa == 0 {
                                continue;
                            }
                            let sr = div255(u32::from(s[0]) * br);
                            let sg = div255(u32::from(s[1]) * bg);
                            let sb = div255(u32::from(s[2]) * bb);
                            if !blend_enabled || sa == 255 {
                                d[0] = sr;
                                d[1] = sg;
                                d[2] = sb;
                                d[3] = sa;
                            } else {
                                let a64 = u64::from(sa);
                                let sp = rgba_to_lanes([sr, sg, sb, sa]) * a64;
                                blend_over_swar(d, sp, 255 - a64);
                            }
                        }
                    }
                    }
                };
                if area_px >= 65_536 && ys_len >= 48 {
                    parallel_pool::parallel_for(ys_len, 24, &process_scaled_rows);
                } else {
                    process_scaled_rows(0, ys_len);
                }
                crate::profile::record(t_sh, "gfx.blit.downscaled", area_px);
                return;
            }
        }

        // General / rotated / linear / fog / gradient path using incremental affine local-space stepping!
        let [ia, ib, ic, id, itx, ity] = self.projection.inverse_matrix();
        let inv_sx = 1.0 / style.scale[0];
        let inv_sy = 1.0 / style.scale[1];
        let dlx_dx = (ia * cos - ic * sin) * inv_sx;
        let dlx_dy = (ib * cos - id * sin) * inv_sx;
        let dly_dx = (ia * sin + ic * cos) * inv_sy;
        let dly_dy = (ib * sin + id * cos) * inv_sy;

        let x0_f = f64::from(xs.start) + 0.5;
        let y0_f = f64::from(ys.start) + 0.5;
        let wx0 = ia * x0_f + ib * y0_f + itx;
        let wy0 = ic * x0_f + id * y0_f + ity;
        let rx0 = wx0 - style.position[0];
        let ry0 = wy0 - style.position[1];
        let mut row_lx = (rx0 * cos - ry0 * sin) * inv_sx - local_x;
        let mut row_ly = (rx0 * sin + ry0 * cos) * inv_sy - local_y;
        let same_u = sw == dw;
        let same_v = sh == dh;
        let scale_u = sw / dw;
        let scale_v = sh / dh;

        let linear = self.raster.linear;
        let raster = self.raster;
        let untinted = blend == [255, 255, 255, 255] && style.gradient.is_none();
        let has_grad = style.gradient.is_some();
        let stride = self.width as usize;
        let dx0 = xs.start as usize;
        let count = (xs.end - xs.start) as usize;

        // Fast rotated / affine nearest-neighbor path with O(1) per-scanline clipping & SWAR blend
        // (also handles 100% solid fog from d3d_set_fog/draw_sprite_ext_flash).
        if !linear
            && !has_grad
            && (raster.fog.is_none() || matches!(raster.fog, Some((_, 255))))
            && full_mask
            && (normal_blend || add_blend || dest_alpha_blend || !raster.blend)
            && image.width > 0
            && image.height > 0
        {
            let sx_min = sx.floor().max(0.0) as usize;
            let sx_max = ((sx + sw).ceil() as usize)
                .saturating_sub(1)
                .min(image.width - 1);
            let sy_min = sy.floor().max(0.0) as usize;
            let sy_max = ((sy + sh).ceil() as usize)
                .saturating_sub(1)
                .min(image.height - 1);
            if sx_min <= sx_max && sy_min <= sy_max {
                let img_w_f = image.width as f64;
                let img_h_f = image.height as f64;
                let src_stride = image.width;
                let src_rgba = image.rgba;
                let blend_enabled = raster.blend;
                let solid_fog: Option<[u8; 3]> = raster.fog.map(|(fc, _)| [fc[0], fc[1], fc[2]]);
                let untinted_rgb = blend[0] == 255 && blend[1] == 255 && blend[2] == 255;
                let [br, bg, bb, ba] = [
                    u32::from(blend[0]),
                    u32::from(blend[1]),
                    u32::from(blend[2]),
                    u32::from(blend[3]),
                ];
                let ba_u8 = blend[3];
                for y in ys {
                    if let Some((lo, hi)) =
                        clip_affine_span(row_lx, dlx_dx, dw, row_ly, dly_dx, dh, count)
                    {
                        let f_lo = lo as f64;
                        let mut lx = row_lx + f_lo * dlx_dx;
                        let mut ly = row_ly + f_lo * dly_dx;
                        let row_start = (y as usize * stride + dx0 + lo) * 4;
                        let dst_row = &mut self.pixels[row_start..row_start + (hi - lo) * 4];
                        for d in dst_row.chunks_exact_mut(4) {
                            if lx >= 0.0 && lx < dw && ly >= 0.0 && ly < dh {
                                let sample_x = if same_u { sx + lx } else { sx + lx * scale_u };
                                let sample_y = if same_v { sy + ly } else { sy + ly * scale_v };
                                if sample_x >= 0.0
                                    && sample_y >= 0.0
                                    && sample_x < img_w_f
                                    && sample_y < img_h_f
                                {
                                    let px = (sample_x as usize).clamp(sx_min, sx_max);
                                    let py = (sample_y as usize).clamp(sy_min, sy_max);
                                    let off = (py * src_stride + px) * 4;
                                    if dest_alpha_blend && d[3] == 0 {
                                        lx += dlx_dx;
                                        ly += dly_dx;
                                        continue;
                                    }
                                    let sa = src_rgba[off + 3];
                                    let alpha_test = raster.alpha_test;
                                    let alpha_ref = raster.alpha_ref;
                                    if !((normal_blend || add_blend || alpha_test) && sa == 0) {
                                        let a = if ba_u8 == 255 {
                                            sa
                                        } else {
                                            div255(u32::from(sa) * ba)
                                        };
                                        if (!alpha_test || a > alpha_ref) && !((normal_blend || add_blend) && a == 0) {
                                            let (r, g, b) = if let Some([fr, fg, fb]) = solid_fog {
                                                (fr, fg, fb)
                                            } else if untinted_rgb {
                                                (
                                                    src_rgba[off],
                                                    src_rgba[off + 1],
                                                    src_rgba[off + 2],
                                                )
                                            } else {
                                                (
                                                    div255(u32::from(src_rgba[off]) * br),
                                                    div255(u32::from(src_rgba[off + 1]) * bg),
                                                    div255(u32::from(src_rgba[off + 2]) * bb),
                                                )
                                            };
                                            if !blend_enabled {
                                                d[0] = r;
                                                d[1] = g;
                                                d[2] = b;
                                                d[3] = a;
                                            } else if dest_alpha_blend {
                                                if d[3] == 255 {
                                                    d[0] = r;
                                                    d[1] = g;
                                                    d[2] = b;
                                                    d[3] = a;
                                                } else {
                                                    let rgba = [r, g, b, a];
                                                    blend_dest_alpha_swar(d, rgba_to_lanes(rgba), rgba);
                                                }
                                            } else if add_blend {
                                                let a32 = u32::from(a);
                                                d[0] = d[0].saturating_add(div255(u32::from(r) * a32));
                                                d[1] = d[1].saturating_add(div255(u32::from(g) * a32));
                                                d[2] = d[2].saturating_add(div255(u32::from(b) * a32));
                                                d[3] = d[3].saturating_add(div255(u32::from(a) * a32));
                                            } else if a == 255 {
                                                d[0] = r;
                                                d[1] = g;
                                                d[2] = b;
                                                d[3] = 255;
                                            } else {
                                                let a64 = u64::from(a);
                                                blend_over_swar(
                                                    d,
                                                    rgba_to_lanes([r, g, b, a]) * a64,
                                                    255 - a64,
                                                );
                                            }
                                        }
                                    }
                                }
                            }
                            lx += dlx_dx;
                            ly += dly_dx;
                        }
                    }
                    row_lx += dlx_dy;
                    row_ly += dly_dy;
                }
                crate::profile::record(t_sh, "gfx.blit.rotated", area_px);
                return;
            }
        }

        for y in ys {
            if let Some((lo, hi)) =
                clip_affine_span(row_lx, dlx_dx, dw, row_ly, dly_dx, dh, count)
            {
                let f_lo = lo as f64;
                let mut lx = row_lx + f_lo * dlx_dx;
                let mut ly = row_ly + f_lo * dly_dx;
                let row_start = (y as usize * stride + dx0 + lo) * 4;
                let dst_row = &mut self.pixels[row_start..row_start + (hi - lo) * 4];
                for d in dst_row.chunks_exact_mut(4) {
                    if lx >= 0.0 && lx < dw && ly >= 0.0 && ly < dh {
                        let sample_x = if same_u { sx + lx } else { sx + lx * scale_u };
                        let sample_y = if same_v { sy + ly } else { sy + ly * scale_v };
                        if let Some(sample) =
                            image.sample([sample_x, sample_y], page.source, linear)
                        {
                            if !((normal_blend || replace_blend) && sample[3] == 0)
                                && !(subtract_blend && sample == [0, 0, 0, 0])
                            {
                                let rgba = if untinted {
                                    sample
                                } else {
                                    let b = if has_grad {
                                        style
                                            .gradient
                                            .unwrap()
                                            .rgba([dx + lx, dy + ly], blend[3])
                                    } else {
                                        blend
                                    };
                                    [
                                        div255(u32::from(sample[0]) * u32::from(b[0])),
                                        div255(u32::from(sample[1]) * u32::from(b[1])),
                                        div255(u32::from(sample[2]) * u32::from(b[2])),
                                        div255(u32::from(sample[3]) * u32::from(b[3])),
                                    ]
                                };
                                raster.write(d, rgba);
                            }
                        }
                    }
                    lx += dlx_dx;
                    ly += dly_dx;
                }
            }
            row_lx += dlx_dy;
            row_ly += dly_dy;
        }
        crate::profile::record(t_sh, "gfx.blit.general", area_px);
    }
}

#[inline]
fn fill_rgba(dst: &mut [u8], rgba: [u8; 4]) {
    if rgba[0] == rgba[1] && rgba[1] == rgba[2] && rgba[2] == rgba[3] {
        dst.fill(rgba[0]);
        return;
    }
    let pair = [
        rgba[0], rgba[1], rgba[2], rgba[3], rgba[0], rgba[1], rgba[2], rgba[3],
    ];
    let mut chunks = dst.chunks_exact_mut(8);
    for c in &mut chunks {
        c.copy_from_slice(&pair);
    }
    for px in chunks.into_remainder().chunks_exact_mut(4) {
        px.copy_from_slice(&rgba);
    }
}

#[inline(always)]
fn edge([ax, ay]: [f64; 2], [bx, by]: [f64; 2], [x, y]: [f64; 2]) -> f64 {
    (bx - ax) * (y - ay) - (by - ay) * (x - ax)
}

/// Computes a conservative `[lo, hi)` x-offset range within `0..count` where a triangle's
/// three linear edge functions `row_w[k] + dx * dw_dx[k]` can all be inside the triangle.
/// Keeps a 1-pixel safety margin so exact boundary tests inside the loop stay bit-identical.
#[inline]
fn clip_triangle_span(
    row_w: [f64; 3],
    dw_dx: [f64; 3],
    includes_edge: [bool; 3],
    count: usize,
) -> Option<(usize, usize)> {
    if count == 0 {
        return None;
    }
    let count_f = count as f64;
    let mut lo = 0isize;
    let mut hi = count as isize;
    for k in 0..3 {
        let w0 = row_w[k];
        let d = dw_dx[k];
        if d == 0.0 {
            if w0 < 0.0 || (!includes_edge[k] && w0 == 0.0) {
                return None;
            }
        } else if d > 0.0 {
            let t = -w0 / d;
            if t > count_f + 1.0 {
                return None;
            }
            if t > 1.0 {
                let ilo = (t.floor() as isize - 1).max(0);
                if ilo > lo {
                    lo = ilo;
                }
            }
        } else {
            let t = -w0 / d;
            if t < -1.0 {
                return None;
            }
            if t < count_f {
                let ihi = (t.ceil() as isize + 1).min(count as isize);
                if ihi < hi {
                    hi = ihi;
                }
            }
        }
        if lo >= hi {
            return None;
        }
    }
    Some((lo as usize, hi as usize))
}

/// Computes a conservative `[lo, hi)` x-offset range within `0..count` where affine local
/// coordinates `0.0 <= row_lx + dx * dlx_dx < dw` and `0.0 <= row_ly + dx * dly_dx < dh`.
#[inline]
fn clip_affine_span(
    row_lx: f64,
    dlx_dx: f64,
    dw: f64,
    row_ly: f64,
    dly_dx: f64,
    dh: f64,
    count: usize,
) -> Option<(usize, usize)> {
    if count == 0 {
        return None;
    }
    let count_f = count as f64;
    let mut lo = 0isize;
    let mut hi = count as isize;
    for (v0, dv, limit) in [(row_lx, dlx_dx, dw), (row_ly, dly_dx, dh)] {
        if dv == 0.0 {
            if v0 < 0.0 || v0 >= limit {
                return None;
            }
        } else {
            let t0 = -v0 / dv;
            let t1 = (limit - v0) / dv;
            let (t_min, t_max) = if t0 <= t1 { (t0, t1) } else { (t1, t0) };
            if t_max < -1.0 || t_min > count_f + 1.0 {
                return None;
            }
            if t_min > 1.0 {
                let ilo = (t_min.floor() as isize - 1).max(0);
                if ilo > lo {
                    lo = ilo;
                }
            }
            if t_max < count_f {
                let ihi = (t_max.ceil() as isize + 1).min(count as isize);
                if ihi < hi {
                    hi = ihi;
                }
            }
        }
        if lo >= hi {
            return None;
        }
    }
    Some((lo as usize, hi as usize))
}

#[inline]
fn weighted_color<const N: usize>(colors: &[[u8; 4]; N], weights: [f64; N]) -> [u8; 4] {
    if colors.iter().all(|&c| c == colors[0]) {
        return colors[0];
    }
    std::array::from_fn(|c| {
        colors
            .iter()
            .zip(weights)
            .map(|(rgba, w)| f64::from(rgba[c]) * w)
            .sum::<f64>()
            .round() as u8
    })
}

#[inline]
fn bounds(points: [[f64; 2]; 4]) -> ([f64; 2], [f64; 2]) {
    let min_x = points[0][0]
        .min(points[1][0])
        .min(points[2][0])
        .min(points[3][0]);
    let min_y = points[0][1]
        .min(points[1][1])
        .min(points[2][1])
        .min(points[3][1]);
    let max_x = points[0][0]
        .max(points[1][0])
        .max(points[2][0])
        .max(points[3][0]);
    let max_y = points[0][1]
        .max(points[1][1])
        .max(points[2][1])
        .max(points[3][1]);
    ([min_x, min_y], [max_x, max_y])
}

fn pixel_count(width: u32, height: u32) -> Result<usize> {
    let count = u64::from(width) * u64::from(height);
    if count == 0 || count > 32 * 1024 * 1024 {
        return Err(Error::new(format!(
            "unsupported image dimensions {width}×{height}"
        )));
    }
    Ok(count as usize)
}

#[derive(Clone, Copy)]
pub(crate) struct ImageView<'a> {
    pub width: usize,
    pub height: usize,
    pub rgba: &'a [u8],
}

impl ImageView<'_> {
    #[inline(always)]
    pub(crate) fn pixel(&self, x: usize, y: usize) -> [u8; 4] {
        let at = (y * self.width + x) * 4;
        [
            self.rgba[at],
            self.rgba[at + 1],
            self.rgba[at + 2],
            self.rgba[at + 3],
        ]
    }

    #[inline]
    pub(crate) fn sample(
        &self,
        [x, y]: [f64; 2],
        [sx, sy, w, h]: [f64; 4],
        linear: bool,
    ) -> Option<[u8; 4]> {
        if x < 0.0 || y < 0.0 || x >= self.width as f64 || y >= self.height as f64 {
            return None;
        }
        if !linear {
            let x_min = sx.floor().max(0.0) as usize;
            let x_max = ((sx + w).ceil() as usize)
                .saturating_sub(1)
                .min(self.width - 1);
            let y_min = sy.floor().max(0.0) as usize;
            let y_max = ((sy + h).ceil() as usize)
                .saturating_sub(1)
                .min(self.height - 1);
            if x_min > x_max || y_min > y_max {
                return None;
            }
            return Some(self.pixel(
                (x as usize).clamp(x_min, x_max),
                (y as usize).clamp(y_min, y_max),
            ));
        }
        let neighbors = |point: f64, start: f64, size: f64, limit: usize| {
            let left = (point - 0.5).floor();
            let min = start.floor().max(0.0) as usize;
            let max = ((start + size).ceil() as usize)
                .saturating_sub(1)
                .min(limit - 1);
            let clamp = |offset: f64| {
                if offset < 0.0 {
                    min
                } else {
                    (offset as usize).max(min).min(max)
                }
            };
            (clamp(left), clamp(left + 1.0), point - 0.5 - left)
        };
        let (x0, x1, tx) = neighbors(x, sx, w, self.width);
        let (y0, y1, ty) = neighbors(y, sy, h, self.height);
        let a = self.pixel(x0, y0);
        let b = self.pixel(x1, y0);
        let c = self.pixel(x0, y1);
        let d = self.pixel(x1, y1);
        let tx = tx as f32;
        let ty = ty as f32;
        Some(std::array::from_fn(|i| {
            let top = f32::from(a[i]) + (f32::from(b[i]) - f32::from(a[i])) * tx;
            let bot = f32::from(c[i]) + (f32::from(d[i]) - f32::from(c[i])) * tx;
            (top + (bot - top) * ty).round() as u8
        }))
    }
}

struct Image {
    width: usize,
    height: usize,
    rgba: Vec<u8>,
}

static TEX_ACCESS_EPOCH: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(1);

struct Texture {
    encoded: Vec<u8>,
    decoded: OnceLock<Result<Image>>,
    last_used: core::sync::atomic::AtomicU32,
}

impl Texture {
    fn new(encoded: Vec<u8>) -> Self {
        Self {
            encoded,
            decoded: OnceLock::new(),
            last_used: core::sync::atomic::AtomicU32::new(0),
        }
    }

    #[cfg(test)]
    fn from_image(image: Image) -> Self {
        let cell = OnceLock::new();
        let _ = cell.get_or_init(|| Ok(image));
        Self {
            encoded: Vec::new(),
            decoded: cell,
            last_used: core::sync::atomic::AtomicU32::new(u32::MAX),
        }
    }

    #[inline]
    fn image(&self) -> Result<&Image> {
        let epoch = TEX_ACCESS_EPOCH.load(core::sync::atomic::Ordering::Relaxed);
        self.last_used
            .store(epoch, core::sync::atomic::Ordering::Relaxed);
        self.decoded
            .get_or_init(|| decode_texture(&self.encoded))
            .as_ref()
            .map_err(Clone::clone)
    }
}

fn decode_texture(encoded: &[u8]) -> Result<Image> {
    if encoded.starts_with(PNG_SIGNATURE) {
        return decode_png(encoded);
    }
    if encoded.starts_with(b"fioq") {
        return decode_gm_qoi(encoded);
    }
    if encoded.starts_with(b"2zoq") {
        let offset = [8, 12]
            .into_iter()
            .find(|&offset| encoded.get(offset..offset + 3) == Some(b"BZh"))
            .ok_or_else(|| Error::new("invalid BZip2 texture header"))?;
        let data = crate::nostd_codecs::decompress_bzip2(&encoded[offset..], 170 * 1024 * 1024)?;
        return decode_gm_qoi(&data);
    }
    Err(Error::new("unsupported embedded texture encoding"))
}

fn decode_gm_qoi(encoded: &[u8]) -> Result<Image> {
    if encoded.len() < 12 || &encoded[..4] != b"fioq" {
        return Err(Error::new("invalid GameMaker QOI signature"));
    }
    let width = u32::from(u16::from_le_bytes([encoded[4], encoded[5]]));
    let height = u32::from(u16::from_le_bytes([encoded[6], encoded[7]]));
    let count = pixel_count(width, height)?;
    let length = u32::from_le_bytes(encoded[8..12].try_into().unwrap()) as usize;
    let stream = encoded
        .get(12..12 + length)
        .ok_or_else(|| Error::new("truncated GameMaker QOI stream"))?;
    let mut pos = 0usize;
    let total_bytes = count * 4;
    let mut rgba = vec![0_u8; total_bytes];
    let mut out = 0usize;
    let mut pixel = [0_u8, 0, 0, 255];
    let mut cache = [[0_u8; 4]; 64];
    #[inline(always)]
    fn signed(bits: u32, size: u32) -> u8 {
        let shift = 32 - size;
        ((((bits << shift) as i32) >> shift) & 255) as u8
    }
    while out < total_bytes {
        if pos >= stream.len() {
            return Err(Error::new("truncated GameMaker QOI data"));
        }
        let code = stream[pos];
        pos += 1;
        let repeat = match code {
            0x00..=0x3f => {
                pixel = cache[code as usize];
                1
            }
            0x40..=0x5f => usize::from(code & 31) + 1,
            0x60..=0x7f => {
                if pos >= stream.len() {
                    return Err(Error::new("truncated GameMaker QOI run"));
                }
                let b = stream[pos];
                pos += 1;
                ((usize::from(code & 31) << 8) | usize::from(b)) + 33
            }
            0x80..=0xbf => {
                let bits = u32::from(code);
                pixel[0] = pixel[0].wrapping_add(signed(bits >> 4, 2));
                pixel[1] = pixel[1].wrapping_add(signed(bits >> 2, 2));
                pixel[2] = pixel[2].wrapping_add(signed(bits, 2));
                1
            }
            0xc0..=0xdf => {
                if pos >= stream.len() {
                    return Err(Error::new("truncated GameMaker QOI diff"));
                }
                let bits = (u32::from(code) << 8) | u32::from(stream[pos]);
                pos += 1;
                pixel[0] = pixel[0].wrapping_add(signed(bits >> 8, 5));
                pixel[1] = pixel[1].wrapping_add(signed(bits >> 4, 4));
                pixel[2] = pixel[2].wrapping_add(signed(bits, 4));
                1
            }
            0xe0..=0xef => {
                if pos + 2 > stream.len() {
                    return Err(Error::new("truncated GameMaker QOI diff"));
                }
                let bits = (u32::from(code) << 16)
                    | (u32::from(stream[pos]) << 8)
                    | u32::from(stream[pos + 1]);
                pos += 2;
                pixel[0] = pixel[0].wrapping_add(signed(bits >> 15, 5));
                pixel[1] = pixel[1].wrapping_add(signed(bits >> 10, 5));
                pixel[2] = pixel[2].wrapping_add(signed(bits >> 5, 5));
                pixel[3] = pixel[3].wrapping_add(signed(bits, 5));
                1
            }
            _ => {
                for (channel, value) in pixel.iter_mut().enumerate() {
                    if code & (8 >> channel) != 0 {
                        if pos >= stream.len() {
                            return Err(Error::new("truncated GameMaker QOI literal"));
                        }
                        *value = stream[pos];
                        pos += 1;
                    }
                }
                1
            }
        };
        let bytes_needed = repeat * 4;
        if bytes_needed > total_bytes - out {
            return Err(Error::new("GameMaker QOI run exceeds image dimensions"));
        }
        cache[usize::from((pixel[0] ^ pixel[1] ^ pixel[2] ^ pixel[3]) & 63)] = pixel;
        if repeat == 1 {
            rgba[out..out + 4].copy_from_slice(&pixel);
            out += 4;
        } else {
            fill_rgba(&mut rgba[out..out + bytes_needed], pixel);
            out += bytes_needed;
        }
    }
    Ok(Image {
        width: width as usize,
        height: height as usize,
        rgba,
    })
}

fn decode_png(encoded: &[u8]) -> Result<Image> {
    let (width, height, rgba) = crate::nostd_codecs::decode_png_rgba8(encoded)?;
    let _ = pixel_count(width as u32, height as u32)?;
    Ok(Image { width, height, rgba })
}

#[derive(Clone, Copy)]
pub(crate) struct PageItem {
    pub source: [f64; 4],
    pub target: [f64; 4],
    pub texture: usize,
}

#[derive(Clone, Debug)]
pub(crate) struct NineSlice {
    pub enabled: bool,
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
    pub tilemode: [i32; 5],
}

impl Default for NineSlice {
    fn default() -> Self {
        Self {
            enabled: false,
            left: 0.0,
            top: 0.0,
            right: 0.0,
            bottom: 0.0,
            tilemode: [0; 5],
        }
    }
}

#[derive(Debug)]
pub(crate) struct Sprite {
    pub name: Arc<str>,
    pub size: [u32; 2],
    pub bounds: [i32; 4],
    pub bbox_mode: u32,
    pub sep_masks: u32,
    pub masks: Vec<Vec<u8>>,
    pub origin: [f64; 2],
    pub speed: Option<(f64, bool)>,
    pub frames: Vec<usize>,
    pub nineslice: Option<NineSlice>,
    special: bool,
}

#[derive(Clone)]
pub(crate) struct SpriteDraw {
    pub id: i32,
    pub frame: f64,
    pub position: [f64; 2],
    pub scale: [f64; 2],
    pub angle: f64,
    pub blend: Color,
    pub alpha: f64,
    pub gradient: Option<Gradient>,
}

#[derive(Default)]
pub struct Graphics {
    pub(crate) sprites: Vec<Option<Sprite>>,
    dynamic_sprites: FxHashMap<i32, Vec<Canvas>>,
    pub(crate) fonts: Vec<Option<crate::fonts::Font>>,
    pub(crate) pages: FxHashMap<usize, PageItem>,
    textures: Vec<Option<Texture>>,
    pub(crate) backgrounds: Vec<Background>,
    pub texture_groups: std::collections::BTreeMap<Arc<str>, Vec<i32>>,
}

pub(crate) struct Background {
    pub page: usize,
    pub tile_size: [u32; 2],
    pub separation: [u32; 2],
    pub border: [u32; 2],
    pub columns: u32,
    pub frames: u32,
    pub tiles: Vec<u32>,
    pub frame_us: u64,
}

impl Graphics {
    #[cfg(not(target_arch = "wasm32"))]
    #[allow(dead_code)]
    pub(crate) fn extract_page_rgba(&self, page_id: usize, out_w: u32, out_h: u32) -> Option<Vec<u8>> {
        let page = self.pages.get(&page_id)?;
        let tex = self.textures.get(page.texture)?.as_ref()?;
        let img = tex.image().ok()?;
        let w = out_w.max(1) as usize;
        let h = out_h.max(1) as usize;
        let mut out = vec![0u8; w * h * 4];
        let sx = page.source[0].max(0.0) as usize;
        let sy = page.source[1].max(0.0) as usize;
        let sw = page.source[2].max(0.0) as usize;
        let sh = page.source[3].max(0.0) as usize;
        let tx = page.target[0].max(0.0) as usize;
        let ty = page.target[1].max(0.0) as usize;
        let copy_w = sw.min(img.width.saturating_sub(sx)).min(w.saturating_sub(tx));
        let copy_h = sh.min(img.height.saturating_sub(sy)).min(h.saturating_sub(ty));
        for row in 0..copy_h {
            let src_off = ((sy + row) * img.width + sx) * 4;
            let dst_off = ((ty + row) * w + tx) * 4;
            out[dst_off..dst_off + copy_w * 4]
                .copy_from_slice(&img.rgba[src_off..src_off + copy_w * 4]);
        }
        Some(out)
    }

    pub(crate) fn parse(archive: &Archive<'_>, info: &GameInfo) -> Result<Self> {
        let mut graphics = Self::default();
        let tpag = archive.list(b"TPAG")?;
        graphics.pages.reserve(tpag.len());
        for pointer in tpag {
            let mut reader = archive.at(b"TPAG", pointer)?;
            let source = [
                reader.half()?,
                reader.half()?,
                reader.half()?,
                reader.half()?,
            ]
            .map(f64::from);
            let target = [
                reader.half()?,
                reader.half()?,
                reader.half()?,
                reader.half()?,
            ]
            .map(f64::from);
            reader.skip(4)?;
            let texture = reader.half()? as usize;
            graphics.pages.insert(
                pointer,
                PageItem {
                    source,
                    target,
                    texture,
                },
            );
        }
        let pointers = archive.list(b"TXTR")?;
        let size = pointers
            .get(1)
            .zip(pointers.first())
            .and_then(|(b, a)| b.checked_sub(*a))
            .filter(|value| matches!(value, 8 | 12 | 16 | 28));
        let guessed_size = if info.version >= [2022, 9, 0, 0] {
            28
        } else if info.version >= [2022, 3, 0, 0] {
            16
        } else if info.version >= [2, 0, 6, 0] {
            12
        } else {
            8
        };
        let mut blobs = Vec::with_capacity(pointers.len());
        for pointer in pointers {
            let mut reader = archive.at(b"TXTR", pointer)?;
            let header_size = size.unwrap_or(guessed_size);
            reader.skip(header_size - 4)?;
            let mut blob = reader.pointer()?;
            if size.is_none() && !is_embedded_texture(archive, blob) {
                for header_size in [8, 12, 16, 28] {
                    let mut probe = archive.at(b"TXTR", pointer)?;
                    if probe.skip(header_size - 4).is_ok() {
                        if let Ok(candidate) = probe.pointer() {
                            if is_embedded_texture(archive, candidate) {
                                blob = candidate;
                                break;
                            }
                        }
                    }
                }
            }
            blobs.push(blob);
        }
        let mut boundaries: Vec<_> = blobs
            .iter()
            .copied()
            .filter(|address| *address != 0)
            .collect();
        boundaries.sort_unstable();
        boundaries.dedup();
        graphics.textures.reserve(blobs.len());
        for address in blobs {
            let texture = if address == 0 {
                None
            } else {
                let mut reader = archive.at(b"TXTR", address)?;
                let index = boundaries.partition_point(|boundary| *boundary <= address);
                let len = boundaries
                    .get(index)
                    .map(|value| value - address)
                    .unwrap_or(reader.remaining());
                let encoded = reader.take(len)?;
                Some(Texture::new(encoded.to_vec()))
            };
            graphics.textures.push(texture);
        }

        let sprt = archive.list(b"SPRT")?;
        let sprt_end = archive.range(b"SPRT").map(|r| r.end).unwrap_or(0);
        graphics.sprites.reserve(sprt.len());
        for (idx, &pointer) in sprt.iter().enumerate() {
            let entry_end = sprt
                .get(idx + 1)
                .copied()
                .filter(|&next| next >= pointer)
                .unwrap_or(sprt_end);
            let mut reader = archive.at(b"SPRT", pointer)?;
            let name = archive.string(reader.pointer()?)?;
            let size = [reader.uint()?, reader.uint()?];
            let (left, right, bottom, top) =
                (reader.int()?, reader.int()?, reader.int()?, reader.int()?);
            reader.skip(12)?; // transparent, smooth, preload
            let bbox_mode = reader.uint()?;
            let sep_masks = reader.uint()?;
            let origin = [f64::from(reader.int()?), f64::from(reader.int()?)];
            let mut count = reader.int()?;
            let mut speed = None;
            let mut special = false;
            let mut nineslice_ptr = 0usize;
            if count == -1 {
                let version = reader.uint()?;
                special = reader.uint()? != 0;
                if info.version[0] >= 2 {
                    speed = Some((reader.single()?, reader.uint()? != 0));
                    if version >= 2 {
                        reader.skip(4)?;
                    }
                    if version >= 3 {
                        nineslice_ptr = reader.pointer()?;
                    }
                }
                count = if special { 0 } else { reader.int()? };
            }
            if count < 0 || count as usize > reader.remaining() / 4 {
                return Err(Error::new(format!(
                    "invalid texture frame count for {name}"
                )));
            }
            let frames = (0..count)
                .map(|_| reader.pointer())
                .collect::<Result<_>>()?;
            let mut masks = Vec::new();
            let avail = entry_end.saturating_sub(reader.position());
            if sep_masks == 1 && !special && avail >= 4 {
                let mask_count = reader.uint()? as usize;
                let mask_len = (size[0] as usize)
                    .div_ceil(8)
                    .saturating_mul(size[1] as usize);
                if mask_count > 0 && mask_len > 0 {
                    if let Some(total) = mask_count.checked_mul(mask_len) {
                        if total <= entry_end.saturating_sub(reader.position()) {
                            masks.reserve(mask_count);
                            for _ in 0..mask_count {
                                masks.push(reader.take(mask_len)?.to_vec());
                            }
                        }
                    }
                }
            }
            let nineslice = if nineslice_ptr != 0 {
                if let Ok(mut ns_reader) = archive.at(b"SPRT", nineslice_ptr) {
                    if ns_reader.remaining() >= 40 {
                        let left = f64::from(ns_reader.int()?);
                        let top = f64::from(ns_reader.int()?);
                        let right = f64::from(ns_reader.int()?);
                        let bottom = f64::from(ns_reader.int()?);
                        let enabled = ns_reader.uint()? != 0;
                        let tilemode = [
                            ns_reader.int()?,
                            ns_reader.int()?,
                            ns_reader.int()?,
                            ns_reader.int()?,
                            ns_reader.int()?,
                        ];
                        Some(NineSlice {
                            enabled,
                            left,
                            top,
                            right,
                            bottom,
                            tilemode,
                        })
                    } else {
                        None
                    }
                } else {
                    None
                }
            } else {
                None
            };
            graphics.sprites.push(Some(Sprite {
                name,
                size,
                origin,
                bounds: [left, top, right, bottom],
                bbox_mode,
                sep_masks,
                masks,
                speed,
                frames,
                nineslice,
                special,
            }));
        }
        if let Some(range) = archive.range(b"TGIN").filter(|range| range.len() > 4) {
            let mut groups = archive.open(b"TGIN")?;
            let revision = groups.uint()?;
            if revision != 1 {
                return Err(Error::new(format!("unknown TGIN revision {revision}")));
            }
            let pointers = groups.pointers()?;
            for (index, &pointer) in pointers.iter().enumerate() {
                let end = pointers.get(index + 1).copied().unwrap_or(range.end);
                let mut group = archive.at(b"TGIN", pointer)?;
                let name = archive.string(group.pointer()?)?;
                let first = group.pointer()?;
                let pages = if (group.position()..end).contains(&first) {
                    first
                } else {
                    group.skip(8)?;
                    group.pointer()?
                };
                let mut resources = archive.at(b"TGIN", pages)?;
                let count = resources.count(4)?;
                let ids = (0..count).map(|_| resources.int()).collect::<Result<_>>()?;
                graphics.texture_groups.insert(name, ids);
            }
        }
        if graphics.texture_groups.is_empty() {
            graphics.texture_groups.insert(
                Arc::from("Default"),
                (0..graphics.textures.len() as i32).collect(),
            );
        }

        graphics.fonts = crate::fonts::load_fonts(archive, info)?;
        for pointer in archive.list(b"BGND")? {
            let mut reader = archive.at(b"BGND", pointer)?;
            reader.skip(16)?;
            let page = reader.pointer()?;
            let mut bg = Background {
                page,
                tile_size: [0; 2],
                separation: [0; 2],
                border: [0; 2],
                columns: 0,
                frames: 0,
                tiles: Vec::new(),
                frame_us: 0,
            };
            if info.version[0] >= 2 {
                reader.skip(4)?;
                bg.tile_size = [reader.uint()?, reader.uint()?];
                if info.version >= [2024, 14, 1, 0] {
                    bg.separation = [reader.uint()?, reader.uint()?];
                }
                bg.border = [reader.uint()?, reader.uint()?];
                bg.columns = reader.uint()?;
                bg.frames = reader.uint()?;
                let count = u64::from(reader.uint()?) * u64::from(bg.frames);
                reader.skip(4)?;
                bg.frame_us = reader.long()?.max(0) as u64;
                if count > reader.remaining() as u64 / 4 {
                    return Err(Error::new("truncated tileset table"));
                }
                bg.tiles = (0..count).map(|_| reader.uint()).collect::<Result<_>>()?;
            }
            graphics.backgrounds.push(bg);
        }
        Ok(graphics)
    }

    #[inline]
    pub(crate) fn page_item(&self, pointer: usize) -> Option<&PageItem> {
        self.pages.get(&pointer)
    }

    #[inline]
    pub(crate) fn texture_image_view(&self, index: usize) -> Result<ImageView<'_>> {
        let texture = self
            .textures
            .get(index)
            .and_then(Option::as_ref)
            .ok_or_else(|| Error::new("missing embedded texture page"))?;
        let image = texture.image()?;
        Ok(ImageView {
            width: image.width,
            height: image.height,
            rgba: &image.rgba,
        })
    }

    /// Xbox 360 RAM optimization: keep all texture pages maximally compressed in RAM
    /// (PNG / QOI / BZip2+QOI) and decode lazily on first draw instead of pre-expanding all pages!
    pub fn prewarm_textures(&self) {
        let _ = self.textures.len();
    }

    pub(crate) fn frame_size(&self, pointer: usize) -> Option<[u32; 2]> {
        let item = self.pages.get(&pointer)?;
        Some([item.target[2] as u32, item.target[3] as u32])
    }

    pub(crate) fn draw_font_sprite_shaded(
        &self,
        canvas: &mut Canvas,
        draw: &SpriteDraw,
        proportional: bool,
        shader: Option<&PreparedShader<'_>>,
    ) -> Result<()> {
        let sprite = self
            .sprite(draw.id)
            .ok_or_else(|| Error::new("missing font sprite"))?;
        if let Some(item) = sprite
            .frames
            .get(draw.frame as usize)
            .and_then(|pointer| self.pages.get(pointer))
        {
            let origin = if proportional {
                [item.target[0], 0.0]
            } else {
                [0.0, 0.0]
            };
            self.draw_item_shaded(canvas, item, draw, origin, shader)?;
        }
        Ok(())
    }

    pub fn prefetch_texture(&self, index: i32) -> Result<bool> {
        self.textures
            .get(index as usize)
            .and_then(Option::as_ref)
            .map(|texture| texture.image().map(|_| true))
            .transpose()
            .map(|result| result.unwrap_or(false))
    }

    pub fn texture_ready(&self, index: i32) -> bool {
        self.textures
            .get(index as usize)
            .and_then(Option::as_ref)
            .is_some_and(|texture| texture.decoded.get().is_some_and(Result::is_ok))
    }

    pub fn flush_texture(&mut self, index: i32) {
        if let Some(texture) = self
            .textures
            .get_mut(index as usize)
            .and_then(Option::as_mut)
        {
            if !texture.encoded.is_empty() {
                texture.decoded.take();
            }
        }
    }

    /// Advance the LRU epoch and evict least-recently-used decoded RGBA texture pages
    /// whenever total decoded texture RAM exceeds `budget_bytes` (e.g. 48 MiB on Xbox 360)!
    /// Evicted pages are transparently re-decoded on demand from `encoded` if needed again.
    pub fn trim_decoded_textures(&mut self, budget_bytes: usize) {
        let cur_epoch = TEX_ACCESS_EPOCH.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        let mut total = 0usize;
        let mut candidates: Vec<(u32, usize, usize)> = Vec::new();
        for (idx, slot) in self.textures.iter().enumerate() {
            if let Some(tex) = slot.as_ref() {
                if let Some(Ok(img)) = tex.decoded.get() {
                    let bytes = img.rgba.len();
                    total = total.saturating_add(bytes);
                    let used = tex.last_used.load(core::sync::atomic::Ordering::Relaxed);
                    // Only evict pages that can be re-decoded from `encoded` and weren't just used this tick
                    if !tex.encoded.is_empty() && used < cur_epoch {
                        candidates.push((used, idx, bytes));
                    }
                }
            }
        }
        if total <= budget_bytes || candidates.is_empty() {
            return;
        }
        candidates.sort_unstable_by_key(|&(used, _, _)| used);
        let target = budget_bytes / 2;
        for (_, idx, bytes) in candidates {
            if total <= target {
                break;
            }
            if let Some(tex) = self.textures[idx].as_mut() {
                tex.decoded.take();
                total = total.saturating_sub(bytes);
            }
        }
    }

    #[inline]
    pub(crate) fn sprite(&self, index: i32) -> Option<&Sprite> {
        self.sprites.get(usize::try_from(index).ok()?)?.as_ref()
    }

    #[inline]
    pub(crate) fn dynamic_sprite_frames(&self, id: i32) -> Option<&[Canvas]> {
        self.dynamic_sprites.get(&id).map(Vec::as_slice)
    }

    #[inline]
    pub(crate) fn background(&self, index: i32) -> Option<&Background> {
        self.backgrounds.get(usize::try_from(index).ok()?)
    }

    pub(crate) fn background_size(&self, index: i32) -> Option<[u32; 2]> {
        self.frame_size(self.background(index)?.page)
    }

    pub(crate) fn draw_background_shaded(
        &self,
        canvas: &mut Canvas,
        rect: [f64; 4],
        style: &SpriteDraw,
        shader: Option<&PreparedShader<'_>>,
    ) -> Result<()> {
        if let Some(page) = self
            .background(style.id)
            .and_then(|bg| self.pages.get(&bg.page))
        {
            if let Some(part) = page_region(page, rect) {
                self.draw_item_shaded(canvas, &part, style, [0.0; 2], shader)?;
            }
        }
        Ok(())
    }

    pub(crate) fn sprite_texture_ref(&self, id: i32, frame: f64) -> Option<TextureRef> {
        let sprite = self.sprite(id)?;
        if self.dynamic_sprites.contains_key(&id) {
            return Some(TextureRef::DynamicSprite(id));
        }
        if sprite.frames.is_empty() {
            return None;
        }
        let index = ((frame + 1e-9).floor() as i64).rem_euclid(sprite.frames.len() as i64) as usize;
        let pointer = sprite.frames[index];
        (pointer != 0 && self.pages.contains_key(&pointer)).then_some(TextureRef::PageItem(pointer))
    }

    pub(crate) fn background_texture_ref(&self, id: i32) -> Option<TextureRef> {
        let bg = self.background(id)?;
        (bg.page != 0 && self.pages.contains_key(&bg.page)).then_some(TextureRef::PageItem(bg.page))
    }

    pub(crate) fn font_texture_ref(&self, id: i32) -> Option<TextureRef> {
        match self.fonts.get(usize::try_from(id).ok()?)?.as_ref()? {
            crate::fonts::Font::Atlas { page, .. } => {
                (*page != 0 && self.pages.contains_key(page)).then_some(TextureRef::PageItem(*page))
            }
            crate::fonts::Font::Sprite { sprite, .. } => self.sprite_texture_ref(*sprite, 0.0),
        }
    }

    #[cfg_attr(not(feature = "gpu"), allow(dead_code))]
    pub(crate) fn page_image(&self, page_index: usize) -> Option<ImageView<'_>> {
        let texture = self.textures.get(page_index)?.as_ref()?;
        let img = texture.image().ok()?;
        Some(ImageView {
            width: img.width,
            height: img.height,
            rgba: &img.rgba,
        })
    }

    #[cfg_attr(not(feature = "gpu"), allow(dead_code))]
    pub(crate) fn page_item_image(&self, pointer: usize) -> Option<ImageView<'_>> {
        let page = self.pages.get(&pointer)?;
        self.page_image(page.texture)
    }

    #[cfg_attr(not(feature = "gpu"), allow(dead_code))]
    pub(crate) fn dynamic_sprite_image(&self, id: i32) -> Option<ImageView<'_>> {
        let canvas = self.dynamic_sprites.get(&id)?.first()?;
        let (w, h) = canvas.dimensions();
        Some(ImageView {
            width: w as usize,
            height: h as usize,
            rgba: canvas.pixels(),
        })
    }

    pub(crate) fn texture_page_dimensions(&self, page_index: usize) -> Option<(usize, usize)> {
        let texture = self.textures.get(page_index)?.as_ref()?;
        let image = texture.image().ok()?;
        Some((image.width, image.height))
    }

    pub(crate) fn texture_dimensions(
        &self,
        tex: TextureRef,
        surface_dims: Option<(u32, u32)>,
    ) -> (f64, f64, f64, f64) {
        match tex {
            TextureRef::PageItem(pointer) => {
                if let Some(page) = self.pages.get(&pointer) {
                    let (tw, th) = self
                        .texture_page_dimensions(page.texture)
                        .unwrap_or((1, 1));
                    return (page.source[2], page.source[3], tw as f64, th as f64);
                }
                (0.0, 0.0, 1.0, 1.0)
            }
            TextureRef::Page(index) => {
                let (tw, th) = self.texture_page_dimensions(index).unwrap_or((1, 1));
                (tw as f64, th as f64, tw as f64, th as f64)
            }
            TextureRef::DynamicSprite(id) => {
                if let Some(canvas) = self.dynamic_sprites.get(&id).and_then(|v| v.first()) {
                    let (w, h) = canvas.dimensions();
                    return (f64::from(w), f64::from(h), f64::from(w), f64::from(h));
                }
                (0.0, 0.0, 1.0, 1.0)
            }
            TextureRef::Surface(_) => {
                let (w, h) = surface_dims.unwrap_or((1, 1));
                (f64::from(w), f64::from(h), f64::from(w), f64::from(h))
            }
        }
    }

    pub(crate) fn texture_uvs(
        &self,
        tex: TextureRef,
        surface_dims: Option<(u32, u32)>,
    ) -> [f64; 8] {
        match tex {
            TextureRef::PageItem(pointer) => {
                if let Some(page) = self.pages.get(&pointer) {
                    let (tw, th) = self
                        .texture_page_dimensions(page.texture)
                        .unwrap_or((1, 1));
                    let tw = (tw.max(1)) as f64;
                    let th = (th.max(1)) as f64;
                    let [sx, sy, sw, sh] = page.source;
                    let [tx, ty, target_w, target_h] = page.target;
                    return [
                        sx / tw,
                        sy / th,
                        (sx + sw) / tw,
                        (sy + sh) / th,
                        tx,
                        ty,
                        if target_w > 0.0 { sw / target_w } else { 1.0 },
                        if target_h > 0.0 { sh / target_h } else { 1.0 },
                    ];
                }
                [0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0, 1.0]
            }
            TextureRef::Page(_) | TextureRef::DynamicSprite(_) | TextureRef::Surface(_) => {
                let _ = surface_dims;
                [0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0, 1.0]
            }
        }
    }

    pub(crate) fn sprite_uvs(&self, id: i32, frame: f64) -> Option<[f64; 8]> {
        let sprite = self.sprite(id)?;
        let tex = self.sprite_texture_ref(id, frame)?;
        let mut uvs = self.texture_uvs(tex, None);
        if let TextureRef::PageItem(pointer) = tex {
            if let Some(page) = self.pages.get(&pointer) {
                let sw = f64::from(sprite.size[0].max(1));
                let sh = f64::from(sprite.size[1].max(1));
                uvs[4] = page.target[0];
                uvs[5] = page.target[1];
                uvs[6] = page.target[2] / sw;
                uvs[7] = page.target[3] / sh;
            }
        }
        Some(uvs)
    }

    pub(crate) fn resolve_texture_image<'a>(
        &'a self,
        tex: TextureRef,
        surface: Option<&'a Canvas>,
        use_subregion: bool,
    ) -> Result<Option<(ImageView<'a>, [f64; 4])>> {
        match tex {
            TextureRef::PageItem(pointer) => {
                let Some(page) = self.pages.get(&pointer) else {
                    return Ok(None);
                };
                let Some(texture) = self.textures.get(page.texture).and_then(Option::as_ref) else {
                    return Ok(None);
                };
                let image = texture.image()?;
                let region = if use_subregion {
                    page.source
                } else {
                    [0.0, 0.0, image.width as f64, image.height as f64]
                };
                Ok(Some((
                    ImageView {
                        width: image.width,
                        height: image.height,
                        rgba: &image.rgba,
                    },
                    region,
                )))
            }
            TextureRef::Page(index) => {
                let Some(texture) = self.textures.get(index).and_then(Option::as_ref) else {
                    return Ok(None);
                };
                let image = texture.image()?;
                Ok(Some((
                    ImageView {
                        width: image.width,
                        height: image.height,
                        rgba: &image.rgba,
                    },
                    [0.0, 0.0, image.width as f64, image.height as f64],
                )))
            }
            TextureRef::DynamicSprite(id) => {
                let Some(canvas) = self.dynamic_sprites.get(&id).and_then(|v| v.first()) else {
                    return Ok(None);
                };
                Ok(Some((
                    ImageView {
                        width: canvas.width as usize,
                        height: canvas.height as usize,
                        rgba: &canvas.pixels,
                    },
                    [0.0, 0.0, f64::from(canvas.width), f64::from(canvas.height)],
                )))
            }
            TextureRef::Surface(_) => {
                let Some(canvas) = surface else {
                    return Ok(None);
                };
                Ok(Some((
                    ImageView {
                        width: canvas.width as usize,
                        height: canvas.height as usize,
                        rgba: &canvas.pixels,
                    },
                    [0.0, 0.0, f64::from(canvas.width), f64::from(canvas.height)],
                )))
            }
        }
    }

    pub(crate) fn draw_sprite_pos_shaded(
        &self,
        canvas: &mut Canvas,
        id: i32,
        frame: f64,
        corners: [[f64; 2]; 4],
        alpha: f64,
        shader: Option<&PreparedShader<'_>>,
    ) -> Result<()> {
        let Some(tex) = self.sprite_texture_ref(id, frame) else {
            return Ok(());
        };
        let Some((image, region)) = self.resolve_texture_image(tex, None, true)? else {
            return Ok(());
        };
        let color = Color::WHITE.rgba(alpha);
        let verts = [
            PrimitiveVertex {
                position: [corners[0][0], corners[0][1], 0.0],
                uv: [0.0, 0.0],
                color,
                normal: [0.0, 0.0, 1.0],
            },
            PrimitiveVertex {
                position: [corners[1][0], corners[1][1], 0.0],
                uv: [1.0, 0.0],
                color,
                normal: [0.0, 0.0, 1.0],
            },
            PrimitiveVertex {
                position: [corners[2][0], corners[2][1], 0.0],
                uv: [1.0, 1.0],
                color,
                normal: [0.0, 0.0, 1.0],
            },
            PrimitiveVertex {
                position: [corners[3][0], corners[3][1], 0.0],
                uv: [0.0, 1.0],
                color,
                normal: [0.0, 0.0, 1.0],
            },
        ];
        canvas.draw_primitives_shaded(
            4,
            &[verts[0], verts[1], verts[2], verts[0], verts[2], verts[3]],
            Some((image, region)),
            shader,
        );
        Ok(())
    }

    pub fn duplicate_sprite(&mut self, id: i32) -> Result<i32> {
        let Some(sprite) = self.sprite(id) else {
            return Ok(-1);
        };
        let new_id = self.sprites.len() as i32;
        let cloned = Sprite {
            name: Arc::from(format!("{}_dup_{new_id}", sprite.name)),
            size: sprite.size,
            bounds: sprite.bounds,
            bbox_mode: sprite.bbox_mode,
            sep_masks: sprite.sep_masks,
            masks: sprite.masks.clone(),
            origin: sprite.origin,
            speed: sprite.speed,
            frames: sprite.frames.clone(),
            nineslice: sprite.nineslice.clone(),
            special: sprite.special,
        };
        if let Some(frames) = self.dynamic_sprites.get(&id) {
            let mut copies = Vec::with_capacity(frames.len());
            for canvas in frames {
                let (w, h) = canvas.dimensions();
                let mut copy = Canvas::new(w, h)?;
                copy.copy_from(canvas);
                copies.push(copy);
            }
            self.dynamic_sprites.insert(new_id, copies);
        }
        self.sprites.push(Some(cloned));
        Ok(new_id)
    }

    pub fn set_sprite_bbox(&mut self, id: i32, bounds: [i32; 4]) -> Result<()> {
        if let Some(sprite) = self
            .sprites
            .get_mut(id as usize)
            .and_then(Option::as_mut)
        {
            sprite.bounds = bounds;
        }
        Ok(())
    }

    pub fn set_sprite_bbox_mode(&mut self, id: i32, mode: u32) {
        if let Some(sprite) = self.sprites.get_mut(id as usize).and_then(Option::as_mut) {
            sprite.bbox_mode = mode;
        }
    }

    #[cfg(test)]
    pub(crate) fn set_sprite_collision_mask(
        &mut self,
        id: i32,
        sep_masks: u32,
        masks: Vec<Vec<u8>>,
    ) {
        if let Some(sprite) = self.sprites.get_mut(id as usize).and_then(Option::as_mut) {
            sprite.sep_masks = sep_masks;
            sprite.masks = masks;
        }
    }

    pub fn set_sprite_speed(&mut self, id: i32, speed: f64, per_frame: bool) -> Result<()> {
        if let Some(sprite) = self
            .sprites
            .get_mut(id as usize)
            .and_then(Option::as_mut)
        {
            sprite.speed = Some((speed, per_frame));
        }
        Ok(())
    }

    pub fn assign_sprite(&mut self, dst: i32, src: i32) -> Result<()> {
        let Some(src_spr) = self.sprite(src) else {
            return Ok(());
        };
        let (size, bounds, bbox_mode, sep_masks, masks, origin, speed, frames, nineslice, special) = (
            src_spr.size,
            src_spr.bounds,
            src_spr.bbox_mode,
            src_spr.sep_masks,
            src_spr.masks.clone(),
            src_spr.origin,
            src_spr.speed,
            src_spr.frames.clone(),
            src_spr.nineslice.clone(),
            src_spr.special,
        );
        let dyn_copy = if let Some(dyn_frames) = self.dynamic_sprites.get(&src) {
            let mut out = Vec::with_capacity(dyn_frames.len());
            for c in dyn_frames {
                let (w, h) = c.dimensions();
                let mut copy = Canvas::new(w, h)?;
                copy.copy_from(c);
                out.push(copy);
            }
            Some(out)
        } else {
            None
        };
        if let Some(dst_spr) = self.sprites.get_mut(dst as usize).and_then(Option::as_mut) {
            dst_spr.size = size;
            dst_spr.bounds = bounds;
            dst_spr.bbox_mode = bbox_mode;
            dst_spr.sep_masks = sep_masks;
            dst_spr.masks = masks;
            dst_spr.origin = origin;
            dst_spr.speed = speed;
            dst_spr.frames = frames;
            dst_spr.nineslice = nineslice;
            dst_spr.special = special;
            if let Some(out) = dyn_copy {
                self.dynamic_sprites.insert(dst, out);
            } else {
                self.dynamic_sprites.remove(&dst);
            }
        }
        Ok(())
    }

    pub fn merge_sprites(&mut self, dst: i32, src: i32) -> Result<()> {
        let Some(src_frames) = self.sprite(src).map(|s| s.frames.clone()) else {
            return Ok(());
        };
        if let Some(dst_spr) = self.sprites.get_mut(dst as usize).and_then(Option::as_mut) {
            dst_spr.frames.extend(src_frames);
        }
        Ok(())
    }

    pub fn add_sprite_from_png(
        &mut self,
        bytes: &[u8],
        imgnum: i32,
        remove_background: bool,
        smooth: bool,
        origin: [f64; 2],
    ) -> Result<i32> {
        let img = decode_texture(bytes)?;
        let total_w = img.width as i32;
        let total_h = img.height as i32;
        let count = imgnum.max(1).min(total_w.max(1));
        let frame_w = (total_w / count).max(1);
        let full = Canvas {
            width: img.width as u32,
            height: img.height as u32,
            pixels: img.rgba,
            depth_buffer: Vec::new(),
            projection: Projection::default(),
            matrix_mvp: None,
            viewport_rect: [0.0, 0.0, img.width as f64, img.height as f64],
            clip: [0, 0, total_w, total_h],
            raster: RasterState::default(),
        };
        let mut frames = Vec::with_capacity(count as usize);
        for i in 0..count {
            frames.push(full.crop([i * frame_w, 0, frame_w, total_h], remove_background, smooth)?);
        }
        self.new_sprite_frames(frames, origin)
    }

    pub fn new_sprite(&mut self, image: Canvas, origin: [f64; 2]) -> Result<i32> {
        self.new_sprite_frames(vec![image], origin)
    }

    pub fn new_sprite_frames(&mut self, frames: Vec<Canvas>, origin: [f64; 2]) -> Result<i32> {
        if frames.is_empty() {
            return Err(Error::new("dynamic sprite has no frames"));
        }
        let added_pixels: usize = frames.iter().map(|c| c.pixels.len()).sum();
        let current_pixels: usize = self
            .dynamic_sprites
            .values()
            .flat_map(|v| v.iter())
            .map(|image| image.pixels.len())
            .sum();
        if current_pixels + added_pixels > 128 * 1024 * 1024 {
            return Err(Error::new("dynamic sprite storage limit exceeded"));
        }
        let id = self.sprites.len() as i32;
        let (width, height) = frames[0].dimensions();
        let frame_count = frames.len();
        let sprite = Sprite {
            name: Arc::from(format!("__dynamic_sprite_{id}")),
            size: [width, height],
            bounds: [0, 0, width as i32 - 1, height as i32 - 1],
            bbox_mode: 0,
            sep_masks: 0,
            masks: Vec::new(),
            origin,
            speed: None,
            frames: vec![0; frame_count],
            nineslice: None,
            special: false,
        };
        self.dynamic_sprites.insert(id, frames);
        self.sprites.push(Some(sprite));
        Ok(id)
    }

    #[cfg(test)]
    pub(crate) fn add_test_tileset(
        &mut self,
        image: Canvas,
        tile_size: [u32; 2],
        columns: u32,
        tiles: Vec<u32>,
    ) -> i32 {
        let (width, height) = image.dimensions();
        let tex_idx = self.textures.len();
        self.textures.push(Some(Texture::from_image(Image {
            width: width as usize,
            height: height as usize,
            rgba: image.pixels,
        })));
        let page_key = self.pages.len() + 1;
        self.pages.insert(
            page_key,
            PageItem {
                source: [0.0, 0.0, f64::from(width), f64::from(height)],
                target: [0.0, 0.0, f64::from(width), f64::from(height)],
                texture: tex_idx,
            },
        );
        let id = self.backgrounds.len() as i32;
        self.backgrounds.push(Background {
            page: page_key,
            tile_size,
            separation: [0, 0],
            border: [0, 0],
            columns,
            frames: 1,
            tiles,
            frame_us: 0,
        });
        id
    }

    #[cfg(test)]
    pub(crate) fn draw_part(
        &self,
        canvas: &mut Canvas,
        rect: [f64; 4],
        style: &SpriteDraw,
    ) -> Result<()> {
        self.draw_part_shaded(canvas, rect, style, None)
    }

    pub(crate) fn draw_part_shaded(
        &self,
        canvas: &mut Canvas,
        rect: [f64; 4],
        style: &SpriteDraw,
        shader: Option<&PreparedShader<'_>>,
    ) -> Result<()> {
        let Some(sprite) = self.sprite(style.id) else {
            return Ok(());
        };
        if let Some(frames) = self.dynamic_sprites.get(&style.id) {
            if !frames.is_empty() {
                let idx = (style.frame.floor() as i64).rem_euclid(frames.len() as i64) as usize;
                canvas.draw_canvas_part_shaded(&frames[idx], rect, style, shader);
            }
        } else if let Some(page) = self.sprite_item(sprite, style.frame) {
            if let Some(part) = page_region(page, rect) {
                self.draw_item_shaded(canvas, &part, style, [0.0; 2], shader)?;
            }
        }
        Ok(())
    }

    fn sprite_item(&self, sprite: &Sprite, frame: f64) -> Option<&PageItem> {
        if sprite.frames.is_empty() {
            return None;
        }
        let index = ((frame + 1e-9).floor() as i64).rem_euclid(sprite.frames.len() as i64) as usize;
        self.pages.get(&sprite.frames[index])
    }

    pub(crate) fn draw_tiled_shaded(
        &self,
        canvas: &mut Canvas,
        mut style: SpriteDraw,
        background: bool,
        shader: Option<&PreparedShader<'_>>,
    ) -> Result<()> {
        let (size, origin) = if background {
            if let Some(size) = self.background_size(style.id) {
                (size.map(f64::from), [0.0; 2])
            } else {
                return Ok(());
            }
        } else if let Some(sprite) = self.sprite(style.id) {
            (sprite.size.map(f64::from), sprite.origin)
        } else {
            return Ok(());
        };
        let step = std::array::from_fn::<_, 2, _>(|i| (size[i] * style.scale[i]).abs());
        if step.iter().any(|&v| v <= 0.0 || !v.is_finite()) {
            return Ok(());
        }
        let visible = canvas.visible_rect();
        let shift: [f64; 2] = std::array::from_fn(|i| {
            origin[i] * style.scale[i] - (size[i] * style.scale[i]).min(0.0)
        });
        let start: [f64; 2] = std::array::from_fn(|i| {
            visible[i] + (style.position[i] - shift[i] - visible[i]).rem_euclid(step[i]) - step[i]
        });
        let count: [usize; 2] = std::array::from_fn(|i| (visible[i + 2] / step[i]).ceil() as usize);
        if count.iter().any(|&n| n > 8190) || count[0].saturating_mul(count[1]) > 1_000_000 {
            return Ok(());
        }
        for y in 0..count[1] + 2 {
            for x in 0..count[0] + 2 {
                style.position = [
                    start[0] + x as f64 * step[0] + shift[0],
                    start[1] + y as f64 * step[1] + shift[1],
                ];
                if background {
                    self.draw_background_shaded(
                        canvas,
                        [0.0, 0.0, size[0], size[1]],
                        &style,
                        shader,
                    )?;
                } else {
                    self.draw_shaded(canvas, &style, shader)?;
                }
            }
        }
        Ok(())
    }

    pub fn delete_sprite(&mut self, id: i32) -> bool {
        if self.dynamic_sprites.remove(&id).is_none() {
            return false;
        }
        if let Some(slot) = self.sprites.get_mut(id as usize) {
            *slot = None;
        }
        true
    }

    pub(crate) fn set_sprite_nineslice(&mut self, id: i32, ns: Option<NineSlice>) {
        if let Some(sprite) = self.sprites.get_mut(id as usize).and_then(Option::as_mut) {
            sprite.nineslice = ns;
        }
    }

    pub fn sprite_origin(&mut self, id: i32, origin: [f64; 2]) -> Result<()> {
        if let Some(sprite) = self
            .sprites
            .get_mut(id as usize)
            .and_then(Option::as_mut)
        {
            sprite.origin = origin;
        }
        Ok(())
    }

    pub(crate) fn draw(&self, canvas: &mut Canvas, style: &SpriteDraw) -> Result<()> {
        self.draw_shaded(canvas, style, None)
    }

    pub(crate) fn draw_shaded(
        &self,
        canvas: &mut Canvas,
        style: &SpriteDraw,
        shader: Option<&PreparedShader<'_>>,
    ) -> Result<()> {
        if style.id < 0 {
            return Ok(());
        }
        let Some(sprite) = self.sprite(style.id) else {
            return Ok(());
        };
        if let Some(ns) = sprite.nineslice.as_ref().filter(|ns| ns.enabled) {
            if style.scale[0] != 1.0
                || style.scale[1] != 1.0
                || ns.tilemode.iter().any(|&m| m == 4)
            {
                return self.draw_nineslice_shaded(canvas, sprite, style, ns, sprite.origin, shader);
            }
        }
        if let Some(frames) = self.dynamic_sprites.get(&style.id) {
            if !frames.is_empty() {
                let idx = (style.frame.floor() as i64).rem_euclid(frames.len() as i64) as usize;
                canvas.draw_canvas_at_shaded(&frames[idx], style, sprite.origin, shader);
            }
            return Ok(());
        }
        if sprite.special {
            return Err(Error::new(format!(
                "unsupported sprite format for {}",
                sprite.name
            )));
        }
        if sprite.frames.is_empty() {
            return Ok(());
        }
        let frame = ((style.frame + 1e-9).floor() as i64).rem_euclid(sprite.frames.len() as i64) as usize;
        let pointer = sprite.frames[frame];
        if pointer == 0 {
            return Ok(());
        }
        let page = self
            .pages
            .get(&pointer)
            .ok_or_else(|| Error::new("missing texture page item"))?;
        self.draw_item_shaded(canvas, page, style, sprite.origin, shader)
    }

    pub(crate) fn draw_stretched_shaded(
        &self,
        canvas: &mut Canvas,
        style: &SpriteDraw,
        dest_size: [f64; 2],
        shader: Option<&PreparedShader<'_>>,
    ) -> Result<()> {
        if style.id < 0 {
            return Ok(());
        }
        let Some(sprite) = self.sprite(style.id) else {
            return Ok(());
        };
        let [w, h] = sprite.size.map(f64::from);
        if w <= 0.0 || h <= 0.0 {
            return Ok(());
        }
        let mut sized = style.clone();
        sized.scale = [dest_size[0] / w, dest_size[1] / h];
        if let Some(ns) = sprite.nineslice.as_ref().filter(|ns| ns.enabled) {
            self.draw_nineslice_shaded(canvas, sprite, &sized, ns, [0.0, 0.0], shader)
        } else {
            self.draw_part_shaded(canvas, [0.0, 0.0, w, h], &sized, shader)
        }
    }

    fn draw_nineslice_shaded(
        &self,
        canvas: &mut Canvas,
        sprite: &Sprite,
        style: &SpriteDraw,
        ns: &NineSlice,
        origin: [f64; 2],
        shader: Option<&PreparedShader<'_>>,
    ) -> Result<()> {
        let [w, h] = sprite.size.map(f64::from);
        let [sx, sy] = style.scale;
        let dw = w * sx.abs();
        let dh = h * sy.abs();
        if w <= 0.0 || h <= 0.0 || dw <= 0.0 || dh <= 0.0 || !dw.is_finite() || !dh.is_finite() {
            return Ok(());
        }
        let l = ns.left.clamp(0.0, w);
        let r = ns.right.clamp(0.0, w - l);
        let t = ns.top.clamp(0.0, h);
        let b = ns.bottom.clamp(0.0, h - t);
        let mw = (w - l - r).max(0.0);
        let mh = (h - t - b).max(0.0);

        let (dl, dr, dmw) = if l + r <= dw {
            (l, r, dw - l - r)
        } else if l + r > 0.0 {
            let dl = dw * (l / (l + r));
            (dl, dw - dl, 0.0)
        } else {
            (0.0, 0.0, dw)
        };
        let (dt, db, dmh) = if t + b <= dh {
            (t, b, dh - t - b)
        } else if t + b > 0.0 {
            let dt = dh * (t / (t + b));
            (dt, dh - dt, 0.0)
        } else {
            (0.0, 0.0, dh)
        };

        let x0 = -origin[0] * sx.abs();
        let y0 = -origin[1] * sy.abs();
        let xs = [
            (0.0, l, x0, dl),
            (l, mw, x0 + dl, dmw),
            (w - r, r, x0 + dl + dmw, dr),
        ];
        let ys = [
            (0.0, t, y0, dt),
            (t, mh, y0 + dt, dmh),
            (h - b, b, y0 + dt + dmh, db),
        ];
        let [cl, ct, cr, cb] = canvas.clip;
        if cl >= cr || ct >= cb {
            return Ok(());
        }
        let (sn, cs) = if style.angle != 0.0 {
            style.angle.to_radians().sin_cos()
        } else {
            (0.0, 1.0)
        };
        let mut vis_lx = [f64::INFINITY, f64::NEG_INFINITY];
        let mut vis_ly = [f64::INFINITY, f64::NEG_INFINITY];
        for [dx, dy] in [
            [f64::from(cl), f64::from(ct)],
            [f64::from(cr), f64::from(ct)],
            [f64::from(cl), f64::from(cb)],
            [f64::from(cr), f64::from(cb)],
        ] {
            let [wx, wy] = canvas.projection.to_world([dx, dy]);
            let rx = wx - style.position[0];
            let ry = wy - style.position[1];
            let fx = rx * cs - ry * sn;
            let fy = rx * sn + ry * cs;
            let lx = if sx < 0.0 { -fx } else { fx };
            let ly = if sy < 0.0 { -fy } else { fy };
            vis_lx[0] = vis_lx[0].min(lx);
            vis_lx[1] = vis_lx[1].max(lx);
            vis_ly[0] = vis_ly[0].min(ly);
            vis_ly[1] = vis_ly[1].max(ly);
        }
        let vis_x = if vis_lx[0].is_finite() && vis_lx[1].is_finite() {
            [vis_lx[0] - 1.0, vis_lx[1] + 1.0]
        } else {
            [f64::NEG_INFINITY, f64::INFINITY]
        };
        let vis_y = if vis_ly[0].is_finite() && vis_ly[1].is_finite() {
            [vis_ly[0] - 1.0, vis_ly[1] + 1.0]
        } else {
            [f64::NEG_INFINITY, f64::INFINITY]
        };

        #[derive(Clone, Copy)]
        struct Span {
            src: f64,
            src_len: f64,
            dst: f64,
            dst_len: f64,
            flip: bool,
        }
        fn collect_spans(
            src: f64,
            src_len: f64,
            dst: f64,
            dst_len: f64,
            mode: i32,
            vis: [f64; 2],
            out: &mut Vec<Span>,
        ) {
            out.clear();
            if src_len <= 0.0 || dst_len <= 1e-6 || mode == 4 {
                return;
            }
            if dst + dst_len <= vis[0] || dst >= vis[1] {
                return;
            }
            if mode == 0 {
                out.push(Span {
                    src,
                    src_len,
                    dst,
                    dst_len,
                    flip: false,
                });
                return;
            }
            let total_tiles = if mode == 3 {
                ((dst_len + 1e-6) / src_len).floor().max(0.0) as u64
            } else {
                ((dst_len - 1e-6) / src_len).ceil().max(0.0) as u64
            };
            if total_tiles == 0 {
                return;
            }
            let k_start = if vis[0].is_finite() {
                (((vis[0] - dst) / src_len).floor().max(0.0) as u64).min(total_tiles)
            } else {
                0
            };
            let k_end = if vis[1].is_finite() {
                (((vis[1] - dst) / src_len).ceil().max(0.0) as u64).min(total_tiles)
            } else {
                total_tiles
            };
            for idx in k_start..k_end {
                let offset = idx as f64 * src_len;
                let rem = dst_len - offset;
                if rem <= 1e-6 {
                    break;
                }
                let piece = rem.min(src_len);
                let flip = mode == 2 && (idx & 1) == 1;
                let piece_src = if flip { src + (src_len - piece) } else { src };
                out.push(Span {
                    src: piece_src,
                    src_len: piece,
                    dst: dst + offset,
                    dst_len: piece,
                    flip,
                });
            }
        }

        let mut x_spans = Vec::with_capacity(8);
        let mut y_spans = Vec::with_capacity(8);
        for (row, &(sy_src, sh_src, dy_dst, dh_dst)) in ys.iter().enumerate() {
            if sh_src <= 0.0 || dh_dst <= 0.0 {
                continue;
            }
            for (col, &(sx_src, sw_src, dx_dst, dw_dst)) in xs.iter().enumerate() {
                if sw_src <= 0.0 || dw_dst <= 0.0 {
                    continue;
                }
                let (mode_x, mode_y) = match (col, row) {
                    (0, 1) => (0, ns.tilemode[0]), // left
                    (1, 0) => (ns.tilemode[1], 0), // top
                    (2, 1) => (0, ns.tilemode[2]), // right
                    (1, 2) => (ns.tilemode[3], 0), // bottom
                    (1, 1) => (ns.tilemode[4], ns.tilemode[4]), // center
                    _ => (0, 0),                   // corners
                };
                if mode_x == 4 || mode_y == 4 {
                    continue;
                }
                collect_spans(sx_src, sw_src, dx_dst, dw_dst, mode_x, vis_x, &mut x_spans);
                collect_spans(sy_src, sh_src, dy_dst, dh_dst, mode_y, vis_y, &mut y_spans);
                for &ysp in &y_spans {
                    let ly = if ysp.flip { ysp.dst + ysp.dst_len } else { ysp.dst };
                    let fy = if sy < 0.0 { -ly } else { ly };
                    let sub_sy = (ysp.dst_len / ysp.src_len)
                        * if (sy < 0.0) ^ ysp.flip { -1.0 } else { 1.0 };
                    for &xsp in &x_spans {
                        let lx = if xsp.flip { xsp.dst + xsp.dst_len } else { xsp.dst };
                        let fx = if sx < 0.0 { -lx } else { lx };
                        let sub_sx = (xsp.dst_len / xsp.src_len)
                            * if (sx < 0.0) ^ xsp.flip { -1.0 } else { 1.0 };
                        let mut sub = style.clone();
                        sub.position = [
                            style.position[0] + fx * cs + fy * sn,
                            style.position[1] - fx * sn + fy * cs,
                        ];
                        sub.scale = [sub_sx, sub_sy];
                        self.draw_part_shaded(
                            canvas,
                            [xsp.src, ysp.src, xsp.src_len, ysp.src_len],
                            &sub,
                            shader,
                        )?;
                    }
                }
            }
        }
        Ok(())
    }

    pub(crate) fn extract_sprite_icon(&self) -> Option<Canvas> {
        let mut best: Option<(i32, usize)> = None;
        for (idx, slot) in self.sprites.iter().enumerate() {
            let Some(spr) = slot.as_ref() else {
                continue;
            };
            if spr.special || spr.frames.is_empty() || spr.frames[0] == 0 {
                continue;
            }
            let [w, h] = spr.size;
            if w < 8 || h < 8 || w > 512 || h > 512 {
                continue;
            }
            let lower = spr.name.to_ascii_lowercase();
            let aspect = (w.max(h) as f64) / (w.min(h).max(1) as f64);
            let mut score = 0i32;
            if lower.contains("heart") && (lower.contains("logo") || lower == "spr_heart") {
                score += 120;
            } else if lower.contains("icon") {
                score += 100;
            } else if lower.contains("heart") {
                score += 90;
            } else if lower.contains("logo") {
                score += 75;
            } else {
                score += 10;
            }
            if aspect <= 1.25 {
                score += 30;
            } else if aspect <= 2.0 {
                score += 10;
            } else {
                score -= 20;
            }
            if (16..=128).contains(&w) && (16..=128).contains(&h) {
                score += 15;
            }
            if best.is_none_or(|(best_score, _)| score > best_score) {
                best = Some((score, idx));
            }
        }
        let (_, spr_idx) = best?;
        let spr = self.sprite(spr_idx as i32)?;
        let [w, h] = spr.size;
        let side = w.max(h);
        let scale = if side < 64 { (64 / side.max(1)).max(1) } else { 1 };
        let out_side = (side * scale).clamp(16, 256);
        let mut canvas = Canvas::new(out_side, out_side).ok()?;
        let mut draw = crate::render_state::default_sprite_draw([
            f64::from(out_side - w * scale) * 0.5 + spr.origin[0] * f64::from(scale),
            f64::from(out_side - h * scale) * 0.5 + spr.origin[1] * f64::from(scale),
        ]);
        draw.id = spr_idx as i32;
        draw.scale = [f64::from(scale), f64::from(scale)];
        self.draw_shaded(&mut canvas, &draw, None).ok()?;
        // Verify it actually drew at least one non-transparent pixel.
        if canvas.pixels().chunks_exact(4).any(|px| px[3] > 0) {
            Some(canvas)
        } else {
            None
        }
    }

    fn draw_item_shaded(
        &self,
        canvas: &mut Canvas,
        page: &PageItem,
        style: &SpriteDraw,
        origin: [f64; 2],
        shader: Option<&PreparedShader<'_>>,
    ) -> Result<()> {
        let image = self.texture_image_view(page.texture)?;
        canvas.blit_with_shader(image, page, style, origin, shader);
        Ok(())
    }
}

#[inline]
pub(crate) fn page_region(page: &PageItem, region: [f64; 4]) -> Option<PageItem> {
    let [x, y, width, height] = region;
    let [target_x, target_y, target_w, target_h] = page.target;
    if width <= 0.0 || height <= 0.0 || target_w <= 0.0 || target_h <= 0.0 {
        return None;
    }
    let left = target_x.max(x);
    let top = target_y.max(y);
    let width = (x + width).min(target_x + target_w) - left;
    let height = (y + height).min(target_y + target_h) - top;
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    let x_scale = page.source[2] / target_w;
    let y_scale = page.source[3] / target_h;
    Some(PageItem {
        source: [
            page.source[0] + (left - target_x) * x_scale,
            page.source[1] + (top - target_y) * y_scale,
            width * x_scale,
            height * y_scale,
        ],
        target: [left - x, top - y, width, height],
        texture: page.texture,
    })
}

fn is_embedded_texture(archive: &Archive<'_>, pointer: usize) -> bool {
    archive
        .at(b"TXTR", pointer)
        .and_then(|mut reader| reader.take(8))
        .is_ok_and(|bytes| {
            bytes == PNG_SIGNATURE || bytes.starts_with(b"fioq") || bytes.starts_with(b"2zoq")
        })
}

/// Extract the primary application icon (`RT_GROUP_ICON` -> `RT_ICON`) from a Windows PE `.exe`.
pub(crate) fn decode_pe_icon(pe: &[u8]) -> Option<Canvas> {
    let u16_at = |off: usize| -> Option<u16> {
        Some(u16::from_le_bytes(pe.get(off..off + 2)?.try_into().ok()?))
    };
    let u32_at = |off: usize| -> Option<u32> {
        Some(u32::from_le_bytes(pe.get(off..off + 4)?.try_into().ok()?))
    };
    if pe.get(0..2) != Some(b"MZ") {
        return None;
    }
    let pe_off = u32_at(0x3c)? as usize;
    if pe.get(pe_off..pe_off + 4) != Some(b"PE\0\0") {
        return None;
    }
    let num_sec = usize::from(u16_at(pe_off + 6)?);
    let opt_sz = usize::from(u16_at(pe_off + 20)?);
    let magic = u16_at(pe_off + 24)?;
    let dd_off = pe_off + 24 + if magic == 0x20b { 112 } else { 96 };
    let rsrc_rva = u32_at(dd_off + 16)?;
    if rsrc_rva == 0 {
        return None;
    }
    let sec_off = pe_off + 24 + opt_sz;
    let mut secs = Vec::with_capacity(num_sec);
    for i in 0..num_sec {
        let s = sec_off + i * 40;
        let vsz = u32_at(s + 8)?;
        let vrva = u32_at(s + 12)?;
        let rsz = u32_at(s + 16)?;
        let rptr = u32_at(s + 20)?;
        secs.push((vrva, vsz.max(rsz), rptr));
    }
    let rva2off = |rva: u32| -> Option<usize> {
        for &(vrva, span, rptr) in &secs {
            if rva >= vrva && rva < vrva.saturating_add(span) {
                return Some((rptr + (rva - vrva)) as usize);
            }
        }
        None
    };
    let rsrc_base = rva2off(rsrc_rva)?;
    let list_dir = |off: usize| -> Option<Vec<(u32, u32)>> {
        let named = usize::from(u16_at(off + 12)?);
        let ided = usize::from(u16_at(off + 14)?);
        let mut out = Vec::with_capacity(named + ided);
        for i in 0..named + ided {
            let eid = u32_at(off + 16 + i * 8)?;
            let sub = u32_at(off + 20 + i * 8)?;
            out.push((eid, sub));
        }
        Some(out)
    };
    let mut icon_blobs: std::collections::BTreeMap<u16, &[u8]> = std::collections::BTreeMap::new();
    let mut group_icon_ids: Vec<(u32, u16)> = Vec::new();
    for (rtype, rsub) in list_dir(rsrc_base)? {
        if rtype != 3 && rtype != 14 {
            continue;
        }
        if (rsub & 0x8000_0000) == 0 {
            continue;
        }
        for (nid, nsub) in list_dir(rsrc_base + (rsub & 0x7fff_ffff) as usize)? {
            if (nsub & 0x8000_0000) == 0 {
                continue;
            }
            for (_, lsub) in list_dir(rsrc_base + (nsub & 0x7fff_ffff) as usize)? {
                let data_entry = rsrc_base + (lsub & 0x7fff_ffff) as usize;
                let drva = u32_at(data_entry)?;
                let dsz = u32_at(data_entry + 4)? as usize;
                let doff = rva2off(drva)?;
                let blob = pe.get(doff..doff + dsz)?;
                if rtype == 3 {
                    icon_blobs.insert(nid as u16, blob);
                } else if rtype == 14 && blob.len() >= 6 {
                    let count = usize::from(u16::from_le_bytes([blob[4], blob[5]]));
                    for k in 0..count {
                        let e = 6 + k * 14;
                        if e + 14 > blob.len() {
                            break;
                        }
                        let w = if blob[e] == 0 { 256u32 } else { u32::from(blob[e]) };
                        let bpp = u32::from(u16::from_le_bytes([blob[e + 6], blob[e + 7]]));
                        let iid = u16::from_le_bytes([blob[e + 12], blob[e + 13]]);
                        // Prefer 32bpp icons up to 128-256px
                        let score = w.min(256) * 64 + bpp;
                        group_icon_ids.push((score, iid));
                    }
                }
            }
        }
    }
    group_icon_ids.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, iid) in group_icon_ids {
        let Some(&blob) = icon_blobs.get(&iid) else {
            continue;
        };
        if let Some(canvas) = decode_ico_blob(blob) {
            return Some(canvas);
        }
    }
    None
}

fn decode_ico_blob(blob: &[u8]) -> Option<Canvas> {
    if blob.starts_with(&PNG_SIGNATURE) {
        let img = decode_texture(blob).ok()?;
        let mut canvas = Canvas::new(img.width as u32, img.height as u32).ok()?;
        canvas.pixels_mut().copy_from_slice(&img.rgba);
        return Some(canvas);
    }
    if blob.len() < 40 {
        return None;
    }
    let bih_sz = u32::from_le_bytes(blob[0..4].try_into().ok()?) as usize;
    let bw = i32::from_le_bytes(blob[4..8].try_into().ok()?).unsigned_abs();
    let bh2 = i32::from_le_bytes(blob[8..12].try_into().ok()?);
    let top_down = bh2 < 0;
    let bh = (bh2.unsigned_abs() / 2).max(1);
    let bpp = u16::from_le_bytes(blob[14..16].try_into().ok()?);
    let comp = u32::from_le_bytes(blob[16..20].try_into().ok()?);
    if comp != 0 || bw == 0 || bw > 512 || bh > 512 || bih_sz < 40 || bih_sz > blob.len() {
        return None;
    }
    let mut canvas = Canvas::new(bw, bh).ok()?;
    let px_data = &blob[bih_sz..];
    match bpp {
        32 => {
            let stride = bw as usize * 4;
            if px_data.len() < stride * bh as usize {
                return None;
            }
            let mask_off = stride * bh as usize;
            let mask_stride = (bw as usize).div_ceil(32) * 4;
            let has_mask = px_data.len() >= mask_off + mask_stride * bh as usize;
            let mut any_alpha = false;
            for y in 0..bh as usize {
                let sy = if top_down { y } else { bh as usize - 1 - y };
                let row = &px_data[sy * stride..(sy + 1) * stride];
                let dst = &mut canvas.pixels_mut()[y * stride..(y + 1) * stride];
                for x in 0..bw as usize {
                    let b = row[x * 4];
                    let g = row[x * 4 + 1];
                    let r = row[x * 4 + 2];
                    let a = row[x * 4 + 3];
                    if a != 0 {
                        any_alpha = true;
                    }
                    dst[x * 4..x * 4 + 4].copy_from_slice(&[r, g, b, a]);
                }
            }
            if !any_alpha && has_mask {
                for y in 0..bh as usize {
                    let sy = if top_down { y } else { bh as usize - 1 - y };
                    let mrow = &px_data[mask_off + sy * mask_stride..];
                    let dst = &mut canvas.pixels_mut()[y * stride..(y + 1) * stride];
                    for x in 0..bw as usize {
                        let bit = (mrow[x / 8] >> (7 - (x % 8))) & 1;
                        dst[x * 4 + 3] = if bit == 0 { 255 } else { 0 };
                    }
                }
            }
            Some(canvas)
        }
        24 => {
            let stride = (bw as usize * 3).div_ceil(4) * 4;
            let mask_off = stride * bh as usize;
            if px_data.len() < mask_off {
                return None;
            }
            let mask_stride = (bw as usize).div_ceil(32) * 4;
            let has_mask = px_data.len() >= mask_off + mask_stride * bh as usize;
            for y in 0..bh as usize {
                let sy = if top_down { y } else { bh as usize - 1 - y };
                let row = &px_data[sy * stride..];
                let mrow = has_mask.then(|| &px_data[mask_off + sy * mask_stride..]);
                let dst = &mut canvas.pixels_mut()[y * bw as usize * 4..(y + 1) * bw as usize * 4];
                for x in 0..bw as usize {
                    let b = row[x * 3];
                    let g = row[x * 3 + 1];
                    let r = row[x * 3 + 2];
                    let a = match mrow {
                        Some(m) if ((m[x / 8] >> (7 - (x % 8))) & 1) != 0 => 0,
                        _ => 255,
                    };
                    dst[x * 4..x * 4 + 4].copy_from_slice(&[r, g, b, a]);
                }
            }
            Some(canvas)
        }
        _ => None,
    }
}

#[inline]
fn mul_mat4_f64(a: [f64; 16], b: [f64; 16]) -> [f64; 16] {
    let mut out = [0.0f64; 16];
    for col in 0..4 {
        for row in 0..4 {
            let mut sum = 0.0;
            for k in 0..4 {
                sum += a[k * 4 + row] * b[col * 4 + k];
            }
            out[col * 4 + row] = sum;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render_state::default_sprite_draw;

    #[test]
    fn gamemaker_qoi_pixels_survive_bzip2_texture_wrapping() {
        let mut qoi = b"fioq\x02\0\x01\0\x03\0\0\0".to_vec();
        qoi.extend([0xf8, 255, 0x40]);
        let expected = [255, 0, 0, 255, 255, 0, 0, 255];
        assert_eq!(decode_texture(&qoi).unwrap().rgba, expected);
        let mut wrapped = b"2zoq\x02\0\x01\0".to_vec();
        wrapped.extend_from_slice(&(qoi.len() as u32).to_le_bytes());
        let mut compressor = bzip2::write::BzEncoder::new(wrapped, bzip2::Compression::fast());
        compressor.write_all(&qoi).unwrap();
        let wrapped = compressor.finish().unwrap();
        let image = decode_texture(&wrapped).unwrap();
        assert_eq!((image.width, image.height), (2, 1));
        assert_eq!(image.rgba, expected);
        assert!(decode_texture(&qoi[..qoi.len() - 1]).is_err());
    }

    #[test]
    fn view_projection_clips_geometry_and_gui_can_use_its_own_coordinates() {
        let mut canvas = Canvas::new(8, 4).unwrap();
        let port = [4.0, 0.0, 4.0, 4.0];
        canvas.set_projection(Projection::view([10.0, 20.0, 2.0, 2.0], port, 0.0), port);
        canvas.rectangle([9.0, 20.0], [12.0, 21.0], false, Color::WHITE, 1.0);
        assert_eq!(canvas.pixel(3, 0), [0, 0, 0, 0]);
        assert_eq!(canvas.pixel(4, 1), [255; 4]);
        assert_eq!(canvas.pixel(7, 2), [0, 0, 0, 0]);

        canvas.reset_projection();
        let mut graphics = Graphics::default();
        let mut image = Canvas::new(1, 1).unwrap();
        image.clear(Color(0xff), 1.0);
        let id = graphics.new_sprite(image, [3.0, 3.0]).unwrap();
        let mut draw = default_sprite_draw([0.0, 0.0]);
        draw.id = id;
        draw.scale = [2.0, 2.0];
        graphics
            .draw_part(&mut canvas, [0.0, 0.0, 1.0, 1.0], &draw)
            .unwrap();
        assert_eq!(canvas.pixel(1, 1), [255, 0, 0, 255]);
        assert_eq!(canvas.pixel(2, 1), [0, 0, 0, 0]);
    }

    #[test]
    fn surface_blending_supports_separate_alpha_and_no_diagonal_seam() {
        let mut canvas = Canvas::new(2, 2).unwrap();
        canvas.raster.factors = [5, 6, 2, 6];
        canvas.polygon(
            [[0.0, 0.0], [2.0, 0.0], [2.0, 2.0], [0.0, 2.0]],
            [[255, 0, 0, 128]; 4],
            false,
        );
        assert!(canvas.pixels.chunks_exact(4).all(|p| p == [128, 0, 0, 128]));
        canvas.raster.blend = false;
        canvas.raster.color_mask = [false, true, true, false];
        canvas.plot(0, 0, [0, 240, 200, 0]);
        assert_eq!(canvas.pixel(0, 0), [128, 240, 200, 128]);
    }

    #[test]
    fn solid_fog_tint_preserves_sprite_transparency() {
        let mut canvas = Canvas::new(2, 1).unwrap();
        canvas.raster.fog = Some(([255, 0, 0, 255], 255));
        canvas.plot(0, 0, [255, 255, 255, 0]);
        canvas.plot(1, 0, [255, 255, 255, 128]);
        assert_eq!(canvas.pixel(0, 0), [0, 0, 0, 0]);
        assert_eq!(canvas.pixel(1, 0), [128, 0, 0, 64]);
    }

    #[test]
    fn linear_atlas_sampling_stays_inside_the_sprite_region() {
        let atlas = ImageView {
            width: 3,
            height: 1,
            rgba: &[255, 0, 0, 255, 0, 0, 255, 255, 0, 255, 0, 255],
        };
        let region = [0.0, 0.0, 2.0, 1.0];
        assert_eq!(
            atlas.sample([1.0, 0.5], region, true),
            Some([128, 0, 128, 255])
        );
        assert_eq!(
            atlas.sample([1.9, 0.5], region, true),
            Some([0, 0, 255, 255])
        );
        assert_eq!(
            atlas.sample([1.0, 0.5], region, false),
            Some([0, 0, 255, 255])
        );
    }

    #[test]
    fn primitive_texture_subregion_vs_full_page() {
        // 4x2 atlas: left 2x2 is red, right 2x2 is blue.
        let mut rgba = vec![0u8; 4 * 2 * 4];
        for y in 0..2 {
            for x in 0..4 {
                let i = (y * 4 + x) * 4;
                rgba[i..i + 4].copy_from_slice(if x < 2 {
                    &[255, 0, 0, 255]
                } else {
                    &[0, 0, 255, 255]
                });
            }
        }
        let atlas = ImageView {
            width: 4,
            height: 2,
            rgba: &rgba,
        };
        let quad = [
            PrimitiveVertex {
                position: [0.0, 0.0, 0.0],
                uv: [0.0, 0.0],
                color: [255; 4],
                normal: [0.0, 0.0, 1.0],
            },
            PrimitiveVertex {
                position: [4.0, 0.0, 0.0],
                uv: [1.0, 0.0],
                color: [255; 4],
                normal: [0.0, 0.0, 1.0],
            },
            PrimitiveVertex {
                position: [0.0, 2.0, 0.0],
                uv: [0.0, 1.0],
                color: [255; 4],
                normal: [0.0, 0.0, 1.0],
            },
            PrimitiveVertex {
                position: [4.0, 2.0, 0.0],
                uv: [1.0, 1.0],
                color: [255; 4],
                normal: [0.0, 0.0, 1.0],
            },
        ];

        // Subregion [2, 0, 2, 2] (draw_primitive_end / sprite_get_texture): entire quad is blue.
        let mut sub_canvas = Canvas::new(4, 2).unwrap();
        sub_canvas.draw_primitives_shaded(5, &quad, Some((atlas, [2.0, 0.0, 2.0, 2.0])), None);
        assert_eq!(sub_canvas.pixel(0, 0), [0, 0, 255, 255]);
        assert_eq!(sub_canvas.pixel(3, 1), [0, 0, 255, 255]);

        // Full page [0, 0, 4, 2] (vertex_submit): left is red, right is blue.
        let mut full_canvas = Canvas::new(4, 2).unwrap();
        full_canvas.draw_primitives_shaded(5, &quad, Some((atlas, [0.0, 0.0, 4.0, 2.0])), None);
        assert_eq!(full_canvas.pixel(0, 0), [255, 0, 0, 255]);
        assert_eq!(full_canvas.pixel(3, 1), [0, 0, 255, 255]);
    }

    #[test]
    fn fast_blit_paths_match_reference_raster_state() {
        // Test subtract (full mask + alpha_only_mask), 1:1, and exact 2x paired-row blits
        // across transparent, semi-transparent, opaque, additive, alpha-tinted, and color-tinted pixels.
        let src_w = 11u32;
        let src_h = 5u32;
        let mut src = Canvas::new(src_w, src_h).unwrap();
        for y in 0..src_h as usize {
            for x in 0..src_w as usize {
                let i = (y * src_w as usize + x) * 4;
                let a = match (x + y * 3) % 5 {
                    0 => 0,
                    1 => 255,
                    2 => 128,
                    3 => 255,
                    _ => 63,
                };
                src.pixels[i..i + 4].copy_from_slice(&[
                    ((x * 29 + y * 53) & 255) as u8,
                    ((x * 71 + y * 17) & 255) as u8,
                    ((x * 13 + y * 97) & 255) as u8,
                    a,
                ]);
            }
        }
        let make_bg = |w: u32, h: u32| -> Canvas {
            let mut c = Canvas::new(w, h).unwrap();
            for y in 0..h as usize {
                for x in 0..w as usize {
                    let i = (y * w as usize + x) * 4;
                    // Mix uniform 2x2 blocks and varied pixels to exercise both blend_over_2x2 branches.
                    let bx = if y < 4 { x / 2 } else { x };
                    let by = if y < 4 { y / 2 } else { y };
                    c.pixels[i..i + 4].copy_from_slice(&[
                        ((bx * 41 + 20) & 255) as u8,
                        ((by * 67 + 40) & 255) as u8,
                        (((bx + by) * 31 + 10) & 255) as u8,
                        220,
                    ]);
                }
            }
            c
        };

        let configs: &[(i32, [bool; 4], bool, [f64; 2], Color, f64, [f64; 2])] = &[
            (0, [true; 4], true, [1.0, 1.0], Color::WHITE, 1.0, [0.0, 0.0]),
            (0, [true; 4], true, [1.0, 1.0], Color::WHITE, 0.6, [0.0, 0.0]),
            (0, [true; 4], true, [1.0, 1.0], Color(0x80c040), 0.75, [0.0, 0.0]),
            (1, [true; 4], true, [1.0, 1.0], Color::WHITE, 0.8, [0.0, 0.0]),
            (3, [true; 4], true, [1.0, 1.0], Color::WHITE, 1.0, [0.0, 0.0]),
            (3, [false, false, false, true], true, [1.0, 1.0], Color::WHITE, 0.8, [0.0, 0.0]),
            (3, [true; 4], true, [2.0, 2.0], Color(0x90a0b0), 0.7, [-1.0, -1.0]),
            (3, [false, false, false, true], true, [2.0, 2.0], Color::WHITE, 1.0, [1.0, 0.0]),
            (0, [true; 4], true, [2.0, 2.0], Color::WHITE, 1.0, [-1.0, -1.0]),
            (0, [true; 4], false, [2.0, 2.0], Color::WHITE, 1.0, [1.0, 1.0]),
            (0, [true; 4], true, [2.0, 2.0], Color::WHITE, 0.55, [1.0, 0.0]),
            (0, [true; 4], true, [2.0, 2.0], Color(0x5090d0), 0.7, [0.0, 1.0]),
            (1, [true; 4], true, [2.0, 2.0], Color(0xff8040), 0.9, [1.0, 1.0]),
        ];

        for &(bm, mask, blend_en, scale, tint, alpha, pos) in configs {
            let (dw, dh) = (25u32, 13u32);
            let mut fast = make_bg(dw, dh);
            fast.raster.set_blend_mode(bm);
            fast.raster.color_mask = mask;
            fast.raster.blend = blend_en;
            let mut draw = default_sprite_draw(pos);
            draw.scale = scale;
            draw.blend = tint;
            draw.alpha = alpha;
            fast.draw_canvas_shaded(&src, &draw, None);

            // Reference: force general path using a tiny non-zero alpha_test? No, alpha_test skips a==0;
            // instead use RasterState::write directly per pixel with the exact same nearest sampling.
            let mut expected = make_bg(dw, dh);
            expected.raster = fast.raster;
            let b_rgba = tint.rgba(alpha);
            for y in 0..dh as i32 {
                let sy = ((f64::from(y) + 0.5 - pos[1]) / scale[1]).floor() as i32;
                if sy < 0 || sy >= src_h as i32 {
                    continue;
                }
                for x in 0..dw as i32 {
                    let sx = ((f64::from(x) + 0.5 - pos[0]) / scale[0]).floor() as i32;
                    if sx < 0 || sx >= src_w as i32 {
                        continue;
                    }
                    let s = src.pixel(sx, sy);
                    let rgba = [
                        div255(u32::from(s[0]) * u32::from(b_rgba[0])),
                        div255(u32::from(s[1]) * u32::from(b_rgba[1])),
                        div255(u32::from(s[2]) * u32::from(b_rgba[2])),
                        div255(u32::from(s[3]) * u32::from(b_rgba[3])),
                    ];
                    let off = (y as usize * dw as usize + x as usize) * 4;
                    expected.raster.write(&mut expected.pixels[off..off + 4], rgba);
                }
            }
            assert_eq!(
                fast.pixels, expected.pixels,
                "mismatch for bm={bm} mask={mask:?} blend={blend_en} scale={scale:?} alpha={alpha} pos={pos:?}"
            );
        }
    }

    #[test]
    fn fast_shader_paths_match_shade_pixel_reference() {
        // Test ShadowBlend (1:1 & 2x), ForceColour, PalSwapper, and Lut512 persistent cache +
        // duplicate-row / 2-pixel pair fast path against reference shade_pixel + RasterState::write.
        let mut src = Canvas::new(11, 6).unwrap();
        for y in 0..6usize {
            let src_y = if y == 1 || y == 3 { y - 1 } else { y }; // duplicate rows to test copy_within
            for x in 0..11usize {
                let i = (y * 11 + x) * 4;
                let a = if y < 4 {
                    255
                } else {
                    match x % 4 {
                        0 => 0,
                        1 => 255,
                        2 => 140,
                        _ => 255,
                    }
                };
                // Repeat pairs on even/odd x to hit both p0==p1 and p0!=p1 paths
                let bx = if x < 6 { x / 2 } else { x };
                src.pixels[i..i + 4].copy_from_slice(&[
                    ((bx * 37 + src_y * 43 + 10) & 255) as u8,
                    ((bx * 19 + src_y * 71 + 20) & 255) as u8,
                    ((bx * 61 + src_y * 23 + 30) & 255) as u8,
                    a,
                ]);
            }
        }

        let make_bg = |w: u32, h: u32| -> Canvas {
            let mut c = Canvas::new(w, h).unwrap();
            for y in 0..h as usize {
                for x in 0..w as usize {
                    let i = (y * w as usize + x) * 4;
                    let bx = if y < 6 { x / 2 } else { x };
                    let by = if y < 6 { y / 2 } else { y };
                    c.pixels[i..i + 4].copy_from_slice(&[
                        ((bx * 23 + 50) & 255) as u8,
                        ((by * 47 + 80) & 255) as u8,
                        (((bx + by) * 17 + 110) & 255) as u8,
                        255,
                    ]);
                }
            }
            c
        };

        // 1. ShadowBlend (1:1 and 2x), ForceColour, PalSwapper
        let shaders: Vec<(PreparedShader<'_>, [f64; 2], f64)> = vec![
            (PreparedShader::ShadowBlend { col: [40, 20, 70, 140] }, [1.0, 1.0], 1.0),
            (PreparedShader::ShadowBlend { col: [40, 20, 70, 140] }, [2.0, 2.0], 1.0),
            (PreparedShader::ShadowBlend { col: [40, 20, 70, 255] }, [2.0, 2.0], 0.6),
            (PreparedShader::ForceColour { rgb: [210, 95, 45] }, [2.0, 2.0], 0.7),
            (
                PreparedShader::PalSwapper {
                    entries: vec![
                        (src.pixel(0, 0), [250, 10, 20, 255]),
                        (src.pixel(4, 2), [10, 240, 30, 200]),
                    ],
                },
                [1.0, 1.0],
                0.85,
            ),
        ];

        for (shader, scale, alpha) in &shaders {
            let (dw, dh) = (25u32, 14u32);
            let mut fast = make_bg(dw, dh);
            let mut draw = default_sprite_draw([1.0, 0.0]);
            draw.scale = *scale;
            draw.alpha = *alpha;
            fast.draw_canvas_shaded(&src, &draw, Some(shader));

            let mut expected = make_bg(dw, dh);
            let tint = draw.blend.rgba(*alpha);
            for y in 0..dh as i32 {
                let sy = ((f64::from(y) + 0.5) / scale[1]).floor() as i32;
                if sy < 0 || sy >= 6 {
                    continue;
                }
                for x in 0..dw as i32 {
                    let sx = ((f64::from(x) + 0.5 - 1.0) / scale[0]).floor() as i32;
                    if sx < 0 || sx >= 11 {
                        continue;
                    }
                    let base = src.pixel(sx, sy);
                    if let Some(rgba) = shader.shade_pixel(ShadeInput {
                        base,
                        tint,
                        atlas_uv: [0.0, 0.0],
                        frag_coord: [0.0, 0.0],
                        world_pos: [0.0, 0.0],
                        normal: [0.0, 0.0, 1.0],
                        base_img: None,
                        linear: false,
                    }) {
                        let off = (y as usize * dw as usize + x as usize) * 4;
                        expected.raster.write(&mut expected.pixels[off..off + 4], rgba);
                    }
                }
            }
            assert_eq!(fast.pixels, expected.pixels, "shader fast path mismatch for scale={scale:?} alpha={alpha}");
        }

        // 2. Lut512 persistent cache across repeated calls, strength changes, and LUT data changes
        let mut lut_rgba = vec![0u8; 512 * 512 * 4];
        for b_slice in 0..64usize {
            let bx = (b_slice % 8) * 64;
            let by = (b_slice / 8) * 64;
            let bv = ((b_slice * 255 + 31) / 63) as u8;
            for g in 0..64usize {
                let gv = ((g * 255 + 31) / 63) as u8;
                for r in 0..64usize {
                    let rv = ((r * 255 + 31) / 63) as u8;
                    let idx = ((by + g) * 512 + (bx + r)) * 4;
                    lut_rgba[idx] = rv.saturating_add(20);
                    lut_rgba[idx + 1] = gv / 2;
                    lut_rgba[idx + 2] = 255 - bv / 2;
                    lut_rgba[idx + 3] = 255;
                }
            }
        }
        for &(strength, mutate_lut) in &[(1.0f32, false), (1.0f32, false), (0.5f32, false), (1.0f32, true)] {
            if mutate_lut {
                for p in lut_rgba.chunks_exact_mut(4) {
                    p[0] = 255 - p[0];
                }
            }
            let lut_view = ImageView {
                width: 512,
                height: 512,
                rgba: &lut_rgba,
            };
            let shader = PreparedShader::Lut {
                strength,
                tex: crate::shaders::ShaderImage::Borrowed(lut_view),
                region: [0.0, 0.0, 512.0, 512.0],
            };
            let mut fast = make_bg(11, 6);
            let draw = default_sprite_draw([0.0, 0.0]);
            fast.draw_canvas_shaded(&src, &draw, Some(&shader));

            let mut expected = make_bg(11, 6);
            let s256 = (strength.clamp(0.0, 1.0) * 256.0).round() as u32;
            let inv_s256 = 256 - s256;
            for y in 0..6usize {
                for x in 0..11usize {
                    let base = src.pixel(x as i32, y as i32);
                    let l = LUT512_TABLES.sample_rgb(&lut_rgba, base[0], base[1], base[2]);
                    let m = if s256 >= 256 {
                        l
                    } else {
                        [
                            ((u32::from(base[0]) * inv_s256 + u32::from(l[0]) * s256 + 128) >> 8) as u8,
                            ((u32::from(base[1]) * inv_s256 + u32::from(l[1]) * s256 + 128) >> 8) as u8,
                            ((u32::from(base[2]) * inv_s256 + u32::from(l[2]) * s256 + 128) >> 8) as u8,
                        ]
                    };
                    let off = (y * 11 + x) * 4;
                    expected.raster.write(&mut expected.pixels[off..off + 4], [m[0], m[1], m[2], base[3]]);
                }
            }
            assert_eq!(
                fast.pixels, expected.pixels,
                "Lut512 fast path mismatch for strength={strength} mutate_lut={mutate_lut}"
            );
        }
    }

    #[test]
    fn half_pixel_aligned_glyph_blit_preserves_every_scanline() {
        let mut atlas_rgba = vec![0u8; 256 * 256 * 4];
        for y in 0..256usize {
            for x in 0..256usize {
                let off = (y * 256 + x) * 4;
                atlas_rgba[off] = x as u8;
                atlas_rgba[off + 1] = y as u8;
                atlas_rgba[off + 2] = 200;
                atlas_rgba[off + 3] = 255;
            }
        }
        let atlas = ImageView {
            width: 256,
            height: 256,
            rgba: &atlas_rgba,
        };
        let cam = [1600.0, 1086.0, 640.0, 480.0];

        // 1:1 axis-aligned fast path, general gradient path, and shaded fast path
        // across non-power-of-two glyph sizes and half-pixel world coordinates
        // (matching Ch5 battle speech bubbles such as writingy = 1304.5).
        for &(gw, gh) in &[(7, 9), (11, 14), (13, 15), (9, 17)] {
            let sx = 100.0;
            let sy = 71.0;
            let page = PageItem {
                source: [sx, sy, gw as f64, gh as f64],
                target: [0.0, 0.0, gw as f64, gh as f64],
                texture: 0,
            };
            for dy in [0, 3, 17, 118, 218, 307] {
                let pos_x = cam[0] + 300.5;
                let pos_y = cam[1] + dy as f64 + 0.5;
                for mode in 0..3 {
                    let mut canvas = Canvas::new(640, 480).unwrap();
                    let viewport = [0.0, 0.0, 640.0, 480.0];
                    canvas.set_projection(Projection::view(cam, viewport, 0.0), viewport);
                    let mut style = default_sprite_draw([pos_x, pos_y]);
                    if mode == 1 {
                        style.gradient = Some(Gradient {
                            rect: [0.0, 0.0, gw as f64, gh as f64],
                            colors: [Color(0xFF_FF_FF); 4],
                        });
                    }
                    let shader = PreparedShader::ForceFullAlpha;
                    canvas.blit_with_shader(
                        atlas,
                        &page,
                        &style,
                        [0.0, 0.0],
                        (mode == 2).then_some(&shader),
                    );
                    for row in 0..gh {
                        for col in 0..gw {
                            let px = canvas.pixel(300 + col, dy + row);
                            assert_eq!(
                                px,
                                [(100 + col) as u8, (71 + row) as u8, 200, 255],
                                "mismatch at mode={mode} size=({gw}x{gh}) dy={dy} cell=({col},{row})"
                            );
                        }
                    }
                    // Verify no stray pixels outside the glyph rect
                    if dy > 0 {
                        assert_eq!(canvas.pixel(300, dy - 1), [0, 0, 0, 0]);
                    }
                    assert_eq!(canvas.pixel(300, dy + gh), [0, 0, 0, 0]);
                }
            }
        }

        // 2x viewport projection at half-pixel coordinates (every source row maps to exactly 2 rows)
        let page = PageItem {
            source: [100.0, 71.0, 11.0, 14.0],
            target: [0.0, 0.0, 11.0, 14.0],
            texture: 0,
        };
        let mut canvas2x = Canvas::new(1280, 960).unwrap();
        let viewport2x = [0.0, 0.0, 1280.0, 960.0];
        canvas2x.set_projection(Projection::view(cam, viewport2x, 0.0), viewport2x);
        let style = default_sprite_draw([cam[0] + 300.5, cam[1] + 218.5]);
        canvas2x.blit(atlas, &page, &style, [0.0, 0.0]);
        for row in 0..14 {
            for sub in 0..2 {
                let y = 218 * 2 + 1 + row * 2 + sub;
                for col in 0..11 {
                    let x = 300 * 2 + 1 + col * 2;
                    assert_eq!(
                        canvas2x.pixel(x, y),
                        [(100 + col) as u8, (71 + row) as u8, 200, 255],
                        "2x mismatch at row={row} sub={sub} col={col}"
                    );
                }
            }
        }

        // Horizontally flipped half-pixel glyph blit
        let mut flipped = Canvas::new(640, 480).unwrap();
        let viewport = [0.0, 0.0, 640.0, 480.0];
        flipped.set_projection(Projection::view(cam, viewport, 0.0), viewport);
        let mut fstyle = default_sprite_draw([cam[0] + 300.5, cam[1] + 218.5]);
        fstyle.scale = [-1.0, 1.0];
        flipped.blit(atlas, &page, &fstyle, [0.0, 0.0]);
        for row in 0..14 {
            for col in 0..11 {
                let px = flipped.pixel(300 - col, 218 + row);
                assert_eq!(
                    px,
                    [(100 + col) as u8, (71 + row) as u8, 200, 255],
                    "flipped mismatch at row={row} col={col}"
                );
            }
        }
    }

    #[test]
    fn tower_shader_fast_path_matches_shade_pixel_reference() {
        let mut src = Canvas::new(16, 12).unwrap();
        for y in 0..12i32 {
            for x in 0..16i32 {
                let alpha = if (x + y) % 5 == 0 {
                    0
                } else if (x + y) % 3 == 0 {
                    160
                } else {
                    255
                };
                src.plot(x, y, [(x * 15) as u8, (y * 20) as u8, 120, alpha]);
            }
        }
        let img = ImageView {
            width: 16,
            height: 12,
            rgba: src.pixels(),
        };
        let page = PageItem {
            source: [0.0, 0.0, 16.0, 12.0],
            target: [0.0, 0.0, 16.0, 12.0],
            texture: 0,
        };
        for face in [0, 1] {
            for blend_enabled in [false, true] {
                let shader = PreparedShader::Tower {
                    rotation: 0.25,
                    height: 0.15,
                    scale: 1.0,
                    texel_x: 16.0,
                    face,
                    blend_col: [0.2, 0.4, 0.8],
                };
                let mut fast = Canvas::new(24, 18).unwrap();
                let mut slow = Canvas::new(24, 18).unwrap();
                for y in 0..18i32 {
                    for x in 0..24i32 {
                        let bg = [30, 50, 70, 255];
                        fast.plot(x, y, bg);
                        slow.plot(x, y, bg);
                    }
                }
                fast.raster.blend = blend_enabled;
                slow.raster.blend = blend_enabled;
                let style = default_sprite_draw([2.0, 2.0]);
                fast.blit_shaded(img, &page, &style, [0.0, 0.0], &shader);
                for y in 2..14usize {
                    for x in 2..18usize {
                        let sx = (x - 2) as f64 + 0.5;
                        let sy = (y - 2) as f64 + 0.5;
                        let base = img.sample([sx, sy], page.source, false).unwrap();
                        if let Some(rgba) = shader.shade_pixel(ShadeInput {
                            base,
                            tint: [255, 255, 255, 255],
                            atlas_uv: [sx / 16.0, sy / 12.0],
                            frag_coord: [x as f64 + 0.5, y as f64 + 0.5],
                            world_pos: [x as f64 + 0.5, y as f64 + 0.5],
                            normal: [0.0, 0.0, 1.0],
                            base_img: Some(img),
                            linear: false,
                        }) {
                            let off = (y * 24 + x) * 4;
                            slow.raster.write(&mut slow.pixels[off..off + 4], rgba);
                        }
                    }
                }
                for y in 0..18i32 {
                    for x in 0..24i32 {
                        let a = fast.pixel(x, y);
                        let b = slow.pixel(x, y);
                        for c in 0..4 {
                            assert!(
                                (i32::from(a[c]) - i32::from(b[c])).abs() <= 1,
                                "Tower mismatch face={face} blend={blend_enabled} at ({x},{y}) ch={c}: fast={a:?} ref={b:?}"
                            );
                        }
                    }
                }
            }
        }

        // Also test large tinted 2x Tower draw (exercises paired-row + parallel_pool path!)
        let mut src_big = Canvas::new(128, 128).unwrap();
        for y in 0..128i32 {
            for x in 0..128i32 {
                let a = if (x + y * 3) % 4 == 0 { 0 } else if (x * 7 + y) % 9 == 0 { 140 } else { 255 };
                src_big.plot(x, y, [(x * 2) as u8, (y * 2) as u8, ((x ^ y) as u8), a]);
            }
        }
        let img_big = ImageView { width: 128, height: 128, rgba: src_big.pixels() };
        let page_big = PageItem { source: [0.0, 0.0, 128.0, 128.0], target: [0.0, 0.0, 128.0, 128.0], texture: 0 };
        let shader_big = PreparedShader::Tower {
            rotation: 0.42,
            height: -0.35,
            scale: 1.5,
            texel_x: 128.0,
            face: 0,
            blend_col: [0.15, 0.35, 0.55],
        };
        let mut fast_big = Canvas::new(160, 256).unwrap();
        let mut slow_big = Canvas::new(160, 256).unwrap();
        for y in 0..256i32 {
            for x in 0..160i32 {
                let bg = [18, 28, 42, 255];
                fast_big.plot(x, y, bg);
                slow_big.plot(x, y, bg);
            }
        }
        let mut style_big = default_sprite_draw([0.0, 0.0]);
        style_big.scale = [1.25, 2.0];
        style_big.blend = Color(0x00C09060); // R=0x60, G=0x90, B=0xC0 tinted!
        fast_big.blit_shaded(img_big, &page_big, &style_big, [0.0, 0.0], &shader_big);
        let tint_big = style_big.blend.rgba(1.0);
        for y in 0..256usize {
            let sy = (y as f64 + 0.5) / 2.0;
            for x in 0..160usize {
                let sx = (x as f64 + 0.5) / 1.25;
                let base = img_big.sample([sx, sy], page_big.source, false).unwrap();
                if let Some(rgba) = shader_big.shade_pixel(ShadeInput {
                    base,
                    tint: tint_big,
                    atlas_uv: [sx / 128.0, sy / 128.0],
                    frag_coord: [x as f64 + 0.5, y as f64 + 0.5],
                    world_pos: [x as f64 + 0.5, y as f64 + 0.5],
                    normal: [0.0, 0.0, 1.0],
                    base_img: Some(img_big),
                    linear: false,
                }) {
                    let off = (y * 160 + x) * 4;
                    slow_big.raster.write(&mut slow_big.pixels[off..off + 4], rgba);
                }
            }
        }
        for y in 0..256i32 {
            for x in 0..160i32 {
                let a = fast_big.pixel(x, y);
                let b = slow_big.pixel(x, y);
                for c in 0..4 {
                    assert!(
                        (i32::from(a[c]) - i32::from(b[c])).abs() <= 1,
                        "Tower big/parallel mismatch at ({x},{y}) ch={c}: fast={a:?} ref={b:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn castlereflect_and_solid_fog_fast_paths_match_reference() {
        use crate::shaders::ShaderImage;

        let mut tile = Canvas::new(20, 14).unwrap();
        let mut obj = Canvas::new(20, 14).unwrap();
        let mut mask = Canvas::new(20, 14).unwrap();
        for y in 0..14i32 {
            for x in 0..20i32 {
                let ta = if (x + y) % 3 == 0 { 0 } else { 200 };
                tile.plot(x, y, [40 + (x * 8) as u8, 60 + (y * 10) as u8, 120, ta]);
                let oa = if (x * 2 + y) % 5 == 0 { 220 } else { 0 };
                obj.plot(x, y, [210, 90, 50, oa]);
                let ma = if x < 4 { 255 } else if x < 10 { 128 } else { 0 };
                mask.plot(x, y, [0, 0, 0, ma]);
            }
        }
        let tile_img = ImageView { width: 20, height: 14, rgba: tile.pixels() };
        let page = PageItem { source: [0.0, 0.0, 20.0, 14.0], target: [0.0, 0.0, 20.0, 14.0], texture: 0 };
        let shader_lb = PreparedShader::CastleReflectLayerBlend {
            obj_tex: Some(ShaderImage::Borrowed(ImageView { width: 20, height: 14, rgba: obj.pixels() })),
            mask_tex: Some(ShaderImage::Borrowed(ImageView { width: 20, height: 14, rgba: mask.pixels() })),
            obj_uvs: [0.0, 0.0, 1.0, 1.0],
            tile_uvs: [0.0, 0.0, 1.0, 1.0],
            mask_uvs: [0.0, 0.0, 1.0, 1.0],
            bounds: [0.0, 0.0, 1.0, 1.0],
        };
        for mode in [0i32, 1, -1] {
            let mut fast = Canvas::new(24, 18).unwrap();
            let mut slow = Canvas::new(24, 18).unwrap();
            for y in 0..18i32 {
                for x in 0..24i32 {
                    let bg = [25, 35, 45, 200];
                    fast.plot(x, y, bg);
                    slow.plot(x, y, bg);
                }
            }
            if mode < 0 {
                fast.raster.blend = false;
                slow.raster.blend = false;
            } else {
                fast.raster.set_blend_mode(mode);
                slow.raster.set_blend_mode(mode);
            }
            let mut style = default_sprite_draw([2.0, 2.0]);
            style.alpha = 0.8;
            fast.blit_shaded(tile_img, &page, &style, [0.0, 0.0], &shader_lb);
            let tint = style.blend.rgba(style.alpha);
            for y in 2..16usize {
                for x in 2..22usize {
                    let sx = (x - 2) as f64 + 0.5;
                    let sy = (y - 2) as f64 + 0.5;
                    let base = tile_img.sample([sx, sy], page.source, false).unwrap();
                    if let Some(rgba) = shader_lb.shade_pixel(ShadeInput {
                        base,
                        tint,
                        atlas_uv: [sx / 20.0, sy / 14.0],
                        frag_coord: [x as f64 + 0.5, y as f64 + 0.5],
                        world_pos: [x as f64 + 0.5, y as f64 + 0.5],
                        normal: [0.0, 0.0, 1.0],
                        base_img: Some(tile_img),
                        linear: false,
                    }) {
                        let off = (y * 24 + x) * 4;
                        slow.raster.write(&mut slow.pixels[off..off + 4], rgba);
                    }
                }
            }
            for y in 0..18i32 {
                for x in 0..24i32 {
                    let a = fast.pixel(x, y);
                    let b = slow.pixel(x, y);
                    for c in 0..4 {
                        assert!(
                            (i32::from(a[c]) - i32::from(b[c])).abs() <= 2,
                            "CastleReflectLB mismatch mode={mode} at ({x},{y}) ch={c}: fast={a:?} ref={b:?}"
                        );
                    }
                }
            }
        }

        // Solid-fog fast path (1:1, flipped -1:1, upscaled 2x, blend on/off) vs reference RasterState::write
        for (scale, blend_enabled, alpha) in [
            ([1.0, 1.0], true, 1.0),
            ([-1.0, 1.0], true, 0.7),
            ([2.0, 2.0], true, 1.0),
            ([1.0, 1.0], false, 0.6),
        ] {
            let mut fast = Canvas::new(48, 36).unwrap();
            let mut slow = Canvas::new(48, 36).unwrap();
            for y in 0..36i32 {
                for x in 0..48i32 {
                    let bg = [60, 80, 100, 255];
                    fast.plot(x, y, bg);
                    slow.plot(x, y, bg);
                }
            }
            fast.raster.blend = blend_enabled;
            slow.raster.blend = blend_enabled;
            fast.raster.fog = Some(([10, 25, 40, 255], 255));
            slow.raster.fog = Some(([10, 25, 40, 255], 255));
            let pos = if scale[0] < 0.0 { [24.0, 2.0] } else { [2.0, 2.0] };
            let mut style = default_sprite_draw(pos);
            style.scale = scale;
            style.alpha = alpha;
            fast.blit(tile_img, &page, &style, [0.0, 0.0]);
            let tint = style.blend.rgba(alpha);
            for y in 0..36usize {
                for x in 0..48usize {
                    let lx = (x as f64 + 0.5 - pos[0]) / scale[0];
                    let ly = (y as f64 + 0.5 - pos[1]) / scale[1];
                    if (0.0..20.0).contains(&lx) && (0.0..14.0).contains(&ly) {
                        let s = tile_img.sample([lx, ly], page.source, false).unwrap();
                        let rgba = [
                            div255(u32::from(s[0]) * u32::from(tint[0])),
                            div255(u32::from(s[1]) * u32::from(tint[1])),
                            div255(u32::from(s[2]) * u32::from(tint[2])),
                            div255(u32::from(s[3]) * u32::from(tint[3])),
                        ];
                        let off = (y * 48 + x) * 4;
                        slow.raster.write(&mut slow.pixels[off..off + 4], rgba);
                    }
                }
            }
            for y in 0..36i32 {
                for x in 0..48i32 {
                    assert_eq!(
                        fast.pixel(x, y),
                        slow.pixel(x, y),
                        "solid_fog mismatch scale={scale:?} blend={blend_enabled} alpha={alpha} at ({x},{y})"
                    );
                }
            }
        }
    }

    #[test]
    fn palette_mapper_forcecolour_add_and_ripple_rect_match_reference() {
        let mut src = Canvas::new(16, 12).unwrap();
        let palette_in = [[20, 40, 60], [100, 150, 200], [220, 180, 90]];
        for y in 0..12i32 {
            for x in 0..16i32 {
                let c = palette_in[((x + y) as usize) % palette_in.len()];
                let a = if (x + y) % 5 == 0 {
                    0
                } else if (x * 3 + y) % 7 == 0 {
                    180
                } else {
                    255
                };
                src.plot(x, y, [c[0], c[1], c[2], a]);
            }
        }
        let img = ImageView {
            width: 16,
            height: 12,
            rgba: src.pixels(),
        };
        let page = PageItem {
            source: [0.0, 0.0, 16.0, 12.0],
            target: [0.0, 0.0, 16.0, 12.0],
            texture: 0,
        };
        let entries = vec![
            ([20, 40, 60], [180, 30, 90]),
            ([100, 150, 200], [40, 220, 120]),
        ];
        for (simple, scale, alpha) in [
            (false, [1.0, 1.0], 1.0),
            (false, [2.0, 2.0], 0.8),
            (true, [2.0, 2.0], 1.0),
            (true, [-1.0, 1.0], 0.7),
        ] {
            let shader = PreparedShader::PaletteMapper {
                entries: entries.clone(),
                blend: 0.65,
                simple,
            };
            let mut fast = Canvas::new(40, 30).unwrap();
            let mut slow = Canvas::new(40, 30).unwrap();
            for y in 0..30i32 {
                for x in 0..40i32 {
                    let bg = [15, 25, 35, 255];
                    fast.plot(x, y, bg);
                    slow.plot(x, y, bg);
                }
            }
            let pos = if scale[0] < 0.0 { [20.0, 2.0] } else { [2.0, 2.0] };
            let mut style = default_sprite_draw(pos);
            style.scale = scale;
            style.alpha = alpha;
            style.blend = Color(0x00E0C0A0);
            fast.blit_shaded(img, &page, &style, [0.0, 0.0], &shader);
            let tint = style.blend.rgba(alpha);
            for y in 0..30usize {
                for x in 0..40usize {
                    let lx = (x as f64 + 0.5 - pos[0]) / scale[0];
                    let ly = (y as f64 + 0.5 - pos[1]) / scale[1];
                    if (0.0..16.0).contains(&lx) && (0.0..12.0).contains(&ly) {
                        let base = img.sample([lx, ly], page.source, false).unwrap();
                        if let Some(rgba) = shader.shade_pixel(ShadeInput {
                            base,
                            tint,
                            atlas_uv: [lx * (1.0 / 16.0), ly * (1.0 / 12.0)],
                            frag_coord: [x as f64 + 0.5, y as f64 + 0.5],
                            world_pos: [x as f64 + 0.5, y as f64 + 0.5],
                            normal: [0.0, 0.0, 1.0],
                            base_img: Some(img),
                            linear: false,
                        }) {
                            let off = (y * 40 + x) * 4;
                            slow.raster.write(&mut slow.pixels[off..off + 4], rgba);
                        }
                    }
                }
            }
            for y in 0..30i32 {
                for x in 0..40i32 {
                    assert_eq!(
                        fast.pixel(x, y),
                        slow.pixel(x, y),
                        "PaletteMapper mismatch simple={simple} scale={scale:?} at ({x},{y})"
                    );
                }
            }
        }

        // ForceColour with bm_add
        let fc = PreparedShader::ForceColour { rgb: [240, 120, 60] };
        let mut fast_fc = Canvas::new(24, 18).unwrap();
        let mut slow_fc = Canvas::new(24, 18).unwrap();
        for y in 0..18i32 {
            for x in 0..24i32 {
                let bg = [40, 50, 60, 200];
                fast_fc.plot(x, y, bg);
                slow_fc.plot(x, y, bg);
            }
        }
        fast_fc.raster.set_blend_mode(1);
        slow_fc.raster.set_blend_mode(1);
        let mut fc_style = default_sprite_draw([2.0, 2.0]);
        fc_style.alpha = 0.75;
        fast_fc.blit_shaded(img, &page, &fc_style, [0.0, 0.0], &fc);
        let fc_tint = fc_style.blend.rgba(fc_style.alpha);
        for y in 2..14usize {
            for x in 2..18usize {
                let base = img
                    .sample([(x - 2) as f64 + 0.5, (y - 2) as f64 + 0.5], page.source, false)
                    .unwrap();
                if let Some(rgba) = fc.shade_pixel(ShadeInput {
                    base,
                    tint: fc_tint,
                    atlas_uv: [0.0, 0.0],
                    frag_coord: [x as f64 + 0.5, y as f64 + 0.5],
                    world_pos: [x as f64 + 0.5, y as f64 + 0.5],
                    normal: [0.0, 0.0, 1.0],
                    base_img: Some(img),
                    linear: false,
                }) {
                    let off = (y * 24 + x) * 4;
                    slow_fc.raster.write(&mut slow_fc.pixels[off..off + 4], rgba);
                }
            }
        }
        for y in 0..18i32 {
            for x in 0..24i32 {
                assert_eq!(
                    fast_fc.pixel(x, y),
                    slow_fc.pixel(x, y),
                    "ForceColour bm_add mismatch at ({x},{y})"
                );
            }
        }

        // rectangle_shaded with shd_ripple under normal blend and sepalpha [2, 1, 5, 6]
        let ripple = PreparedShader::Ripple {
            center: [16.0, 16.0],
            rad: [12.0, 24.0, 4.0, 1.0],
            banding: 0,
            fading: true,
        };
        for sep in [false, true] {
            let mut fast_r = Canvas::new(32, 32).unwrap();
            let mut slow_r = Canvas::new(32, 32).unwrap();
            if sep {
                fast_r.raster.factors = [2, 1, 5, 6];
                slow_r.raster.factors = [2, 1, 5, 6];
            }
            let col = Color(0x00FF40C0);
            fast_r.rectangle_shaded([2.0, 2.0], [30.0, 30.0], false, col, 1.0, &ripple);
            let tint = col.rgba(1.0);
            for y in 2..30usize {
                for x in 2..30usize {
                    if let Some(rgba) = ripple.shade_pixel(ShadeInput {
                        base: [255; 4],
                        tint,
                        atlas_uv: [0.0, 0.0],
                        frag_coord: [x as f64 + 0.5, y as f64 + 0.5],
                        world_pos: [x as f64 + 0.5, y as f64 + 0.5],
                        normal: [0.0, 0.0, 1.0],
                        base_img: None,
                        linear: false,
                    }) {
                        let off = (y * 32 + x) * 4;
                        slow_r.raster.write(&mut slow_r.pixels[off..off + 4], rgba);
                    }
                }
            }
            for y in 0..32i32 {
                for x in 0..32i32 {
                    let a = fast_r.pixel(x, y);
                    let b = slow_r.pixel(x, y);
                    if sep && a[3] == 0 && b[3] == 0 {
                        continue;
                    }
                    assert_eq!(a, b, "Ripple rect mismatch sep={sep} at ({x},{y})");
                }
            }
        }
    }

    #[test]
    fn ch3_mask_gradient_crt_and_rainbow_fast_paths_match_reference() {
        // 1. Canvas::rectangle alpha-only mask write & dest-alpha masked draw
        for mode in 0..3 {
            let mut fast = Canvas::new(24, 18).unwrap();
            let mut slow = Canvas::new(24, 18).unwrap();
            for y in 0..18i32 {
                for x in 0..24i32 {
                    let da = match (x + y) % 4 {
                        0 => 0,
                        1 => 128,
                        2 => 200,
                        _ => 255,
                    };
                    let bg = [(x * 9) as u8, (y * 11) as u8, 80, da];
                    fast.plot(x, y, bg);
                    slow.plot(x, y, bg);
                }
            }
            let (col, alpha) = match mode {
                0 => {
                    fast.raster.blend = false;
                    fast.raster.color_mask = [false, false, false, true];
                    slow.raster = fast.raster;
                    (Color(0x00123456), 0.5)
                }
                1 => {
                    fast.raster.blend = true;
                    fast.raster.factors = [7, 8, 7, 8];
                    fast.raster.alpha_test = true;
                    fast.raster.alpha_ref = 1;
                    slow.raster = fast.raster;
                    (Color(0x00E04090), 0.75)
                }
                _ => {
                    fast.raster.blend = true;
                    fast.raster.factors = [7, 8, 7, 8];
                    fast.raster.alpha_test = true;
                    fast.raster.alpha_ref = 200;
                    slow.raster = fast.raster;
                    (Color(0x00E04090), 0.5) // alpha=128 <= 200: rejected by alpha_test
                }
            };
            fast.rectangle([3.0, 2.0], [21.0, 15.0], false, col, alpha);
            let rgba = col.rgba(alpha);
            for y in 2..15i32 {
                for x in 3..21i32 {
                    slow.plot(x, y, rgba);
                }
            }
            assert_eq!(fast.pixels(), slow.pixels(), "rectangle mode={mode} mismatch");
        }

        // 2. Canvas::rectangle_color vertical & horizontal gradients vs polygon reference
        for (cols, dest_alpha) in [
            (
                [
                    [20, 40, 200, 255],
                    [20, 40, 200, 255],
                    [220, 100, 30, 255],
                    [220, 100, 30, 255],
                ],
                false,
            ),
            (
                [
                    [20, 40, 200, 180],
                    [220, 100, 30, 180],
                    [220, 100, 30, 180],
                    [20, 40, 200, 180],
                ],
                false,
            ),
            (
                [
                    [100, 240, 120, 255],
                    [100, 240, 120, 255],
                    [30, 80, 190, 255],
                    [30, 80, 190, 255],
                ],
                true,
            ),
        ] {
            let mut fast = Canvas::new(24, 18).unwrap();
            let mut slow = Canvas::new(24, 18).unwrap();
            for y in 0..18i32 {
                for x in 0..24i32 {
                    let bg = [40, 60, 80, if (x + y) % 3 == 0 { 0 } else if (x + y) % 3 == 1 { 128 } else { 255 }];
                    fast.plot(x, y, bg);
                    slow.plot(x, y, bg);
                }
            }
            if dest_alpha {
                fast.raster.factors = [7, 8, 7, 8];
                slow.raster.factors = [7, 8, 7, 8];
            }
            fast.rectangle_color([2.0, 3.0], [20.0, 15.0], cols, false);
            slow.polygon([[2.0, 3.0], [20.0, 3.0], [20.0, 15.0], [2.0, 15.0]], cols, false);
            for y in 0..18i32 {
                for x in 0..24i32 {
                    let a = fast.pixel(x, y);
                    let b = slow.pixel(x, y);
                    for c in 0..4 {
                        assert!(
                            a[c].abs_diff(b[c]) <= 1,
                            "rectangle_color mismatch dest_alpha={dest_alpha} at ({x},{y}): fast={a:?} slow={b:?}"
                        );
                    }
                }
            }
        }

        // 3. Canvas::blit alpha-mask write & dest-alpha blend (1:1 and scaled) vs reference
        let mut src = Canvas::new(16, 12).unwrap();
        for y in 0..12i32 {
            for x in 0..16i32 {
                let a = match (x + y) % 4 {
                    0 => 0,
                    1 => 1,
                    2 => 140,
                    _ => 255,
                };
                src.plot(x, y, [(x * 16) as u8, (y * 21) as u8, 170, a]);
            }
        }
        let img = ImageView {
            width: 16,
            height: 12,
            rgba: src.pixels(),
        };
        let page = PageItem {
            source: [0.0, 0.0, 16.0, 12.0],
            target: [0.0, 0.0, 16.0, 12.0],
            texture: 0,
        };
        for (alpha_mask, alpha_test, scale, tint_col, alpha) in [
            (true, false, [1.0, 1.0], Color(0x00FFFFFF), 1.0),
            (true, true, [2.0, 2.0], Color(0x00FFFFFF), 0.6),
            (false, true, [1.0, 1.0], Color(0x00FFFFFF), 1.0),
            (false, true, [-2.0, 1.0], Color(0x0080C0FF), 0.8),
            (false, false, [1.0, 1.0], Color(0x00FFFFFF), 1.0),
        ] {
            let mut fast = Canvas::new(40, 32).unwrap();
            let mut slow = Canvas::new(40, 32).unwrap();
            for y in 0..32i32 {
                for x in 0..40i32 {
                    let da = match (x * 3 + y) % 4 {
                        0 => 0,
                        1 => 90,
                        2 => 200,
                        _ => 255,
                    };
                    let bg = [50, 70, 90, da];
                    fast.plot(x, y, bg);
                    slow.plot(x, y, bg);
                }
            }
            if alpha_mask {
                fast.raster.blend = false;
                fast.raster.color_mask = [false, false, false, true];
            } else {
                fast.raster.blend = true;
                fast.raster.factors = [7, 8, 7, 8];
            }
            fast.raster.alpha_test = alpha_test;
            fast.raster.alpha_ref = 1;
            slow.raster = fast.raster;
            let mut style = default_sprite_draw([36.0, 4.0]);
            if scale[0] > 0.0 {
                style.position = [4.0, 4.0];
            }
            style.scale = scale;
            style.blend = tint_col;
            style.alpha = alpha;
            fast.blit(img, &page, &style, [0.0, 0.0]);
            // Reference via general path by forcing a tiny non-zero-like angle=360.0? No, use fog=Some(([0;4],0))!
            slow.raster.fog = Some(([0, 0, 0, 0], 0));
            slow.blit(img, &page, &style, [0.0, 0.0]);
            assert_eq!(
                fast.pixels(),
                slow.pixels(),
                "blit mask/dest_alpha mismatch am={alpha_mask} at={alpha_test} scale={scale:?}"
            );
        }

        // 4. PreparedShader::Crt1 fast path vs shade_pixel reference
        for (chroma, blend_enabled, tint_col, alpha) in [
            (0.0, true, Color(0x00FFFFFF), 1.0),
            (2.5, true, Color(0x00FFFFFF), 1.0),
            (1.5, false, Color(0x00E0C0A0), 0.75),
        ] {
            let shader = PreparedShader::Crt1 {
                texel: [1.0 / 16.0, 1.0 / 12.0],
                vig_scale: 0.25,
                vig_int: 15.0,
                chroma,
                filter_amt: 0.2,
                time: 1.35,
            };
            let mut fast = Canvas::new(24, 18).unwrap();
            let mut slow = Canvas::new(24, 18).unwrap();
            for y in 0..18i32 {
                for x in 0..24i32 {
                    fast.plot(x, y, [30, 40, 50, 255]);
                    slow.plot(x, y, [30, 40, 50, 255]);
                }
            }
            fast.raster.blend = blend_enabled;
            slow.raster.blend = blend_enabled;
            let mut style = default_sprite_draw([2.0, 2.0]);
            style.blend = tint_col;
            style.alpha = alpha;
            fast.blit_shaded(img, &page, &style, [0.0, 0.0], &shader);
            let tint = tint_col.rgba(alpha);
            for y in 2..14usize {
                for x in 2..18usize {
                    let sx = (x - 2) as f64 + 0.5;
                    let sy = (y - 2) as f64 + 0.5;
                    let base = img.sample([sx, sy], page.source, false).unwrap();
                    if let Some(rgba) = shader.shade_pixel(ShadeInput {
                        base,
                        tint,
                        atlas_uv: [sx / 16.0, sy / 12.0],
                        frag_coord: [x as f64 + 0.5, y as f64 + 0.5],
                        world_pos: [x as f64 + 0.5, y as f64 + 0.5],
                        normal: [0.0, 0.0, 1.0],
                        base_img: Some(img),
                        linear: false,
                    }) {
                        let off = (y * 24 + x) * 4;
                        slow.raster.write(&mut slow.pixels[off..off + 4], rgba);
                    }
                }
            }
            for y in 0..18i32 {
                for x in 0..24i32 {
                    let a = fast.pixel(x, y);
                    let b = slow.pixel(x, y);
                    for c in 0..4 {
                        assert!(
                            a[c].abs_diff(b[c]) <= 1,
                            "Crt1 mismatch chroma={chroma} blend={blend_enabled} at ({x},{y}): fast={a:?} slow={b:?}"
                        );
                    }
                }
            }
        }

        // 5. PreparedShader::Rainbow fast path vs shade_pixel reference
        let rainbow = PreparedShader::Rainbow {
            u0: 0.0,
            inv_du: 1.0,
            offset: 0.37,
        };
        for blend_enabled in [false, true] {
            let mut fast = Canvas::new(24, 18).unwrap();
            let mut slow = Canvas::new(24, 18).unwrap();
            for y in 0..18i32 {
                for x in 0..24i32 {
                    fast.plot(x, y, [25, 35, 45, 255]);
                    slow.plot(x, y, [25, 35, 45, 255]);
                }
            }
            fast.raster.blend = blend_enabled;
            slow.raster.blend = blend_enabled;
            let mut style = default_sprite_draw([2.0, 2.0]);
            style.blend = Color(0x00D0E0FF);
            style.alpha = 0.8;
            fast.blit_shaded(img, &page, &style, [0.0, 0.0], &rainbow);
            let tint = style.blend.rgba(style.alpha);
            for y in 2..14usize {
                for x in 2..18usize {
                    let sx = (x - 2) as f64 + 0.5;
                    let sy = (y - 2) as f64 + 0.5;
                    let base = img.sample([sx, sy], page.source, false).unwrap();
                    if let Some(rgba) = rainbow.shade_pixel(ShadeInput {
                        base,
                        tint,
                        atlas_uv: [sx / 16.0, sy / 12.0],
                        frag_coord: [x as f64 + 0.5, y as f64 + 0.5],
                        world_pos: [x as f64 + 0.5, y as f64 + 0.5],
                        normal: [0.0, 0.0, 1.0],
                        base_img: Some(img),
                        linear: false,
                    }) {
                        let off = (y * 24 + x) * 4;
                        slow.raster.write(&mut slow.pixels[off..off + 4], rgba);
                    }
                }
            }
            assert_eq!(
                fast.pixels(),
                slow.pixels(),
                "Rainbow mismatch blend={blend_enabled}"
            );
        }

        // 6. PreparedShader::BoxBlur (horizontal & vertical) fast path vs shade_pixel reference
        let box_cases = [
            // shd_blur_h: odd symmetric radius, fractional offset (obj_ch5_DW30_Draw_0 pattern)
            (
                PreparedShader::BoxBlur {
                    step: [1.0 / 16.0, 0.0],
                    start: -5,
                    end: 5,
                },
                [2.37, 1.63],
                [1.0, 1.0],
                true,
                false,
                Color(0x00FFFFFF),
                0.75,
            ),
            // shd_blur_h: radius 0 (1 tap), alpha 0.15
            (
                PreparedShader::BoxBlur {
                    step: [1.0 / 16.0, 0.0],
                    start: 0,
                    end: 0,
                },
                [0.25, 2.75],
                [1.0, 1.0],
                true,
                false,
                Color(0x00FFFFFF),
                0.15,
            ),
            // shd_blur_left: asymmetric [0..=4], tinted, scaled + flipped, blend disabled
            (
                PreparedShader::BoxBlur {
                    step: [1.0 / 16.0, 0.0],
                    start: 0,
                    end: 4,
                },
                [36.0, 2.0],
                [-2.0, 1.5],
                false,
                false,
                Color(0x0080C0FF),
                0.6,
            ),
            // shd_blur_h with additive blending
            (
                PreparedShader::BoxBlur {
                    step: [1.0 / 16.0, 0.0],
                    start: -3,
                    end: 3,
                },
                [2.0, 2.0],
                [1.0, 1.0],
                true,
                true,
                Color(0x00E0A060),
                0.5,
            ),
            // shd_blur_cardinal vertical (1:1)
            (
                PreparedShader::BoxBlur {
                    step: [0.0, 1.0 / 12.0],
                    start: -3,
                    end: 3,
                },
                [2.4, 2.6],
                [1.0, 1.0],
                true,
                false,
                Color(0x00FFFFFF),
                0.8,
            ),
            // shd_blur_cardinal vertical (scaled & flipped vertically)
            (
                PreparedShader::BoxBlur {
                    step: [0.0, 1.0 / 12.0],
                    start: -2,
                    end: 2,
                },
                [2.0, 26.0],
                [1.0, -2.0],
                true,
                false,
                Color(0x00FFD090),
                0.9,
            ),
        ];
        for (idx, (blur, pos, scale, blend_enabled, add, tint_col, alpha)) in
            box_cases.into_iter().enumerate()
        {
            let mut fast = Canvas::new(40, 32).unwrap();
            let mut slow = Canvas::new(40, 32).unwrap();
            for y in 0..32i32 {
                for x in 0..40i32 {
                    let bg = [((x * 7 + y * 3) & 255) as u8, 45, 75, 255];
                    fast.plot(x, y, bg);
                    slow.plot(x, y, bg);
                }
            }
            fast.raster.blend = blend_enabled;
            if add {
                fast.raster.factors = [5, 2, 5, 2];
            }
            slow.raster = fast.raster;
            let mut style = default_sprite_draw(pos);
            style.scale = scale;
            style.blend = tint_col;
            style.alpha = alpha;
            fast.blit_shaded(img, &page, &style, [0.0, 0.0], &blur);
            let tint = tint_col.rgba(alpha);
            for y in 0..32i32 {
                let ly = (f64::from(y) + 0.5 - pos[1]) / scale[1];
                if !(0.0..12.0).contains(&ly) {
                    continue;
                }
                for x in 0..40i32 {
                    let lx = (f64::from(x) + 0.5 - pos[0]) / scale[0];
                    if !(0.0..16.0).contains(&lx) {
                        continue;
                    }
                    if let Some(base) = img.sample([lx, ly], page.source, false) {
                        if let Some(rgba) = blur.shade_pixel(ShadeInput {
                            base,
                            tint,
                            atlas_uv: [lx * (1.0 / 16.0), ly * (1.0 / 12.0)],
                            frag_coord: [f64::from(x) + 0.5, f64::from(y) + 0.5],
                            world_pos: [f64::from(x) + 0.5, f64::from(y) + 0.5],
                            normal: [0.0, 0.0, 1.0],
                            base_img: Some(img),
                            linear: false,
                        }) {
                            let off = (y as usize * 40 + x as usize) * 4;
                            slow.raster.write(&mut slow.pixels[off..off + 4], rgba);
                        }
                    }
                }
            }
            for y in 0..32i32 {
                for x in 0..40i32 {
                    let a = fast.pixel(x, y);
                    let b = slow.pixel(x, y);
                    assert_eq!(
                        a, b,
                        "BoxBlur case #{idx} mismatch at ({x},{y})"
                    );
                }
            }
        }
    }

    #[test]
    fn knight_battle_fast_paths_parity() {
        let mut src_rgba = vec![0u8; 16 * 12 * 4];
        for y in 0..12usize {
            for x in 0..16usize {
                let off = (y * 16 + x) * 4;
                let inside = (3..=12).contains(&x) && (2..=9).contains(&y);
                src_rgba[off] = ((x * 17 + y * 9) & 0xff) as u8;
                src_rgba[off + 1] = ((x * 7 + y * 23) & 0xff) as u8;
                src_rgba[off + 2] = ((x * 13 + y * 11) & 0xff) as u8;
                src_rgba[off + 3] = if inside {
                    if (x + y) % 3 == 0 { 160 } else { 255 }
                } else {
                    0
                };
            }
        }
        let img = ImageView {
            width: 16,
            height: 12,
            rgba: &src_rgba,
        };
        let page = PageItem {
            source: [0.0, 0.0, 16.0, 12.0],
            target: [0.0, 0.0, 16.0, 12.0],
            texture: 0,
        };

        // 1. FountainEffect_fast parity (normal & alt, normal & add blend)
        for (idx, &(alt, blend_mode, tint_rgb, alpha)) in [
            (false, 0, Color(0x00ff_8844), 1.0),
            (true, 0, Color(0x00cc_66ff), 0.8),
            (true, 1, Color(0x00ff_ffff), 1.0),
        ]
        .iter()
        .enumerate()
        {
            let shader = PreparedShader::FountainEffect {
                time: 12.34,
                fall: 3.5,
                pos_offset: [0.25, 0.1],
                res: [2.0, 2.0],
                uvs: [0.0, 0.0, 1.0, 1.0],
                alt,
            };
            let style = SpriteDraw {
                id: 0,
                frame: 0.0,
                position: [4.0, 3.0],
                scale: [2.0, 2.0],
                angle: 0.0,
                blend: tint_rgb,
                alpha,
                gradient: None,
            };
            let mut fast = Canvas::new(40, 32).unwrap();
            let mut slow = Canvas::new(40, 32).unwrap();
            fast.clear(Color(0x0011_2233), 1.0);
            slow.clear(Color(0x0011_2233), 1.0);
            fast.raster.set_blend_mode(blend_mode);
            slow.raster.set_blend_mode(blend_mode);
            fast.blit_with_shader(img, &page, &style, [0.0, 0.0], Some(&shader));
            let tint = style.blend.rgba(style.alpha);
            for y in 0..32i32 {
                let ly = (f64::from(y) + 0.5 - style.position[1]) / style.scale[1];
                if !(0.0..12.0).contains(&ly) {
                    continue;
                }
                for x in 0..40i32 {
                    let lx = (f64::from(x) + 0.5 - style.position[0]) / style.scale[0];
                    if !(0.0..16.0).contains(&lx) {
                        continue;
                    }
                    if let Some(base) = img.sample([lx, ly], page.source, false) {
                        if let Some(rgba) = shader.shade_pixel(ShadeInput {
                            base,
                            tint,
                            atlas_uv: [lx / 16.0, ly / 12.0],
                            frag_coord: [f64::from(x) + 0.5, f64::from(y) + 0.5],
                            world_pos: [f64::from(x) + 0.5, f64::from(y) + 0.5],
                            normal: [0.0, 0.0, 1.0],
                            base_img: Some(img),
                            linear: false,
                        }) {
                            let off = (y as usize * 40 + x as usize) * 4;
                            slow.raster.write(&mut slow.pixels[off..off + 4], rgba);
                        }
                    }
                }
            }
            for y in 0..32i32 {
                for x in 0..40i32 {
                    let a = fast.pixel(x, y);
                    let b = slow.pixel(x, y);
                    for c in 0..4 {
                        assert!(
                            a[c].abs_diff(b[c]) <= 1,
                            "FountainEffect case #{idx} mismatch at ({x},{y}) ch {c}: {a:?} vs {b:?}"
                        );
                    }
                }
            }
        }

        // 2. Outline_fast parity
        let outline = PreparedShader::Outline {
            col: [255, 64, 96, 255],
            step: [1.0 / 16.0, 1.0 / 12.0],
        };
        let style_o = SpriteDraw {
            id: 0,
            frame: 0.0,
            position: [2.0, 2.0],
            scale: [2.0, 2.0],
            angle: 0.0,
            blend: Color(0x00ee_ddcc),
            alpha: 0.75,
            gradient: None,
        };
        let mut fast_o = Canvas::new(40, 32).unwrap();
        let mut slow_o = Canvas::new(40, 32).unwrap();
        fast_o.clear(Color(0x0008_1018), 1.0);
        slow_o.clear(Color(0x0008_1018), 1.0);
        fast_o.blit_with_shader(img, &page, &style_o, [0.0, 0.0], Some(&outline));
        let tint_o = style_o.blend.rgba(style_o.alpha);
        for y in 0..32i32 {
            let ly = (f64::from(y) + 0.5 - style_o.position[1]) / style_o.scale[1];
            if !(0.0..12.0).contains(&ly) {
                continue;
            }
            for x in 0..40i32 {
                let lx = (f64::from(x) + 0.5 - style_o.position[0]) / style_o.scale[0];
                if !(0.0..16.0).contains(&lx) {
                    continue;
                }
                if let Some(base) = img.sample([lx, ly], page.source, false) {
                    if let Some(rgba) = outline.shade_pixel(ShadeInput {
                        base,
                        tint: tint_o,
                        atlas_uv: [lx / 16.0, ly / 12.0],
                        frag_coord: [f64::from(x) + 0.5, f64::from(y) + 0.5],
                        world_pos: [f64::from(x) + 0.5, f64::from(y) + 0.5],
                        normal: [0.0, 0.0, 1.0],
                        base_img: Some(img),
                        linear: false,
                    }) {
                        let off = (y as usize * 40 + x as usize) * 4;
                        slow_o.raster.write(&mut slow_o.pixels[off..off + 4], rgba);
                    }
                }
            }
        }
        for y in 0..32i32 {
            for x in 0..40i32 {
                assert_eq!(
                    fast_o.pixel(x, y),
                    slow_o.pixel(x, y),
                    "Outline mismatch at ({x},{y})"
                );
            }
        }

        // 3. Rotated blit parity against general path (via alpha_test=false vs alpha_test=true, ref=0)
        let rot_style = SpriteDraw {
            id: 0,
            frame: 0.0,
            position: [20.0, 16.0],
            scale: [1.5, 1.5],
            angle: 37.0,
            blend: Color(0x00ff_cc88),
            alpha: 0.85,
            gradient: None,
        };
        let mut rot_fast = Canvas::new(40, 32).unwrap();
        let mut rot_ref = Canvas::new(40, 32).unwrap();
        rot_fast.clear(Color(0x0010_2030), 1.0);
        rot_ref.clear(Color(0x0010_2030), 1.0);
        rot_ref.raster.alpha_test = true;
        rot_ref.raster.alpha_ref = 0;
        rot_fast.blit(img, &page, &rot_style, [8.0, 6.0]);
        rot_ref.blit(img, &page, &rot_style, [8.0, 6.0]);
        for y in 0..32i32 {
            for x in 0..40i32 {
                assert_eq!(
                    rot_fast.pixel(x, y),
                    rot_ref.pixel(x, y),
                    "Rotated blit mismatch at ({x},{y})"
                );
            }
        }
    }

    #[test]
    fn circle_replace_blend_alpha_zero_punches_transparent_hole() {
        // Simulates DELTARUNE Ch4 obj_church_old_man_ripple_effect_Draw_0:
        // gpu_set_blendmode_ext(bm_one, bm_zero) draws concentric rings and then
        // punches out the center with draw_set_alpha(0); draw_circle(...).
        let mut canvas = Canvas::new(32, 32).unwrap();
        canvas.clear(Color(0), 0.0);
        canvas.raster.blend = true;
        canvas.raster.factors = [2, 1, 2, 1]; // bm_one, bm_zero
        canvas.raster.equations = [1, 1];

        canvas.circle([16.0, 16.0], 12.0, false, Color(0x00FF00), 1.0);
        canvas.circle([16.0, 16.0], 6.0, false, Color(0), 0.0);

        // Center must be punched out to fully transparent black.
        assert_eq!(&canvas.pixels[(16 * 32 + 16) * 4..][..4], &[0, 0, 0, 0]);
        // Outer ring must remain solid green.
        assert_eq!(&canvas.pixels[(7 * 32 + 16) * 4..][..4], &[0, 255, 0, 255]);
    }

    #[test]
    fn replace_blend_preserves_shadows_under_transparent_draws() {
        // Simulates DELTARUNE Ch2 obj_teacup_Draw_0:
        // gpu_set_blendmode_ext(bm_one, bm_zero) drawing overlapping bullet shadows.
        let mut pixels = vec![0u8; 8 * 8 * 4];
        // Solid 4x4 square in the middle, transparent 2px border around it.
        for y in 2..6 {
            for x in 2..6 {
                let i = (y * 8 + x) * 4;
                pixels[i..i + 4].copy_from_slice(&[255, 255, 255, 255]);
            }
        }
        let img = ImageView {
            width: 8,
            height: 8,
            rgba: &pixels,
        };
        let page = PageItem {
            source: [0.0, 0.0, 8.0, 8.0],
            target: [0.0, 0.0, 8.0, 8.0],
            texture: 0,
        };
        let mut canvas = Canvas::new(16, 16).unwrap();
        canvas.clear(Color(0), 0.0);
        canvas.raster.blend = true;
        canvas.raster.factors = [2, 1, 2, 1]; // bm_one, bm_zero
        canvas.raster.equations = [1, 1];

        // 1. Draw visible bullet shadow at alpha = 0.8 (covering 4..12, 4..12).
        let shadow1 = SpriteDraw {
            id: 0,
            frame: 0.0,
            position: [0.0, 0.0],
            scale: [2.0, 2.0],
            angle: 0.0,
            blend: Color(0),
            alpha: 0.8,
            gradient: None,
        };
        canvas.blit(img, &page, &shadow1, [0.0, 0.0]);
        assert_eq!(canvas.pixel(8, 8), [0, 0, 0, 204]);

        // 2. Draw off-screen higher bullet at alpha = 0.0 over the center.
        // Must NOT punch a transparent hole into shadow1.
        let shadow_zero = SpriteDraw {
            id: 0,
            frame: 0.0,
            position: [4.0, 4.0],
            scale: [1.0, 1.0],
            angle: 0.0,
            blend: Color(0),
            alpha: 0.0,
            gradient: None,
        };
        canvas.blit(img, &page, &shadow_zero, [0.0, 0.0]);
        assert_eq!(canvas.pixel(8, 8), [0, 0, 0, 204]);

        // 3. Draw another visible bullet whose transparent corner overlaps (5, 5).
        // Must NOT erase (5, 5) with transparent corner pixels.
        let shadow2 = SpriteDraw {
            id: 0,
            frame: 0.0,
            position: [4.0, 4.0],
            scale: [1.0, 1.0],
            angle: 0.0,
            blend: Color(0),
            alpha: 0.6,
            gradient: None,
        };
        canvas.blit(img, &page, &shadow2, [0.0, 0.0]);
        assert_eq!(canvas.pixel(5, 5), [0, 0, 0, 204]);
        assert_eq!(canvas.pixel(8, 8), [0, 0, 0, 153]);
    }

    #[test]
    fn circle_color_multiply_fast_matches_general() {
        for &(c0, c1, alpha, mask) in &[
            (Color(0x00FFFFFF), Color(0x00000000), 1.0_f64, [true; 4]),
            (Color(0x00FF8040), Color(0x00204080), 0.75_f64, [true; 4]),
            (Color(0x00C0C0C0), Color(0x00101010), 0.5_f64, [true, true, true, false]),
        ] {
            let mut fast = Canvas::new(40, 40).unwrap();
            let mut slow = Canvas::new(40, 40).unwrap();
            for y in 0..40 {
                for x in 0..40 {
                    let px = [
                        ((x * 7) % 256) as u8,
                        ((y * 9) % 256) as u8,
                        (((x + y) * 5) % 256) as u8,
                        200,
                    ];
                    fast.plot(x, y, px);
                    slow.plot(x, y, px);
                }
            }
            fast.raster.blend = true;
            fast.raster.factors = [1, 3, 1, 3];
            fast.raster.equations = [1, 1];
            fast.raster.color_mask = mask;

            slow.raster = fast.raster;
            // Force generic fallback via alpha_test (alpha_ref=0; all circle pixels have a > 0)
            slow.raster.alpha_test = true;
            slow.raster.alpha_ref = 0;

            let cols = [c0.rgba(alpha), c1.rgba(alpha)];
            fast.circle_color([20.0, 20.0], 14.0, false, cols);
            slow.circle_color([20.0, 20.0], 14.0, false, cols);
            assert_eq!(fast.pixels(), slow.pixels(), "circle_color multiply mismatch for mask={mask:?}");
        }
    }

    #[test]
    fn blit_sepalpha_cone_and_subtract_alphatest_match_general() {
        let mut rgba = vec![0u8; 8 * 8 * 4];
        for y in 0..8 {
            for x in 0..8 {
                let i = (y * 8 + x) * 4;
                rgba[i] = ((x * 35) % 256) as u8;
                rgba[i + 1] = ((y * 35) % 256) as u8;
                rgba[i + 2] = 180;
                rgba[i + 3] = if (x + y) % 3 == 0 { 0 } else if (x + y) % 3 == 1 { 120 } else { 255 };
            }
        }
        let img = ImageView {
            width: 8,
            height: 8,
            rgba: &rgba,
        };
        let page = PageItem {
            source: [0.0, 0.0, 8.0, 8.0],
            target: [0.0, 0.0, 8.0, 8.0],
            texture: 0,
        };
        let cases: &[([u8; 4], [bool; 4], bool, u8, [f64; 2], Color, f64)] = &[
            ([5, 2, 7, 1], [true; 4], true, 0, [1.0, 1.0], Color(0x00FFFFFF), 1.0),
            ([5, 6, 7, 1], [true; 4], true, 0, [2.0, 2.0], Color(0x00A0C0FF), 0.8),
            ([1, 4, 1, 4], [true; 4], true, 0, [1.0, 1.0], Color(0x00FFFFFF), 1.0),
            ([1, 4, 1, 4], [true; 4], true, 100, [2.0, 2.0], Color(0x00FFE080), 0.9),
            ([1, 4, 1, 4], [false, false, false, true], true, 50, [1.0, 1.0], Color(0x00FFFFFF), 0.75),
        ];
        for &(factors, mask, alpha_test, alpha_ref, scale, blend, alpha) in cases {
            let mut fast = Canvas::new(24, 24).unwrap();
            let mut slow = Canvas::new(24, 24).unwrap();
            for y in 0..24 {
                for x in 0..24 {
                    let px = [
                        ((x * 11) % 256) as u8,
                        ((y * 13) % 256) as u8,
                        190,
                        180,
                    ];
                    fast.plot(x, y, px);
                    slow.plot(x, y, px);
                }
            }
            fast.raster.blend = true;
            fast.raster.factors = factors;
            fast.raster.equations = [1, 1];
            fast.raster.color_mask = mask;
            fast.raster.alpha_test = alpha_test;
            fast.raster.alpha_ref = alpha_ref;

            slow.raster = fast.raster;
            let draw_fast = SpriteDraw {
                id: 0,
                frame: 0.0,
                position: [4.0, 4.0],
                scale,
                angle: 0.0,
                blend,
                alpha,
                gradient: None,
            };
            let draw_slow = SpriteDraw {
                gradient: Some(Gradient { colors: [blend; 4], rect: [0.0, 0.0, 8.0, 8.0] }),
                ..draw_fast
            };
            fast.blit(img, &page, &draw_fast, [0.0, 0.0]);
            slow.blit(img, &page, &draw_slow, [0.0, 0.0]);
            assert_eq!(
                fast.pixels(),
                slow.pixels(),
                "blit fast vs general mismatch for factors={factors:?} mask={mask:?} at={alpha_test} ref={alpha_ref}"
            );
        }
    }

    #[test]
    fn ch3_subtract_circle_rect_and_grad_triangle_match_general() {
        // 1. circle_color with bm_subtract (uniform & radial gradient)
        for colors in [
            [[255, 255, 255, 255], [255, 255, 255, 255]],
            [[200, 120, 60, 180], [20, 40, 220, 40]],
        ] {
            let mut fast = Canvas::new(32, 32).unwrap();
            let mut slow = Canvas::new(32, 32).unwrap();
            for (i, px) in fast.pixels.chunks_exact_mut(4).enumerate() {
                px.copy_from_slice(&[((i * 19) % 256) as u8, ((i * 41) % 256) as u8, ((i * 73) % 256) as u8, 220]);
            }
            slow.pixels.copy_from_slice(&fast.pixels);
            fast.raster.blend = true;
            fast.raster.factors = [1, 4, 1, 4];
            fast.raster.equations = [1, 1];
            slow.raster = fast.raster;
            slow.raster.alpha_test = true;
            slow.raster.alpha_ref = 0; // force general path when colors[0][3] > 0
            fast.circle_color([16.0, 16.0], 11.0, false, colors);
            slow.circle_color([16.0, 16.0], 11.0, false, colors);
            for (i, (&a, &b)) in fast.pixels().iter().zip(slow.pixels().iter()).enumerate() {
                assert!((i16::from(a) - i16::from(b)).abs() <= 1, "circle bm_subtract mismatch at {i}: fast={a} slow={b}");
            }
        }

        // 2. rectangle_color with bm_subtract (horizontal & vertical gradient)
        for cols in [
            [[255, 255, 255, 255], [0, 0, 0, 255], [0, 0, 0, 255], [255, 255, 255, 255]],
            [[200, 100, 50, 255], [200, 100, 50, 255], [20, 40, 180, 100], [20, 40, 180, 100]],
        ] {
            let mut fast = Canvas::new(32, 32).unwrap();
            let mut slow = Canvas::new(32, 32).unwrap();
            for (i, px) in fast.pixels.chunks_exact_mut(4).enumerate() {
                px.copy_from_slice(&[((i * 13) % 256) as u8, ((i * 29) % 256) as u8, ((i * 59) % 256) as u8, 255]);
            }
            slow.pixels.copy_from_slice(&fast.pixels);
            fast.raster.blend = true;
            fast.raster.factors = [1, 4, 1, 4];
            fast.raster.equations = [1, 1];
            slow.raster = fast.raster;
            fast.rectangle_color([2.0, 3.0], [28.0, 27.0], cols, false);
            slow.polygon([[2.0, 3.0], [28.0, 3.0], [28.0, 27.0], [2.0, 27.0]], cols, false);
            for (i, (&a, &b)) in fast.pixels().iter().zip(slow.pixels().iter()).enumerate() {
                assert!((i16::from(a) - i16::from(b)).abs() <= 1, "rect bm_subtract mismatch at {i}: fast={a} slow={b}");
            }
        }

        // 3. gradient triangle fast scanline path vs general raster.write
        let tri_verts = [[3.0, 4.0], [29.0, 8.0], [12.0, 28.0]];
        let tri_cols = [[255, 40, 80, 220], [40, 220, 100, 140], [30, 80, 255, 60]];
        for (blend, factors) in [(false, [5, 6, 5, 6]), (true, [5, 6, 5, 6]), (true, [5, 2, 5, 2])] {
            let mut fast = Canvas::new(32, 32).unwrap();
            let mut slow = Canvas::new(32, 32).unwrap();
            for (i, px) in fast.pixels.chunks_exact_mut(4).enumerate() {
                px.copy_from_slice(&[((i * 11) % 256) as u8, ((i * 23) % 256) as u8, ((i * 37) % 256) as u8, 200]);
            }
            slow.pixels.copy_from_slice(&fast.pixels);
            fast.raster.blend = blend;
            fast.raster.factors = factors;
            fast.raster.equations = [1, 1];
            slow.raster = fast.raster;
            slow.raster.alpha_test = true;
            slow.raster.alpha_ref = 0; // force general triangle path
            fast.polygon(tri_verts, tri_cols, false);
            slow.polygon(tri_verts, tri_cols, false);
            for (i, (&a, &b)) in fast.pixels().iter().zip(slow.pixels().iter()).enumerate() {
                assert!((i16::from(a) - i16::from(b)).abs() <= 1, "grad triangle mismatch (blend={blend}, factors={factors:?}) at {i}: fast={a} slow={b}");
            }
        }
    }

    #[test]
    fn ch3_sepalpha_over_rotated_dest_alpha_and_lum_to_trans_match_general() {
        let mut src_px = vec![0u8; 8 * 8 * 4];
        for y in 0..8 {
            for x in 0..8 {
                let off = (y * 8 + x) * 4;
                src_px[off] = (x * 36) as u8;
                src_px[off + 1] = (y * 36) as u8;
                src_px[off + 2] = ((x + y) * 18) as u8;
                src_px[off + 3] = if (x + y) % 5 == 0 { 0 } else { (60 + x * 25).min(255) as u8 };
            }
        }
        let img = ImageView { width: 8, height: 8, rgba: &src_px };
        let page = PageItem {
            source: [0.0, 0.0, 8.0, 8.0],
            target: [0.0, 0.0, 8.0, 8.0],
            texture: 0,
        };
        let blend = Color(0xFFB4DC);

        // 1. sepalpha_over [5, 6, 2, 6] (chromakey_on)
        {
            let mut fast = Canvas::new(24, 24).unwrap();
            let mut slow = Canvas::new(24, 24).unwrap();
            for (i, px) in fast.pixels.chunks_exact_mut(4).enumerate() {
                px.copy_from_slice(&[((i * 17) % 256) as u8, ((i * 31) % 256) as u8, ((i * 53) % 256) as u8, ((i * 29) % 256) as u8]);
            }
            slow.pixels.copy_from_slice(&fast.pixels);
            fast.raster.blend = true;
            fast.raster.factors = [5, 6, 2, 6];
            fast.raster.equations = [1, 1];
            slow.raster = fast.raster;
            let draw_fast = SpriteDraw { id: 0, frame: 0.0, position: [4.0, 4.0], scale: [2.0, 2.0], angle: 0.0, blend, alpha: 0.85, gradient: None };
            let draw_slow = SpriteDraw { gradient: Some(Gradient { colors: [blend; 4], rect: [0.0, 0.0, 8.0, 8.0] }), ..draw_fast };
            fast.blit(img, &page, &draw_fast, [0.0, 0.0]);
            slow.blit(img, &page, &draw_slow, [0.0, 0.0]);
            assert_eq!(fast.pixels(), slow.pixels(), "sepalpha_over [5,6,2,6] mismatch");
        }

        // 2. rotated dest_alpha_blend + alpha_test (obj_dw_green_room_bg_fx)
        {
            let mut fast = Canvas::new(24, 24).unwrap();
            let mut slow = Canvas::new(24, 24).unwrap();
            for (i, px) in fast.pixels.chunks_exact_mut(4).enumerate() {
                px.copy_from_slice(&[((i * 19) % 256) as u8, ((i * 37) % 256) as u8, ((i * 61) % 256) as u8, if i % 3 == 0 { 0 } else if i % 3 == 1 { 128 } else { 255 }]);
            }
            slow.pixels.copy_from_slice(&fast.pixels);
            fast.raster.blend = true;
            fast.raster.factors = [7, 8, 7, 8];
            fast.raster.equations = [1, 1];
            fast.raster.alpha_test = true;
            fast.raster.alpha_ref = 10;
            slow.raster = fast.raster;
            let draw_fast = SpriteDraw { id: 0, frame: 0.0, position: [12.0, 12.0], scale: [2.0, 2.0], angle: 27.0, blend, alpha: 0.9, gradient: None };
            let draw_slow = SpriteDraw { gradient: Some(Gradient { colors: [blend; 4], rect: [0.0, 0.0, 8.0, 8.0] }), ..draw_fast };
            fast.blit(img, &page, &draw_fast, [4.0, 4.0]);
            slow.blit(img, &page, &draw_slow, [4.0, 4.0]);
            assert_eq!(fast.pixels(), slow.pixels(), "rotated dest_alpha + alpha_test mismatch");
        }

        // 3. PreparedShader::LuminosityToTransparency fast path vs general shader path
        {
            let mut fast = Canvas::new(24, 24).unwrap();
            let mut slow = Canvas::new(24, 24).unwrap();
            for (i, px) in fast.pixels.chunks_exact_mut(4).enumerate() {
                px.copy_from_slice(&[((i * 23) % 256) as u8, ((i * 43) % 256) as u8, ((i * 67) % 256) as u8, 255]);
            }
            slow.pixels.copy_from_slice(&fast.pixels);
            fast.raster.blend = true;
            fast.raster.factors = [5, 6, 5, 6];
            fast.raster.equations = [1, 1];
            slow.raster = fast.raster;
            let draw_fast = SpriteDraw { id: 0, frame: 0.0, position: [4.0, 4.0], scale: [2.0, 2.0], angle: 0.0, blend: Color::WHITE, alpha: 0.75, gradient: None };
            let draw_slow = SpriteDraw { gradient: Some(Gradient { colors: [Color::WHITE; 4], rect: [0.0, 0.0, 8.0, 8.0] }), ..draw_fast };
            let shader = PreparedShader::LuminosityToTransparency;
            fast.blit_shaded(img, &page, &draw_fast, [0.0, 0.0], &shader);
            slow.blit_shaded(img, &page, &draw_slow, [0.0, 0.0], &shader);
            for (i, (&a, &b)) in fast.pixels().iter().zip(slow.pixels().iter()).enumerate() {
                assert!((i16::from(a) - i16::from(b)).abs() <= 1, "LuminosityToTransparency mismatch at {i}: fast={a} slow={b}");
            }
        }

        // 4. PreparedShader::FakeDepth fast path vs general shader path (Ch4 Titan climb)
        {
            let mut fast = Canvas::new(24, 24).unwrap();
            let mut slow = Canvas::new(24, 24).unwrap();
            for (i, px) in fast.pixels.chunks_exact_mut(4).enumerate() {
                px.copy_from_slice(&[((i * 11) % 256) as u8, ((i * 29) % 256) as u8, ((i * 47) % 256) as u8, 255]);
            }
            slow.pixels.copy_from_slice(&fast.pixels);
            fast.raster.blend = true;
            fast.raster.factors = [5, 6, 5, 6];
            fast.raster.equations = [1, 1];
            slow.raster = fast.raster;
            let draw_fast = SpriteDraw { id: 0, frame: 0.0, position: [4.0, 4.0], scale: [2.0, 2.0], angle: 0.0, blend, alpha: 0.85, gradient: None };
            let draw_slow = SpriteDraw { gradient: Some(Gradient { colors: [blend; 4], rect: [0.0, 0.0, 8.0, 8.0] }), ..draw_fast };
            let shader = PreparedShader::FakeDepth { extents: [0.45, 0.45], center_x: 0.5 };
            fast.blit_shaded(img, &page, &draw_fast, [0.0, 0.0], &shader);
            slow.blit_shaded(img, &page, &draw_slow, [0.0, 0.0], &shader);
            for (i, (&a, &b)) in fast.pixels().iter().zip(slow.pixels().iter()).enumerate() {
                assert!((i16::from(a) - i16::from(b)).abs() <= 1, "FakeDepth fast mismatch at {i}: fast={a} slow={b}");
            }
        }

        // 5. PreparedShader::Prophecy fast path vs general shader path (Ch4 3rd Sanctuary)
        {
            let mut fast = Canvas::new(24, 24).unwrap();
            let mut slow = Canvas::new(24, 24).unwrap();
            for (i, px) in fast.pixels.chunks_exact_mut(4).enumerate() {
                px.copy_from_slice(&[((i * 13) % 256) as u8, ((i * 31) % 256) as u8, ((i * 53) % 256) as u8, 255]);
            }
            slow.pixels.copy_from_slice(&fast.pixels);
            fast.raster.blend = true;
            fast.raster.factors = [5, 6, 5, 6];
            fast.raster.equations = [1, 1];
            slow.raster = fast.raster;
            let draw_fast = SpriteDraw { id: 0, frame: 0.0, position: [4.0, 4.0], scale: [2.0, 2.0], angle: 0.0, blend: Color::WHITE, alpha: 0.8, gradient: None };
            let draw_slow = SpriteDraw { gradient: Some(Gradient { colors: [Color::WHITE; 4], rect: [0.0, 0.0, 8.0, 8.0] }), ..draw_fast };
            let mut s1_px = vec![0u8; 8 * 8 * 4];
            let mut s2_px = vec![0u8; 8 * 8 * 4];
            for (i, px) in s1_px.chunks_exact_mut(4).enumerate() {
                px.copy_from_slice(&[((i * 17) % 256) as u8, ((i * 41) % 256) as u8, ((i * 73) % 256) as u8, 255]);
            }
            for (i, px) in s2_px.chunks_exact_mut(4).enumerate() {
                px.copy_from_slice(&[((i * 29) % 256) as u8, ((i * 59) % 256) as u8, ((i * 89) % 256) as u8, 255]);
            }
            let shader = PreparedShader::Prophecy {
                s1: Some(crate::shaders::ShaderImage::Owned { width: 8, height: 8, rgba: s1_px }),
                s2: Some(crate::shaders::ShaderImage::Owned { width: 8, height: 8, rgba: s2_px }),
                time: 12.5,
                opacity: 0.75,
                col: [0.3, 0.7, 1.0],
            };
            fast.blit_shaded(img, &page, &draw_fast, [0.0, 0.0], &shader);
            slow.blit_shaded(img, &page, &draw_slow, [0.0, 0.0], &shader);
            for (i, (&a, &b)) in fast.pixels().iter().zip(slow.pixels().iter()).enumerate() {
                assert!((i16::from(a) - i16::from(b)).abs() <= 1, "Prophecy fast mismatch at {i}: fast={a} slow={b}");
            }
        }

        // 6. alpha_blend_mask_fast (color_mask=[false,false,false,true] with normal & add blend)
        for &factors in &[[5, 6, 5, 6], [5, 2, 5, 2]] {
            let mut fast = Canvas::new(24, 24).unwrap();
            let mut slow = Canvas::new(24, 24).unwrap();
            for (i, px) in fast.pixels.chunks_exact_mut(4).enumerate() {
                px.copy_from_slice(&[100, 150, 200, ((i * 37) % 256) as u8]);
            }
            slow.pixels.copy_from_slice(&fast.pixels);
            fast.raster.blend = true;
            fast.raster.factors = factors;
            fast.raster.equations = [1, 1];
            fast.raster.color_mask = [false, false, false, true];
            slow.raster = fast.raster;
            let draw_fast = SpriteDraw { id: 0, frame: 0.0, position: [4.0, 4.0], scale: [2.0, 2.0], angle: 0.0, blend, alpha: 0.65, gradient: None };
            let draw_slow = SpriteDraw { gradient: Some(Gradient { colors: [blend; 4], rect: [0.0, 0.0, 8.0, 8.0] }), ..draw_fast };
            fast.blit(img, &page, &draw_fast, [0.0, 0.0]);
            slow.blit(img, &page, &draw_slow, [0.0, 0.0]);
            assert_eq!(fast.pixels(), slow.pixels(), "alpha_blend_mask mismatch for factors={factors:?}");
        }
    }

    #[test]
    fn pal_swapper_dest_alpha_with_zero_tint_alpha_and_alpha_test() {
        // Reproduces DELTARUNE Ch3 Board 4 (obj_ch3_GSC07_bg):
        // gpu_set_blendmode_ext(bm_dest_alpha=7, bm_inv_dest_alpha=8),
        // gpu_set_alphatestenable(true), pal_swap_set(...), draw_sprite_ext(..., alpha=0).
        // shd_pal_swapper calls DoAlphaTest(col) on texture alpha BEFORE multiplying by v_vColour.
        let mut dst = Canvas::new(4, 1).unwrap();
        dst.raster.blend = false;
        // Pixel 0: dest.a = 255 (stage floor mask), pixel 1: dest.a = 0 (TV cutout),
        // pixel 2: dest.a = 255 (source transparent), pixel 3: dest.a = 255 (unmapped source).
        dst.plot(0, 0, [5, 5, 5, 255]);
        dst.plot(1, 0, [200, 100, 20, 0]);
        dst.plot(2, 0, [30, 40, 50, 255]);
        dst.plot(3, 0, [5, 5, 5, 255]);

        let mut src = Canvas::new(4, 1).unwrap();
        src.raster.blend = false;
        src.plot(0, 0, [10, 20, 30, 255]); // mapped by palette -> [180, 40, 60, 255]
        src.plot(1, 0, [10, 20, 30, 255]); // masked out by dest.a == 0
        src.plot(2, 0, [10, 20, 30, 0]);   // discarded by DoAlphaTest(col)
        src.plot(3, 0, [70, 80, 90, 255]); // unmapped -> stays [70, 80, 90, 255]

        dst.raster.blend = true;
        dst.raster.factors = [7, 8, 7, 8]; // bm_dest_alpha, bm_inv_dest_alpha
        dst.raster.equations = [1, 1];
        dst.raster.alpha_test = true;
        dst.raster.alpha_ref = 0;

        let shader = PreparedShader::PalSwapper {
            entries: vec![([10, 20, 30, 255], [180, 40, 60, 255])],
        };
        let page = PageItem {
            source: [0.0, 0.0, 4.0, 1.0],
            target: [0.0, 0.0, 4.0, 1.0],
            texture: 0,
        };
        let style = SpriteDraw {
            id: 0,
            frame: 0.0,
            position: [0.0, 0.0],
            scale: [1.0, 1.0],
            angle: 0.0,
            blend: Color(0x00FF_FFFF),
            alpha: 0.0,
            gradient: None,
        };
        let view = ImageView {
            width: src.width as usize,
            height: src.height as usize,
            rgba: src.pixels(),
        };
        dst.blit_shaded(view, &page, &style, [0.0, 0.0], &shader);

        // Pixel 0: palette-swapped RGB written (dest.a was 255), out.a = 0*1 + 1*0 = 0
        assert_eq!(dst.pixel(0, 0), [180, 40, 60, 0]);
        // Pixel 1: TV cutout (dest.a == 0) preserves lava background
        assert_eq!(dst.pixel(1, 0), [200, 100, 20, 0]);
        // Pixel 2: transparent source pixel discarded by DoAlphaTest(col)
        assert_eq!(dst.pixel(2, 0), [30, 40, 50, 255]);
        // Pixel 3: unmapped opaque source pixel written
        assert_eq!(dst.pixel(3, 0), [70, 80, 90, 0]);
    }

    #[test]
    fn roar_parallel_blit_and_circle_match_reference() {
        // Exercises parallel_for paths (area_px >= 65_536, ys_len >= 48) used by
        // DELTARUNE Ch3 Roaring Knight afterimage_screen, ball_surface add_blend,
        // and multiply-gradient circles.
        let (w, h) = (320u32, 240u32);
        let mut src_canvas = Canvas::new(w, h).unwrap();
        for (i, px) in src_canvas.pixels.chunks_exact_mut(4).enumerate() {
            let r = if i % 5 == 0 { 0 } else { ((i * 19) % 256) as u8 };
            let g = if i % 5 == 0 { 0 } else { ((i * 37) % 256) as u8 };
            let b = if i % 5 == 0 { 0 } else { ((i * 53) % 256) as u8 };
            let a = match i % 7 {
                0 => 0,
                1 => 128,
                _ => 255,
            };
            px.copy_from_slice(&[r, g, b, a]);
        }
        let img = ImageView { width: w as usize, height: h as usize, rgba: &src_canvas.pixels };
        let page = PageItem {
            source: [0.0, 0.0, w as f64, h as f64],
            target: [0.0, 0.0, w as f64, h as f64],
            texture: 0,
        };

        let make_bg = || {
            let mut c = Canvas::new(w, h).unwrap();
            for (i, px) in c.pixels.chunks_exact_mut(4).enumerate() {
                px.copy_from_slice(&[
                    ((i * 13) % 256) as u8,
                    ((i * 29) % 256) as u8,
                    ((i * 43) % 256) as u8,
                    255,
                ]);
            }
            c
        };

        // 1. Near-1x upscaled rgb_white alpha-blended blit (obj_afterimage_screen)
        {
            let mut fast = make_bg();
            let mut slow = make_bg();
            let draw_fast = SpriteDraw {
                id: 0,
                frame: 0.0,
                position: [-8.0, -6.0],
                scale: [1.28, 1.28], // 65536 / 1.28 = 51200 exact in 16.16 fixed-point
                angle: 0.0,
                blend: Color::WHITE,
                alpha: 0.45,
                gradient: None,
            };
            let draw_slow = SpriteDraw {
                gradient: Some(Gradient {
                    colors: [Color::WHITE; 4],
                    rect: [0.0, 0.0, w as f64, h as f64],
                }),
                ..draw_fast
            };
            fast.blit(img, &page, &draw_fast, [0.0, 0.0]);
            slow.blit(img, &page, &draw_slow, [0.0, 0.0]);
            for y in 0..h as usize {
                for x in 0..w as usize {
                    let i = (y * w as usize + x) * 4;
                    let fp = &fast.pixels()[i..i + 4];
                    let sp = &slow.pixels()[i..i + 4];
                    assert_eq!(fp, sp, "near-1x upscaled parallel blit mismatch at ({x}, {y})");
                }
            }
        }

        // 2. 1:1 add_blend (opaque white + tinted with black pixels, obj_knight_roaring2)
        for &(blend, alpha) in &[
            (Color::WHITE, 1.0),
            (Color(0x40_80_FF), 0.65),
        ] {
            let mut fast = make_bg();
            let mut slow = make_bg();
            fast.raster.factors = [5, 2, 5, 2];
            slow.raster.factors = [5, 2, 5, 2];
            let draw_fast = SpriteDraw {
                id: 0,
                frame: 0.0,
                position: [0.0, 0.0],
                scale: [1.0, 1.0],
                angle: 0.0,
                blend,
                alpha,
                gradient: None,
            };
            let draw_slow = SpriteDraw {
                gradient: Some(Gradient {
                    colors: [blend; 4],
                    rect: [0.0, 0.0, w as f64, h as f64],
                }),
                ..draw_fast
            };
            fast.blit(img, &page, &draw_fast, [0.0, 0.0]);
            slow.blit(img, &page, &draw_slow, [0.0, 0.0]);
            for y in 0..h as usize {
                for x in 0..w as usize {
                    let i = (y * w as usize + x) * 4;
                    let fp = &fast.pixels()[i..i + 4];
                    let sp = &slow.pixels()[i..i + 4];
                    assert_eq!(fp, sp, "1:1 add_blend parallel blit mismatch for alpha={alpha} at ({x}, {y})");
                }
            }
        }

        // 3. Parallelized multiply-gradient circle_color (obj_knight_roaring2 ball_surface)
        {
            let mut fast = make_bg();
            let mut slow = make_bg();
            fast.raster.factors = [1, 3, 1, 3];
            slow.raster.factors = [1, 3, 1, 3];
            // Trigger fallback scalar path on `slow` via alpha_test=true (ref=0, all a=255 pass)
            slow.raster.alpha_test = true;
            slow.raster.alpha_ref = 0;
            let c0 = Color::WHITE.rgba(1.0);
            let c1 = Color(5855577).rgba(1.0);
            fast.circle_color([160.0, 120.0], 400.0, false, [c0, c1]);
            slow.circle_color([160.0, 120.0], 400.0, false, [c0, c1]);
            for (i, (&a, &b)) in fast.pixels().iter().zip(slow.pixels().iter()).enumerate() {
                assert!(
                    (i16::from(a) - i16::from(b)).abs() <= 1,
                    "parallel circle_color mismatch at {i}: fast={a} slow={b}"
                );
            }
        }
    }
}
