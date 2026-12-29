#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod actions;
mod autostart;
mod chord_fsm;
mod config;
mod foreground;
mod inject;
mod input_hook;
mod input_shared;
mod logging;
mod plugins;
mod settings;
mod single_instance;
mod tray;
mod wheel;
mod wheel_math;
mod win;

use single_instance::Acquire;
use windows::Win32::Foundation::{COLORREF, HINSTANCE};
use windows::Win32::Graphics::Gdi::CreateSolidBrush;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{ICC_TAB_CLASSES, INITCOMMONCONTROLSEX, InitCommonControlsEx};
use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, GetMessageW, MSG, TranslateMessage};

fn main() {
    let log_path = logging::init();
    logging::info(&format!("SideWheel {} starting", env!("CARGO_PKG_VERSION")));

    let autostart_launch = std::env::args_os().any(|arg| arg == "--autostart");

    let _instance_guard = match single_instance::acquire() {
        Ok(Acquire::First(guard)) => guard,
        Ok(Acquire::AlreadyRunning) => {
            let activated = single_instance::activate_existing();
            logging::info(&format!(
                "second instance detected; existing window activated={activated}"
            ));
            return;
        }
        Err(error) => {
            logging::error(&error);
            win::show_error("SideWheel", &format!("启动失败：\n{error}"));
            return;
        }
    };

    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let icce = INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_TAB_CLASSES,
        };
        let _ = InitCommonControlsEx(&icce);
    }

    let config_path = config::config_path();
    let mut cfg = config::load_or_default(&config_path);
    cfg.autostart = autostart::is_enabled();
    if let Err(error) = config::save(&config_path, &cfg) {
        logging::error(&format!("save reconciled config failed: {error}"));
    }

    win::init_state(win::AppState {
        config: cfg,
        config_path: config_path.clone(),
        log_path,
        settings_hwnd: 0,
        tray_hwnd: 0,
        tray_icon: 0,
        tray_added: false,
        exiting: false,
        background_brush: 0,
        autostart_check: 0,
        info_label: 0,
        status_label: 0,
    });

    let hinstance = match unsafe { GetModuleHandleW(None) } {
        Ok(module) => HINSTANCE(module.0),
        Err(error) => {
            logging::error(&format!("GetModuleHandleW failed: {error}"));
            win::show_error("SideWheel", &format!("启动失败：\n{error}"));
            return;
        }
    };

    let background = unsafe { CreateSolidBrush(COLORREF(0x00F0F0F0)) };
    if background.0.is_null() {
        logging::error("CreateSolidBrush failed");
        win::show_error("SideWheel", "启动失败：无法创建窗口背景画刷");
        return;
    }
    {
        let mut st = win::state().lock().unwrap_or_else(|e| e.into_inner());
        st.background_brush = background.0 as isize;
    }

    if let Err(error) = settings::register_class(hinstance, background) {
        logging::error(&error);
        win::show_error("SideWheel", &format!("启动失败：\n{error}"));
        return;
    }
    if let Err(error) = tray::register_class(hinstance, background) {
        logging::error(&error);
        win::show_error("SideWheel", &format!("启动失败：\n{error}"));
        return;
    }

    // Build the action registry (built-ins + enabled plugins) before any UI.
    win::apply_runtime_config();

    let tray_hwnd = match tray::create_window(hinstance) {
        Ok(handle) => handle,
        Err(error) => {
            logging::error(&error);
            win::show_error("SideWheel", &format!("启动失败：\n{error}"));
            return;
        }
    };
    {
        let mut st = win::state().lock().unwrap_or_else(|e| e.into_inner());
        st.tray_hwnd = win::hwnd_isize(tray_hwnd);
    }

    if let Err(error) = wheel::init(hinstance) {
        logging::error(&format!("wheel init failed: {error}"));
        win::show_error("SideWheel", &format!("轮盘初始化失败：\n{error}"));
    }

    let settings_hwnd = match settings::create_window(hinstance) {
        Ok(handle) => handle,
        Err(error) => {
            logging::error(&error);
            win::show_error("SideWheel", &format!("启动失败：\n{error}"));
            return;
        }
    };
    {
        let mut st = win::state().lock().unwrap_or_else(|e| e.into_inner());
        st.settings_hwnd = win::hwnd_isize(settings_hwnd);
    }

    foreground::start();
    if let Err(error) = input_hook::start() {
        logging::error(&error);
        win::show_error("SideWheel", &format!("输入钩子初始化失败：\n{error}"));
    }

    let mut tray_ok = true;
    if let Err(error) = tray::add_tray_icon(hinstance) {
        tray_ok = false;
        logging::error(&format!("add tray icon failed: {error}"));
        win::show_error("SideWheel", &format!("托盘图标创建失败：\n{error}"));
    }

    logging::info(&format!(
        "started: config={}, autostart_launch={autostart_launch}, tray={tray_ok}, pid={}",
        config_path.display(),
        std::process::id()
    ));

    if !autostart_launch || !tray_ok {
        win::show_settings();
    }

    unsafe {
        let mut message = MSG::default();
        loop {
            let result = GetMessageW(&mut message, None, 0, 0);
            if result.0 == 0 || result.0 == -1 {
                break;
            }
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }

    input_hook::stop();
    wheel::shutdown();
    logging::info("stopped");
}
