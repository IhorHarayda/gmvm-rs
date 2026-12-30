//! Zero-overhead no-op profiler stub for Xbox 360 bare-metal target.

use alloc::string::String;

#[inline(always)]
pub fn is_enabled() -> bool {
    false
}

pub fn set_enabled(_on: bool) {}
pub fn reset() {}
pub fn count_frame() {}

#[inline(always)]
pub fn start() -> Option<()> {
    None
}

#[inline(always)]
pub fn record(_t0: Option<()>, _key: &str, _aux: u64) {}

pub fn report() -> String {
    String::new()
}
