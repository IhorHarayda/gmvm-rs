//! Official Xbox 360 Kernel (`xboxkrnl.exe`) & XAM (`xam.xex`) Import Bindings,
//! Xenos `VdSwap` Framebuffer Presenter, and Segregated-Freelist Global Allocator!
//!
//! ZERO custom syscalls — calls 100% authentic Xbox 360 XEX2 import thunks at `0x8201_0000`
//! compatible with BOTH `xenia-rs` AND official C++ Xenia Canary / real Xbox 360!

#![cfg(target_os = "none")]
#![allow(dead_code)]

use core::alloc::{GlobalAlloc, Layout};
use core::arch::asm;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// Fixed official Xbox 360 Import Thunk addresses injected by `elf2xex` in `.text.imports` (`0x8201_0000`).
/// Both official Xenia Canary (`XexModule::SetupLibraryImports`) and `xenia-rs` bind these slots to the
/// real `xboxkrnl.exe` and `xam.xex` kernel exports!
mod imp {
    pub const DBG_PRINT: u32 = 0x8201_0000;                        // xboxkrnl 0x0003
    pub const EX_TERMINATE_THREAD: u32 = 0x8201_0010;              // xboxkrnl 0x0019
    pub const KE_DELAY_EXECUTION_THREAD: u32 = 0x8201_0020;        // xboxkrnl 0x005A
    pub const MM_ALLOCATE_PHYSICAL_MEMORY_EX: u32 = 0x8201_0030;   // xboxkrnl 0x00BA
    pub const MM_GET_PHYSICAL_ADDRESS: u32 = 0x8201_0040;          // xboxkrnl 0x00BE
    pub const NT_ALLOCATE_VIRTUAL_MEMORY: u32 = 0x8201_0050;       // xboxkrnl 0x00CC
    pub const NT_CLOSE: u32 = 0x8201_0060;                         // xboxkrnl 0x00CF
    pub const NT_OPEN_FILE: u32 = 0x8201_0070;                     // xboxkrnl 0x00DF
    pub const NT_QUERY_INFORMATION_FILE: u32 = 0x8201_0080;        // xboxkrnl 0x00E8
    pub const NT_READ_FILE: u32 = 0x8201_0090;                     // xboxkrnl 0x00F0
    pub const VD_ENABLE_RB_RPTR_WRITEBACK: u32 = 0x8201_00A0;      // xboxkrnl 0x01B6
    pub const VD_GET_SYSTEM_COMMAND_BUFFER: u32 = 0x8201_00B0;     // xboxkrnl 0x01BD
    pub const VD_INITIALIZE_ENGINES: u32 = 0x8201_00C0;            // xboxkrnl 0x01C2
    pub const VD_INITIALIZE_RING_BUFFER: u32 = 0x8201_00D0;        // xboxkrnl 0x01C3
    pub const VD_SET_DISPLAY_MODE: u32 = 0x8201_00E0;              // xboxkrnl 0x01D3
    pub const VD_SWAP: u32 = 0x8201_00F0;                          // xboxkrnl 0x025B
    pub const NT_FREE_VIRTUAL_MEMORY: u32 = 0x8201_0100;           // xboxkrnl 0x00DC
    pub const XAUDIO_REGISTER_RENDER_DRIVER_CLIENT: u32 = 0x8201_0110; // xboxkrnl 0x01F3
    pub const XAUDIO_SUBMIT_RENDER_DRIVER_FRAME: u32 = 0x8201_0120;    // xboxkrnl 0x01F5
    pub const KE_QUERY_SYSTEM_TIME: u32 = 0x8201_0130;             // xboxkrnl 0x0084
    pub const XAM_INPUT_GET_STATE: u32 = 0x8201_0140;              // xam.xex  0x0191
    pub const XAM_INPUT_SET_STATE: u32 = 0x8201_0150;              // xam.xex  0x0192
}

#[inline(always)]
unsafe fn call_thunk4(addr: u32, a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    let f: extern "C" fn(u32, u32, u32, u32) -> u32 =
        unsafe { core::mem::transmute(addr as usize) };
    f(a0, a1, a2, a3)
}

#[inline(always)]
unsafe fn call_thunk1(addr: u32, a0: u32) -> u32 {
    let f: extern "C" fn(u32) -> u32 = unsafe { core::mem::transmute(addr as usize) };
    f(a0)
}

#[inline(always)]
unsafe fn call_thunk2(addr: u32, a0: u32, a1: u32) -> u32 {
    let f: extern "C" fn(u32, u32) -> u32 = unsafe { core::mem::transmute(addr as usize) };
    f(a0, a1)
}

