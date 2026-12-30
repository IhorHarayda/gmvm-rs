//! Bare-Metal Xbox 360 PowerPC Syscall ABI, Slab+Bump Global Allocator, and Panic Handler.
//!
//! Active only when compiling for bare-metal PowerPC Big-Endian (`target_os = "none"`).

#![cfg(target_os = "none")]

use core::alloc::{GlobalAlloc, Layout};
use core::arch::asm;
use core::sync::atomic::{AtomicU32, Ordering};

/// Xenia-RS / Xbox 360 Guest Syscall Numbers (passed in `r0` to PowerPC `sc` instruction;
/// args in `r3..r6`, return value in `r3`).
pub mod sys {
    pub const DBG_PRINT: u32 = 0x0001;
    pub const ALLOC_VIRTUAL: u32 = 0x0002;
    pub const XAM_INPUT_GET_STATE: u32 = 0x0010;
    pub const XENOS_PRESENT_RGBA: u32 = 0x0020;
    pub const APU_SUBMIT_PCM16: u32 = 0x0030;
    pub const DISC_OPEN: u32 = 0x0040;
    pub const DISC_SIZE: u32 = 0x0041;
    pub const DISC_READ_AT: u32 = 0x0042;
    pub const EXIT_PROCESS: u32 = 0x00FF;
}

#[inline(always)]
pub unsafe fn syscall4(num: u32, a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    let ret: u32;
    unsafe {
        asm!(
            "sc",
            in("r0") num,
            inout("r3") a0 => ret,
            in("r4") a1,
            in("r5") a2,
            in("r6") a3,
            clobber_abi("C"),
        );
    }
    ret
}

pub fn dbg_print(msg: &str) {
    unsafe {
        let _ = syscall4(sys::DBG_PRINT, msg.as_ptr() as u32, msg.len() as u32, 0, 0);
    }
}

pub fn xenos_present_rgba(pixels: &[u8], width: u32, height: u32) -> u32 {
    unsafe {
        syscall4(
            sys::XENOS_PRESENT_RGBA,
            pixels.as_ptr() as u32,
            width,
            height,
            pixels.len() as u32,
        )
    }
}

pub fn apu_submit_pcm16(samples: &[i16]) -> u32 {
    unsafe {
        syscall4(
            sys::APU_SUBMIT_PCM16,
            samples.as_ptr() as u32,
            samples.len() as u32,
            0,
            0,
        )
    }
}

pub fn xam_input_get_buttons(user_index: u32) -> u32 {
    unsafe { syscall4(sys::XAM_INPUT_GET_STATE, user_index, 0, 0, 0) }
}

/// Open a file from the mounted Xbox 360 GDFX `.iso` disc (`game:\<path>`). Returns handle `>= 1` or `0`.
pub fn disc_open(path: &str) -> u32 {
    unsafe { syscall4(sys::DISC_OPEN, path.as_ptr() as u32, path.len() as u32, 0, 0) }
}

/// Query file size (bytes) of an open Xbox 360 disc handle.
pub fn disc_size(handle: u32) -> u64 {
    unsafe { syscall4(sys::DISC_SIZE, handle, 0, 0, 0) as u64 }
}

/// Stream `buf.len()` bytes starting at `offset` from an open Xbox 360 disc handle directly into `buf`.
pub fn disc_read_at(handle: u32, offset: u64, buf: &mut [u8]) -> usize {
    unsafe {
        syscall4(
            sys::DISC_READ_AT,
            handle,
            offset as u32,
            buf.as_mut_ptr() as u32,
            buf.len() as u32,
        ) as usize
    }
}

pub fn exit_process(code: u32) -> ! {
    unsafe {
        let _ = syscall4(sys::EXIT_PROCESS, code, 0, 0, 0);
    }
    loop {}
}

/// Segregated-freelist + bump `#[global_allocator]` backed by Xbox 360 `ALLOC_VIRTUAL`.
///
/// Uses 24 power-of-two size classes (16 B .. 128 MiB) so temporary `Vec` / `String` /
/// texture decode buffers are recycled instead of exhausting Xbox 360's 512 MiB unified RAM!
pub struct Xbox360Allocator {
    cursor: AtomicU32,
    limit: AtomicU32,
    /// Intrusive singly-linked free-list heads (guest addresses) for classes `2^(4+i)` (`16..=128 MiB`).
    free_heads: [AtomicU32; 24],
}

impl Xbox360Allocator {
    pub const fn new() -> Self {
        const ZERO: AtomicU32 = AtomicU32::new(0);
        Self {
            cursor: AtomicU32::new(0),
            limit: AtomicU32::new(0),
            free_heads: [ZERO; 24],
        }
    }

    #[inline]
    fn size_class(size: usize, align: usize) -> Option<(usize, usize)> {
        let req = size.max(align).max(16);
        let rounded = req.next_power_of_two();
        let shift = rounded.trailing_zeros() as usize;
        if shift < 4 || shift - 4 >= 24 {
            return None;
        }
        Some((shift - 4, rounded))
    }

    unsafe fn bump_alloc(&self, size: u32, align: u32) -> *mut u8 {
        let cur = self.cursor.load(Ordering::Relaxed);
        let lim = self.limit.load(Ordering::Relaxed);
        let aligned = (cur.wrapping_add(align - 1)) & !(align - 1);
        let next = aligned.wrapping_add(size);

        if cur != 0 && next >= aligned && next <= lim {
            self.cursor.store(next, Ordering::Relaxed);
            return aligned as *mut u8;
        }

        // Request a fresh slab (at least 8 MiB or the requested block + align) from Xbox 360 virtual heap
        let chunk = size.saturating_add(align).max(8 * 1024 * 1024);
        let base = unsafe { syscall4(sys::ALLOC_VIRTUAL, chunk, 0, 0, 0) };
        if base == 0 {
            return core::ptr::null_mut();
        }
        let aligned_base = (base.wrapping_add(align - 1)) & !(align - 1);
        self.cursor
            .store(aligned_base.wrapping_add(size), Ordering::Relaxed);
        self.limit.store(base.wrapping_add(chunk), Ordering::Relaxed);
        aligned_base as *mut u8
    }
}

unsafe impl GlobalAlloc for Xbox360Allocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if let Some((class_idx, class_size)) = Self::size_class(layout.size(), layout.align()) {
            let head = self.free_heads[class_idx].load(Ordering::Relaxed);
            if head != 0 {
                let next = unsafe { *(head as *const u32) };
                self.free_heads[class_idx].store(next, Ordering::Relaxed);
                return head as *mut u8;
            }
            return unsafe { self.bump_alloc(class_size as u32, class_size.min(65536) as u32) };
        }
        let align = (layout.align() as u32).max(16);
        let size = (layout.size() as u32).max(16);
        unsafe { self.bump_alloc(size, align) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if ptr.is_null() {
            return;
        }
        if let Some((class_idx, _)) = Self::size_class(layout.size(), layout.align()) {
            let addr = ptr as u32;
            let prev = self.free_heads[class_idx].load(Ordering::Relaxed);
            unsafe { *(addr as *mut u32) = prev };
            self.free_heads[class_idx].store(addr, Ordering::Relaxed);
        }
    }
}
