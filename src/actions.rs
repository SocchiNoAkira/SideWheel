use crate::config::WheelItem;
use crate::inject;
use crate::win::to_wide;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{OnceLock, RwLock};
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Shutdown::LockWorkStation;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::PCWSTR;

#[derive(Clone, Debug, PartialEq)]
pub enum ParamKind {
    Text,
    Multiline,
    Hotkey,
    Path,
    File,
    Folder,
    Url,
    Bool,
    Choice(Vec<String>),
}

#[derive(Clone, Debug)]
pub struct ParamDef {
    pub key: String,
    pub label: String,
    pub kind: ParamKind,
    pub required: bool,
    pub default: String,
}

impl ParamDef {
    pub fn text(key: &str, label: &str, required: bool) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            kind: ParamKind::Text,
            required,
            default: String::new(),
        }
    }

    pub fn with_kind(mut self, kind: ParamKind) -> Self {
        self.kind = kind;
        self
    }

    pub fn with_default(mut self, value: &str) -> Self {
        self.default = value.into();
        self
    }
}

#[derive(Clone, Debug)]
pub enum ActionSource {
    Builtin,
    Custom,
    Plugin { plugin_id: String, native: bool },
}

#[derive(Clone, Debug)]
pub enum Executor {
    Keys(Vec<u16>),
    Lock,
    Open { target: String, args: String },
    Url(String),
    Text(String),
    CustomHotkey,
    CustomOpen,
    CustomUrl,
    CustomText,
    NativePlugin {
        plugin_id: String,
        dll_path: std::path::PathBuf,
        action_id: String,
    },
}

#[derive(Clone, Debug)]
pub struct ActionDef {
    pub id: String,
    pub name: String,
    pub category: String,
    pub icon: String,
    pub description: String,
    pub params: Vec<ParamDef>,
    pub executor: Executor,
    pub source: ActionSource,
}

struct Registry {
    actions: Vec<ActionDef>,
    index: HashMap<String, usize>,
}

static REGISTRY: OnceLock<RwLock<Registry>> = OnceLock::new();

fn registry() -> &'static RwLock<Registry> {
    REGISTRY.get_or_init(|| {
        RwLock::new(Registry {
            actions: Vec::new(),
            index: HashMap::new(),
        })
    })
}

pub fn replace_actions(actions: Vec<ActionDef>) {
    let mut index = HashMap::new();
    for (i, action) in actions.iter().enumerate() {
        index.entry(action.id.clone()).or_insert(i);
    }
    if let Ok(mut guard) = registry().write() {
        guard.actions = actions;
        guard.index = index;
    }
}

pub fn all_actions() -> Vec<ActionDef> {
    registry()
        .read()
        .map(|r| r.actions.clone())
        .unwrap_or_default()
}

pub fn find_action(id: &str) -> Option<ActionDef> {
    registry().read().ok().and_then(|r| {
        r.index
            .get(id)
            .and_then(|&i| r.actions.get(i).cloned())
    })
}

pub fn default_params(def: &ActionDef) -> Value {
    let mut map = Map::new();
    for param in &def.params {
        map.insert(param.key.clone(), Value::String(param.default.clone()));
    }
    Value::Object(map)
}