#[inline(always)]
unsafe fn call_thunk3(addr: u32, a0: u32, a1: u32, a2: u32) -> u32 {
    let f: extern "C" fn(u32, u32, u32) -> u32 = unsafe { core::mem::transmute(addr as usize) };
    f(a0, a1, a2)
}

#[inline(always)]
unsafe fn call_thunk5(addr: u32, a0: u32, a1: u32, a2: u32, a3: u32, a4: u32) -> u32 {
    let f: extern "C" fn(u32, u32, u32, u32, u32) -> u32 =
        unsafe { core::mem::transmute(addr as usize) };
    f(a0, a1, a2, a3, a4)
}

#[inline(always)]
unsafe fn call_thunk6(addr: u32, a0: u32, a1: u32, a2: u32, a3: u32, a4: u32, a5: u32) -> u32 {
    let f: extern "C" fn(u32, u32, u32, u32, u32, u32) -> u32 =
        unsafe { core::mem::transmute(addr as usize) };
    f(a0, a1, a2, a3, a4, a5)
}

#[inline(always)]
unsafe fn call_thunk8(
    addr: u32,
    a0: u32,
    a1: u32,
    a2: u32,
    a3: u32,
    a4: u32,
    a5: u32,
    a6: u32,
    a7: u32,
) -> u32 {
    let f: extern "C" fn(u32, u32, u32, u32, u32, u32, u32, u32) -> u32 =
        unsafe { core::mem::transmute(addr as usize) };
    f(a0, a1, a2, a3, a4, a5, a6, a7)
}

/// Official Xbox 360 PPC64 ABI 10-argument call for `VdSwap`:
/// args 0..7 in `r3..r10`, arg 8 (`width_ptr`) at `r1 + 0x54`, arg 9 (`height_ptr`) at `r1 + 0x5C`!
/// Matches `kernel/util/shim_utils.h::get_arg_stack_ptr<uint32_t>` bit-for-bit in official Xenia Canary!
#[inline(never)]
unsafe fn call_vd_swap_10(
    rb_slot: u32,
    fetch_ptr: u32,
    unk2: u32,
    unk3: u32,
    unk4: u32,
    fb_ptr: u32,
    fmt_ptr: u32,
    cs_ptr: u32,
    width_ptr: u32,
    height_ptr: u32,
) {
    unsafe {
        asm!(
            "stwu 1, -112(1)",
            "stw {a8}, 0x54(1)",
            "stw {a9}, 0x5C(1)",
            "mtctr {target}",
            "bctrl",
            "addi 1, 1, 112",
            target = in(reg) imp::VD_SWAP,
            a8 = in(reg) width_ptr,
            a9 = in(reg) height_ptr,
            in("r3") rb_slot,
            in("r4") fetch_ptr,
            in("r5") unk2,
            in("r6") unk3,
            in("r7") unk4,
            in("r8") fb_ptr,
            in("r9") fmt_ptr,
            in("r10") cs_ptr,
            clobber_abi("C"),
        );
    }
}

/// Print a debug message via official `xboxkrnl.exe::DbgPrint(const char* fmt)`.
pub fn dbg_print(msg: &str) {
    let mut buf = [0u8; 512];
    let n = msg.len().min(509);
    buf[..n].copy_from_slice(&msg.as_bytes()[..n]);
    buf[n] = b'\n';
    buf[n + 1] = 0;
    unsafe {
        let _ = call_thunk1(imp::DBG_PRINT, buf.as_ptr() as u32);
    }
}

/// Terminate guest thread cleanly via official `xboxkrnl.exe::ExTerminateThread(exit_code)`.
pub fn exit_process(code: u32) -> ! {
    unsafe {
        let _ = call_thunk1(imp::EX_TERMINATE_THREAD, code);
    }
    loop {}
}

/// Query monotonic Xbox 360 system time in 100ns ticks via official `xboxkrnl.exe::KeQuerySystemTime`.
pub fn ke_query_system_time() -> u64 {
    let mut t: u64 = 0;
    unsafe {
        let _ = call_thunk1(imp::KE_QUERY_SYSTEM_TIME, (&mut t as *mut u64) as u32);
    }
    t
}

