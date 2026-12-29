use crate::actions::{self, ActionDef, ParamDef, ParamKind};
use crate::config::{
    AppConfig, BlockedApp, MAX_ITEMS, MIN_ITEMS, WheelItem, save,
};
use crate::foreground;
use crate::input_shared::WM_APP_PREVIEW_DONE;
use crate::plugins::{self, PluginInfo};
use crate::wheel;
use crate::win::{
    self, ID_EXIT, ID_INFO_LABEL, ID_OPEN_FOLDER,
    SETTINGS_CLASS, WM_APP_SHOW_SETTINGS, hwnd, hwnd_isize, loword, state,
    to_wide,
};
use serde_json::{Map, Value};
use std::cell::RefCell;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicIsize, Ordering};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, DEFAULT_CHARSET, DEFAULT_GUI_FONT,
    DEFAULT_PITCH, FF_DONTCARE, GetDC, GetPixel, GetStockObject, HBRUSH, HDC, InvalidateRect,
    NULL_BRUSH, OPAQUE, OUT_DEFAULT_PRECIS, RDW_ALLCHILDREN, RDW_ERASE, RDW_INVALIDATE,
    RDW_UPDATENOW, RedrawWindow, ReleaseDC, SetBkColor, SetBkMode, SetTextColor,
};
use windows::Win32::System::SystemServices::SS_LEFT;
use windows::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_HIDEREADONLY, OFN_NOCHANGEDIR,
    OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows::Win32::UI::Controls::{
    NMHDR, TCIF_TEXT, TCITEMW, TCM_GETCURSEL, TCM_INSERTITEMW, TCM_SETCURSEL, TCN_SELCHANGE,
};
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForSystem, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows::Win32::UI::WindowsAndMessaging::{
    BM_GETCHECK, BM_SETCHECK, BS_AUTOCHECKBOX, BS_PUSHBUTTON, CB_ADDSTRING, CB_GETCOUNT,
    CB_GETCURSEL, CB_GETLBTEXT, CB_GETLBTEXTLEN, CB_RESETCONTENT, CB_SETCURSEL, CS_HREDRAW,
    CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, GetForegroundWindow,
    GetSystemMetrics, GetWindowTextW, HICON, HMENU, IDC_ARROW, IDI_APPLICATION, KillTimer,
    LB_ADDSTRING, LB_GETCURSEL, LB_GETTEXT, LB_GETTEXTLEN, LB_RESETCONTENT, LB_SETCURSEL,
    LoadCursorW, LoadIconW, MB_ICONERROR, MB_ICONINFORMATION, MB_OK, MESSAGEBOX_STYLE,
    MessageBoxW, PostMessageW, RegisterClassExW, SM_CXSCREEN, SM_CYSCREEN, SW_HIDE, SW_SHOW,
    SendMessageW, SetWindowTextW, ShowWindow, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CLOSE,
    WM_COMMAND, WM_CREATE, WM_CTLCOLORSTATIC, WM_DESTROY, WM_NOTIFY, WM_SETFONT, WM_SETREDRAW,
    WM_TIMER, WNDCLASSEXW, WS_BORDER, WS_CAPTION, WS_CHILD, WS_MINIMIZEBOX, WS_OVERLAPPED,
    WS_SYSMENU, WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
};
use windows::core::{PCWSTR, PWSTR};

const CLIENT_W: i32 = 900;
const CLIENT_H: i32 = 596;

const TAB_ID: u32 = 200;
const TAB_COUNT: usize = 6;
const TIMER_CAPTURE: usize = 2;
const TIMER_RECORD: usize = 3;

const ID_ITEM_LIST: u32 = 1001;
const ID_ITEM_LABEL_EDIT: u32 = 1002;
const ID_ITEM_ICON_COMBO: u32 = 1003;
const ID_ITEM_ICON_PREVIEW: u32 = 1004;
const ID_ITEM_ACTION_INFO: u32 = 1005;
const ID_ITEM_HINT: u32 = 1006;
const ID_ITEM_ADD: u32 = 1010;
const ID_ITEM_DEL: u32 = 1011;
const ID_ITEM_UP: u32 = 1012;
const ID_ITEM_DOWN: u32 = 1013;

const ID_LIB_CATEGORY: u32 = 1100;
const ID_LIB_ACTIONS: u32 = 1101;
const ID_LIB_DETAIL: u32 = 1102;
const ID_LIB_ADD: u32 = 1103;
const ID_LIB_NOTE: u32 = 1104;

const ID_CHORD_EDIT: u32 = 1200;
const ID_DIAMETER_EDIT: u32 = 1201;
const ID_ENABLED_CHECK: u32 = 1202;

const ID_BLOCK_FULLSCREEN: u32 = 1300;
const ID_BLOCK_LIST: u32 = 1301;
const ID_BLOCK_CAPTURE: u32 = 1302;
const ID_BLOCK_BROWSE: u32 = 1303;
const ID_BLOCK_REMOVE: u32 = 1304;
const ID_BLOCK_NOTE: u32 = 1305;

const ID_PLUGIN_LIST: u32 = 1400;
const ID_PLUGIN_TOGGLE: u32 = 1401;
const ID_PLUGIN_RELOAD: u32 = 1402;
const ID_PLUGIN_OPEN: u32 = 1403;
const ID_PLUGIN_DETAIL: u32 = 1404;
const ID_PLUGIN_NOTE: u32 = 1405;

const ID_GENERAL_AUTOSTART: u32 = 1500;
const ID_GENERAL_INFO: u32 = 1501;
const ID_OPEN_PLUGIN_DIR: u32 = 1504;

const ID_PREVIEW: u32 = 1600;
const ID_PREVIEW_STATUS: u32 = 1601;
const ID_SAVE: u32 = 1602;
const ID_CLOSE: u32 = 1603;

const PARAM_BUTTON_BASE: u32 = 2000;
const WM_APP_DEFERRED: u32 = WM_APP + 90;

// Control message constants come from the `windows` crate (imported above) so a
// hand-typed hex value can never drift from the real definition.

const LBN_SELCHANGE: u32 = 1;
const CBN_SELCHANGE: u32 = 1;

const STATIC_LEFT: WINDOW_STYLE = WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | SS_LEFT.0);
const CHECKBOX_STYLE: WINDOW_STYLE = WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | BS_AUTOCHECKBOX as u32);
const BUTTON_STYLE: WINDOW_STYLE = WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | BS_PUSHBUTTON as u32);

thread_local! {
    static UI: RefCell<SettingsUi> = RefCell::new(SettingsUi::new());
    static DEFERRED: RefCell<Vec<DeferredAction>> = const { RefCell::new(Vec::new()) };
}

static TAB_HWND: AtomicIsize = AtomicIsize::new(0);

// Modal dialogs run a nested message loop. Executing them while `UI` is mutably
// borrowed makes Win32 notification messages silently disappear, which desyncs
// listbox selections from the cached indices. Queue them until the borrow ends.
enum DeferredAction {
    Message {
        title: String,
        text: String,
        style: MESSAGEBOX_STYLE,
    },
    PickBlockedExe,
    PickParamFile {
        param_index: usize,
    },
}

struct ParamControl {
    key: String,
    kind: ParamKind,
    label: isize,
    edit: isize,
    button: isize,
    button_kind: u8, // 1 = hotkey record, 2 = browse
}

struct Recording {
    param_index: usize,
    prev_down: HashSet<u16>,
}

struct SettingsUi {
    hwnd: isize,
    tab: isize,
    scale: f32,
    draft: AppConfig,
    current_page: usize,
    pages: [Vec<isize>; TAB_COUNT],

    item_list: isize,
    item_label: isize,
    item_icon: isize,
    item_icon_preview: isize,
    item_action_info: isize,
    item_hint: isize,
    param_controls: Vec<ParamControl>,
    item_index: Option<usize>,

    lib_category: isize,
    lib_actions: isize,
    lib_detail: isize,
    lib_note: isize,
    lib_action_list: Vec<ActionDef>,
    lib_categories: Vec<String>,

    chord_edit: isize,
    diameter_edit: isize,
    enabled_check: isize,

    block_fullscreen: isize,
    block_list: isize,
    block_note: isize,
    capture_remaining: u8,
    capture_timer: bool,

    plugin_list: isize,
    plugin_detail: isize,
    plugin_note: isize,

    autostart_check: isize,
    general_info: isize,

    preview_status: isize,

    font_body: isize,
    font_heading: isize,
    font_small: isize,
    font_icon: isize,

    recording: Option<Recording>,
    recording_timer: bool,
}

impl SettingsUi {
    fn new() -> Self {
        Self {
            hwnd: 0,
            tab: 0,
            scale: 1.0,
            draft: AppConfig::default(),
            current_page: 0,
            pages: Default::default(),
            item_list: 0,
            item_label: 0,
            item_icon: 0,
            item_icon_preview: 0,
            item_action_info: 0,
            item_hint: 0,
            param_controls: Vec::new(),
            item_index: None,
            lib_category: 0,
            lib_actions: 0,
            lib_detail: 0,
            lib_note: 0,
            lib_action_list: Vec::new(),
            lib_categories: Vec::new(),
            chord_edit: 0,
            diameter_edit: 0,
            enabled_check: 0,
            block_fullscreen: 0,
            block_list: 0,
            block_note: 0,
            capture_remaining: 0,
            capture_timer: false,
            plugin_list: 0,
            plugin_detail: 0,
            plugin_note: 0,
            autostart_check: 0,
            general_info: 0,
            preview_status: 0,
            font_body: 0,
            font_heading: 0,
            font_small: 0,
            font_icon: 0,
            recording: None,
            recording_timer: false,
        }
    }
}

// ---------------------------------------------------------------------------
// Registration / window creation
// ---------------------------------------------------------------------------

pub fn register_class(hinstance: HINSTANCE, background: HBRUSH) -> Result<(), String> {
    let class_name = to_wide(SETTINGS_CLASS);
    let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.map_err(|e| format!("加载光标失败：{e}"))?;
    let icon = load_app_icon(hinstance);
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(settings_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: icon,
        hCursor: cursor,
        hbrBackground: background,
        lpszMenuName: PCWSTR::null(),
        lpszClassName: PCWSTR(class_name.as_ptr()),
        hIconSm: icon,
    };
    unsafe {
        if RegisterClassExW(&wc) == 0 {
            let error = windows::Win32::Foundation::GetLastError();
            return Err(format!("注册设置窗口类失败（错误码 {}）", error.0));
        }
    }
    Ok(())
}

