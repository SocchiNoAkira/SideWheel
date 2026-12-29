use crate::win::{
    self, CMD_EXIT, CMD_OPEN_SETTINGS, CMD_TOGGLE_AUTOSTART, CMD_TOGGLE_ENABLED, TRAY_CLASS,
    TRAY_UID, WM_APP_TRAY, hwnd, loword, state, to_wide,
};
use std::sync::OnceLock;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CS_HREDRAW, CS_VREDRAW, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
    DestroyMenu, GetCursorPos, IDC_ARROW, LoadCursorW, LoadIconW, MF_CHECKED, MF_SEPARATOR,
    MF_STRING, MF_UNCHECKED, PostMessageW, PostQuitMessage, RegisterClassExW,
    RegisterWindowMessageW, SetForegroundWindow, TPM_BOTTOMALIGN, TPM_RIGHTBUTTON,
    TrackPopupMenuEx, WM_COMMAND, WM_DESTROY, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_NULL,
    WM_RBUTTONUP, WNDCLASSEXW, WINDOW_EX_STYLE, WS_OVERLAPPED,
};
use windows::core::PCWSTR;

static TASKBAR_CREATED: OnceLock<u32> = OnceLock::new();

pub fn register_class(hinstance: HINSTANCE, background: windows::Win32::Graphics::Gdi::HBRUSH) -> Result<(), String> {
    let class_name = to_wide(TRAY_CLASS);
    let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.map_err(|e| format!("加载光标失败：{e}"))?;
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(tray_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: Default::default(),
        hCursor: cursor,
        hbrBackground: background,
        lpszMenuName: PCWSTR::null(),
        lpszClassName: PCWSTR(class_name.as_ptr()),
        hIconSm: Default::default(),
    };
    unsafe {
        if RegisterClassExW(&wc) == 0 {
            let error = windows::Win32::Foundation::GetLastError();
            return Err(format!("注册托盘窗口类失败（错误码 {}）", error.0));
        }
    }
    Ok(())
}

pub fn create_window(hinstance: HINSTANCE) -> Result<HWND, String> {
    let class_name = to_wide(TRAY_CLASS);
    let title = to_wide("SideWheel Tray");
    unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinstance),
            None,
        )
        .map_err(|e| format!("创建托盘窗口失败：{e}"))
    }
}

fn tooltip_text() -> String {
    let enabled = {
        let st = state().lock().unwrap_or_else(|e| e.into_inner());
        st.config.enabled
    };
    if enabled {
        "SideWheel 侧键轮盘 — 已启用".to_string()
    } else {
        "SideWheel 侧键轮盘 — 已暂停".to_string()
    }
}

fn make_nid(hwnd_value: HWND, flags: u32, icon: isize, tooltip: &str) -> NOTIFYICONDATAW {
    let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd_value;
    nid.uID = TRAY_UID;
    nid.uFlags = windows::Win32::UI::Shell::NOTIFY_ICON_DATA_FLAGS(flags);
    nid.uCallbackMessage = WM_APP_TRAY;
    nid.hIcon = windows::Win32::UI::WindowsAndMessaging::HICON(icon as *mut core::ffi::c_void);
    let tip: Vec<u16> = tooltip.encode_utf16().take(127).collect();
    nid.szTip[..tip.len()].copy_from_slice(&tip);
    nid
}

pub fn add_tray_icon(hinstance: HINSTANCE) -> Result<(), String> {
    let (tray_hwnd, already) = {
        let st = state().lock().unwrap_or_else(|e| e.into_inner());
        (st.tray_hwnd, st.tray_added)
    };
    if tray_hwnd == 0 {
        return Err("托盘窗口尚未创建".into());
    }
    if already {
        return Ok(());
    }

    let icon = unsafe {
        LoadIconW(
            Some(hinstance),
            PCWSTR(std::ptr::without_provenance::<u16>(1)),
        )
            .or_else(|_| LoadIconW(None, windows::Win32::UI::WindowsAndMessaging::IDI_APPLICATION))
            .unwrap_or_default()
    };
    let icon_isize = icon.0 as isize;
    let nid = make_nid(hwnd(tray_hwnd), (NIF_MESSAGE | NIF_ICON | NIF_TIP).0, icon_isize, &tooltip_text());
    let ok = unsafe { Shell_NotifyIconW(NIM_ADD, &nid) };
    if !ok.as_bool() {
        return Err("Shell_NotifyIconW(NIM_ADD) 失败".into());
    }
    {
        let mut st = state().lock().unwrap_or_else(|e| e.into_inner());
        st.tray_icon = icon_isize;
        st.tray_added = true;
    }
    Ok(())
}

pub fn remove_tray_icon() {
    let (tray_hwnd, added) = {
        let st = state().lock().unwrap_or_else(|e| e.into_inner());
        (st.tray_hwnd, st.tray_added)
    };
    if tray_hwnd == 0 || !added {
        return;
    }
    let nid = make_nid(hwnd(tray_hwnd), 0, 0, "");
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    }
    let mut st = state().lock().unwrap_or_else(|e| e.into_inner());
    st.tray_added = false;
}