/// Sleep the current Xbox 360 thread for `hundred_ns` * 100 nanoseconds via official
/// `xboxkrnl.exe::KeDelayExecutionThread(KernelMode=0, alertable=0, &relative_interval)`.
pub fn sleep_100ns(hundred_ns: u64) {
    if hundred_ns == 0 {
        return;
    }
    // Negative 64-bit value = relative duration in 100ns units (PowerPC Big-Endian native!)
    let rel_interval: i64 = -(hundred_ns as i64);
    unsafe {
        let _ = call_thunk3(
            imp::KE_DELAY_EXECUTION_THREAD,
            0, // KernelMode
            0, // alertable = false
            (&rel_interval as *const i64) as u32,
        );
    }
}

// ============================================================================
// Official Xbox 360 XAudio Render Driver Client (`0x01F3` + `0x01F5`)!
// Lock-free SPSC stereo 44100 Hz -> 48000 Hz planar 6-channel BE f32 resampler!
// Works natively on BOTH official Xenia Canary (async worker thread callback)
// AND `xenia-rs` (direct synchronous frame submission to PulseAudio)!
// ============================================================================

const AUDIO_RING_FRAMES: usize = 16384; // ~0.37s stereo @ 44100 Hz (power of two)
const AUDIO_RING_MASK: usize = AUDIO_RING_FRAMES - 1;

static mut AUDIO_RING_L: [f32; AUDIO_RING_FRAMES] = [0.0; AUDIO_RING_FRAMES];
static mut AUDIO_RING_R: [f32; AUDIO_RING_FRAMES] = [0.0; AUDIO_RING_FRAMES];
static AUDIO_WRITE_POS: AtomicU32 = AtomicU32::new(0);
static AUDIO_READ_POS: AtomicU32 = AtomicU32::new(0);
static XAUDIO_DRIVER: AtomicU32 = AtomicU32::new(0);
static XAUDIO_CALLBACK_SEEN: AtomicBool = AtomicBool::new(false);
static mut XAUDIO_FRAME_PLANAR: [f32; 6 * 256] = [0.0; 6 * 256];
static mut XAUDIO_RESAMP_FRAC: f64 = 0.0;
static mut XAUDIO_LAST_L: f32 = 0.0;
static mut XAUDIO_LAST_R: f32 = 0.0;

#[inline]
unsafe fn fill_and_submit_xaudio_256(driver: u32) {
    // Resample 44100 Hz stereo ring -> 48000 Hz planar 6ch (256 samples/channel, big-endian native f32!)
    const STEP: f64 = 44100.0 / 48000.0;
    let w = AUDIO_WRITE_POS.load(Ordering::Acquire);
    let mut r = AUDIO_READ_POS.load(Ordering::Relaxed);
    let mut frac = unsafe { XAUDIO_RESAMP_FRAC };
    let mut last_l = unsafe { XAUDIO_LAST_L };
    let mut last_r = unsafe { XAUDIO_LAST_R };

    let frame_ptr = core::ptr::addr_of_mut!(XAUDIO_FRAME_PLANAR) as *mut f32;
    let ring_l = core::ptr::addr_of!(AUDIO_RING_L) as *const f32;
    let ring_r = core::ptr::addr_of!(AUDIO_RING_R) as *const f32;

    for i in 0..256usize {
        let avail = w.wrapping_sub(r);
        if avail >= 2 {
            let idx0 = (r as usize) & AUDIO_RING_MASK;
            let idx1 = (r.wrapping_add(1) as usize) & AUDIO_RING_MASK;
            let l0 = unsafe { *ring_l.add(idx0) };
            let r0 = unsafe { *ring_r.add(idx0) };
            let l1 = unsafe { *ring_l.add(idx1) };
            let r1 = unsafe { *ring_r.add(idx1) };
            let f = frac as f32;
            let sl = (l0 + (l1 - l0) * f).clamp(-1.0, 1.0);
            let sr = (r0 + (r1 - r0) * f).clamp(-1.0, 1.0);
            last_l = sl;
            last_r = sr;
            unsafe {
                *frame_ptr.add(i) = sl;
                *frame_ptr.add(256 + i) = sr;
            }
            frac += STEP;
            if frac >= 1.0 {
                frac -= 1.0;
                r = r.wrapping_add(1);
            }
        } else if avail == 1 {
            let idx0 = (r as usize) & AUDIO_RING_MASK;
            last_l = unsafe { *ring_l.add(idx0) }.clamp(-1.0, 1.0);
            last_r = unsafe { *ring_r.add(idx0) }.clamp(-1.0, 1.0);
            unsafe {
                *frame_ptr.add(i) = last_l;
                *frame_ptr.add(256 + i) = last_r;
            }
            frac += STEP;
            if frac >= 1.0 {
                frac -= 1.0;
                r = r.wrapping_add(1);
            }
        } else {
            // Smooth decay to silence on underrun (zero click!)
            last_l *= 0.95;
            last_r *= 0.95;
            unsafe {
                *frame_ptr.add(i) = last_l;
                *frame_ptr.add(256 + i) = last_r;
            }
        }
    }
    // Channels 2..5 stay 0.0 (already zero-initialized)
    AUDIO_READ_POS.store(r, Ordering::Release);
    unsafe {
        XAUDIO_RESAMP_FRAC = frac;
        XAUDIO_LAST_L = last_l;
        XAUDIO_LAST_R = last_r;
        let _ = call_thunk2(imp::XAUDIO_SUBMIT_RENDER_DRIVER_FRAME, driver, frame_ptr as u32);
    }
}