fn load_app_icon(hinstance: HINSTANCE) -> HICON {
    unsafe {
        LoadIconW(
            Some(hinstance),
            PCWSTR(std::ptr::without_provenance::<u16>(1)),
        )
        .or_else(|_| LoadIconW(None, IDI_APPLICATION))
        .unwrap_or_default()
    }
}

pub fn create_window(hinstance: HINSTANCE) -> Result<HWND, String> {
    let class_name = to_wide(SETTINGS_CLASS);
    let title = to_wide("SideWheel 设置");
    let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
    let dpi = unsafe { GetDpiForSystem() };
    let scale = dpi as f32 / 96.0;
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: (CLIENT_W as f32 * scale).round() as i32,
        bottom: (CLIENT_H as f32 * scale).round() as i32,
    };
    unsafe {
        let _ = AdjustWindowRectExForDpi(&mut rect, style, false, WINDOW_EX_STYLE(0), dpi);
    }
    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;
    let (screen_w, screen_h) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    let x = ((screen_w - width) / 2).max(0);
    let y = ((screen_h - height) / 2).max(0);

    unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            style,
            x,
            y,
            width,
            height,
            None,
            None,
            Some(hinstance),
            None,
        )
        .map_err(|e| format!("创建设置窗口失败：{e}"))
    }
}

pub fn reload_from_state() {
    UI.with(|cell| {
        let mut ui = cell.borrow_mut();
        if ui.hwnd != 0 {
            ui.reload_from_state();
        }
    });
}

// ---------------------------------------------------------------------------
// Window procedure
// ---------------------------------------------------------------------------