pub fn param_string(params: &Value, key: &str) -> String {
    params
        .get(key)
        .and_then(|v| match v {
            Value::String(s) => Some(s.clone()),
            Value::Bool(b) => Some(b.to_string()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        })
        .unwrap_or_default()
}

pub fn validate_params(def: &ActionDef, params: &Value) -> Result<(), String> {
    for param in &def.params {
        let value = param_string(params, &param.key);
        let trimmed = value.trim();
        if param.required && trimmed.is_empty() {
            return Err(format!("请填写「{}」", param.label));
        }
        match &param.kind {
            ParamKind::Hotkey if !trimmed.is_empty() => {
                parse_hotkey(trimmed).map_err(|e| format!("「{}」无效：{e}", param.label))?;
            }
            ParamKind::Url if !trimmed.is_empty() => {
                if !is_http_url(trimmed) {
                    return Err(format!("「{}」必须以 http:// 或 https:// 开头", param.label));
                }
            }
            ParamKind::Bool if !trimmed.is_empty() => {
                if trimmed != "true" && trimmed != "false" {
                    return Err(format!("「{}」必须是 true 或 false", param.label));
                }
            }
            ParamKind::Choice(options) if !trimmed.is_empty()
                && !options.iter().any(|o| o == trimmed) => {
                    return Err(format!("「{}」的值不在可选范围内", param.label));
                }
            _ => {}
        }
    }
    Ok(())
}

pub fn summarize(def: &ActionDef, params: &Value) -> String {
    for param in &def.params {
        let value = param_string(params, &param.key);
        let trimmed = value.trim();
        if trimmed.is_empty() {
            continue;
        }
        match param.kind {
            ParamKind::Hotkey | ParamKind::Url => return trimmed.to_string(),
            ParamKind::Path | ParamKind::File | ParamKind::Folder => {
                if let Some(name) = Path::new(trimmed).file_name() {
                    return name.to_string_lossy().to_string();
                }
                return trimmed.to_string();
            }
            ParamKind::Text | ParamKind::Multiline => {
                let short: String = trimmed.chars().take(12).collect();
                return if trimmed.chars().count() > 12 {
                    format!("{short}…")
                } else {
                    short
                };
            }
            _ => {}
        }
    }
    match &def.executor {
        Executor::Keys(vks) => hotkey_display(vks),
        Executor::Lock => "Win+L".into(),
        Executor::Open { target, .. } => short_target(target),
        Executor::Url(url) => url.clone(),
        Executor::Text(text) => truncate_text(text),
        _ => def.name.clone(),
    }
}

fn truncate_text(text: &str) -> String {
    let trimmed = text.trim();
    let short: String = trimmed.chars().take(12).collect();
    if trimmed.chars().count() > 12 {
        format!("{short}…")
    } else {
        short
    }
}

fn short_target(target: &str) -> String {
    match target {
        "ms-screenclip:" => "Win+Shift+S".into(),
        "notepad.exe" => "记事本".into(),
        "calc.exe" => "计算器".into(),
        "wt.exe" => "终端".into(),
        "control.exe" => "控制面板".into(),
        "shell:RecycleBinFolder" => "回收站".into(),
        other => Path::new(other)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| other.to_string()),
    }
}

pub fn hotkey_display(vks: &[u16]) -> String {
    let mut parts = Vec::new();
    for &vk in vks {
        let name = match vk {
            VK_LCONTROL => "Ctrl",
            VK_LMENU => "Alt",
            VK_LSHIFT => "Shift",
            VK_LWIN => "Win",
            0xAF => "音量+",
            0xAE => "音量-",
            0xAD => "静音",
            0xB3 => "播放/暂停",
            0xB0 => "下一曲",
            0xB1 => "上一曲",
            0x09 => "Tab",
            0x0D => "Enter",
            0x1B => "Esc",
            0x20 => "Space",
            0x08 => "Backspace",
            0x2E => "Delete",
            0x2D => "Insert",
            0x24 => "Home",
            0x23 => "End",
            0x21 => "PageUp",
            0x22 => "PageDown",
            0x25 => "Left",
            0x26 => "Up",
            0x27 => "Right",
            0x28 => "Down",
            0x2C => "PrintScreen",
            0x13 => "Pause",
            0x14 => "CapsLock",
            0xBA => ";",
            0xBB => "=",
            0xBC => ",",
            0xBD => "-",
            0xBE => ".",
            0xBF => "/",
            0xC0 => "`",
            0xDB => "[",
            0xDC => "\\",
            0xDD => "]",
            0xDE => "'",
            0x70..=0x87 => {
                parts.push(format!("F{}", vk - 0x70 + 1));
                continue;
            }
            0x30..=0x39 | 0x41..=0x5A => {
                parts.push((vk as u8 as char).to_string());
                continue;
            }
            _ => {
                parts.push(format!("VK{vk:02X}"));
                continue;
            }
        };
        parts.push(name.to_string());
    }
    parts.join("+")
}