/// Official Xbox 360 XAudio Render Driver callback invoked by Xenia Canary's APU thread every 5.33 ms!
extern "C" fn xaudio_render_callback(_arg: u32) {
    XAUDIO_CALLBACK_SEEN.store(true, Ordering::Release);
    let driver = XAUDIO_DRIVER.load(Ordering::Acquire);
    if driver != 0 {
        unsafe { fill_and_submit_xaudio_256(driver) };
    }
}

/// Initialize official Xbox 360 XAudio hardware render client (`XAudioRegisterRenderDriverClient`).
pub fn xaudio_init() -> bool {
    if XAUDIO_DRIVER.load(Ordering::Acquire) != 0 {
        return true;
    }
    let cb_desc: [u32; 2] = [xaudio_render_callback as *const () as usize as u32, 0];
    let mut driver: u32 = 0;
    let status = unsafe {
        call_thunk2(
            imp::XAUDIO_REGISTER_RENDER_DRIVER_CLIENT,
            cb_desc.as_ptr() as u32,
            (&mut driver as *mut u32) as u32,
        )
    };
    if status == 0 && driver != 0 {
        XAUDIO_DRIVER.store(driver, Ordering::Release);
        true
    } else {
        false
    }
}

/// Push interleaved 44.1 kHz stereo f32 samples from `gmvm` into Xbox 360 XAudio.
pub fn xaudio_push_stereo_44100(interleaved: &[f32]) {
    let driver = XAUDIO_DRIVER.load(Ordering::Acquire);
    if driver == 0 || interleaved.len() < 2 {
        return;
    }
    let mut w = AUDIO_WRITE_POS.load(Ordering::Relaxed);
    let r = AUDIO_READ_POS.load(Ordering::Acquire);
    let ring_l = core::ptr::addr_of_mut!(AUDIO_RING_L) as *mut f32;
    let ring_r = core::ptr::addr_of_mut!(AUDIO_RING_R) as *mut f32;

    for pair in interleaved.chunks_exact(2) {
        if w.wrapping_sub(r) as usize >= AUDIO_RING_FRAMES - 2 {
            break; // Ring full — drop excess rather than overwriting unread audio
        }
        let idx = (w as usize) & AUDIO_RING_MASK;
        unsafe {
            *ring_l.add(idx) = pair[0];
            *ring_r.add(idx) = pair[1];
        }
        w = w.wrapping_add(1);
    }
    AUDIO_WRITE_POS.store(w, Ordering::Release);

    // If running on a single-threaded host (e.g., `xenia-rs`) where no async audio thread
    // invokes `xaudio_render_callback`, synchronously drain into `XAudioSubmitRenderDriverFrame`!
    if !XAUDIO_CALLBACK_SEEN.load(Ordering::Acquire) {
        while AUDIO_WRITE_POS
            .load(Ordering::Relaxed)
            .wrapping_sub(AUDIO_READ_POS.load(Ordering::Relaxed))
            >= 240
        {
            unsafe { fill_and_submit_xaudio_256(driver) };
        }
    }
}

/// Full Xbox 360 controller snapshot returned by `xam.xex::XamInputGetState`.
#[derive(Clone, Copy, Debug, Default)]
pub struct XInputGamepad {
    pub buttons: u16,
    pub left_trigger: u8,
    pub right_trigger: u8,
    pub thumb_lx: i16,
    pub thumb_ly: i16,
    pub thumb_rx: i16,
    pub thumb_ry: i16,
}

#[repr(C)]
struct XInputStateBe {
    packet_number: u32,
    buttons: u16,
    left_trigger: u8,
    right_trigger: u8,
    thumb_lx: i16,
    thumb_ly: i16,
    thumb_rx: i16,
    thumb_ry: i16,
}