pub fn refresh_tray_tooltip() {
    let (tray_hwnd, added) = {
        let st = state().lock().unwrap_or_else(|e| e.into_inner());
        (st.tray_hwnd, st.tray_added)
    };
    if tray_hwnd == 0 || !added {
        return;
    }
    let nid = make_nid(hwnd(tray_hwnd), NIF_TIP.0, 0, &tooltip_text());
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

pub fn show_balloon(title: &str, message: &str) {
    let (tray_hwnd, added) = {
        let st = state().lock().unwrap_or_else(|e| e.into_inner());
        (st.tray_hwnd, st.tray_added)
    };
    if tray_hwnd == 0 || !added {
        return;
    }
    let mut nid = make_nid(hwnd(tray_hwnd), NIF_INFO.0, 0, "");
    let title_units: Vec<u16> = title.encode_utf16().take(63).collect();
    let message_units: Vec<u16> = message.encode_utf16().take(255).collect();
    nid.szInfoTitle[..title_units.len()].copy_from_slice(&title_units);
    nid.szInfo[..message_units.len()].copy_from_slice(&message_units);
    nid.dwInfoFlags = NIIF_INFO;
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

fn show_tray_menu(tray_hwnd: HWND) {
    let (enabled, autostart) = {
        let st = state().lock().unwrap_or_else(|e| e.into_inner());
        (st.config.enabled, st.config.autostart)
    };
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        let open = to_wide("打开设置");
        let toggle = to_wide(if enabled { "暂停轮盘" } else { "启用轮盘" });
        let auto = to_wide("开机自启动");
        let exit = to_wide("退出 SideWheel");
        let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN_SETTINGS as usize, PCWSTR(open.as_ptr()));
        let _ = AppendMenuW(
            menu,
            MF_STRING | if enabled { MF_CHECKED } else { MF_UNCHECKED },
            CMD_TOGGLE_ENABLED as usize,
            PCWSTR(toggle.as_ptr()),
        );
        let _ = AppendMenuW(
            menu,
            MF_STRING | if autostart { MF_CHECKED } else { MF_UNCHECKED },
            CMD_TOGGLE_AUTOSTART as usize,
            PCWSTR(auto.as_ptr()),
        );
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, CMD_EXIT as usize, PCWSTR(exit.as_ptr()));

        let mut point = POINT::default();
        let _ = GetCursorPos(&mut point);
        let _ = SetForegroundWindow(tray_hwnd);
        let _ = TrackPopupMenuEx(
            menu,
            (TPM_RIGHTBUTTON | TPM_BOTTOMALIGN).0,
            point.x,
            point.y,
            tray_hwnd,
            None,
        );
        let _ = PostMessageW(Some(tray_hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
    }
}

fn handle_tray_command(id: u32) {
    match id {
        CMD_OPEN_SETTINGS => win::show_settings(),
        CMD_TOGGLE_ENABLED => {
            let current = {
                let st = state().lock().unwrap_or_else(|e| e.into_inner());
                st.config.enabled
            };
            if let Err(error) = win::set_wheel_enabled(!current) {
                win::show_error("SideWheel", &format!("切换轮盘启用状态失败：\n{error}"));
            }
        }
        CMD_TOGGLE_AUTOSTART => {
            let current = {
                let st = state().lock().unwrap_or_else(|e| e.into_inner());
                st.config.autostart
            };
            if let Err(error) = win::set_autostart(!current) {
                win::show_error("SideWheel", &format!("切换开机自启动失败：\n{error}"));
            }
        }
        CMD_EXIT => win::request_exit(),
        _ => {}
    }
}

unsafe extern "system" fn tray_proc(
    hwnd_value: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let taskbar_created = *TASKBAR_CREATED
        .get_or_init(|| unsafe { RegisterWindowMessageW(PCWSTR(to_wide("TaskbarCreated").as_ptr())) });

    if message == taskbar_created && taskbar_created != 0 {
        {
            let mut st = state().lock().unwrap_or_else(|e| e.into_inner());
            st.tray_added = false;
        }
        if let Ok(hinstance) = unsafe {
            windows::Win32::System::LibraryLoader::GetModuleHandleW(None)
                .map(|m| HINSTANCE(m.0))
        } && let Err(error) = add_tray_icon(hinstance)
        {
            crate::logging::error(&format!("re-add tray icon failed: {error}"));
        }
        return LRESULT(0);
    }

    match message {
        WM_APP_TRAY => {
            let event = loword(lparam.0);
            if event == WM_LBUTTONUP || event == WM_LBUTTONDBLCLK {
                win::show_settings();
            } else if event == WM_RBUTTONUP {
                show_tray_menu(hwnd_value);
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = loword(wparam.0 as isize);
            handle_tray_command(id);
            LRESULT(0)
        }
        WM_DESTROY => {
            remove_tray_icon();
            {
                let mut st = state().lock().unwrap_or_else(|e| e.into_inner());
                st.tray_hwnd = 0;
            }
            unsafe {
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd_value, message, wparam, lparam) },
    }
}