pub fn execute_item(item: &WheelItem) -> Result<(), String> {
    let def = find_action(&item.action_id)
        .ok_or_else(|| format!("动作不可用：{}", item.action_id))?;
    execute_action(&def, &item.params)
}

pub fn item_closes_immediately(item: &WheelItem) -> bool {
    matches!(
        find_action(&item.action_id).map(|d| d.executor),
        Some(Executor::Open { .. })
            | Some(Executor::Url(_))
            | Some(Executor::CustomOpen)
            | Some(Executor::CustomUrl)
    )
}

pub fn execute_action(def: &ActionDef, params: &Value) -> Result<(), String> {
    validate_params(def, params)?;
    match &def.executor {
        Executor::Keys(vks) => {
            if inject::send_hotkey(vks, 20) {
                Ok(())
            } else {
                Err("发送快捷键失败".into())
            }
        }
        Executor::Lock => unsafe { LockWorkStation() }.map_err(|e| format!("锁定电脑失败：{e}")),
        Executor::Open { target, args } => shell_open(target, args, working_directory(target)),
        Executor::Url(url) => open_url(url),
        Executor::Text(text) => {
            if inject::send_text(text) {
                Ok(())
            } else {
                Err("输入文本失败".into())
            }
        }
        Executor::CustomHotkey => {
            let text = param_string(params, "hotkey");
            let vks = parse_hotkey(&text)?;
            if inject::send_hotkey(&vks, 20) {
                Ok(())
            } else {
                Err("发送快捷键失败".into())
            }
        }
        Executor::CustomOpen => {
            let path = param_string(params, "path");
            let args = param_string(params, "args");
            shell_open(path.trim(), &args, working_directory(path.trim()))
        }
        Executor::CustomUrl => open_url(param_string(params, "url").trim()),
        Executor::CustomText => {
            let text = param_string(params, "text");
            if inject::send_text(&text) {
                Ok(())
            } else {
                Err("输入文本失败".into())
            }
        }
        Executor::NativePlugin {
            plugin_id,
            dll_path,
            action_id,
        } => crate::plugins::execute_native(plugin_id, dll_path, action_id, params),
    }
}

fn is_http_url(value: &str) -> bool {
    let lower = value.to_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

fn open_url(url: &str) -> Result<(), String> {
    if !is_http_url(url) {
        return Err("网址必须以 http:// 或 https:// 开头".into());
    }
    shell_open(url, "", None)
}

fn working_directory(target: &str) -> Option<String> {
    let path = Path::new(target);
    if path.is_file() {
        return path
            .parent()
            .map(|p| p.to_string_lossy().to_string());
    }
    None
}

fn shell_open(target: &str, args: &str, directory: Option<String>) -> Result<(), String> {
    let target = target.trim();
    if target.is_empty() {
        return Err("打开目标为空".into());
    }
    let operation = to_wide("open");
    let target_w = to_wide(target);
    let args_w = if args.trim().is_empty() {
        None
    } else {
        Some(to_wide(args))
    };
    let dir_w = directory.filter(|d| !d.is_empty()).map(|d| to_wide(&d));

    let params_ptr = args_w
        .as_ref()
        .map(|w| PCWSTR(w.as_ptr()))
        .unwrap_or(PCWSTR::null());
    let dir_ptr = dir_w
        .as_ref()
        .map(|w| PCWSTR(w.as_ptr()))
        .unwrap_or(PCWSTR::null());
    let result = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(operation.as_ptr()),
            PCWSTR(target_w.as_ptr()),
            params_ptr,
            dir_ptr,
            SW_SHOWNORMAL,
        )
    };
    if result.0 as isize > 32 {
        return Ok(());
    }

    // Windows Terminal is not present on every Windows 10 install.
    if target.eq_ignore_ascii_case("wt.exe") {
        let fallback = to_wide("cmd.exe");
        let result = unsafe {
            ShellExecuteW(
                None,
                PCWSTR(operation.as_ptr()),
                PCWSTR(fallback.as_ptr()),
                params_ptr,
                PCWSTR::null(),
                SW_SHOWNORMAL,
            )
        };
        if result.0 as isize > 32 {
            return Ok(());
        }
    }
    Err(format!("无法打开「{target}」（ShellExecute 返回 {}）", result.0 as isize))
}

