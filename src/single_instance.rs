use crate::win::{SETTINGS_CLASS, WM_APP_SHOW_SETTINGS, hwnd, to_wide};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, LPARAM, WPARAM,
};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW};
use windows::core::PCWSTR;

const MUTEX_NAME: &str = r"Local\SideWheel.SingleInstance";

pub struct SingleInstance {
    handle: HANDLE,
}

impl Drop for SingleInstance {
    fn drop(&mut self) {
        if !self.handle.0.is_null() {
            unsafe {
                let _ = CloseHandle(self.handle);
            }
        }
    }
}

pub enum Acquire {
    First(SingleInstance),
    AlreadyRunning,
}

pub fn acquire() -> Result<Acquire, String> {
    let name = to_wide(MUTEX_NAME);
    unsafe {
        let handle = CreateMutexW(None, false, PCWSTR(name.as_ptr()))
            .map_err(|e| format!("创建单实例互斥量失败：{e}"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = CloseHandle(handle);
            Ok(Acquire::AlreadyRunning)
        } else {
            Ok(Acquire::First(SingleInstance { handle }))
        }
    }
}

/// Ask the running instance to surface its settings window. The first instance
/// creates that window before entering its message loop, so retry briefly for
/// the launch race.
pub fn activate_existing() -> bool {
    let class = to_wide(SETTINGS_CLASS);
    for _ in 0..15 {
        unsafe {
            let found = FindWindowW(PCWSTR(class.as_ptr()), PCWSTR::null());
            if let Ok(window) = found
                && !window.0.is_null()
            {
                let _ = PostMessageW(
                    Some(hwnd(window.0 as isize)),
                    WM_APP_SHOW_SETTINGS,
                    WPARAM(0),
                    LPARAM(0),
                );
                return true;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    false
}
