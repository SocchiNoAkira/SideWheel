use std::sync::atomic::{AtomicBool, AtomicI32, AtomicIsize, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

pub const WM_APP_WHEEL_OPEN: u32 = 0x8000 + 40;
pub const WM_APP_WHEEL_SELECT: u32 = 0x8000 + 41;
pub const WM_APP_WHEEL_FINISH: u32 = 0x8000 + 42;

pub const WM_APP_HOOK_CANCEL: u32 = 0x8000 + 50;
pub const WM_APP_HOOK_WHEEL_READY: u32 = 0x8000 + 51;
pub const WM_APP_HOOK_REPLAY_CLICK: u32 = 0x8000 + 52;
pub const WM_APP_HOOK_SHUTDOWN: u32 = 0x8000 + 53;
pub const WM_APP_HOOK_SET_CHORD_MS: u32 = 0x8000 + 54;

pub const WM_APP_MONITOR_REFRESH: u32 = 0x8000 + 60;
pub const WM_APP_PREVIEW_DONE: u32 = 0x8000 + 70;

// Bit layout must match chord_fsm::{BIT_X1, BIT_X2, BIT_L, BIT_R, BIT_M}.
pub const HELD_X1: u8 = 1;
pub const HELD_X2: u8 = 2;
pub const HELD_L: u8 = 4;
pub const HELD_R: u8 = 8;
pub const HELD_M: u8 = 16;

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------
// Wheel enabled flag and window/thread handles
// ---------------------------------------------------------------------------

static ENABLED: AtomicBool = AtomicBool::new(true);
static CHORD_MS: AtomicU32 = AtomicU32::new(150);
static WHEEL_HWND: AtomicIsize = AtomicIsize::new(0);
static HOOK_THREAD_ID: AtomicU32 = AtomicU32::new(0);
static HOOK_HEARTBEAT: AtomicU64 = AtomicU64::new(0);
static HOOK_HELD: AtomicU8 = AtomicU8::new(0);

/// Physical button state observed directly by WH_MOUSE_LL. Unlike
/// GetAsyncKeyState(VK_XBUTTON1/2), this remains accurate even when the
/// low-level hook swallows the XBUTTON messages.
pub fn publish_hook_held(mask: u8) {
    HOOK_HELD.store(mask, Ordering::Release);
}

pub fn read_hook_held() -> u8 {
    HOOK_HELD.load(Ordering::Acquire)
}

pub fn hook_held_set(bit: u8) {
    HOOK_HELD.fetch_or(bit, Ordering::AcqRel);
}

pub fn hook_held_clear(bit: u8) {
    HOOK_HELD.fetch_and(!bit, Ordering::AcqRel);
}

pub fn set_enabled(enabled: bool) {
    ENABLED.store(enabled, Ordering::Release);
}

pub fn is_enabled() -> bool {
    ENABLED.load(Ordering::Acquire)
}

pub fn set_chord_window_ms(ms: u16) {
    CHORD_MS.store(ms as u32, Ordering::Release);
}

pub fn chord_window_ms() -> u32 {
    CHORD_MS.load(Ordering::Acquire)
}

pub fn set_wheel_hwnd(hwnd: isize) {
    WHEEL_HWND.store(hwnd, Ordering::Release);
}

pub fn wheel_hwnd() -> isize {
    WHEEL_HWND.load(Ordering::Acquire)
}

pub fn set_hook_thread_id(thread_id: u32) {
    HOOK_THREAD_ID.store(thread_id, Ordering::Release);
}

pub fn hook_thread_id() -> u32 {
    HOOK_THREAD_ID.load(Ordering::Acquire)
}

pub fn beat_hook_heartbeat() {
    HOOK_HEARTBEAT.store(now_ms(), Ordering::Release);
}

#[allow(dead_code)]
pub fn hook_heartbeat() -> u64 {
    HOOK_HEARTBEAT.load(Ordering::Acquire)
}

pub fn post_to_wheel(message: u32, wparam: usize, lparam: isize) -> bool {
    let handle = wheel_hwnd();
    if handle == 0 {
        return false;
    }
    unsafe {
        PostMessageW(
            Some(HWND(handle as *mut core::ffi::c_void)),
            message,
            WPARAM(wparam),
            LPARAM(lparam),
        )
        .is_ok()
    }
}

pub fn post_hook_message(message: u32, wparam: usize, lparam: isize) -> bool {
    let tid = hook_thread_id();
    if tid == 0 {
        return false;
    }
    unsafe {
        windows::Win32::UI::WindowsAndMessaging::PostThreadMessageW(
            tid,
            message,
            WPARAM(wparam),
            LPARAM(lparam),
        )
        .is_ok()
    }
}

// ---------------------------------------------------------------------------
// Wheel layout snapshot (written by the UI thread, read by the hook thread)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayoutData {
    pub top_left_x: i32,
    pub top_left_y: i32,
    pub size_px: i32,
    pub count: u32,
    pub scale: f32,
}