// ---------------------------------------------------------------------------
// Clipboard helper (also exposed to native plugins through the host API)
// ---------------------------------------------------------------------------

pub fn set_clipboard_text(text: &str) -> bool {
    let units: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = units.len() * std::mem::size_of::<u16>();
    for attempt in 0..5 {
        unsafe {
            if OpenClipboard(None).is_err() {
                if attempt < 4 {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                continue;
            }
            let mut ok = false;
            if EmptyClipboard().is_ok()
                && let Ok(handle) = GlobalAlloc(GMEM_MOVEABLE, bytes) {
                    let ptr = GlobalLock(handle) as *mut u16;
                    if !ptr.is_null() {
                        std::ptr::copy_nonoverlapping(units.as_ptr(), ptr, units.len());
                        let _ = GlobalUnlock(handle);
                        let clipboard_handle = HANDLE(handle.0);
                        if SetClipboardData(13, Some(clipboard_handle)).is_ok() {
                            ok = true;
                        } else {
                            let error = windows::Win32::Foundation::GetLastError();
                            crate::logging::error(&format!("SetClipboardData failed: {error:?}"));
                            let _ = GlobalFree(Some(HGLOBAL(handle.0)));
                        }
                    } else {
                        let _ = GlobalFree(Some(HGLOBAL(handle.0)));
                    }
                }
            let _ = CloseClipboard();
            if ok {
                return true;
            }
        }
    }
    false
}

// ---------------------------------------------------------------------------
// Hotkey parsing
// ---------------------------------------------------------------------------

const VK_LSHIFT: u16 = 0xA0;
const VK_LCONTROL: u16 = 0xA2;
const VK_LMENU: u16 = 0xA4;
const VK_LWIN: u16 = 0x5B;

pub fn parse_hotkey(input: &str) -> Result<Vec<u16>, String> {
    let parts: Vec<&str> = input
        .split('+')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if parts.is_empty() {
        return Err("快捷键为空".into());
    }
    let key_token = *parts.last().unwrap();
    if parts.len() == 1 && is_modifier(key_token) {
        return Err("快捷键缺少主键".into());
    }
    let mut keys: Vec<u16> = Vec::new();
    for modifier in &parts[..parts.len() - 1] {
        let vk = match modifier.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => VK_LCONTROL,
            "alt" => VK_LMENU,
            "shift" => VK_LSHIFT,
            "win" | "windows" | "super" => VK_LWIN,
            _ => return Err(format!("未知修饰键「{modifier}」")),
        };
        if !keys.contains(&vk) {
            keys.push(vk);
        }
    }
    let main = key_to_vk(key_token)?;
    if keys.contains(&main) {
        return Err("主键与修饰键重复".into());
    }
    keys.push(main);
    Ok(keys)
}

fn is_modifier(token: &str) -> bool {
    matches!(
        token.to_ascii_lowercase().as_str(),
        "ctrl" | "control" | "alt" | "shift" | "win" | "windows" | "super"
    )
}

