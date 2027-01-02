#[cfg(not(target_arch = "wasm32"))]
use std::cell::RefCell;
#[cfg(not(target_arch = "wasm32"))]
use std::collections::BTreeMap;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(not(target_arch = "wasm32"))]
use std::time::Instant;

#[cfg(not(target_arch = "wasm32"))]
static ENABLED: AtomicBool = AtomicBool::new(false);

#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct Entry {
    calls: u64,
    ns: u64,
    aux: u64,
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct State {
    frames: u64,
    buckets: BTreeMap<String, Entry>,
}

#[cfg(not(target_arch = "wasm32"))]
thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

#[inline(always)]
pub fn is_enabled() -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    {
        ENABLED.load(Ordering::Relaxed)
    }
    #[cfg(target_arch = "wasm32")]
    {
        false
    }
}

pub fn set_enabled(on: bool) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        ENABLED.store(on, Ordering::Relaxed);
        if on {
            STATE.with(|s| *s.borrow_mut() = State::default());
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = on;
    }
}

pub fn reset() {
    #[cfg(not(target_arch = "wasm32"))]
    STATE.with(|s| *s.borrow_mut() = State::default());
}

pub fn count_frame() {
    #[cfg(not(target_arch = "wasm32"))]
    if is_enabled() {
        STATE.with(|s| s.borrow_mut().frames += 1);
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[inline(always)]
pub fn start() -> Option<Instant> {
    is_enabled().then(Instant::now)
}

#[cfg(target_arch = "wasm32")]
#[inline(always)]
pub fn start() -> Option<()> {
    None
}

#[cfg(not(target_arch = "wasm32"))]
#[inline(always)]
pub fn record(t0: Option<Instant>, key: &str, aux: u64) {
    if let Some(t0) = t0 {
        let elapsed = t0.elapsed().as_nanos() as u64;
        STATE.with(|s| {
            let mut st = s.borrow_mut();
            let e = st.buckets.entry(key.to_string()).or_default();
            e.calls += 1;
            e.ns += elapsed;
            e.aux += aux;
        });
    }
}

#[cfg(target_arch = "wasm32")]
#[inline(always)]
pub fn record(_t0: Option<()>, _key: &str, _aux: u64) {}

pub fn report() -> String {
    #[cfg(not(target_arch = "wasm32"))]
    {
        STATE.with(|s| {
            let st = s.borrow();
            let frames = st.frames.max(1) as f64;
            let mut rows: Vec<(&String, &Entry)> = st.buckets.iter().collect();
            rows.sort_by_key(|row| std::cmp::Reverse(row.1.ns));
            let mut out = format!("=== PROFILE ({} frames) ===\n", st.frames);
            for (name, e) in rows.into_iter().take(45) {
                let total_ms = e.ns as f64 / 1e6;
                let us_per_frame = (e.ns as f64 / 1e3) / frames;
                let calls_per_frame = e.calls as f64 / frames;
                if e.aux > 0 {
                    out.push_str(&format!(
                        "{name:<42} {:>8.2} ms total | {:>8.1} us/f | {:>6.1} calls/f | aux/f={:.0}\n",
                        total_ms,
                        us_per_frame,
                        calls_per_frame,
                        e.aux as f64 / frames
                    ));
                } else {
                    out.push_str(&format!(
                        "{name:<42} {:>8.2} ms total | {:>8.1} us/f | {:>6.1} calls/f\n",
                        total_ms, us_per_frame, calls_per_frame
                    ));
                }
            }
            out
        })
    }
    #[cfg(target_arch = "wasm32")]
    {
        String::new()
    }
}
