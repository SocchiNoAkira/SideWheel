use crate::config::BlockingConfig;
use crate::input_shared::{
    self, BlockSnapshot, WM_APP_MONITOR_REFRESH, now_ms, publish_block_snapshot,
};
use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{OnceLock, RwLock};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, MonitorFromWindow,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    EVENT_SYSTEM_FOREGROUND, GetClassNameW, GetForegroundWindow, GetMessageW, GetWindowRect,
    GetWindowThreadProcessId, IsIconic, IsZoomed, MSG, PostThreadMessageW, SetTimer,
    WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_QUIT, WM_TIMER,
};
use windows::core::PWSTR;

const FULLSCREEN_TOLERANCE: i32 = 2;

#[derive(Clone, Debug, Default)]
pub struct BlockingRules {
    pub fullscreen: bool,
    pub apps: Vec<AppRule>,
}

#[derive(Clone, Debug)]
pub struct AppRule {
    pub name_lower: String,
    pub path_lower: String,
}

impl BlockingRules {
    pub fn from_config(config: &BlockingConfig) -> Self {
        let apps = config
            .apps
            .iter()
            .filter(|app| app.enabled)
            .filter_map(|app| {
                let name_lower = app.name.trim().to_lowercase();
                let path_lower = app.path.trim().to_lowercase();
                if name_lower.is_empty() && path_lower.is_empty() {
                    None
                } else {
                    Some(AppRule {
                        name_lower,
                        path_lower,
                    })
                }
            })
            .collect();
        Self {
            fullscreen: config.fullscreen,
            apps,
        }
    }

    pub fn matches(&self, process_name: &str, process_path: &str) -> bool {
        let name = process_name.to_lowercase();
        let path = process_path.to_lowercase();
        self.apps.iter().any(|rule| {
            (!rule.name_lower.is_empty() && rule.name_lower == name)
                || (!rule.path_lower.is_empty() && rule.path_lower == path)
        })
    }
}

static RULES: OnceLock<RwLock<BlockingRules>> = OnceLock::new();
static MONITOR_TID: AtomicU32 = AtomicU32::new(0);

fn rules_cell() -> &'static RwLock<BlockingRules> {
    RULES.get_or_init(|| RwLock::new(BlockingRules::default()))
}

pub fn set_rules(rules: BlockingRules) {
    if let Ok(mut guard) = rules_cell().write() {
        *guard = rules;
    }
    refresh_now();
}

pub fn refresh_now() {
    let tid = MONITOR_TID.load(Ordering::Acquire);
    if tid != 0 {
        unsafe {
            let _ = PostThreadMessageW(tid, WM_APP_MONITOR_REFRESH, WPARAM(0), LPARAM(0));
        }
    }
}

pub fn start() {
    let _ = std::thread::Builder::new()
        .name("SideWheel.Foreground".into())
        .spawn(|| {
            let tid = unsafe { windows::Win32::System::Threading::GetCurrentThreadId() };
            MONITOR_TID.store(tid, Ordering::Release);
            // Create the thread message queue before any hook callback can post to it.
            let mut msg = MSG::default();
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::PeekMessageW(
                    &mut msg,
                    None,
                    0,
                    0,
                    windows::Win32::UI::WindowsAndMessaging::PM_NOREMOVE,
                );
            }
            let hook = unsafe {
                SetWinEventHook(
                    EVENT_SYSTEM_FOREGROUND,
                    EVENT_SYSTEM_FOREGROUND,
                    None,
                    Some(win_event_proc),
                    0,
                    0,
                    WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                )
            };
            unsafe {
                let _ = SetTimer(None, 2, 200, None);
            }
            compute_and_publish();
            loop {
                let result = unsafe { GetMessageW(&mut msg, None, 0, 0) };
                if result.0 <= 0 || msg.message == WM_QUIT {
                    break;
                }
                if msg.message == WM_TIMER || msg.message == WM_APP_MONITOR_REFRESH {
                    compute_and_publish();
                }
            }
            if !hook.0.is_null() {
                unsafe {
                    let _ = UnhookWinEvent(hook);
                }
            }
        });
}

unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    _event: u32,
    _hwnd: HWND,
    _id_object: i32,
    _id_child: i32,
    _thread_id: u32,
    _time: u32,
) {
    let tid = MONITOR_TID.load(Ordering::Acquire);
    if tid != 0 {
        unsafe {
            let _ = PostThreadMessageW(tid, WM_APP_MONITOR_REFRESH, WPARAM(0), LPARAM(0));
        }
    }
}