fn key_to_vk(token: &str) -> Result<u16, String> {
    let token = token.trim();
    let lower = token.to_ascii_lowercase();
    if let Some(vk) = match lower.as_str() {
        "tab" => Some(0x09),
        "enter" | "return" => Some(0x0D),
        "esc" | "escape" => Some(0x1B),
        "space" => Some(0x20),
        "backspace" | "back" => Some(0x08),
        "delete" | "del" => Some(0x2E),
        "insert" | "ins" => Some(0x2D),
        "home" => Some(0x24),
        "end" => Some(0x23),
        "pageup" | "pgup" => Some(0x21),
        "pagedown" | "pgdn" => Some(0x22),
        "left" | "arrowleft" => Some(0x25),
        "up" | "arrowup" => Some(0x26),
        "right" | "arrowright" => Some(0x27),
        "down" | "arrowdown" => Some(0x28),
        "printscreen" | "prtsc" => Some(0x2C),
        "pause" => Some(0x13),
        "capslock" => Some(0x14),
        "volumeup" => Some(0xAF),
        "volumedown" => Some(0xAE),
        "volumemute" | "mute" => Some(0xAD),
        "mediaplaypause" | "playpause" => Some(0xB3),
        "medianext" | "nexttrack" => Some(0xB0),
        "mediaprev" | "prevtrack" => Some(0xB1),
        ";" => Some(0xBA),
        "=" => Some(0xBB),
        "," => Some(0xBC),
        "-" => Some(0xBD),
        "." => Some(0xBE),
        "/" => Some(0xBF),
        "`" => Some(0xC0),
        "[" => Some(0xDB),
        "\\" => Some(0xDC),
        "]" => Some(0xDD),
        "'" => Some(0xDE),
        _ => None,
    } {
        return Ok(vk);
    }
    let upper = token.to_ascii_uppercase();
    if upper.len() == 1 {
        let ch = upper.as_bytes()[0];
        if ch.is_ascii_alphanumeric() {
            return Ok(ch as u16);
        }
    }
    if let Some(rest) = upper.strip_prefix('F')
        && let Ok(number) = rest.parse::<u8>()
            && (1..=24).contains(&number) {
                return Ok(0x70 + (number - 1) as u16);
            }
    Err(format!("无法识别的按键「{token}」"))
}

// ---------------------------------------------------------------------------
// Built-in catalog
// ---------------------------------------------------------------------------

fn keys(chord: &str) -> Executor {
    Executor::Keys(parse_hotkey(chord).unwrap_or_else(|e| panic!("bad builtin chord {chord}: {e}")))
}

fn preset(
    id: &str,
    name: &str,
    category: &str,
    icon: &str,
    description: &str,
    executor: Executor,
) -> ActionDef {
    ActionDef {
        id: id.into(),
        name: name.into(),
        category: category.into(),
        icon: icon.into(),
        description: description.into(),
        params: Vec::new(),
        executor,
        source: ActionSource::Builtin,
    }
}