unsafe extern "system" fn settings_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_CREATE => {
            UI.with(|cell| {
                let mut ui = cell.borrow_mut();
                ui.hwnd = hwnd_isize(window);
                ui.scale = unsafe { GetDpiForWindow(window) } as f32 / 96.0;
                ui.build_controls();
                ui.reload_from_state();
            });
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = loword(wparam.0 as isize);
            let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
            UI.with(|cell| {
                if let Ok(mut ui) = cell.try_borrow_mut() {
                    ui.on_command(id, code);
                }
            });
            LRESULT(0)
        }
        WM_NOTIFY => {
            let nm = lparam.0 as *const NMHDR;
            if !nm.is_null() {
                let nm = unsafe { &*nm };
                UI.with(|cell| {
                    if let Ok(mut ui) = cell.try_borrow_mut()
                        && nm.hwndFrom == hwnd(ui.tab)
                        && nm.code == TCN_SELCHANGE
                    {
                        let sel = unsafe { SendMessageW(hwnd(ui.tab), TCM_GETCURSEL, None, None).0 as usize };
                        ui.switch_page(sel.min(TAB_COUNT - 1));
                    }
                });
            }
            LRESULT(0)
        }
        WM_APP_PREVIEW_DONE => {
            let result = wheel::take_preview_result();
            UI.with(|cell| {
                if let Ok(ui) = cell.try_borrow()
                    && ui.preview_status != 0 {
                        set_text(ui.preview_status, &result);
                    }
            });
            LRESULT(0)
        }
        WM_APP_DEFERRED => {
            let actions = DEFERRED.with(|cell| std::mem::take(&mut *cell.borrow_mut()));
            for action in actions {
                match action {
                    DeferredAction::Message { title, text, style } => {
                        show_message(hwnd_isize(window), &title, &text, style);
                    }
                    DeferredAction::PickBlockedExe => {
                        if let Some(path) = pick_file(
                            hwnd_isize(window),
                            "选择要屏蔽的程序",
                            "可执行文件 (*.exe)\0*.exe\0所有文件 (*.*)\0*.*\0\0",
                        ) {
                            UI.with(|cell| {
                                cell.borrow_mut().add_blocked_app_from_path(&path);
                            });
                        }
                    }
                    DeferredAction::PickParamFile { param_index } => {
                        if let Some(path) = pick_file(hwnd_isize(window), "选择文件", "所有文件 (*.*)\0*.*\0\0") {
                            UI.with(|cell| {
                                cell.borrow_mut().apply_param_file(param_index, &path);
                            });
                        }
                    }
                }
            }
            LRESULT(0)
        }
        WM_TIMER => {
            let timer_id = wparam.0;
            UI.with(|cell| {
                if let Ok(mut ui) = cell.try_borrow_mut() {
                    ui.on_timer(timer_id);
                }
            });
            LRESULT(0)
        }
        WM_CTLCOLORSTATIC => {
            let hdc = HDC(wparam.0 as *mut core::ffi::c_void);
            // Transparent STATIC labels leave old glyphs behind when SetWindowTextW
            // shortens their text. Draw text with an opaque background sampled from
            // the tab control so updated labels erase cleanly without visible boxes.
            let tab = TAB_HWND.load(Ordering::Relaxed);
            let bg = if tab != 0 {
                unsafe {
                    let tab_hwnd = hwnd(tab);
                    let tab_dc = GetDC(Some(tab_hwnd));
                    let pixel = GetPixel(tab_dc, 4, 4);
                    let _ = ReleaseDC(Some(tab_hwnd), tab_dc);
                    pixel
                }
            } else {
                COLORREF(0x00F0F0F0)
            };
            unsafe {
                let _ = SetBkMode(hdc, OPAQUE);
                let _ = SetBkColor(hdc, bg);
                let _ = SetTextColor(hdc, COLORREF(0x00262626));
                let brush = GetStockObject(NULL_BRUSH);
                LRESULT(brush.0 as isize)
            }
        }
        WM_APP_SHOW_SETTINGS => {
            win::show_settings();
            LRESULT(0)
        }
        WM_CLOSE => {
            let exiting = {
                let st = state().lock().unwrap_or_else(|e| e.into_inner());
                st.exiting
            };
            if exiting {
                unsafe {
                    let _ = DestroyWindow(window);
                }
            } else {
                unsafe {
                    let _ = ShowWindow(window, SW_HIDE);
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            UI.with(|cell| {
                let mut ui = cell.borrow_mut();
                ui.stop_recording();
                if ui.capture_timer {
                    unsafe {
                        let _ = KillTimer(Some(window), TIMER_CAPTURE);
                    }
                    ui.capture_timer = false;
                }
                ui.hwnd = 0;
            });
            {
                let mut st = state().lock().unwrap_or_else(|e| e.into_inner());
                st.settings_hwnd = 0;
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

// ---------------------------------------------------------------------------
// Control construction
// ---------------------------------------------------------------------------

impl SettingsUi {
    fn s(&self, value: i32) -> i32 {
        (value as f32 * self.scale).round() as i32
    }

    fn hinstance() -> HINSTANCE {
        unsafe { windows::Win32::System::LibraryLoader::GetModuleHandleW(None) }
            .map(|m| HINSTANCE(m.0))
            .unwrap_or_default()
    }

    #[allow(clippy::too_many_arguments)]
    fn make(
        &self,
        page: usize,
        class: &str,
        text: &str,
        style: WINDOW_STYLE,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        id: u32,
        font: isize,
    ) -> isize {
        let hinstance = Self::hinstance();
        let class_w = to_wide(class);
        let text_w = to_wide(text);
        let control = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                PCWSTR(class_w.as_ptr()),
                PCWSTR(text_w.as_ptr()),
                style,
                self.s(x),
                self.s(y),
                self.s(w),
                self.s(h),
                Some(hwnd(self.hwnd)),
                Some(HMENU(id as *mut core::ffi::c_void)),
                Some(hinstance),
                None,
            )
        }
        .unwrap_or_default();
        if !control.0.is_null() {
            unsafe {
                let _ = SendMessageW(
                    control,
                    WM_SETFONT,
                    Some(WPARAM(font as usize)),
                    Some(LPARAM(1)),
                );
            }
        }
        let value = hwnd_isize(control);
        if page < TAB_COUNT {
            // Caller records into pages[page] via add_handle.
        }
        value
    }

    fn add_handle(&mut self, page: usize, handle: isize) {
        if handle != 0 && page < TAB_COUNT {
            self.pages[page].push(handle);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn label(&mut self, page: usize, text: &str, x: i32, y: i32, w: i32, h: i32, font: isize, id: u32) -> isize {
        let h = self.make(page, "STATIC", text, STATIC_LEFT, x, y, w, h, id, font);
        self.add_handle(page, h);
        h
    }

    #[allow(clippy::too_many_arguments)]
    fn button(&mut self, page: usize, text: &str, x: i32, y: i32, w: i32, h: i32, id: u32) -> isize {
        let handle = self.make(page, "BUTTON", text, BUTTON_STYLE, x, y, w, h, id, self.font_body);
        self.add_handle(page, handle);
        handle
    }

    #[allow(clippy::too_many_arguments)]
    fn checkbox(&mut self, page: usize, text: &str, x: i32, y: i32, w: i32, h: i32, id: u32) -> isize {
        let handle = self.make(page, "BUTTON", text, CHECKBOX_STYLE, x, y, w, h, id, self.font_body);
        self.add_handle(page, handle);
        handle
    }

    #[allow(clippy::too_many_arguments)]
    fn edit(&mut self, page: usize, text: &str, x: i32, y: i32, w: i32, h: i32, id: u32, multiline: bool) -> isize {
        let mut style = WS_CHILD.0 | WS_VISIBLE.0 | WS_BORDER.0 | WS_TABSTOP.0;
        if multiline {
            // ES_MULTILINE | ES_AUTOVSCROLL | ES_NOHIDESEL | ES_WANTRETURN
            style |= 0x0004 | 0x0040 | 0x0100 | 0x1000;
            style |= WS_VSCROLL.0;
        } else {
            style |= 0x0080; // ES_AUTOHSCROLL
        }
        let handle = self.make(page, "EDIT", text, WINDOW_STYLE(style), x, y, w, h, id, self.font_body);
        self.add_handle(page, handle);
        handle
    }

    fn listbox(&mut self, page: usize, x: i32, y: i32, w: i32, h: i32, id: u32) -> isize {
        let style = WS_CHILD.0 | WS_VISIBLE.0 | WS_BORDER.0 | WS_VSCROLL.0 | 0x0001 | 0x0100; // LBS_NOTIFY | LBS_NOINTEGRALHEIGHT
        let handle = self.make(page, "LISTBOX", "", WINDOW_STYLE(style), x, y, w, h, id, self.font_body);
        self.add_handle(page, handle);
        handle
    }

    fn combobox(&mut self, page: usize, x: i32, y: i32, w: i32, id: u32) -> isize {
        let style = WS_CHILD.0 | WS_VISIBLE.0 | WS_VSCROLL.0 | WS_TABSTOP.0 | 0x0003; // CBS_DROPDOWNLIST
        let handle = self.make(page, "COMBOBOX", "", WINDOW_STYLE(style), x, y, w, 220, id, self.font_body);
        self.add_handle(page, handle);
        handle
    }

    fn build_controls(&mut self) {
        self.font_heading = self.create_font(22, 600, "Microsoft YaHei UI");
        self.font_body = self.create_font(13, 400, "Microsoft YaHei UI");
        self.font_small = self.create_font(11, 400, "Microsoft YaHei UI");
        self.font_icon = self.create_font(22, 400, "Segoe MDL2 Assets");

        // Tab control.
        let tab = self.make(
            99,
            "SysTabControl32",
            "",
            WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | WS_TABSTOP.0),
            12,
            12,
            876,
            524,
            TAB_ID,
            self.font_body,
        );
        self.tab = tab;
        TAB_HWND.store(tab, Ordering::Relaxed);
        for (index, title) in ["轮盘", "功能库", "触发与外观", "屏蔽规则", "插件", "常规"].iter().enumerate() {
            let mut text = to_wide(title);
            let mut item: TCITEMW = unsafe { std::mem::zeroed() };
            item.mask = TCIF_TEXT;
            item.pszText = PWSTR(text.as_mut_ptr());
            unsafe {
                let _ = SendMessageW(
                    hwnd(tab),
                    TCM_INSERTITEMW,
                    Some(WPARAM(index)),
                    Some(LPARAM(&mut item as *mut TCITEMW as isize)),
                );
            }
        }

        self.build_page_wheel();
        self.build_page_library();
        self.build_page_trigger();
        self.build_page_blocking();
        self.build_page_plugins();
        self.build_page_general();

        // Global bottom bar (always visible).
        let preview = self.button(99, "预览轮盘", 30, 548, 140, 34, ID_PREVIEW);
        let preview_status = self.label(99, "预览不会执行动作；Esc 或右键取消。", 182, 556, 440, 24, self.font_small, ID_PREVIEW_STATUS);
        let save_btn = self.button(99, "保存并应用", 650, 548, 120, 34, ID_SAVE);
        let close_btn = self.button(99, "关闭", 780, 548, 90, 34, ID_CLOSE);
        self.preview_status = preview_status;
        let _ = (preview, save_btn, close_btn);

        self.current_page = 0;
        self.apply_page_visibility(0);
    }

    fn create_font(&self, px: i32, weight: i32, face: &str) -> isize {
        let face_w = to_wide(face);
        let font = unsafe {
            CreateFontW(
                -self.s(px),
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
                PCWSTR(face_w.as_ptr()),
            )
        };
        if font.0.is_null() {
            unsafe {
                let stock = GetStockObject(DEFAULT_GUI_FONT);
                stock.0 as isize
            }
        } else {
            font.0 as isize
        }
    }

    fn build_page_wheel(&mut self) {
        let body = self.font_body;
        let small = self.font_small;
        let heading = self.font_heading;
        self.label(0, "轮盘选项", 30, 56, 300, 28, heading, 0);
        self.label(0, "1–8 项；修改会写入草稿，点击底部“保存并应用”后生效。", 30, 88, 480, 22, small, 0);
        let list = self.listbox(0, 30, 118, 300, 230, ID_ITEM_LIST);
        self.item_list = list;
        self.button(0, "添加功能", 30, 358, 140, 32, ID_ITEM_ADD);
        self.button(0, "删除", 176, 358, 110, 32, ID_ITEM_DEL);
        self.button(0, "上移", 292, 358, 110, 32, ID_ITEM_UP);
        self.button(0, "下移", 408, 358, 110, 32, ID_ITEM_DOWN);
        self.label(
            0,
            "说明：\r\n· 鼠标移出中心死区后按方向选中，回到中心取消。\r\n· 1 项时打开即选中，松开侧键执行。\r\n· 松开任意侧键触发；Esc 或右键取消。\r\n· 提示：删除最后一项或超过 8 项会被禁止。",
            30,
            408,
            500,
            96,
            small,
            0,
        );

        // Editor panel.
        self.label(0, "选项设置", 552, 56, 300, 28, heading, 0);
        self.label(0, "名称（最多 12 字）", 552, 96, 300, 20, small, 0);
        let label_edit = self.edit(0, "", 552, 118, 318, 28, ID_ITEM_LABEL_EDIT, false);
        self.item_label = label_edit;
        self.label(0, "图标", 552, 154, 160, 20, small, 0);
        let combo = self.combobox(0, 552, 176, 264, ID_ITEM_ICON_COMBO);
        self.item_icon = combo;
        let icon_preview = self.label(0, "", 830, 172, 36, 36, self.font_icon, ID_ITEM_ICON_PREVIEW);
        self.item_icon_preview = icon_preview;
        self.label(0, "动作", 552, 212, 160, 20, small, 0);
        let info = self.label(0, "", 552, 234, 318, 44, body, ID_ITEM_ACTION_INFO);
        self.item_action_info = info;
        let hint = self.label(
            0,
            "选中左侧选项后在此编辑。自定义动作与插件动作会显示参数表单。",
            552,
            286,
            318,
            36,
            small,
            ID_ITEM_HINT,
        );
        self.item_hint = hint;
    }

    fn build_page_library(&mut self) {
        let heading = self.font_heading;
        let small = self.font_small;
        self.label(1, "功能库", 30, 56, 300, 28, heading, 0);
        self.label(1, "分类", 30, 92, 180, 20, small, 0);
        self.label(1, "功能", 232, 92, 330, 20, small, 0);
        self.label(1, "详情", 584, 92, 280, 20, small, 0);
        let cat = self.listbox(1, 30, 114, 184, 310, ID_LIB_CATEGORY);
        let acts = self.listbox(1, 232, 114, 332, 310, ID_LIB_ACTIONS);
        let detail = self.label(1, "", 584, 114, 296, 310, self.font_body, ID_LIB_DETAIL);
        self.lib_category = cat;
        self.lib_actions = acts;
        self.lib_detail = detail;
        self.button(1, "添加到轮盘", 584, 436, 150, 34, ID_LIB_ADD);
        let note = self.label(1, "最多 8 项；添加后自动回到“轮盘”页编辑名称、图标与参数。", 30, 450, 520, 44, small, ID_LIB_NOTE);
        self.lib_note = note;
    }

    fn build_page_trigger(&mut self) {
        let heading = self.font_heading;
        let small = self.font_small;
        let body = self.font_body;
        self.label(2, "触发与外观", 30, 56, 300, 28, heading, 0);
        self.label(2, "双键判定窗口（毫秒）", 40, 108, 260, 22, body, 0);
        let chord = self.edit(2, "150", 300, 104, 110, 28, ID_CHORD_EDIT, false);
        self.chord_edit = chord;
        self.label(
            2,
            "范围 80–300。两键在此时间内先后按下视为“同时按下”；单侧键原功能保留。",
            40,
            142,
            700,
            24,
            small,
            0,
        );
        self.label(2, "轮盘直径（逻辑像素）", 40, 196, 260, 22, body, 0);
        let diameter = self.edit(2, "360", 300, 192, 110, 28, ID_DIAMETER_EDIT, false);
        self.diameter_edit = diameter;
        self.label(
            2,
            "范围 280–480。高 DPI 下按系统缩放自动放大，并夹紧到当前显示器工作区。",
            40,
            230,
            700,
            24,
            small,
            0,
        );
        let enabled = self.checkbox(2, "启用双键轮盘（取消勾选后双侧键完全透传）", 40, 286, 520, 28, ID_ENABLED_CHECK);
        self.enabled_check = enabled;
        self.label(
            2,
            "交互说明：\r\n· 轮盘以鼠标位置为中心弹出，不抢焦点、鼠标点击穿透。\r\n· 移出 28 逻辑像素中心死区后按方向选中；回到中心取消选中。\r\n· 任意侧键先松开即触发已选项；未选中时取消。\r\n· Esc、右键、前台窗口切换或进入屏蔽应用会取消轮盘。\r\n· 动画：0.42+0.028N 秒逐项展开、EaseOutBack 回弹、悬停弹簧与 0.16+0.01N 秒收起。",
            40,
            338,
            760,
            150,
            small,
            0,
        );
    }

    fn build_page_blocking(&mut self) {
        let heading = self.font_heading;
        let small = self.font_small;
        self.label(3, "屏蔽规则", 30, 56, 300, 28, heading, 0);
        let fullscreen = self.checkbox(3, "全屏应用在前台时屏蔽轮盘（游戏、全屏视频等）", 40, 100, 560, 28, ID_BLOCK_FULLSCREEN);
        self.block_fullscreen = fullscreen;
        self.label(
            3,
            "命中屏蔽时完全不拦截双侧键；若前台在轮盘打开后切入屏蔽应用，会立即取消。",
            40,
            134,
            780,
            24,
            small,
            0,
        );
        self.label(3, "应用黑名单（按进程名或完整路径匹配，不区分大小写）", 40, 176, 600, 22, self.font_body, 0);
        let list = self.listbox(3, 40, 204, 560, 230, ID_BLOCK_LIST);
        self.block_list = list;
        self.button(3, "捕获前台应用（3 秒后）", 620, 204, 230, 34, ID_BLOCK_CAPTURE);
        self.button(3, "浏览 exe…", 620, 248, 230, 34, ID_BLOCK_BROWSE);
        self.button(3, "移除所选", 620, 292, 230, 34, ID_BLOCK_REMOVE);
        let note = self.label(
            3,
            "捕获：点击后 3 秒内切换到目标应用，程序会记录其进程名与路径。\r\n说明：管理员权限应用需要以管理员身份运行 SideWheel 才能拦截。",
            40,
            450,
            800,
            48,
            small,
            ID_BLOCK_NOTE,
        );
        self.block_note = note;
    }

    fn build_page_plugins(&mut self) {
        let heading = self.font_heading;
        let small = self.font_small;
        self.label(4, "插件", 30, 56, 300, 28, heading, 0);
        self.label(4, "已安装插件", 40, 96, 380, 20, small, 0);
        let list = self.listbox(4, 40, 118, 380, 260, ID_PLUGIN_LIST);
        self.plugin_list = list;
        self.button(4, "启用 / 禁用所选", 440, 118, 200, 34, ID_PLUGIN_TOGGLE);
        self.button(4, "重新加载插件", 440, 162, 200, 34, ID_PLUGIN_RELOAD);
        self.button(4, "打开用户插件目录", 440, 206, 200, 34, ID_PLUGIN_OPEN);
        let detail = self.label(4, "", 40, 394, 820, 110, self.font_body, ID_PLUGIN_DETAIL);
        self.plugin_detail = detail;
        let note = self.label(
            4,
            "原生 DLL 插件默认禁用，启用时记录文件哈希；清单或 DLL 变化后需重新启用。\r\n声明式扩展包（plugin.json）不含可执行代码。插件开关立即生效并保存。",
            40,
            502,
            820,
            36,
            small,
            ID_PLUGIN_NOTE,
        );
        self.plugin_note = note;
    }

    fn build_page_general(&mut self) {
        let heading = self.font_heading;
        let small = self.font_small;
        self.label(5, "常规", 30, 56, 300, 28, heading, 0);
        let auto = self.checkbox(5, "开机自启动（登录后在后台启动，不显示设置窗口）", 40, 104, 560, 28, ID_GENERAL_AUTOSTART);
        self.autostart_check = auto;
        let info = self.label(5, "", 40, 152, 800, 264, self.font_body, ID_GENERAL_INFO);
        self.general_info = info;
        self.button(5, "打开配置文件夹", 40, 430, 170, 34, ID_OPEN_FOLDER);
        self.button(5, "打开插件目录", 226, 430, 170, 34, ID_OPEN_PLUGIN_DIR);
        self.button(5, "退出 SideWheel", 412, 430, 170, 34, ID_EXIT);
        self.label(
            5,
            "SideWheel 完全本地运行：无网络请求、无遥测，不记录按键内容与窗口标题。",
            40,
            484,
            800,
            24,
            small,
            0,
        );
    }

    fn apply_page_visibility(&self, page: usize) {
        if self.hwnd == 0 {
            return;
        }
        let main = hwnd(self.hwnd);
        unsafe {
            let _ = SendMessageW(main, WM_SETREDRAW, Some(WPARAM(0)), None);
        }
        for (index, handles) in self.pages.iter().enumerate() {
            let show = index == page;
            for &handle in handles {
                if handle != 0 {
                    unsafe {
                        let _ = ShowWindow(hwnd(handle), if show { SW_SHOW } else { SW_HIDE });
                    }
                }
            }
        }
        unsafe {
            let _ = SendMessageW(main, WM_SETREDRAW, Some(WPARAM(1)), None);
            let _ = RedrawWindow(
                Some(main),
                None,
                None,
                RDW_INVALIDATE | RDW_ALLCHILDREN | RDW_ERASE | RDW_UPDATENOW,
            );
        }
    }

    fn switch_page(&mut self, page: usize) {
        if page == self.current_page {
            return;
        }
        if self.current_page == 0 {
            self.commit_item_editor();
            self.refresh_item_list();
        } else if self.current_page == 2 {
            let _ = self.read_trigger_fields();
        } else if self.current_page == 3 {
            self.draft.blocking.fullscreen = checked(self.block_fullscreen);
        }
        self.stop_recording();
        if self.capture_timer {
            unsafe {
                let _ = KillTimer(Some(hwnd(self.hwnd)), TIMER_CAPTURE);
            }
            self.capture_timer = false;
        }
        self.current_page = page;
        self.apply_page_visibility(page);
        match page {
            0 => {
                self.refresh_item_list();
                let index = self.item_index.unwrap_or(0);
                self.load_item_editor(index);
            }
            1 => self.refresh_library(),
            2 => self.load_trigger_fields(),
            3 => self.refresh_block_list(),
            4 => self.refresh_plugin_list(),
            5 => self.update_general_info(),
            _ => {}
        }
    }

    fn reload_from_state(&mut self) {
        let cfg = {
            let st = state().lock().unwrap_or_else(|e| e.into_inner());
            st.config.clone()
        };
        self.draft = cfg;
        self.stop_recording();
        self.load_trigger_fields();
        self.load_block_fields();
        self.refresh_block_list();
        self.refresh_library();
        self.refresh_plugin_list();
        self.item_index = Some(0);
        self.refresh_item_list();
        self.load_item_editor(0);
        self.update_general_info();
        set_tab_selection(self.tab, self.current_page);
        self.apply_page_visibility(self.current_page);
        if self.preview_status != 0 {
            set_text(self.preview_status, "预览不会执行动作；Esc 或右键取消。");
        }
    }
}

// ---------------------------------------------------------------------------
// Item page
// ---------------------------------------------------------------------------

impl SettingsUi {
    fn refresh_item_list(&mut self) {
        if self.item_list == 0 {
            return;
        }
        list_begin_update(self.item_list);
        list_reset(self.item_list);
        for (index, item) in self.draft.items.iter().enumerate() {
            let summary = match actions::find_action(&item.action_id) {
                Some(def) => {
                    let s = actions::summarize(&def, &item.params);
                    if actions::validate_params(&def, &item.params).is_ok() {
                        s
                    } else {
                        format!("{s}（参数待完善）")
                    }
                }
                None => "动作不可用".to_string(),
            };
            list_add(self.item_list, &format!("{}. {}  ·  {}", index + 1, item.label, summary));
        }
        if self.item_index.is_none() && !self.draft.items.is_empty() {
            self.item_index = Some(0);
        }
        if let Some(index) = self.item_index {
            let index = index.min(self.draft.items.len().saturating_sub(1));
            list_set_sel(self.item_list, index);
        }
        list_end_update(self.item_list);
    }

    fn load_item_editor(&mut self, index: usize) {
        self.destroy_param_controls();
        if self.draft.items.is_empty() {
            self.item_index = None;
            return;
        }
        let index = index.min(self.draft.items.len() - 1);
        self.item_index = Some(index);
        let item = self.draft.items[index].clone();
        set_text(self.item_label, &item.label);
        populate_icon_combo(self.item_icon, &item.icon);
        update_icon_preview(self.item_icon_preview, &item.icon);

        let Some(def) = actions::find_action(&item.action_id) else {
            set_text(self.item_action_info, &format!("动作不可用：{}\r\n请从“功能库”重新添加该功能。", item.action_id));
            set_text(self.item_hint, "当前项引用的动作不存在（可能是插件被禁用或删除）。");
            return;
        };
        let source = match &def.source {
            actions::ActionSource::Builtin => "内置".to_string(),
            actions::ActionSource::Custom => "自定义".to_string(),
            actions::ActionSource::Plugin { plugin_id, native } => {
                if *native {
                    format!("原生插件 · {plugin_id}")
                } else {
                    format!("扩展包 · {plugin_id}")
                }
            }
        };
        set_text(
            self.item_action_info,
            &format!("{}  ·  {}  ·  {}\r\n{}", def.name, def.category, source, def.description),
        );

        if def.params.is_empty() {
            set_text(self.item_hint, "此动作无需参数；可直接修改名称与图标。");
            return;
        }
        set_text(self.item_hint, "修改参数后请点击“保存并应用”。");

        let mut y = 286;
        for (param_index, param) in def.params.iter().enumerate() {
            self.create_param_control(index, param_index, param, &item, y);
            y += match param.kind {
                ParamKind::Multiline => 108,
                _ => 64,
            };
            if y > 430 {
                break;
            }
        }
    }

    fn create_param_control(&mut self, item_index: usize, param_index: usize, param: &ParamDef, item: &WheelItem, y: i32) {
        let value = actions::param_string(&item.params, &param.key);
        let value = if value.is_empty() { param.default.clone() } else { value };
        let required_mark = if param.required { " *" } else { "" };
        let label_handle = self.make(
            0,
            "STATIC",
            &format!("{}{}", param.label, required_mark),
            STATIC_LEFT,
            552,
            y,
            318,
            20,
            0,
            self.font_small,
        );
        self.add_handle(0, label_handle);
        let control_id = 3000 + param_index as u32;
        let edit;
        let mut button = 0isize;
        let mut button_kind = 0u8;
        match &param.kind {
            ParamKind::Bool => {
                edit = self.checkbox(0, "启用", 552, y + 22, 300, 24, control_id);
                set_checked(edit, value == "true");
            }
            ParamKind::Choice(options) => {
                edit = self.combobox(0, 552, y + 22, 318, control_id);
                for option in options {
                    combo_add(edit, option);
                }
                combo_set_text(edit, if value.is_empty() { options.first().map(String::as_str).unwrap_or("") } else { &value });
            }
            ParamKind::Multiline => {
                edit = self.edit(0, &value, 552, y + 22, 318, 66, control_id, true);
            }
            ParamKind::Hotkey => {
                edit = self.edit(0, &value, 552, y + 22, 220, 26, control_id, false);
                let bid = PARAM_BUTTON_BASE + param_index as u32;
                button = self.button(0, "录制", 780, y + 22, 90, 26, bid);
                button_kind = 1;
            }
            ParamKind::Path | ParamKind::File => {
                edit = self.edit(0, &value, 552, y + 22, 220, 26, control_id, false);
                let bid = PARAM_BUTTON_BASE + param_index as u32;
                button = self.button(0, "浏览…", 780, y + 22, 90, 26, bid);
                button_kind = 2;
            }
            _ => {
                edit = self.edit(0, &value, 552, y + 22, 318, 26, control_id, false);
            }
        }
        let _ = item_index;
        self.param_controls.push(ParamControl {
            key: param.key.clone(),
            kind: param.kind.clone(),
            label: label_handle,
            edit,
            button,
            button_kind,
        });
    }

    fn destroy_param_controls(&mut self) {
        self.stop_recording();
        for control in self.param_controls.drain(..) {
            for handle in [control.label, control.edit, control.button] {
                if handle != 0 {
                    self.pages[0].retain(|&h| h != handle);
                    unsafe {
                        let _ = DestroyWindow(hwnd(handle));
                    }
                }
            }
        }
    }

    fn commit_item_editor(&mut self) {
        let Some(index) = self.item_index else {
            return;
        };
        if index >= self.draft.items.len() || self.item_label == 0 {
            return;
        }
        let label = get_text(self.item_label).trim().to_string();
        let label = if label.is_empty() {
            format!("选项 {}", index + 1)
        } else {
            label.chars().take(12).collect()
        };
        let icon = combo_text(self.item_icon);
        let icon = if icon.is_empty() { "circle".to_string() } else { icon };

        let mut params = self.draft.items[index].params.clone();
        if !params.is_object() {
            params = Value::Object(Map::new());
        }
        if let Some(map) = params.as_object_mut() {
            for control in &self.param_controls {
                let value = match control.kind {
                    ParamKind::Bool => {
                        if checked(control.edit) { "true".to_string() } else { "false".to_string() }
                    }
                    ParamKind::Choice(_) => combo_text(control.edit),
                    _ => get_text(control.edit).trim().to_string(),
                };
                map.insert(control.key.clone(), Value::String(value));
            }
        }
        self.draft.items[index].label = label;
        self.draft.items[index].icon = icon;
        self.draft.items[index].params = params;
    }

    /// Authoritative item index: the listbox selection, synchronized back into
    /// `item_index` so editor, delete and move always target the highlighted row.
    fn selected_item_index(&mut self) -> Option<usize> {
        let index = resolve_item_index(
            list_selected(self.item_list),
            self.item_index,
            self.draft.items.len(),
        )?;
        self.item_index = Some(index);
        list_set_sel(self.item_list, index);
        Some(index)
    }

    fn on_item_selected(&mut self) {
        let Some(selected) = list_selected(self.item_list) else {
            return;
        };
        if self.item_index == Some(selected) {
            return;
        }
        // Commit editor values to the *old* item before switching, then update
        // the cached index and listbox together (never refresh the listbox while
        // it still points at the old index).
        self.commit_item_editor();
        self.item_index = Some(selected);
        self.refresh_item_list();
        self.load_item_editor(selected);
    }

    fn add_blank_item(&mut self) {
        self.commit_item_editor();
        if self.draft.items.len() >= MAX_ITEMS {
            defer_message(self.hwnd, "SideWheel", "轮盘最多只能有 8 个选项。", MB_OK | MB_ICONINFORMATION);
            return;
        }
        self.switch_page(1);
    }

    fn delete_item(&mut self) {
        self.commit_item_editor();
        if self.draft.items.len() <= MIN_ITEMS {
            defer_message(self.hwnd, "SideWheel", "轮盘至少保留 1 个选项。", MB_OK | MB_ICONINFORMATION);
            return;
        }
        let Some(index) = self.selected_item_index() else {
            return;
        };
        if index >= self.draft.items.len() {
            return;
        }
        self.draft.items.remove(index);
        let next = index.min(self.draft.items.len() - 1);
        self.item_index = Some(next);
        self.refresh_item_list();
        self.load_item_editor(next);
    }

    fn move_item(&mut self, delta: isize) {
        self.commit_item_editor();
        let Some(index) = self.selected_item_index() else {
            return;
        };
        let target = index as isize + delta;
        if target < 0 || target >= self.draft.items.len() as isize {
            return;
        }
        let target = target as usize;
        self.draft.items.swap(index, target);
        self.item_index = Some(target);
        self.refresh_item_list();
        self.load_item_editor(target);
    }
}

// ---------------------------------------------------------------------------
// Library page
// ---------------------------------------------------------------------------

impl SettingsUi {
    fn refresh_library(&mut self) {
        if self.lib_category == 0 {
            return;
        }
        let actions = actions::all_actions();
        let mut categories = vec!["全部".to_string()];
        for action in &actions {
            if !categories.iter().any(|c| c == &action.category) {
                categories.push(action.category.clone());
            }
        }
        self.lib_categories = categories;
        let previous = list_selected(self.lib_category).unwrap_or(0);
        list_begin_update(self.lib_category);
        list_reset(self.lib_category);
        for category in &self.lib_categories {
            list_add(self.lib_category, category);
        }
        let selected = previous.min(self.lib_categories.len().saturating_sub(1));
        list_set_sel(self.lib_category, selected);
        list_end_update(self.lib_category);
        self.refresh_library_actions();
    }

    fn refresh_library_actions(&mut self) {
        if self.lib_actions == 0 {
            return;
        }
        let category_index = list_selected(self.lib_category).unwrap_or(0);
        let category = self
            .lib_categories
            .get(category_index)
            .cloned()
            .unwrap_or_else(|| "全部".into());
        let previous_id = list_selected(self.lib_actions)
            .and_then(|i| self.lib_action_list.get(i))
            .map(|a| a.id.clone());
        self.lib_action_list = actions::all_actions()
            .into_iter()
            .filter(|a| category == "全部" || a.category == category)
            .collect();
        list_begin_update(self.lib_actions);
        list_reset(self.lib_actions);
        for action in &self.lib_action_list {
            list_add(self.lib_actions, &action.name);
        }
        if !self.lib_action_list.is_empty() {
            let select = previous_id
                .as_deref()
                .and_then(|id| self.lib_action_list.iter().position(|a| a.id == id))
                .unwrap_or(0);
            list_set_sel(self.lib_actions, select);
        }
        list_end_update(self.lib_actions);
        self.update_library_detail();
    }

    fn update_library_detail(&mut self) {
        let Some(index) = list_selected(self.lib_actions) else {
            set_text(self.lib_detail, "请选择一个功能。");
            return;
        };
        let Some(def) = self.lib_action_list.get(index) else {
            set_text(self.lib_detail, "请选择一个功能。");
            return;
        };
        let source = match &def.source {
            actions::ActionSource::Builtin => "内置".to_string(),
            actions::ActionSource::Custom => "自定义动作".to_string(),
            actions::ActionSource::Plugin { plugin_id, native } => {
                if *native {
                    format!("原生插件 · {plugin_id}")
                } else {
                    format!("声明式扩展包 · {plugin_id}")
                }
            }
        };
        let mut text = format!(
            "{}\r\n分类：{}\r\n来源：{}\r\n\r\n{}",
            def.name, def.category, source, def.description
        );
        if def.params.is_empty() {
            text.push_str("\r\n\r\n参数：无");
        } else {
            text.push_str("\r\n\r\n参数：");
            for param in &def.params {
                let required = if param.required { "（必填）" } else { "（可选）" };
                text.push_str(&format!("\r\n· {} {required}", param.label));
            }
        }
        set_text(self.lib_detail, &text);
    }

    fn add_library_action(&mut self) {
        // Always resolve from the live listbox selection; if the cached action
        // list ever diverged from the displayed rows, rebuild before adding.
        let mut index = list_selected(self.lib_actions);
        let mut def = index.and_then(|i| self.lib_action_list.get(i).cloned());
        if let (Some(i), Some(action)) = (index, def.as_ref())
            && list_get_text(self.lib_actions, i) != action.name
        {
            self.refresh_library_actions();
            index = list_selected(self.lib_actions);
            def = index.and_then(|i| self.lib_action_list.get(i).cloned());
        }
        let (Some(_index), Some(def)) = (index, def) else {
            return;
        };
        self.commit_item_editor();
        if self.draft.items.len() >= MAX_ITEMS {
            set_text(self.lib_note, "轮盘已满（最多 8 项），请先在“轮盘”页删除一个选项。");
            return;
        }
        let id = format!("item-{:x}-{}", input_shared_now(), self.draft.items.len());
        let item = WheelItem {
            id,
            label: def.name.chars().take(12).collect(),
            icon: def.icon.clone(),
            action_id: def.id.clone(),
            params: actions::default_params(&def),
        };
        self.draft.items.push(item);
        let new_index = self.draft.items.len() - 1;
        self.item_index = Some(new_index);
        // Switch to the wheel tab and edit the new item immediately.
        self.current_page = 0;
        self.apply_page_visibility(0);
        self.refresh_item_list();
        self.load_item_editor(new_index);
        set_tab_selection(self.tab, 0);
        set_text(self.preview_status, &format!("已添加「{}」，请确认参数后保存并应用。", def.name));
    }
}

fn input_shared_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------
// Trigger page
// ---------------------------------------------------------------------------

impl SettingsUi {
    fn load_trigger_fields(&mut self) {
        set_text(self.chord_edit, &self.draft.trigger.chord_window_ms.to_string());
        set_text(self.diameter_edit, &self.draft.wheel.diameter.to_string());
        set_checked(self.enabled_check, self.draft.enabled);
    }

    fn read_trigger_fields(&mut self) -> Result<(), String> {
        let chord: u16 = get_text(self.chord_edit)
            .trim()
            .parse()
            .map_err(|_| "双键判定窗口必须是数字（80–300）".to_string())?;
        if !(80..=300).contains(&chord) {
            return Err("双键判定窗口必须在 80–300 毫秒之间".into());
        }
        let diameter: u16 = get_text(self.diameter_edit)
            .trim()
            .parse()
            .map_err(|_| "轮盘直径必须是数字（280–480）".to_string())?;
        if !(280..=480).contains(&diameter) {
            return Err("轮盘直径必须在 280–480 之间".into());
        }
        self.draft.trigger.chord_window_ms = chord;
        self.draft.wheel.diameter = diameter;
        self.draft.enabled = checked(self.enabled_check);
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Blocking page
// ---------------------------------------------------------------------------

impl SettingsUi {
    fn load_block_fields(&mut self) {
        set_checked(self.block_fullscreen, self.draft.blocking.fullscreen);
    }

    fn refresh_block_list(&mut self) {
        if self.block_list == 0 {
            return;
        }
        list_begin_update(self.block_list);
        list_reset(self.block_list);
        for app in &self.draft.blocking.apps {
            let text = if app.path.is_empty() {
                app.name.clone()
            } else {
                format!("{}  —  {}", app.name, app.path)
            };
            list_add(self.block_list, &text);
        }
        list_end_update(self.block_list);
    }

    fn add_blocked_app(&mut self, name: &str, path: &str) {
        let name = name.trim();
        let path = path.trim();
        if name.is_empty() {
            return;
        }
        let exists = self.draft.blocking.apps.iter().any(|app| {
            app.name.eq_ignore_ascii_case(name) && (path.is_empty() || app.path.eq_ignore_ascii_case(path))
        });
        if exists {
            set_text(self.block_note, &format!("「{name}」已在黑名单中。"));
            return;
        }
        self.draft.blocking.apps.push(BlockedApp {
            name: name.to_string(),
            path: path.to_string(),
            enabled: true,
        });
        self.refresh_block_list();
        set_text(self.block_note, &format!("已添加：{name}。点击“保存并应用”后生效。"));
    }

    fn start_capture(&mut self) {
        self.capture_remaining = 3;
        self.capture_timer = true;
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::SetTimer(
                Some(hwnd(self.hwnd)),
                TIMER_CAPTURE,
                1000,
                None,
            );
        }
        set_text(self.block_note, "3 秒后捕获当前前台应用，请立即切换到目标应用…");
    }

    fn on_capture_tick(&mut self) {
        if !self.capture_timer {
            return;
        }
        if self.capture_remaining > 1 {
            self.capture_remaining -= 1;
            set_text(
                self.block_note,
                &format!("{} 秒后捕获当前前台应用，请立即切换到目标应用…", self.capture_remaining),
            );
            return;
        }
        self.capture_timer = false;
        unsafe {
            let _ = KillTimer(Some(hwnd(self.hwnd)), TIMER_CAPTURE);
        }
        let foreground = unsafe { GetForegroundWindow() };
        if foreground.0.is_null() {
            set_text(self.block_note, "捕获失败：没有前台窗口。");
            return;
        }
        let (pid, name, path) = foreground::window_process_identity(foreground);
        if pid == std::process::id() || name.is_empty() {
            set_text(self.block_note, "捕获失败：当前前台是 SideWheel 自身或无法读取进程，请重试并切换到目标应用。");
            return;
        }
        self.add_blocked_app(&name, &path);
    }

    fn browse_blocked_exe(&mut self) {
        defer_pick_blocked_exe(self.hwnd);
    }

    fn add_blocked_app_from_path(&mut self, path: &std::path::Path) {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let path_text = path.to_string_lossy().to_string();
        self.add_blocked_app(&name, &path_text);
    }

    fn remove_blocked_app(&mut self) {
        let Some(index) = list_selected(self.block_list) else {
            set_text(self.block_note, "请先在列表中选择要移除的应用。");
            return;
        };
        if index < self.draft.blocking.apps.len() {
            let removed = self.draft.blocking.apps.remove(index);
            self.refresh_block_list();
            set_text(self.block_note, &format!("已移除：{}。点击“保存并应用”后生效。", removed.name));
        }
    }
}

// ---------------------------------------------------------------------------
// Plugins page
// ---------------------------------------------------------------------------

impl SettingsUi {
    fn refresh_plugin_list(&mut self) {
        if self.plugin_list == 0 {
            return;
        }
        let previous = list_selected(self.plugin_list).unwrap_or(0);
        list_begin_update(self.plugin_list);
        list_reset(self.plugin_list);
        let infos = plugins::list_plugins();
        for info in &infos {
            let kind = if info.native { "原生" } else { "扩展包" };
            list_add(self.plugin_list, &format!("{}  [{} · {}]", info.name, kind, info.status_text()));
        }
        if !infos.is_empty() {
            list_set_sel(self.plugin_list, previous.min(infos.len() - 1));
        }
        list_end_update(self.plugin_list);
        self.update_plugin_detail();
    }

    fn selected_plugin(&self) -> Option<PluginInfo> {
        let index = list_selected(self.plugin_list)?;
        plugins::list_plugins().get(index).cloned()
    }

    fn update_plugin_detail(&mut self) {
        let Some(info) = self.selected_plugin() else {
            set_text(
                self.plugin_detail,
                "未发现插件。\r\n将插件文件夹放入程序目录的 plugins\\ 或用户目录 %APPDATA%\\SideWheel\\plugins\\ 后点击“重新加载插件”。\r\n程序附带两个示例插件：sample.pack（声明式扩展包）与 sample.date（原生 DLL 插件）。",
            );
            return;
        };
        let kind = if info.native { "原生 DLL 插件（可执行代码）" } else { "声明式扩展包（无代码）" };
        let mut text = format!(
            "{}\r\nID：{}    版本：{}\r\n类型：{}\r\n状态：{}\r\n动作数：{}\r\n哈希：{}\r\n目录：{}",
            info.name,
            info.id,
            info.version,
            kind,
            info.status_text(),
            info.actions_count,
            info.hash,
            info.dir.display()
        );
        if !info.description.is_empty() {
            text.push_str(&format!("\r\n说明：{}", info.description));
        }
        if let Some(error) = &info.error {
            text.push_str(&format!("\r\n错误：{error}"));
        }
        set_text(self.plugin_detail, &text);
    }

    fn toggle_selected_plugin(&mut self) {
        let Some(info) = self.selected_plugin() else {
            set_text(self.plugin_note, "没有可操作的插件。");
            return;
        };
        let enable = !info.effective;
        if enable && info.error.is_some() {
            defer_message(self.hwnd, "SideWheel", &format!("插件无法启用：{}", info.error.clone().unwrap_or_default()), MB_OK | MB_ICONERROR);
            return;
        }
        self.commit_item_editor();
        if let Err(error) = plugins::set_enabled(&mut self.draft.plugins, &info.id, enable) {
            defer_message(self.hwnd, "SideWheel", &format!("切换插件状态失败：{error}"), MB_OK | MB_ICONERROR);
            return;
        }
        if let Err(error) = self.persist_runtime_config() {
            defer_message(self.hwnd, "SideWheel", &format!("保存插件配置失败：{error}"), MB_OK | MB_ICONERROR);
            return;
        }
        self.refresh_plugin_list();
        self.refresh_library();
        set_text(
            self.plugin_note,
            &format!(
                "{}：{}。{}",
                info.name,
                if enable { "已启用" } else { "已禁用" },
                if enable && info.native { "原生 DLL 仅在执行其动作时加载。" } else { "已立即生效并保存。" }
            ),
        );
    }

    fn reload_plugins(&mut self) {
        let config = {
            let st = state().lock().unwrap_or_else(|e| e.into_inner());
            st.config.plugins.clone()
        };
        self.draft.plugins = config;
        plugins::rebuild(&self.draft.plugins);
        self.refresh_plugin_list();
        self.refresh_library();
        let count = plugins::list_plugins().len();
        set_text(self.plugin_note, &format!("已重新扫描插件目录，共发现 {count} 个插件。"));
    }

    fn open_plugin_folder(&mut self) {
        match plugins::open_plugins_folder() {
            Ok(dir) => set_text(self.plugin_note, &format!("已打开用户插件目录：{}", dir.display())),
            Err(error) => defer_message(self.hwnd, "SideWheel", &error, MB_OK | MB_ICONERROR),
        }
    }

    /// Save only plugin-related state and apply it immediately.
    fn persist_runtime_config(&mut self) -> Result<(), String> {
        let (path, mut cfg) = {
            let st = state().lock().unwrap_or_else(|e| e.into_inner());
            (st.config_path.clone(), st.config.clone())
        };
        cfg.plugins = self.draft.plugins.clone();
        save(&path, &cfg)?;
        {
            let mut st = state().lock().unwrap_or_else(|e| e.into_inner());
            st.config.plugins = cfg.plugins.clone();
        }
        win::apply_runtime_config();
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// General page and save
// ---------------------------------------------------------------------------

impl SettingsUi {
    fn update_general_info(&mut self) {
        let (config_path, log_path) = {
            let st = state().lock().unwrap_or_else(|e| e.into_inner());
            (st.config_path.clone(), st.log_path.clone())
        };
        let text = format!(
            "版本 {}\r\n\r\n配置文件：{}\r\n日志文件：{}\r\n\r\n技术栈：Rust + 原生 Win32 + Direct2D/DirectWrite。\r\n轮盘、钩子、动作与插件均在同一进程内运行，无额外运行时依赖。\r\n\r\n插件目录：\r\n· 程序目录\\plugins\\\r\n· %APPDATA%\\SideWheel\\plugins\\",
            env!("CARGO_PKG_VERSION"),
            config_path.display(),
            log_path.display()
        );
        set_text(self.general_info, &text);
        set_checked(self.autostart_check, self.draft.autostart);
    }

    fn save_and_apply(&mut self) {
        self.commit_item_editor();
        if let Err(error) = self.read_trigger_fields() {
            defer_message(self.hwnd, "SideWheel", &error, MB_OK | MB_ICONERROR);
            set_tab_selection(self.tab, 2);
            self.switch_page(2);
            return;
        }
        self.draft.blocking.fullscreen = checked(self.block_fullscreen);
        self.draft.autostart = checked(self.autostart_check);

        if self.draft.items.len() < MIN_ITEMS || self.draft.items.len() > MAX_ITEMS {
            defer_message(self.hwnd, "SideWheel", "轮盘选项数量必须在 1–8 之间。", MB_OK | MB_ICONERROR);
            return;
        }
        for (index, item) in self.draft.items.iter().enumerate() {
            let Some(def) = actions::find_action(&item.action_id) else {
                defer_message(
                    self.hwnd,
                    "SideWheel",
                    &format!("第 {} 项「{}」的动作不可用（{}）。请重新从功能库添加。", index + 1, item.label, item.action_id),
                    MB_OK | MB_ICONERROR,
                );
                set_tab_selection(self.tab, 0);
                self.switch_page(0);
                self.item_index = Some(index);
                self.refresh_item_list();
                self.load_item_editor(index);
                return;
            };
            if let Err(error) = actions::validate_params(&def, &item.params) {
                defer_message(
                    self.hwnd,
                    "SideWheel",
                    &format!("第 {} 项「{}」参数有误：{error}", index + 1, item.label),
                    MB_OK | MB_ICONERROR,
                );
                set_tab_selection(self.tab, 0);
                self.switch_page(0);
                self.item_index = Some(index);
                self.refresh_item_list();
                self.load_item_editor(index);
                return;
            }
        }
        self.draft.normalize();

        let path = {
            let st = state().lock().unwrap_or_else(|e| e.into_inner());
            st.config_path.clone()
        };
        if let Err(error) = save(&path, &self.draft) {
            defer_message(self.hwnd, "SideWheel", &format!("保存配置失败：{error}"), MB_OK | MB_ICONERROR);
            return;
        }
        {
            let mut st = state().lock().unwrap_or_else(|e| e.into_inner());
            st.config = self.draft.clone();
        }
        win::apply_runtime_config();
        // Plugin registry may have been rebuilt; refresh lists from the saved draft.
        self.refresh_plugin_list();
        self.refresh_library();
        self.refresh_item_list();
        let index = self.item_index.unwrap_or(0);
        self.load_item_editor(index);
        crate::logging::info("settings saved and applied");
        set_text(self.preview_status, "已保存并应用，立即生效。");
    }

    fn toggle_autostart(&mut self) {
        let wanted = checked(self.autostart_check);
        if let Err(error) = win::set_autostart(wanted) {
            defer_message(self.hwnd, "SideWheel", &format!("设置开机自启动失败：\n{error}"), MB_OK | MB_ICONERROR);
            set_checked(self.autostart_check, !wanted);
            return;
        }
        self.draft.autostart = wanted;
    }

    fn on_command(&mut self, id: u32, code: u32) {
        if (PARAM_BUTTON_BASE..PARAM_BUTTON_BASE + 100).contains(&id) && code == 0 {
            let param_index = (id - PARAM_BUTTON_BASE) as usize;
            self.on_param_button(param_index);
            return;
        }
        match id {
            ID_ITEM_LIST if code == LBN_SELCHANGE => self.on_item_selected(),
            ID_ITEM_ICON_COMBO if code == CBN_SELCHANGE => {
                let icon = combo_text(self.item_icon);
                update_icon_preview(self.item_icon_preview, &icon);
            }
            ID_ITEM_ADD => self.add_blank_item(),
            ID_ITEM_DEL => self.delete_item(),
            ID_ITEM_UP => self.move_item(-1),
            ID_ITEM_DOWN => self.move_item(1),
            ID_LIB_CATEGORY if code == LBN_SELCHANGE => self.refresh_library_actions(),
            ID_LIB_ACTIONS if code == LBN_SELCHANGE => self.update_library_detail(),
            ID_LIB_ADD => self.add_library_action(),
            ID_BLOCK_CAPTURE => self.start_capture(),
            ID_BLOCK_BROWSE => self.browse_blocked_exe(),
            ID_BLOCK_REMOVE => self.remove_blocked_app(),
            ID_PLUGIN_LIST if code == LBN_SELCHANGE => self.update_plugin_detail(),
            ID_PLUGIN_TOGGLE => self.toggle_selected_plugin(),
            ID_PLUGIN_RELOAD => self.reload_plugins(),
            ID_PLUGIN_OPEN | ID_OPEN_PLUGIN_DIR => self.open_plugin_folder(),
            ID_GENERAL_AUTOSTART => self.toggle_autostart(),
            ID_OPEN_FOLDER | ID_INFO_LABEL => win::open_config_folder(),
            ID_EXIT => win::request_exit(),
            ID_PREVIEW => {
                self.commit_item_editor();
                set_text(self.preview_status, "轮盘预览已打开：移动鼠标选择，左键确认，右键或 Esc 取消。");
                wheel::open_preview();
            }
            ID_SAVE => self.save_and_apply(),
            ID_CLOSE => {
                let exiting = {
                    let st = state().lock().unwrap_or_else(|e| e.into_inner());
                    st.exiting
                };
                if exiting {
                    unsafe {
                        let _ = DestroyWindow(hwnd(self.hwnd));
                    }
                } else {
                    unsafe {
                        let _ = ShowWindow(hwnd(self.hwnd), SW_HIDE);
                    }
                }
            }
            _ => {}
        }
    }

    fn on_param_button(&mut self, param_index: usize) {
        let Some(button_kind) = self.param_controls.get(param_index).map(|c| c.button_kind) else {
            return;
        };
        match button_kind {
            1 => self.start_recording(param_index),
            2 => defer_pick_param_file(self.hwnd, param_index),
            _ => {}
        }
    }

    fn apply_param_file(&mut self, param_index: usize, path: &std::path::Path) {
        if let Some(control) = self.param_controls.get(param_index) {
            set_text(control.edit, &path.to_string_lossy());
        }
    }

    fn on_timer(&mut self, timer_id: usize) {
        if timer_id == TIMER_CAPTURE {
            self.on_capture_tick();
        } else if timer_id == TIMER_RECORD {
            self.poll_recording();
        }
    }
}

// ---------------------------------------------------------------------------
// Hotkey recording
// ---------------------------------------------------------------------------

const RECORDABLE_KEYS: &[u16] = &[
    0x08, 0x09, 0x0D, 0x13, 0x14, 0x1B, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x28,
    0x2C, 0x2D, 0x2E, 0x30, 0x31, 0x32, 0x33, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x41, 0x42,
    0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49, 0x4A, 0x4B, 0x4C, 0x4D, 0x4E, 0x4F, 0x50, 0x51,
    0x52, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5A, 0x70, 0x71, 0x72, 0x73, 0x74, 0x75,
    0x76, 0x77, 0x78, 0x79, 0x7A, 0x7B, 0x7C, 0x7D, 0x7E, 0x7F, 0x80, 0x81, 0x82, 0x83, 0x84,
    0x85, 0x86, 0x87, 0xAD, 0xAE, 0xAF, 0xB0, 0xB1, 0xB3, 0xBA, 0xBB, 0xBC, 0xBD, 0xBE, 0xBF,
    0xC0, 0xDB, 0xDC, 0xDD, 0xDE,
];

impl SettingsUi {
    fn start_recording(&mut self, param_index: usize) {
        let Some(button) = self.param_controls.get(param_index).map(|c| c.button) else {
            return;
        };
        self.stop_recording();
        let mut prev_down = HashSet::new();
        for &vk in RECORDABLE_KEYS {
            if key_down(vk) {
                prev_down.insert(vk);
            }
        }
        for vk in [0x10u16, 0x11, 0x12, 0x5B, 0x5C, 0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5] {
            if key_down(vk) {
                prev_down.insert(vk);
            }
        }
        self.recording = Some(Recording {
            param_index,
            prev_down,
        });
        self.recording_timer = true;
        if button != 0 {
            set_text(button, "按键中…");
        }
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::SetTimer(
                Some(hwnd(self.hwnd)),
                TIMER_RECORD,
                25,
                None,
            );
        }
    }

    fn stop_recording(&mut self) {
        if self.recording_timer {
            unsafe {
                let _ = KillTimer(Some(hwnd(self.hwnd)), TIMER_RECORD);
            }
            self.recording_timer = false;
        }
        if let Some(rec) = self.recording.take()
            && let Some(control) = self.param_controls.get(rec.param_index)
            && control.button != 0
        {
            set_text(control.button, "录制");
        }
    }

    fn poll_recording(&mut self) {
        let Some(rec) = self.recording.as_mut() else {
            self.stop_recording();
            return;
        };
        let mut captured: Option<u16> = None;
        for &vk in RECORDABLE_KEYS {
            let down = key_down(vk);
            let was = rec.prev_down.contains(&vk);
            if down && !was {
                captured = Some(vk);
                break;
            }
        }
        // Refresh the snapshot of held keys so the next poll only reports edges.
        let mut now_down = HashSet::new();
        for &vk in RECORDABLE_KEYS {
            if key_down(vk) {
                now_down.insert(vk);
            }
        }
        rec.prev_down = now_down;
        let Some(vk) = captured else {
            return;
        };
        let param_index = rec.param_index;
        let modifiers = modifier_prefix();
        if vk == 0x1B && modifiers.is_empty() {
            self.stop_recording();
            return;
        }
        let chord = format!("{}{}", modifiers, key_name(vk));
        if let Some(control) = self.param_controls.get(param_index) {
            set_text(control.edit, &chord);
        }
        self.stop_recording();
    }
}

fn key_down(vk: u16) -> bool {
    unsafe { (GetAsyncKeyState(vk as i32) as u16 & 0x8000) != 0 }
}

fn modifier_prefix() -> String {
    let mut prefix = String::new();
    if key_down(0xA2) || key_down(0xA3) || key_down(0x11) {
        prefix.push_str("Ctrl+");
    }
    if key_down(0xA4) || key_down(0xA5) || key_down(0x12) {
        prefix.push_str("Alt+");
    }
    if key_down(0xA0) || key_down(0xA1) || key_down(0x10) {
        prefix.push_str("Shift+");
    }
    if key_down(0x5B) || key_down(0x5C) {
        prefix.push_str("Win+");
    }
    prefix
}

fn key_name(vk: u16) -> String {
    match vk {
        0x08 => "Backspace".into(),
        0x09 => "Tab".into(),
        0x0D => "Enter".into(),
        0x13 => "Pause".into(),
        0x14 => "CapsLock".into(),
        0x1B => "Esc".into(),
        0x20 => "Space".into(),
        0x21 => "PageUp".into(),
        0x22 => "PageDown".into(),
        0x23 => "End".into(),
        0x24 => "Home".into(),
        0x25 => "Left".into(),
        0x26 => "Up".into(),
        0x27 => "Right".into(),
        0x28 => "Down".into(),
        0x2C => "PrintScreen".into(),
        0x2D => "Insert".into(),
        0x2E => "Delete".into(),
        0x30..=0x39 | 0x41..=0x5A => ((vk as u8) as char).to_string(),
        0x70..=0x87 => format!("F{}", vk - 0x70 + 1),
        0xAD => "VolumeMute".into(),
        0xAE => "VolumeDown".into(),
        0xAF => "VolumeUp".into(),
        0xB0 => "MediaNext".into(),
        0xB1 => "MediaPrev".into(),
        0xB3 => "MediaPlayPause".into(),
        0xBA => ";".into(),
        0xBB => "=".into(),
        0xBC => ",".into(),
        0xBD => "-".into(),
        0xBE => ".".into(),
        0xBF => "/".into(),
        0xC0 => "`".into(),
        0xDB => "[".into(),
        0xDC => "\\".into(),
        0xDD => "]".into(),
        0xDE => "'".into(),
        _ => format!("VK{vk:02X}"),
    }
}

// ---------------------------------------------------------------------------
// Small Win32 helpers
// ---------------------------------------------------------------------------

fn defer_message(owner: isize, title: &str, text: &str, style: MESSAGEBOX_STYLE) {
    DEFERRED.with(|cell| {
        cell.borrow_mut().push(DeferredAction::Message {
            title: title.to_string(),
            text: text.to_string(),
            style,
        });
    });
    if owner != 0 {
        unsafe {
            let _ = PostMessageW(Some(hwnd(owner)), WM_APP_DEFERRED, WPARAM(0), LPARAM(0));
        }
    }
}

fn defer_pick_blocked_exe(owner: isize) {
    DEFERRED.with(|cell| cell.borrow_mut().push(DeferredAction::PickBlockedExe));
    if owner != 0 {
        unsafe {
            let _ = PostMessageW(Some(hwnd(owner)), WM_APP_DEFERRED, WPARAM(0), LPARAM(0));
        }
    }
}

fn defer_pick_param_file(owner: isize, param_index: usize) {
    DEFERRED.with(|cell| {
        cell.borrow_mut().push(DeferredAction::PickParamFile { param_index });
    });
    if owner != 0 {
        unsafe {
            let _ = PostMessageW(Some(hwnd(owner)), WM_APP_DEFERRED, WPARAM(0), LPARAM(0));
        }
    }
}

fn show_message(owner: isize, title: &str, text: &str, style: MESSAGEBOX_STYLE) {
    let title_w = to_wide(title);
    let text_w = to_wide(text);
    unsafe {
        let _ = MessageBoxW(
            if owner != 0 { Some(hwnd(owner)) } else { None },
            PCWSTR(text_w.as_ptr()),
            PCWSTR(title_w.as_ptr()),
            style,
        );
    }
}

fn set_text(handle: isize, text: &str) {
    if handle == 0 {
        return;
    }
    let wide = to_wide(text);
    unsafe {
        let _ = SetWindowTextW(hwnd(handle), PCWSTR(wide.as_ptr()));
        let _ = InvalidateRect(Some(hwnd(handle)), None, true);
    }
}

/// Pure resolution used by delete/move so the row operated on always matches
/// the row highlighted in the listbox. Live selection wins over cached state.
fn resolve_item_index(live_selected: Option<usize>, cached: Option<usize>, len: usize) -> Option<usize> {
    if len == 0 {
        return None;
    }
    live_selected.or(cached).map(|i| i.min(len - 1))
}

fn list_begin_update(handle: isize) {
    if handle != 0 {
        unsafe {
            let _ = SendMessageW(hwnd(handle), WM_SETREDRAW, Some(WPARAM(0)), None);
        }
    }
}

fn list_end_update(handle: isize) {
    if handle != 0 {
        unsafe {
            let _ = SendMessageW(hwnd(handle), WM_SETREDRAW, Some(WPARAM(1)), None);
            let _ = InvalidateRect(Some(hwnd(handle)), None, true);
        }
    }
}

fn get_text(handle: isize) -> String {
    if handle == 0 {
        return String::new();
    }
    let mut buffer = vec![0u16; 4096];
    let len = unsafe { GetWindowTextW(hwnd(handle), &mut buffer) };
    String::from_utf16_lossy(&buffer[..len.max(0) as usize])
}

fn set_checked(handle: isize, value: bool) {
    if handle == 0 {
        return;
    }
    unsafe {
        let _ = SendMessageW(
            hwnd(handle),
            BM_SETCHECK,
            Some(WPARAM(if value { 1 } else { 0 })),
            None,
        );
    }
}

fn checked(handle: isize) -> bool {
    if handle == 0 {
        return false;
    }
    unsafe { SendMessageW(hwnd(handle), BM_GETCHECK, None, None).0 == 1 }
}

fn list_reset(handle: isize) {
    if handle != 0 {
        unsafe {
            let _ = SendMessageW(hwnd(handle), LB_RESETCONTENT, None, None);
        }
    }
}

fn list_add(handle: isize, text: &str) {
    if handle == 0 {
        return;
    }
    let wide = to_wide(text);
    unsafe {
        let _ = SendMessageW(
            hwnd(handle),
            LB_ADDSTRING,
            None,
            Some(LPARAM(wide.as_ptr() as isize)),
        );
    }
}

fn list_selected(handle: isize) -> Option<usize> {
    if handle == 0 {
        return None;
    }
    let index = unsafe { SendMessageW(hwnd(handle), LB_GETCURSEL, None, None).0 };
    if index < 0 { None } else { Some(index as usize) }
}

fn list_set_sel(handle: isize, index: usize) {
    if handle != 0 {
        unsafe {
            let _ = SendMessageW(hwnd(handle), LB_SETCURSEL, Some(WPARAM(index)), None);
        }
    }
}

fn list_get_text(handle: isize, index: usize) -> String {
    if handle == 0 {
        return String::new();
    }
    let len = unsafe { SendMessageW(hwnd(handle), LB_GETTEXTLEN, Some(WPARAM(index)), None).0 };
    if len <= 0 {
        return String::new();
    }
    let mut buffer = vec![0u16; len as usize + 1];
    unsafe {
        let _ = SendMessageW(
            hwnd(handle),
            LB_GETTEXT,
            Some(WPARAM(index)),
            Some(LPARAM(buffer.as_mut_ptr() as isize)),
        );
    }
    String::from_utf16_lossy(&buffer[..len as usize])
}

fn combo_add(handle: isize, text: &str) {
    if handle == 0 {
        return;
    }
    let wide = to_wide(text);
    unsafe {
        let _ = SendMessageW(
            hwnd(handle),
            CB_ADDSTRING,
            None,
            Some(LPARAM(wide.as_ptr() as isize)),
        );
    }
}

fn combo_reset(handle: isize) {
    if handle != 0 {
        unsafe {
            let _ = SendMessageW(hwnd(handle), CB_RESETCONTENT, None, None);
        }
    }
}

fn combo_set_sel(handle: isize, index: usize) {
    if handle != 0 {
        unsafe {
            let _ = SendMessageW(hwnd(handle), CB_SETCURSEL, Some(WPARAM(index)), None);
        }
    }
}

fn combo_set_text(handle: isize, text: &str) {
    let len = unsafe { SendMessageW(hwnd(handle), CB_GETCOUNT, None, None).0 };
    for index in 0..len.max(0) as usize {
        let tlen = unsafe { SendMessageW(hwnd(handle), CB_GETLBTEXTLEN, Some(WPARAM(index)), None).0 };
        if tlen <= 0 {
            continue;
        }
        let mut buffer = vec![0u16; tlen as usize + 1];
        unsafe {
            let _ = SendMessageW(
                hwnd(handle),
                CB_GETLBTEXT,
                Some(WPARAM(index)),
                Some(LPARAM(buffer.as_mut_ptr() as isize)),
            );
        }
        if String::from_utf16_lossy(&buffer[..tlen as usize]) == text {
            combo_set_sel(handle, index);
            return;
        }
    }
    if len > 0 {
        combo_set_sel(handle, 0);
    }
}

fn combo_text(handle: isize) -> String {
    if handle == 0 {
        return String::new();
    }
    let index = unsafe { SendMessageW(hwnd(handle), CB_GETCURSEL, None, None).0 };
    if index < 0 {
        return String::new();
    }
    let len = unsafe { SendMessageW(hwnd(handle), CB_GETLBTEXTLEN, Some(WPARAM(index as usize)), None).0 };
    if len <= 0 {
        return String::new();
    }
    let mut buffer = vec![0u16; len as usize + 1];
    unsafe {
        let _ = SendMessageW(
            hwnd(handle),
            CB_GETLBTEXT,
            Some(WPARAM(index as usize)),
            Some(LPARAM(buffer.as_mut_ptr() as isize)),
        );
    }
    String::from_utf16_lossy(&buffer[..len as usize])
}

fn populate_icon_combo(handle: isize, icon: &str) {
    combo_reset(handle);
    for name in actions::icon_names() {
        combo_add(handle, name);
    }
    combo_set_text(handle, icon);
}

fn update_icon_preview(handle: isize, icon: &str) {
    if handle != 0 {
        let glyph = actions::icon_glyph(icon).to_string();
        set_text(handle, &glyph);
    }
}

fn set_tab_selection(tab: isize, index: usize) {
    if tab != 0 {
        unsafe {
            let _ = SendMessageW(hwnd(tab), TCM_SETCURSEL, Some(WPARAM(index)), None);
        }
    }
}

fn pick_file(owner: isize, title: &str, filter: &str) -> Option<PathBuf> {
    let mut file_buffer = vec![0u16; 1024];
    let filter_w: Vec<u16> = filter.encode_utf16().collect();
    let title_w = to_wide(title);
    let mut ofn: OPENFILENAMEW = unsafe { std::mem::zeroed() };
    ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
    ofn.hwndOwner = hwnd(owner);
    ofn.lpstrFilter = PCWSTR(filter_w.as_ptr());
    ofn.lpstrFile = PWSTR(file_buffer.as_mut_ptr());
    ofn.nMaxFile = file_buffer.len() as u32;
    ofn.lpstrTitle = PCWSTR(title_w.as_ptr());
    ofn.Flags = OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR | OFN_HIDEREADONLY;
    let ok = unsafe { GetOpenFileNameW(&mut ofn) }.as_bool();
    if !ok {
        return None;
    }
    let len = file_buffer.iter().position(|&c| c == 0).unwrap_or(file_buffer.len());
    if len == 0 {
        return None;
    }
    Some(PathBuf::from(String::from_utf16_lossy(&file_buffer[..len])))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listbox_message_constants_match_official_win32_values() {
        assert_eq!(LB_GETCURSEL, 0x0188);
        assert_ne!(LB_GETCURSEL, windows::Win32::UI::WindowsAndMessaging::LB_GETSEL);
        assert_eq!(LB_SETCURSEL, 0x0186);
        assert_eq!(LB_RESETCONTENT, 0x0184);
        assert_eq!(CB_GETCURSEL, 0x0147);
        assert_eq!(CB_SETCURSEL, 0x014E);
        assert_eq!(TCM_SETCURSEL, 0x130C);
    }

    #[test]
    fn item_index_resolution_prefers_live_selection() {
        assert_eq!(resolve_item_index(Some(2), Some(0), 5), Some(2));
        assert_eq!(resolve_item_index(None, Some(1), 5), Some(1));
        assert_eq!(resolve_item_index(None, None, 5), None);
        assert_eq!(resolve_item_index(Some(9), Some(0), 3), Some(2));
        assert_eq!(resolve_item_index(Some(0), Some(0), 0), None);
    }

    #[test]
    fn settings_tab_state_switches_without_windows() {
        let mut ui = SettingsUi::new();
        assert_eq!(ui.current_page, 0);
        ui.switch_page(1);
        assert_eq!(ui.current_page, 1);
        ui.switch_page(4);
        assert_eq!(ui.current_page, 4);
        ui.switch_page(0);
        assert_eq!(ui.current_page, 0);
    }
}
