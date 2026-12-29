use crate::config::{AppConfig, save};
use crate::foreground::{self, BlockingRules};
use crate::{autostart, input_shared, logging, plugins, tray};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use windows::Win32::Foundation::{HWND, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    BM_SETCHECK, IsIconic, MB_ICONERROR, MB_OK, MessageBoxW, PostQuitMessage,
    SW_RESTORE, SW_SHOWNORMAL, SendMessageW, SetForegroundWindow, SetWindowTextW, ShowWindow,
    WM_APP,
};
use windows::core::PCWSTR;

pub const SETTINGS_CLASS: &str = "SideWheel.Settings";
pub const TRAY_CLASS: &str = "SideWheel.Tray";

pub const WM_APP_TRAY: u32 = WM_APP + 10;
pub const WM_APP_SHOW_SETTINGS: u32 = WM_APP + 20;

pub const TRAY_UID: u32 = 1;

// Tray menu commands.
pub const CMD_OPEN_SETTINGS: u32 = 201;
pub const CMD_TOGGLE_ENABLED: u32 = 202;
pub const CMD_TOGGLE_AUTOSTART: u32 = 203;
pub const CMD_EXIT: u32 = 204;

// Settings window controls.
pub const ID_INFO_LABEL: u32 = 100;
pub const ID_OPEN_FOLDER: u32 = 101;
pub const ID_EXIT: u32 = 103;

pub struct AppState {
    pub config: AppConfig,
    pub config_path: PathBuf,
    pub log_path: PathBuf,
    pub settings_hwnd: isize,
    pub tray_hwnd: isize,
    pub tray_icon: isize,
    pub tray_added: bool,
    pub exiting: bool,
    pub background_brush: isize,
    pub autostart_check: isize,
    pub info_label: isize,
    pub status_label: isize,
}

static STATE: OnceLock<Mutex<AppState>> = OnceLock::new();

pub fn init_state(state: AppState) {
    let _ = STATE.set(Mutex::new(state));
}

pub fn state() -> &'static Mutex<AppState> {
    STATE.get().expect("application state not initialized")
}

pub fn hwnd(value: isize) -> HWND {
    HWND(value as *mut core::ffi::c_void)
}

pub fn hwnd_isize(value: HWND) -> isize {
    value.0 as isize
}

pub fn to_wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn loword(value: isize) -> u32 {
    (value as usize & 0xFFFF) as u32
}

pub fn show_settings() {
    let handle = {
        let st = state().lock().unwrap_or_else(|e| e.into_inner());
        st.settings_hwnd
    };
    if handle == 0 {
        return;
    }
    unsafe {
        let h = hwnd(handle);
        if IsIconic(h).as_bool() {
            let _ = ShowWindow(h, SW_RESTORE);
        } else {
            let _ = ShowWindow(h, SW_SHOWNORMAL);
        }
        let _ = SetForegroundWindow(h);
    }
    sync_autostart_checkbox();
    update_settings_view();
    crate::settings::reload_from_state();
}

pub fn sync_autostart_checkbox() {
    let (handle, enabled) = {
        let st = state().lock().unwrap_or_else(|e| e.into_inner());
        (st.autostart_check, st.config.autostart)
    };
    if handle != 0 {
        unsafe {
            let _ = SendMessageW(
                hwnd(handle),
                BM_SETCHECK,
                Some(WPARAM(if enabled { 1 } else { 0 })),
                None,
            );
        }
    }
}

pub fn update_settings_view() {
    let (info_handle, status_handle, config_path, log_path, enabled, autostart_enabled) = {
        let st = state().lock().unwrap_or_else(|e| e.into_inner());
        (
            st.info_label,
            st.status_label,
            st.config_path.clone(),
            st.log_path.clone(),
            st.config.enabled,
            st.config.autostart,
        )
    };

    if info_handle != 0 {
        let text = format!(
            "版本 {}\r\n\r\n配置文件：\r\n{}\r\n\r\n日志文件：\r\n{}\r\n\r\n当前阶段：原生骨架与常驻基线（阶段 1）。轮盘触发、动作引擎与插件系统将在后续阶段接入。",
            env!("CARGO_PKG_VERSION"),
            config_path.display(),
            log_path.display()
        );
        set_text(info_handle, &text);
    }

    if status_handle != 0 {
        let text = format!(
            "状态：托盘已就绪  ·  配置已加载  ·  轮盘{}  ·  开机自启{}",
            if enabled { "已启用" } else { "已暂停" },
            if autostart_enabled { "已开启" } else { "未开启" }
        );
        set_text(status_handle, &text);
    }
}