pub fn builtin_actions() -> Vec<ActionDef> {
    let edit = "编辑与剪贴板";
    let system = "窗口与系统";
    let browser = "浏览器与导航";
    let media = "媒体与音量";
    let launch = "启动与打开";
    let custom = "自定义动作";

    let mut actions = vec![
        preset("builtin.copy", "复制", edit, "copy", "复制当前选区到剪贴板（Ctrl+C）", keys("Ctrl+C")),
        preset("builtin.paste", "粘贴", edit, "paste", "粘贴剪贴板内容（Ctrl+V）", keys("Ctrl+V")),
        preset("builtin.cut", "剪切", edit, "cut", "剪切当前选区（Ctrl+X）", keys("Ctrl+X")),
        preset("builtin.undo", "撤销", edit, "undo", "撤销上一步操作（Ctrl+Z）", keys("Ctrl+Z")),
        preset("builtin.redo", "重做", edit, "redo", "重做上一步撤销（Ctrl+Y）", keys("Ctrl+Y")),
        preset("builtin.select-all", "全选", edit, "select-all", "全选当前内容（Ctrl+A）", keys("Ctrl+A")),
        preset("builtin.save", "保存", edit, "save", "保存当前文件（Ctrl+S）", keys("Ctrl+S")),
        preset("builtin.find", "查找", edit, "find", "查找当前内容（Ctrl+F）", keys("Ctrl+F")),
        preset("builtin.print", "打印", edit, "print", "打印当前内容（Ctrl+P）", keys("Ctrl+P")),
        preset("builtin.close-window", "关闭当前窗口", edit, "close", "关闭当前前台窗口（Alt+F4）", keys("Alt+F4")),
        preset("builtin.switch-window", "切换窗口", system, "switch", "切换最近使用的窗口（Alt+Tab）", keys("Alt+Tab")),
        preset("builtin.show-desktop", "显示桌面", system, "desktop", "显示或还原桌面（Win+D）", keys("Win+D")),
        preset("builtin.lock", "锁定电脑", system, "lock", "立即锁定当前 Windows 会话（Win+L）", Executor::Lock),
        preset("builtin.task-manager", "任务管理器", system, "taskmgr", "打开任务管理器（Ctrl+Shift+Esc）", keys("Ctrl+Shift+Esc")),
        preset("builtin.run", "运行", system, "run", "打开运行对话框（Win+R）", keys("Win+R")),
        preset("builtin.explorer", "文件资源管理器", system, "explorer", "打开文件资源管理器（Win+E）", keys("Win+E")),
        preset("builtin.settings", "系统设置", system, "settings", "打开 Windows 设置（Win+I）", keys("Win+I")),
        preset("builtin.screenshot", "截图", system, "screenshot", "打开系统截图工具（Win+Shift+S）", Executor::Open { target: "ms-screenclip:".into(), args: String::new() }),
        preset("builtin.clipboard-history", "剪贴板历史", system, "clipboard", "打开剪贴板历史（Win+V）", keys("Win+V")),
        preset("builtin.project", "投影", system, "project", "打开投影显示选项（Win+P）", keys("Win+P")),
        preset("builtin.task-view", "任务视图", system, "taskview", "打开任务视图（Win+Tab）", keys("Win+Tab")),
        preset("builtin.back", "后退", browser, "back", "当前应用后退（Alt+Left）", keys("Alt+Left")),
        preset("builtin.forward", "前进", browser, "forward", "当前应用前进（Alt+Right）", keys("Alt+Right")),
        preset("builtin.refresh", "刷新", browser, "refresh", "刷新当前页面（F5）", keys("F5")),
        preset("builtin.new-tab", "新建标签页", browser, "new-tab", "新建标签页（Ctrl+T）", keys("Ctrl+T")),
        preset("builtin.close-tab", "关闭标签页", browser, "close-tab", "关闭当前标签页（Ctrl+W）", keys("Ctrl+W")),
        preset("builtin.reopen-tab", "恢复关闭的标签页", browser, "reopen-tab", "恢复刚关闭的标签页（Ctrl+Shift+T）", keys("Ctrl+Shift+T")),
        preset("builtin.address-bar", "聚焦地址栏", browser, "address", "聚焦浏览器地址栏（Ctrl+L）", keys("Ctrl+L")),
        preset("builtin.volume-up", "音量加", media, "volume-up", "提高系统音量", keys("VolumeUp")),
        preset("builtin.volume-down", "音量减", media, "volume-down", "降低系统音量", keys("VolumeDown")),
        preset("builtin.mute", "静音", media, "mute", "切换系统静音", keys("VolumeMute")),
        preset("builtin.play-pause", "播放/暂停", media, "play-pause", "切换媒体播放与暂停", keys("MediaPlayPause")),
        preset("builtin.next-track", "下一曲", media, "next", "切换到下一首", keys("MediaNext")),
        preset("builtin.prev-track", "上一曲", media, "prev", "切换到上一首", keys("MediaPrev")),
        preset("builtin.notepad", "记事本", launch, "notepad", "打开 Windows 记事本", Executor::Open { target: "notepad.exe".into(), args: String::new() }),
        preset("builtin.calculator", "计算器", launch, "calculator", "打开计算器", Executor::Open { target: "calc.exe".into(), args: String::new() }),
        preset("builtin.terminal", "终端", launch, "terminal", "打开 Windows 终端，缺失时退回命令提示符", Executor::Open { target: "wt.exe".into(), args: String::new() }),
        preset("builtin.control-panel", "控制面板", launch, "control", "打开控制面板", Executor::Open { target: "control.exe".into(), args: String::new() }),
        preset("builtin.recycle-bin", "回收站", launch, "recycle", "打开回收站", Executor::Open { target: "shell:RecycleBinFolder".into(), args: String::new() }),
    ];

    actions.push(ActionDef {
        id: "custom.hotkey".into(),
        name: "自定义快捷键".into(),
        category: custom.into(),
        icon: "keyboard".into(),
        description: "发送任意组合键到当前前台应用".into(),
        params: vec![
            ParamDef::text("hotkey", "快捷键", true).with_kind(ParamKind::Hotkey),
        ],
        executor: Executor::CustomHotkey,
        source: ActionSource::Custom,
    });
    actions.push(ActionDef {
        id: "custom.open".into(),
        name: "打开程序/文件/文件夹".into(),
        category: custom.into(),
        icon: "open".into(),
        description: "用系统默认方式打开路径，可附带命令行参数".into(),
        params: vec![
            ParamDef::text("path", "路径", true).with_kind(ParamKind::Path),
            ParamDef::text("args", "参数（可选）", false),
        ],
        executor: Executor::CustomOpen,
        source: ActionSource::Custom,
    });
    actions.push(ActionDef {
        id: "custom.url".into(),
        name: "打开网址".into(),
        category: custom.into(),
        icon: "link".into(),
        description: "用默认浏览器打开 http/https 网址".into(),
        params: vec![
            ParamDef::text("url", "网址", true)
                .with_kind(ParamKind::Url)
                .with_default("https://"),
        ],
        executor: Executor::CustomUrl,
        source: ActionSource::Custom,
    });
    actions.push(ActionDef {
        id: "custom.text".into(),
        name: "输入文本".into(),
        category: custom.into(),
        icon: "text".into(),
        description: "把一段文本直接输入到当前前台应用".into(),
        params: vec![
            ParamDef::text("text", "文本", true).with_kind(ParamKind::Multiline),
        ],
        executor: Executor::CustomText,
        source: ActionSource::Custom,
    });
    actions
}