#[repr(C)]
struct XInputVibrationBe {
    left_motor_speed: u16,
    right_motor_speed: u16,
}

/// Poll Xbox 360 gamepad via official `xam.xex::XamInputGetState(user_index, flags, &state)`.
/// Returns `Some(XInputGamepad)` when controller `user_index` (`0..4`) is connected (`ERROR_SUCCESS == 0`),
/// or `None` when disconnected.
pub fn xam_input_get_state(user_index: u32) -> Option<XInputGamepad> {
    let mut state = XInputStateBe {
        packet_number: 0,
        buttons: 0,
        left_trigger: 0,
        right_trigger: 0,
        thumb_lx: 0,
        thumb_ly: 0,
        thumb_rx: 0,
        thumb_ry: 0,
    };
    let rc = unsafe {
        call_thunk3(
            imp::XAM_INPUT_GET_STATE,
            user_index,
            1, // XINPUT_FLAG_GAMEPAD
            (&mut state as *mut XInputStateBe) as u32,
        )
    };
    if rc == 0 {
        Some(XInputGamepad {
            buttons: state.buttons,
            left_trigger: state.left_trigger,
            right_trigger: state.right_trigger,
            thumb_lx: state.thumb_lx,
            thumb_ly: state.thumb_ly,
            thumb_rx: state.thumb_rx,
            thumb_ry: state.thumb_ry,
        })
    } else {
        None
    }
}

/// Set Xbox 360 controller rumble motors via official `xam.xex::XamInputSetState`.
pub fn xam_input_set_rumble(user_index: u32, left: f64, right: f64) {
    let vib = XInputVibrationBe {
        left_motor_speed: (left.clamp(0.0, 1.0) * 65535.0) as u16,
        right_motor_speed: (right.clamp(0.0, 1.0) * 65535.0) as u16,
    };
    unsafe {
        let _ = call_thunk3(
            imp::XAM_INPUT_SET_STATE,
            user_index,
            0,
            (&vib as *const XInputVibrationBe) as u32,
        );
    }
}

pub fn xam_input_get_buttons(user_index: u32) -> u32 {
    xam_input_get_state(user_index)
        .map(|g| g.buttons as u32)
        .unwrap_or(0)
}

/// Open a file from `game:\<path>` via official `xboxkrnl.exe::NtOpenFile`.
#[repr(C)]
struct XAnsiString {
    length: u16,
    max_length: u16,
    pointer: u32,
}

#[repr(C)]
struct XObjectAttributes {
    root_directory: u32,
    name_ptr: u32,
    attributes: u32,
}

#[repr(C)]
struct XIoStatusBlock {
    status: u32,
    information: u32,
}

pub fn disc_open(rel_path: &str) -> u32 {
    let prefix = b"game:\\";
    let mut path_buf = [0u8; 256];
    let p_len = prefix.len();
    let r_len = rel_path.len().min(path_buf.len() - p_len - 1);
    path_buf[..p_len].copy_from_slice(prefix);
    path_buf[p_len..p_len + r_len].copy_from_slice(&rel_path.as_bytes()[..r_len]);
    let total = p_len + r_len;
    path_buf[total] = 0;

    let ansi = XAnsiString {
        length: total as u16,
        max_length: (total + 1) as u16,
        pointer: path_buf.as_ptr() as u32,
    };
    let obj_attr = XObjectAttributes {
        root_directory: 0,
        name_ptr: (&ansi as *const XAnsiString) as u32,
        attributes: 0x40, // OBJ_CASE_INSENSITIVE
    };
    let mut iosb = XIoStatusBlock {
        status: 0,
        information: 0,
    };
    let mut handle: u32 = 0;
    let status = unsafe {
        call_thunk6(
            imp::NT_OPEN_FILE,
            (&mut handle as *mut u32) as u32,
            0x8010_0000, // GENERIC_READ | SYNCHRONIZE
            (&obj_attr as *const XObjectAttributes) as u32,
            (&mut iosb as *mut XIoStatusBlock) as u32,
            1,    // FILE_SHARE_READ
            0x20, // FILE_SYNCHRONOUS_IO_NONALERT
        )
    };
    if status == 0 {
        handle
    } else {
        0
    }
}