fn set_text(handle: isize, text: &str) {
    let wide = to_wide(text);
    unsafe {
        let _ = SetWindowTextW(hwnd(handle), PCWSTR(wide.as_ptr()));
    }
}

pub fn set_wheel_enabled(enabled: bool) -> Result<(), String> {
    input_shared::set_enabled(enabled);
    if !enabled {
        crate::wheel::cancel();
    }
    let (path, snapshot) = {
        let mut st = state().lock().unwrap_or_else(|e| e.into_inner());
        st.config.enabled = enabled;
        (st.config_path.clone(), st.config.clone())
    };
    save(&path, &snapshot)?;
    logging::info(&format!("wheel enabled set to {enabled}"));
    tray::refresh_tray_tooltip();
    update_settings_view();
    Ok(())
}

/// Push runtime-relevant config values to the hook, foreground monitor and
/// plugin registry. Call after the user saves any setting that affects them.
pub fn apply_runtime_config() {
    let (enabled, chord_ms, blocking, plugin_config) = {
        let st = state().lock().unwrap_or_else(|e| e.into_inner());
        (
            st.config.enabled,
            st.config.trigger.chord_window_ms,
            st.config.blocking.clone(),
            st.config.plugins.clone(),
        )
    };
    input_shared::set_enabled(enabled);
    input_shared::set_chord_window_ms(chord_ms);
    crate::input_hook::set_chord_window_ms(chord_ms);
    foreground::set_rules(BlockingRules::from_config(&blocking));
    plugins::rebuild(&plugin_config);
    tray::refresh_tray_tooltip();
    update_settings_view();
}

pub fn set_autostart(enabled: bool) -> Result<(), String> {
    autostart::set_enabled(enabled)?;
    let (path, snapshot) = {
        let mut st = state().lock().unwrap_or_else(|e| e.into_inner());
        st.config.autostart = enabled;
        (st.config_path.clone(), st.config.clone())
    };
    save(&path, &snapshot)?;
    logging::info(&format!("autostart set to {enabled}"));
    sync_autostart_checkbox();
    update_settings_view();
    Ok(())
}

pub fn open_config_folder() {
    let folder = {
        let st = state().lock().unwrap_or_else(|e| e.into_inner());
        st.config_path
            .parent()
            .map(PathBuf::from)
            .unwrap_or_else(crate::config::app_data_dir)
    };
    if let Err(error) = std::fs::create_dir_all(&folder) {
        logging::error(&format!("create config folder failed: {error}"));
        show_error("SideWheel", &format!("无法创建配置目录：\n{error}"));
        return;
    }
    if let Err(error) = std::process::Command::new("explorer.exe").arg(&folder).spawn() {
        logging::error(&format!("open config folder failed: {error}"));
        show_error("SideWheel", &format!("无法打开配置目录：\n{error}"));
    }
}

pub fn request_exit() {
    let (settings, tray_window, already_exiting) = {
        let mut st = state().lock().unwrap_or_else(|e| e.into_inner());
        if st.exiting {
            (0, 0, true)
        } else {
            st.exiting = true;
            (st.settings_hwnd, st.tray_hwnd, false)
        }
    };
    if already_exiting {
        return;
    }
    logging::info("exit requested");
    unsafe {
        if settings != 0 {
            let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(hwnd(settings));
        }
        if tray_window != 0 {
            let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(hwnd(tray_window));
        }
        PostQuitMessage(0);
    }
}

pub fn show_error(title: &str, message: &str) {
    let title_w = to_wide(title);
    let message_w = to_wide(message);
    unsafe {
        let _ = MessageBoxW(
            None,
            PCWSTR(message_w.as_ptr()),
            PCWSTR(title_w.as_ptr()),
            MB_OK | MB_ICONERROR,
        );
    }
}