// ---------------------------------------------------------------------------
// Icon mapping (Segoe MDL2 Assets glyphs)
// ---------------------------------------------------------------------------

pub fn icon_glyph(name: &str) -> char {
    let code = match name {
        "copy" => 0xE8C8,
        "paste" => 0xE77F,
        "cut" => 0xE8C6,
        "undo" => 0xE7A7,
        "redo" => 0xE7A6,
        "select-all" => 0xE8B3,
        "save" => 0xE74E,
        "find" => 0xE721,
        "print" => 0xE749,
        "close" => 0xE8BB,
        "switch" => 0xE8AB,
        "desktop" => 0xE7F4,
        "lock" => 0xE72E,
        "taskmgr" => 0xE9D9,
        "run" => 0xE768,
        "explorer" => 0xE8B7,
        "settings" => 0xE713,
        "screenshot" => 0xE722,
        "clipboard" => 0xE77F,
        "project" => 0xE7F4,
        "taskview" => 0xE7C4,
        "back" => 0xE72B,
        "forward" => 0xE72A,
        "refresh" => 0xE72C,
        "new-tab" => 0xE710,
        "close-tab" => 0xE711,
        "reopen-tab" => 0xE7A7,
        "address" => 0xE8B7,
        "volume-up" => 0xE767,
        "volume-down" => 0xE993,
        "mute" => 0xE74F,
        "play-pause" => 0xE768,
        "next" => 0xE893,
        "prev" => 0xE892,
        "notepad" => 0xE70F,
        "calculator" => 0xE8EF,
        "terminal" => 0xE756,
        "control" => 0xE713,
        "recycle" => 0xE74D,
        "keyboard" => 0xE765,
        "open" => 0xE8E5,
        "link" => 0xE71B,
        "text" => 0xE8D2,
        "folder" => 0xE8B7,
        "calendar" => 0xE787,
        "plugin" => 0xE71D,
        "image" => 0xE91B,
        "code" => 0xE943,
        "star" => 0xE734,
        "clock" => 0xE823,
        "mail" => 0xE715,
        "search" => 0xE721,
        "power" => 0xE7E8,
        "home" => 0xE80F,
        "globe" => 0xE774,
        "tool" => 0xE90F,
        "music" => 0xE8D6,
        "video" => 0xE714,
        "game" => 0xE7FC,
        "chat" => 0xE8BD,
        "cloud" => 0xE753,
        "download" => 0xE896,
        "upload" => 0xE898,
        "share" => 0xE72D,
        "edit" => 0xE70F,
        "delete" => 0xE74D,
        "add" => 0xE710,
        "info" => 0xE946,
        "warning" => 0xE7BA,
        "error" => 0xE783,
        "check" => 0xE73E,
        _ => 0xE91F, // circle
    };
    char::from_u32(code).unwrap_or('\u{E91F}')
}