/// Query file size via official `xboxkrnl.exe::NtQueryInformationFile(..., XFileNetworkOpenInformation = 34)`.
pub fn disc_size(handle: u32) -> u64 {
    let mut iosb = XIoStatusBlock {
        status: 0,
        information: 0,
    };
    let mut info = [0u8; 56]; // X_FILE_NETWORK_OPEN_INFORMATION (end_of_file at +0x28!)
    let status = unsafe {
        call_thunk5(
            imp::NT_QUERY_INFORMATION_FILE,
            handle,
            (&mut iosb as *mut XIoStatusBlock) as u32,
            info.as_mut_ptr() as u32,
            info.len() as u32,
            34, // XFileNetworkOpenInformation
        )
    };
    if status == 0 {
        u64::from_be_bytes([
            info[0x28], info[0x29], info[0x2A], info[0x2B], info[0x2C], info[0x2D], info[0x2E],
            info[0x2F],
        ])
    } else {
        0
    }
}

/// Stream bytes at `offset` from an open Xbox 360 file handle via official `xboxkrnl.exe::NtReadFile`.
pub fn disc_read_at(handle: u32, offset: u64, buf: &mut [u8]) -> usize {
    let mut iosb = XIoStatusBlock {
        status: 0,
        information: 0,
    };
    let byte_offset: u64 = offset; // PowerPC Big-Endian native u64 == big-endian in guest memory!
    let status = unsafe {
        call_thunk8(
            imp::NT_READ_FILE,
            handle,
            0, // event
            0, // apc_routine
            0, // apc_context
            (&mut iosb as *mut XIoStatusBlock) as u32,
            buf.as_mut_ptr() as u32,
            buf.len() as u32,
            (&byte_offset as *const u64) as u32,
        )
    };
    if status == 0 {
        iosb.information as usize
    } else {
        0
    }
}

// ============================================================================
// Official Xbox 360 Xenos GPU Ring-Buffer + `VdSwap` Framebuffer Presenter!
// ============================================================================

static VIDEO_INIT: AtomicBool = AtomicBool::new(false);
static RB_VA: AtomicU32 = AtomicU32::new(0);
static RB_WPTR_DWORDS: AtomicU32 = AtomicU32::new(0);
static FB_VA: AtomicU32 = AtomicU32::new(0);
static FB_CAP_BYTES: AtomicU32 = AtomicU32::new(0);
static SYS_CMD_BUF: AtomicU32 = AtomicU32::new(0);
static SYS_CMD_ID: AtomicU32 = AtomicU32::new(0xBEEF_0001);

const RB_SIZE_LOG2: u32 = 13; // 1 << (13 + 3) = 65536 bytes = 16384 dwords!
const RB_DWORDS: u32 = 16384;
const CP_RB_WPTR_MMIO: u32 = 0x7FC8_0714; // Xenos GPU register 0x01C5 * 4

fn ensure_video_initialized(needed_fb_bytes: u32) -> bool {
    if !VIDEO_INIT.load(Ordering::Acquire) {
        unsafe {
            let _ = call_thunk5(imp::VD_INITIALIZE_ENGINES, 0x4F81_0000, 0, 0, 0, 0);
            let _ = call_thunk1(imp::VD_SET_DISPLAY_MODE, 0x4000_0000);

            // Allocate 64 KiB physical ring buffer + 4 KiB rptr writeback + 4 KiB system command buffer
            let rb_va = call_thunk6(
                imp::MM_ALLOCATE_PHYSICAL_MEMORY_EX,
                0,
                65536,
                0x404, // PAGE_READWRITE | PAGE_WRITECOMBINE
                0,
                0xFFFF_FFFF,
                0x10000,
            );
            let wb_va = call_thunk6(
                imp::MM_ALLOCATE_PHYSICAL_MEMORY_EX,
                0,
                4096,
                0x404,
                0,
                0xFFFF_FFFF,
                0x1000,
            );
            let sys_va = call_thunk6(
                imp::MM_ALLOCATE_PHYSICAL_MEMORY_EX,
                0,
                4096,
                0x404,
                0,
                0xFFFF_FFFF,
                0x1000,
            );
            if rb_va == 0 || wb_va == 0 || sys_va == 0 {
                return false;
            }
            let rb_pa = call_thunk1(imp::MM_GET_PHYSICAL_ADDRESS, rb_va);
            let wb_pa = call_thunk1(imp::MM_GET_PHYSICAL_ADDRESS, wb_va);

            let _ = call_thunk2(imp::VD_INITIALIZE_RING_BUFFER, rb_pa, RB_SIZE_LOG2);
            let _ = call_thunk2(imp::VD_ENABLE_RB_RPTR_WRITEBACK, wb_pa, 6);

            let mut id_val: u32 = 0xBEEF_0001;
            let _ = call_thunk2(
                imp::VD_GET_SYSTEM_COMMAND_BUFFER,
                sys_va,
                (&mut id_val as *mut u32) as u32,
            );

            RB_VA.store(rb_va, Ordering::Release);
            SYS_CMD_BUF.store(sys_va, Ordering::Release);
            SYS_CMD_ID.store(id_val, Ordering::Release);
            VIDEO_INIT.store(true, Ordering::Release);
        }
    }

    let aligned_fb = (needed_fb_bytes + 0xFFFF) & !0xFFFF;
    if FB_CAP_BYTES.load(Ordering::Acquire) < aligned_fb {
        let fb_va = unsafe {
            call_thunk6(
                imp::MM_ALLOCATE_PHYSICAL_MEMORY_EX,
                0,
                aligned_fb,
                0x404,
                0,
                0xFFFF_FFFF,
                0x10000,
            )
        };
        if fb_va == 0 {
            return false;
        }
        FB_VA.store(fb_va, Ordering::Release);
        FB_CAP_BYTES.store(aligned_fb, Ordering::Release);
    }
    true
}