static LAYOUT_SEQ: AtomicU64 = AtomicU64::new(0);
static LAYOUT_ACTIVE: AtomicBool = AtomicBool::new(false);
static LAYOUT_X: AtomicI32 = AtomicI32::new(0);
static LAYOUT_Y: AtomicI32 = AtomicI32::new(0);
static LAYOUT_SIZE: AtomicI32 = AtomicI32::new(0);
static LAYOUT_COUNT: AtomicU32 = AtomicU32::new(0);
static LAYOUT_SCALE_BITS: AtomicU32 = AtomicU32::new(0);

pub fn publish_layout(layout: Option<LayoutData>) {
    let seq = LAYOUT_SEQ.load(Ordering::Relaxed);
    LAYOUT_SEQ.store(seq.wrapping_add(1), Ordering::Release);
    std::sync::atomic::fence(Ordering::Release);
    match layout {
        Some(l) => {
            LAYOUT_X.store(l.top_left_x, Ordering::Relaxed);
            LAYOUT_Y.store(l.top_left_y, Ordering::Relaxed);
            LAYOUT_SIZE.store(l.size_px, Ordering::Relaxed);
            LAYOUT_COUNT.store(l.count, Ordering::Relaxed);
            LAYOUT_SCALE_BITS.store(l.scale.to_bits(), Ordering::Relaxed);
            LAYOUT_ACTIVE.store(true, Ordering::Relaxed);
        }
        None => {
            LAYOUT_ACTIVE.store(false, Ordering::Relaxed);
        }
    }
    LAYOUT_SEQ.store(seq.wrapping_add(2), Ordering::Release);
}

pub fn read_layout() -> Option<LayoutData> {
    for _ in 0..4 {
        let s1 = LAYOUT_SEQ.load(Ordering::Acquire);
        if s1 & 1 != 0 {
            std::hint::spin_loop();
            continue;
        }
        let active = LAYOUT_ACTIVE.load(Ordering::Relaxed);
        let top_left_x = LAYOUT_X.load(Ordering::Relaxed);
        let top_left_y = LAYOUT_Y.load(Ordering::Relaxed);
        let size_px = LAYOUT_SIZE.load(Ordering::Relaxed);
        let count = LAYOUT_COUNT.load(Ordering::Relaxed);
        let scale = f32::from_bits(LAYOUT_SCALE_BITS.load(Ordering::Relaxed));
        std::sync::atomic::fence(Ordering::Acquire);
        let s2 = LAYOUT_SEQ.load(Ordering::Relaxed);
        if s1 == s2 && active {
            return Some(LayoutData {
                top_left_x,
                top_left_y,
                size_px,
                count,
                scale,
            });
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Foreground / blocking snapshot (written by monitor thread, read by hook)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BlockSnapshot {
    pub blocked_app: bool,
    pub fullscreen: bool,
    pub fullscreen_monitor: isize,
    pub foreground_hwnd: isize,
    pub updated_ms: u64,
}

static BLOCK_SEQ: AtomicU64 = AtomicU64::new(0);
static BLOCK_APP: AtomicBool = AtomicBool::new(false);
static BLOCK_FULLSCREEN: AtomicBool = AtomicBool::new(false);
static BLOCK_MONITOR: AtomicIsize = AtomicIsize::new(0);
static BLOCK_FOREGROUND: AtomicIsize = AtomicIsize::new(0);
static BLOCK_UPDATED_MS: AtomicU64 = AtomicU64::new(0);

pub fn publish_block_snapshot(snapshot: BlockSnapshot) {
    let seq = BLOCK_SEQ.load(Ordering::Relaxed);
    BLOCK_SEQ.store(seq.wrapping_add(1), Ordering::Release);
    std::sync::atomic::fence(Ordering::Release);
    BLOCK_APP.store(snapshot.blocked_app, Ordering::Relaxed);
    BLOCK_FULLSCREEN.store(snapshot.fullscreen, Ordering::Relaxed);
    BLOCK_MONITOR.store(snapshot.fullscreen_monitor, Ordering::Relaxed);
    BLOCK_FOREGROUND.store(snapshot.foreground_hwnd, Ordering::Relaxed);
    BLOCK_UPDATED_MS.store(snapshot.updated_ms, Ordering::Relaxed);
    BLOCK_SEQ.store(seq.wrapping_add(2), Ordering::Release);
}

pub fn read_block_snapshot() -> BlockSnapshot {
    for _ in 0..4 {
        let s1 = BLOCK_SEQ.load(Ordering::Acquire);
        if s1 & 1 != 0 {
            std::hint::spin_loop();
            continue;
        }
        let blocked_app = BLOCK_APP.load(Ordering::Relaxed);
        let fullscreen = BLOCK_FULLSCREEN.load(Ordering::Relaxed);
        let fullscreen_monitor = BLOCK_MONITOR.load(Ordering::Relaxed);
        let foreground_hwnd = BLOCK_FOREGROUND.load(Ordering::Relaxed);
        let updated_ms = BLOCK_UPDATED_MS.load(Ordering::Relaxed);
        std::sync::atomic::fence(Ordering::Acquire);
        let s2 = BLOCK_SEQ.load(Ordering::Relaxed);
        if s1 == s2 {
            return BlockSnapshot {
                blocked_app,
                fullscreen,
                fullscreen_monitor,
                foreground_hwnd,
                updated_ms,
            };
        }
    }
    // A torn read is treated as stale so the hook fails open.
    BlockSnapshot::default()
}