pub fn icon_names() -> Vec<&'static str> {
    vec![
        "circle", "copy", "paste", "cut", "undo", "redo", "save", "find", "print", "close",
        "switch", "desktop", "lock", "taskmgr", "run", "explorer", "settings", "screenshot",
        "clipboard", "project", "taskview", "back", "forward", "refresh", "new-tab", "close-tab",
        "address", "volume-up", "volume-down", "mute", "play-pause", "next", "prev", "notepad",
        "calculator", "terminal", "control", "recycle", "keyboard", "open", "link", "text",
        "folder", "calendar", "plugin", "image", "code", "star", "clock", "mail", "search",
        "power", "home", "globe", "tool", "music", "video", "game", "chat", "cloud", "download",
        "upload", "share", "edit", "delete", "add", "info", "warning", "error", "check",
    ]
}

#[allow(dead_code)]
fn _json_example() -> Value {
    json!({})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_has_39_builtins_and_4_custom() {
        let actions = builtin_actions();
        let builtins = actions
            .iter()
            .filter(|a| matches!(a.source, ActionSource::Builtin))
            .count();
        let custom = actions
            .iter()
            .filter(|a| matches!(a.source, ActionSource::Custom))
            .count();
        assert_eq!(builtins, 39);
        assert_eq!(custom, 4);
        let mut ids = std::collections::HashSet::new();
        for action in &actions {
            assert!(ids.insert(action.id.clone()), "duplicate id {}", action.id);
        }
    }

    #[test]
    fn hotkey_parser_handles_modifiers_and_keys() {
        assert_eq!(parse_hotkey("Ctrl+C").unwrap(), vec![0xA2, 0x43]);
        assert_eq!(
            parse_hotkey("Ctrl+Shift+Esc").unwrap(),
            vec![0xA2, 0xA0, 0x1B]
        );
        assert_eq!(parse_hotkey("Win+D").unwrap(), vec![0x5B, 0x44]);
        assert_eq!(parse_hotkey("Alt+F4").unwrap(), vec![0xA4, 0x73]);
        assert_eq!(parse_hotkey("F5").unwrap(), vec![0x74]);
        assert_eq!(parse_hotkey("VolumeUp").unwrap(), vec![0xAF]);
        assert!(parse_hotkey("").is_err());
        assert!(parse_hotkey("Ctrl").is_err());
        assert!(parse_hotkey("Hyper+C").is_err());
        assert!(parse_hotkey("F25").is_err());
    }

    #[test]
    fn every_builtin_chord_parses() {
        for action in builtin_actions() {
            if let Executor::Keys(vks) = action.executor {
                assert!(!vks.is_empty(), "{} has no keys", action.id);
            }
        }
    }

    #[test]
    fn param_validation_rejects_bad_values() {
        let def = find_or_custom("custom.hotkey");
        let bad = json!({"hotkey": "Ctrl+"});
        assert!(validate_params(&def, &bad).is_err());
        let good = json!({"hotkey": "Ctrl+Alt+K"});
        assert!(validate_params(&def, &good).is_ok());
        let url_def = find_or_custom("custom.url");
        assert!(validate_params(&url_def, &json!({"url": "ftp://x"})).is_err());
        assert!(validate_params(&url_def, &json!({"url": "https://example.com"})).is_ok());
    }

    fn find_or_custom(id: &str) -> ActionDef {
        builtin_actions()
            .into_iter()
            .find(|a| a.id == id)
            .unwrap()
    }
}