/// Present an RGBA8 framebuffer via **100% OFFICIAL XBOX 360 `VdSwap` + Xenos `CP_RB_WPTR`**!
/// Works natively on BOTH `xenia-rs` AND real official C++ Xenia Canary!
pub fn xenos_present_rgba(pixels: &[u8], width: u32, height: u32) -> u32 {
    let pitch_px = (width + 31) & !31;
    let row_bytes = (pitch_px as usize) * 4;
    let fb_bytes = (row_bytes * (height as usize)) as u32;
    if width == 0 || height == 0 || !ensure_video_initialized(fb_bytes) {
        return 0;
    }

    let fb_va = FB_VA.load(Ordering::Acquire);
    let rb_va = RB_VA.load(Ordering::Acquire);

    // Copy RGBA8 pixels into the physical frontbuffer (pitch aligned to 32 pixels = 128 bytes; 640 is already 20*32!)
    unsafe {
        let dst = fb_va as *mut u8;
        if pitch_px == width {
            core::ptr::copy_nonoverlapping(pixels.as_ptr(), dst, pixels.len());
        } else {
            let src_stride = (width as usize) * 4;
            for y in 0..height as usize {
                core::ptr::copy_nonoverlapping(
                    pixels.as_ptr().add(y * src_stride),
                    dst.add(y * row_bytes),
                    src_stride,
                );
            }
        }
    }

    // Build authentic 6-dword `xe_gpu_texture_fetch_t` (stored big-endian in guest memory;
    // official `VdSwap_entry` calls `copy_and_swap_32_unaligned` to read each dword!).
    //   dword_0: type=2 (kTexture) | clamp_x/y/z=2 | pitch=(pitch_px>>5)<<22 | tiled=0 (linear!)
    //   dword_1: format=6 (k_8_8_8_8) | endianness=0 (kNone -> raw RGBA bytes!) | base_address=(fb_va>>12)<<12
    //   dword_2: size_2d = (width-1) | ((height-1) << 13)
    //   dword_3: swizzle = (0 | (1<<3) | (2<<6) | (3<<9)) << 1  (RGBA identity)
    //   dword_4: 0
    //   dword_5: dimension = 1 (k2DOrStacked) << 9
    let fetch_dwords: [u32; 6] = [
        2u32 | (2u32 << 10) | (2u32 << 13) | (2u32 << 16) | ((pitch_px >> 5) << 22),
        6u32 | (fb_va & 0xFFFF_F000),
        ((width - 1) & 0x1FFF) | (((height - 1) & 0x1FFF) << 13),
        (0x0688u32 << 1),
        0,
        1u32 << 9,
    ];

    let wptr = RB_WPTR_DWORDS.load(Ordering::Relaxed);
    let slot_va = rb_va + wptr * 4;
    let next_wptr = (wptr + 64) % RB_DWORDS;

    let frontbuffer_va_arg: u32 = fb_va;
    let tex_fmt_arg: u32 = 6; // TextureFormat::k_8_8_8_8
    let color_space_arg: u32 = 0; // RGB
    let width_arg: u32 = width;
    let height_arg: u32 = height;

    unsafe {
        call_vd_swap_10(
            slot_va,
            fetch_dwords.as_ptr() as u32,
            0,
            SYS_CMD_BUF.load(Ordering::Acquire),
            SYS_CMD_ID.load(Ordering::Acquire),
            (&frontbuffer_va_arg as *const u32) as u32,
            (&tex_fmt_arg as *const u32) as u32,
            (&color_space_arg as *const u32) as u32,
            (&width_arg as *const u32) as u32,
            (&height_arg as *const u32) as u32,
        );
        // Kick Xenos Command Processor by writing new ring-buffer write pointer to CP_RB_WPTR (`0x7FC8_0714`)!
        core::ptr::write_volatile(CP_RB_WPTR_MMIO as *mut u32, next_wptr);
    }
    RB_WPTR_DWORDS.store(next_wptr, Ordering::Relaxed);
    1
}

