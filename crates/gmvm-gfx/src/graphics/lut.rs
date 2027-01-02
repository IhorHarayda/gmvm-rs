use crate::shaders::LUT512_TABLES;
use std::cell::RefCell;

const LUT512_CACHE_LEN: usize = 8192;

pub(super) struct Lut512Cache {
    sig: (usize, usize, u32, u64),
    pub(super) keys: Box<[u32; LUT512_CACHE_LEN]>,
    pub(super) vals: Box<[u32; LUT512_CACHE_LEN]>,
}

impl Lut512Cache {
    pub(super) fn new() -> Self {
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
    pub(super) fn prepare(&mut self, lut_rgba: &[u8], s256: u32) {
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

thread_local! {
    pub(super) static LUT512_CACHE: RefCell<Lut512Cache> = RefCell::new(Lut512Cache::new());
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) mod parallel_pool {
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

    pub fn parallel_for<F>(total: usize, min_chunk: usize, f: &F)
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

#[cfg(target_arch = "wasm32")]
pub(super) mod parallel_pool {
    #[inline]
    pub fn parallel_for<F>(total: usize, _min_chunk: usize, f: &F)
    where
        F: Fn(usize, usize) + Sync,
    {
        f(0, total);
    }
}

pub(super) struct SendMutPixels {
    pub(super) ptr: *mut u8,
    pub(super) len: usize,
}
// SAFETY: Used only when worker threads access strictly disjoint row ranges.
unsafe impl Sync for SendMutPixels {}

impl SendMutPixels {
    #[inline(always)]
    #[allow(clippy::mut_from_ref)]
    pub(super) unsafe fn row_slice_mut(&self, offset: usize, len: usize) -> &mut [u8] {
        debug_assert!(offset + len <= self.len);
        unsafe { std::slice::from_raw_parts_mut(self.ptr.add(offset), len) }
    }
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
pub(super) fn lookup_lut_u32(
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