fn compute_and_publish() {
    let foreground = unsafe { GetForegroundWindow() };
    let current_pid = std::process::id();
    if foreground.0.is_null() {
        publish_block_snapshot(BlockSnapshot {
            updated_ms: now_ms(),
            ..Default::default()
        });
        return;
    }

    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(foreground, Some(&mut pid));
    }
    let foreground_is_self = pid == current_pid;
    let (process_name, process_path) = if foreground_is_self {
        (String::new(), String::new())
    } else {
        process_identity(pid)
    };

    let rules = rules_cell()
        .read()
        .map(|r| r.clone())
        .unwrap_or_default();
    let blocked_app = !foreground_is_self && rules.matches(&process_name, &process_path);
    let fullscreen_monitor = if !foreground_is_self && rules.fullscreen {
        fullscreen_monitor_of(foreground).map(|m| m.0 as isize).unwrap_or(0)
    } else {
        0
    };

    publish_block_snapshot(BlockSnapshot {
        blocked_app,
        fullscreen: fullscreen_monitor != 0,
        fullscreen_monitor,
        foreground_hwnd: foreground.0 as isize,
        updated_ms: now_ms(),
    });
}

pub fn process_identity(pid: u32) -> (String, String) {
    if pid == 0 {
        return (String::new(), String::new());
    }
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return (String::new(), String::new());
        };
        let mut buffer = [0u16; 1024];
        let mut size = buffer.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut size,
        )
        .is_ok();
        let _ = CloseHandle(handle);
        if !ok || size == 0 {
            return (String::new(), String::new());
        }
        let path = String::from_utf16_lossy(&buffer[..size as usize]);
        let name = std::path::Path::new(&path)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        (name, path)
    }
}

pub fn window_process_identity(hwnd: HWND) -> (u32, String, String) {
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    let (name, path) = process_identity(pid);
    (pid, name, path)
}

fn class_name(hwnd: HWND) -> String {
    let mut buffer = [0u16; 128];
    let len = unsafe { GetClassNameW(hwnd, &mut buffer) };
    if len <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buffer[..len as usize])
}

pub fn covers_monitor(window: &RECT, monitor: &RECT) -> bool {
    (window.left - monitor.left).abs() <= FULLSCREEN_TOLERANCE
        && (window.top - monitor.top).abs() <= FULLSCREEN_TOLERANCE
        && (window.right - monitor.right).abs() <= FULLSCREEN_TOLERANCE
        && (window.bottom - monitor.bottom).abs() <= FULLSCREEN_TOLERANCE
}

fn fullscreen_monitor_of(hwnd: HWND) -> Option<windows::Win32::Graphics::Gdi::HMONITOR> {
    let class = class_name(hwnd);
    if matches!(
        class.as_str(),
        "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
    ) {
        return None;
    }
    unsafe {
        if IsIconic(hwnd).as_bool() || IsZoomed(hwnd).as_bool() {
            return None;
        }
    }

    let mut bounds = RECT::default();
    let dwm_ok = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut bounds as *mut RECT as *mut c_void,
            std::mem::size_of::<RECT>() as u32,
        )
        .is_ok()
    };
    if !dwm_ok && unsafe { GetWindowRect(hwnd, &mut bounds) }.is_err() {
        return None;
    }

    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    if monitor.0.is_null() {
        return None;
    }
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        return None;
    }
    if covers_monitor(&bounds, &info.rcMonitor) {
        Some(monitor)
    } else {
        None
    }
}

/// Used by the wheel timer to cancel an open wheel when the foreground app
/// becomes blocked. Stale snapshots do not block UI-side cancellation.
pub fn blocked_at(cursor: POINT) -> bool {
    let snapshot = input_shared::read_block_snapshot();
    if now_ms().saturating_sub(snapshot.updated_ms) > 2000 {
        return false;
    }
    if snapshot.blocked_app {
        return true;
    }
    if snapshot.fullscreen && snapshot.fullscreen_monitor != 0 {
        let monitor = unsafe { MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST) };
        return monitor.0 as isize == snapshot.fullscreen_monitor;
    }
    false
}

pub fn foreground_changed() -> bool {
    let snapshot = input_shared::read_block_snapshot();
    if snapshot.foreground_hwnd == 0 || now_ms().saturating_sub(snapshot.updated_ms) > 2000 {
        return false;
    }
    let current = unsafe { GetForegroundWindow() };
    current.0 as isize != snapshot.foreground_hwnd
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fullscreen_bounds_use_small_tolerance() {
        let monitor = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        let exact = monitor;
        assert!(covers_monitor(&exact, &monitor));
        let slightly_inset = RECT {
            left: 1,
            top: -1,
            right: 1921,
            bottom: 1081,
        };
        assert!(covers_monitor(&slightly_inset, &monitor));
        let maximized_work_area = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        assert!(!covers_monitor(&maximized_work_area, &monitor));
    }

    #[test]
    fn blacklist_matches_name_or_path_case_insensitively() {
        let rules = BlockingRules {
            fullscreen: false,
            apps: vec![AppRule {
                name_lower: "chrome.exe".into(),
                path_lower: String::new(),
            }],
        };
        assert!(rules.matches("Chrome.exe", r"C:\Program Files\Google\Chrome\chrome.exe"));
        assert!(!rules.matches("notepad.exe", r"C:\Windows\notepad.exe"));
    }
}