/// Hybrid segregated-freelist (<= 128 KiB) + direct exact-page `NtAllocateVirtualMemory`/`NtFreeVirtualMemory`
/// (> 128 KiB) global allocator!
/// - Small allocations reuse segregated power-of-two freelists (`16 B ..= 128 KiB`, 14 classes) with zero syscalls.
/// - Large allocations (`> 128 KiB`, e.g. `data.win` chunks, canvases, sound clips) allocate exact 64 KiB pages
///   (NO `next_power_of_two` memory doubling!) and immediately return memory to the Xbox 360 kernel via
///   `NtFreeVirtualMemory(MEM_RELEASE)` on `dealloc` so chapter transitions never OOM!
pub struct Xbox360Allocator {
    cursor: AtomicU32,
    limit: AtomicU32,
    free_heads: [AtomicU32; 14],
}

impl Xbox360Allocator {
    pub const fn new() -> Self {
        const ZERO: AtomicU32 = AtomicU32::new(0);
        Self {
            cursor: AtomicU32::new(0),
            limit: AtomicU32::new(0),
            free_heads: [ZERO; 14],
        }
    }

    #[inline]
    fn size_class(size: usize, align: usize) -> Option<(usize, usize)> {
        let req = size.max(align).max(16);
        if req > 128 * 1024 {
            return None;
        }
        let rounded = req.next_power_of_two();
        let shift = rounded.trailing_zeros() as usize;
        if shift < 4 || shift - 4 >= 14 {
            return None;
        }
        Some((shift - 4, rounded))
    }

    unsafe fn nt_alloc_pages(bytes: u32) -> *mut u8 {
        let mut base: u32 = 0;
        let mut chunk: u32 = (bytes.max(0x10000).saturating_add(0xFFFF)) & !0xFFFF;
        let status = unsafe {
            call_thunk5(
                imp::NT_ALLOCATE_VIRTUAL_MEMORY,
                (&mut base as *mut u32) as u32,
                (&mut chunk as *mut u32) as u32,
                0x2000_3000, // MEM_LARGE_PAGES | MEM_RESERVE | MEM_COMMIT
                0x0000_0004, // PAGE_READWRITE
                0,
            )
        };
        if status != 0 || base == 0 {
            core::ptr::null_mut()
        } else {
            base as *mut u8
        }
    }

    unsafe fn nt_free_pages(ptr: *mut u8) {
        let mut base: u32 = ptr as u32;
        let mut size: u32 = 0; // 0 with MEM_RELEASE frees the entire reserved allocation!
        unsafe {
            let _ = call_thunk4(
                imp::NT_FREE_VIRTUAL_MEMORY,
                (&mut base as *mut u32) as u32,
                (&mut size as *mut u32) as u32,
                0x0000_8000, // MEM_RELEASE
                0,
            );
        }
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

        // Request a fresh 4 MiB slab for small objects via `NtAllocateVirtualMemory`.
        let chunk: u32 = size.saturating_add(align).max(4 * 1024 * 1024);
        let chunk_aligned = (chunk.saturating_add(0xFFFF)) & !0xFFFF;
        let base_ptr = unsafe { Self::nt_alloc_pages(chunk_aligned) };
        if base_ptr.is_null() {
            return core::ptr::null_mut();
        }
        let base = base_ptr as u32;
        let aligned_base = (base.wrapping_add(align - 1)) & !(align - 1);
        self.cursor
            .store(aligned_base.wrapping_add(size), Ordering::Relaxed);
        self.limit.store(base.wrapping_add(chunk_aligned), Ordering::Relaxed);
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
        // Large allocation (> 128 KiB): exact 64 KiB page allocation directly from Xbox 360 kernel!
        // `NtAllocateVirtualMemory` with MEM_LARGE_PAGES is always 64 KiB aligned, satisfying any normal alignment.
        unsafe { Self::nt_alloc_pages(layout.size() as u32) }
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
        } else {
            // Return large allocations immediately to Xbox 360 kernel!
            unsafe { Self::nt_free_pages(ptr) };
        }
    }
}
