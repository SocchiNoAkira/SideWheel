use crate::actions::{
    self, ActionDef, ActionSource, Executor, ParamDef, ParamKind, builtin_actions,
};
use crate::config::PluginConfig;
use crate::logging;
use crate::win::to_wide;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};
use std::sync::{OnceLock, RwLock};
use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_DEFAULT_DIRS, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
    LoadLibraryExW,
};
use windows::core::{PCSTR, PCWSTR};

const PLUGIN_API_VERSION: u32 = 1;

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default)]
struct Manifest {
    id: String,
    name: String,
    version: String,
    #[serde(rename = "apiVersion")]
    api_version: u32,
    description: String,
    entry: Option<String>,
    actions: Vec<ManifestAction>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default)]
struct ManifestAction {
    id: String,
    name: String,
    category: String,
    icon: String,
    description: String,
    #[serde(rename = "type")]
    action_type: String,
    target: String,
    args: String,
    params: Vec<ManifestParam>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default)]
struct ManifestParam {
    key: String,
    label: String,
    #[serde(rename = "type")]
    param_type: String,
    required: bool,
    default: String,
    options: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct PluginInfo {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub dir: PathBuf,
    pub native: bool,
    pub entry: Option<PathBuf>,
    pub hash: String,
    pub actions_count: usize,
    pub error: Option<String>,
    pub requested_enabled: bool,
    pub approved: bool,
    pub effective: bool,
}

impl PluginInfo {
    pub fn status_text(&self) -> &'static str {
        if self.error.is_some() {
            "加载失败"
        } else if self.effective {
            "已启用"
        } else if self.requested_enabled && !self.approved {
            "文件已变更，需重新启用"
        } else {
            "未启用"
        }
    }
}

struct Scanned {
    info: PluginInfo,
    manifest: Option<Manifest>,
}

static PLUGINS: OnceLock<RwLock<Vec<PluginInfo>>> = OnceLock::new();

fn plugins_cell() -> &'static RwLock<Vec<PluginInfo>> {
    PLUGINS.get_or_init(|| RwLock::new(Vec::new()))
}

pub fn list_plugins() -> Vec<PluginInfo> {
    plugins_cell()
        .read()
        .map(|p| p.clone())
        .unwrap_or_default()
}

pub fn find_plugin(id: &str) -> Option<PluginInfo> {
    plugins_cell()
        .read()
        .ok()
        .and_then(|p| p.iter().find(|info| info.id == id).cloned())
}

pub fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn plugin_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![exe_dir().join("plugins")];
    let user = crate::config::app_data_dir().join("plugins");
    if !dirs.contains(&user) {
        dirs.push(user);
    }
    dirs
}

pub fn open_plugins_folder() -> Result<PathBuf, String> {
    let dir = crate::config::app_data_dir().join("plugins");
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建插件目录失败：{e}"))?;
    std::process::Command::new("explorer.exe")
        .arg(&dir)
        .spawn()
        .map_err(|e| format!("打开插件目录失败：{e}"))?;
    Ok(dir)
}

fn fnv1a(bytes: &[u8], hash: &mut u64) {
    for &byte in bytes {
        *hash ^= byte as u64;
        *hash = hash.wrapping_mul(0x100000001b3);
    }
}

fn compute_hash(manifest_bytes: &[u8], entry: Option<&Path>) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    fnv1a(manifest_bytes, &mut hash);
    if let Some(entry) = entry
        && let Ok(bytes) = std::fs::read(entry)
    {
        fnv1a(&bytes, &mut hash);
    }
    format!("{hash:016x}")
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

fn safe_entry(dir: &Path, entry: &str) -> Result<PathBuf, String> {
    let relative = Path::new(entry);
    if relative.is_absolute()
        || relative
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err("entry 必须是插件目录内的相对路径".into());
    }
    let path = dir.join(relative);
    if !path.is_file() {
        return Err(format!("找不到插件入口文件：{}", path.display()));
    }
    Ok(path)
}

fn scan_all() -> Vec<Scanned> {
    let mut result = Vec::new();
    let mut seen_ids = HashSet::new();
    for dir in plugin_dirs() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut subdirs: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_dir())
            .collect();
        subdirs.sort();
        for subdir in subdirs {
            if let Some(scanned) = scan_one(&subdir) {
                if seen_ids.insert(scanned.info.id.clone()) {
                    result.push(scanned);
                } else {
                    logging::error(&format!(
                        "duplicate plugin id '{}' in {} skipped",
                        scanned.info.id,
                        subdir.display()
                    ));
                }
            }
        }
    }
    result
}

fn scan_one(dir: &Path) -> Option<Scanned> {
    let manifest_path = dir.join("plugin.json");
    if !manifest_path.is_file() {
        return None;
    }
    let fallback_name = dir
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "plugin".into());
    let bytes = match std::fs::read(&manifest_path) {
        Ok(bytes) => bytes,
        Err(error) => {
            return Some(Scanned {
                info: PluginInfo {
                    id: fallback_name.clone(),
                    name: fallback_name,
                    version: String::new(),
                    description: String::new(),
                    dir: dir.to_path_buf(),
                    native: false,
                    entry: None,
                    hash: String::new(),
                    actions_count: 0,
                    error: Some(format!("无法读取 plugin.json：{error}")),
                    requested_enabled: false,
                    approved: false,
                    effective: false,
                },
                manifest: None,
            });
        }
    };
    let manifest: Manifest = match serde_json::from_slice(&bytes) {
        Ok(m) => m,
        Err(error) => {
            return Some(Scanned {
                info: PluginInfo {
                    id: fallback_name.clone(),
                    name: fallback_name,
                    version: String::new(),
                    description: String::new(),
                    dir: dir.to_path_buf(),
                    native: false,
                    entry: None,
                    hash: compute_hash(&bytes, None),
                    actions_count: 0,
                    error: Some(format!("plugin.json 解析失败：{error}")),
                    requested_enabled: false,
                    approved: false,
                    effective: false,
                },
                manifest: None,
            });
        }
    };

    let mut error = validate_manifest(&manifest, dir).err();
    let entry_path = if error.is_none() {
        match manifest.entry.as_deref() {
            Some(entry) => match safe_entry(dir, entry) {
                Ok(path) => Some(path),
                Err(e) => {
                    error = Some(e);
                    None
                }
            },
            None => None,
        }
    } else {
        None
    };
    let hash = compute_hash(&bytes, entry_path.as_deref());
    let id = if valid_id(&manifest.id) {
        manifest.id.clone()
    } else {
        fallback_name.clone()
    };
    let info = PluginInfo {
        id,
        name: if manifest.name.trim().is_empty() {
            fallback_name
        } else {
            manifest.name.clone()
        },
        version: manifest.version.clone(),
        description: manifest.description.clone(),
        dir: dir.to_path_buf(),
        native: manifest.entry.is_some(),
        entry: entry_path,
        hash,
        actions_count: manifest.actions.len(),
        error,
        requested_enabled: false,
        approved: false,
        effective: false,
    };
    Some(Scanned {
        info,
        manifest: Some(manifest),
    })
}

fn validate_manifest(manifest: &Manifest, dir: &Path) -> Result<(), String> {
    if !valid_id(&manifest.id) {
        return Err("id 只能包含字母、数字、点、下划线和连字符（最长 64）".into());
    }
    if manifest.name.trim().is_empty() {
        return Err("name 不能为空".into());
    }
    if manifest.api_version != PLUGIN_API_VERSION {
        return Err(format!(
            "不支持的 apiVersion {}（当前仅支持 {}）",
            manifest.api_version, PLUGIN_API_VERSION
        ));
    }
    if manifest.entry.is_some()
        && let Some(entry) = manifest.entry.as_deref() {
            safe_entry(dir, entry)?;
        }
    let native = manifest.entry.is_some();
    let mut ids = HashSet::new();
    for action in &manifest.actions {
        if action.id.trim().is_empty()
            || !action
                .id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        {
            return Err(format!("动作 id「{}」无效", action.id));
        }
        if !ids.insert(action.id.clone()) {
            return Err(format!("动作 id「{}」重复", action.id));
        }
        if action.name.trim().is_empty() {
            return Err(format!("动作「{}」缺少 name", action.id));
        }
        if native {
            let mut param_keys = HashSet::new();
            for param in &action.params {
                if param.key.trim().is_empty() {
                    return Err(format!("动作「{}」的参数缺少 key", action.id));
                }
                if !param_keys.insert(param.key.clone()) {
                    return Err(format!("动作「{}」的参数 key「{}」重复", action.id, param.key));
                }
                parse_param_kind(&param.param_type, &param.options)?;
            }
        } else {
            if !action.params.is_empty() {
                return Err(format!(
                    "声明式动作「{}」不支持 params，请改用原生插件或内置自定义动作",
                    action.id
                ));
            }
            match action.action_type.as_str() {
                "hotkey" => {
                    actions::parse_hotkey(&action.target)
                        .map_err(|e| format!("动作「{}」快捷键无效：{e}", action.id))?;
                }
                "open" => {
                    if action.target.trim().is_empty() {
                        return Err(format!("动作「{}」缺少 target", action.id));
                    }
                }
                "url" => {
                    let lower = action.target.to_lowercase();
                    if !lower.starts_with("http://") && !lower.starts_with("https://") {
                        return Err(format!("动作「{}」网址必须以 http:// 或 https:// 开头", action.id));
                    }
                }
                "text" => {
                    if action.target.is_empty() {
                        return Err(format!("动作「{}」缺少 target 文本", action.id));
                    }
                }
                other => {
                    return Err(format!(
                        "动作「{}」的 type「{other}」无效（可用 hotkey/open/url/text）",
                        action.id
                    ));
                }
            }
        }
    }
    Ok(())
}

fn parse_param_kind(kind: &str, options: &[String]) -> Result<ParamKind, String> {
    Ok(match kind {
        "text" => ParamKind::Text,
        "multiline" => ParamKind::Multiline,
        "hotkey" => ParamKind::Hotkey,
        "path" => ParamKind::Path,
        "file" => ParamKind::File,
        "folder" => ParamKind::Folder,
        "url" => ParamKind::Url,
        "bool" => ParamKind::Bool,
        "choice" => {
            if options.is_empty() {
                return Err("choice 参数必须提供 options".into());
            }
            ParamKind::Choice(options.to_vec())
        }
        other => return Err(format!("未知参数类型「{other}」")),
    })
}

fn build_actions(plugin: &Manifest, info: &PluginInfo) -> Result<Vec<ActionDef>, String> {
    let native = info.native;
    let mut result = Vec::new();
    for action in &plugin.actions {
        let id = format!("plugin.{}.{}", plugin.id, action.id);
        let category = if action.category.trim().is_empty() {
            format!("插件 · {}", plugin.name)
        } else {
            action.category.clone()
        };
        let icon = if action.icon.trim().is_empty() {
            "plugin".to_string()
        } else {
            action.icon.clone()
        };
        let (params, executor) = if native {
            let entry = info
                .entry
                .clone()
                .ok_or_else(|| "原生插件缺少入口 DLL".to_string())?;
            let mut params = Vec::new();
            for p in &action.params {
                params.push(ParamDef {
                    key: p.key.clone(),
                    label: if p.label.trim().is_empty() {
                        p.key.clone()
                    } else {
                        p.label.clone()
                    },
                    kind: parse_param_kind(&p.param_type, &p.options)?,
                    required: p.required,
                    default: p.default.clone(),
                });
            }
            (
                params,
                Executor::NativePlugin {
                    plugin_id: plugin.id.clone(),
                    dll_path: entry,
                    action_id: action.id.clone(),
                },
            )
        } else {
            let executor = match action.action_type.as_str() {
                "hotkey" => Executor::Keys(actions::parse_hotkey(&action.target)?),
                "open" => Executor::Open {
                    target: action.target.clone(),
                    args: action.args.clone(),
                },
                "url" => Executor::Url(action.target.clone()),
                "text" => Executor::Text(action.target.clone()),
                other => return Err(format!("未知动作类型「{other}」")),
            };
            (Vec::new(), executor)
        };
        result.push(ActionDef {
            id,
            name: action.name.clone(),
            category,
            icon,
            description: action.description.clone(),
            params,
            executor,
            source: ActionSource::Plugin {
                plugin_id: plugin.id.clone(),
                native,
            },
        });
    }
    Ok(result)
}

/// Rescan plugins, rebuild the action registry, and refresh effective flags.
pub fn rebuild(config: &PluginConfig) {
    let mut scanned = scan_all();
    let mut all_actions = builtin_actions();
    let mut infos = Vec::new();

    for item in &mut scanned {
        let info = &mut item.info;
        info.requested_enabled = config.enabled.iter().any(|id| id == &info.id);
        info.approved = config
            .approved_hashes
            .get(&info.id)
            .map(|h| h == &info.hash)
            .unwrap_or(false);
        info.effective = info.error.is_none() && info.requested_enabled && info.approved;
        if info.error.is_none()
            && let Some(manifest) = &item.manifest
        {
            match build_actions(manifest, info) {
                Ok(plugin_actions) => {
                    info.actions_count = plugin_actions.len();
                    if info.effective {
                        all_actions.extend(plugin_actions);
                    }
                }
                Err(error) => {
                    info.error = Some(error);
                    info.effective = false;
                    info.actions_count = 0;
                }
            }
        }
        infos.push(info.clone());
    }

    actions::replace_actions(all_actions);
    if let Ok(mut guard) = plugins_cell().write() {
        *guard = infos;
    }
}

/// Toggle a plugin and keep the approval hash in sync. Returns the new state.
pub fn set_enabled(config: &mut PluginConfig, plugin_id: &str, enable: bool) -> Result<(), String> {
    let Some(info) = find_plugin(plugin_id) else {
        return Err(format!("找不到插件：{plugin_id}"));
    };
    if enable {
        if let Some(error) = &info.error {
            return Err(format!("插件无法启用：{error}"));
        }
        if !config.enabled.iter().any(|id| id == plugin_id) {
            config.enabled.push(plugin_id.to_string());
        }
        config
            .approved_hashes
            .insert(plugin_id.to_string(), info.hash.clone());
    } else {
        config.enabled.retain(|id| id != plugin_id);
        config.approved_hashes.remove(plugin_id);
    }
    rebuild(config);
    Ok(())
}

// ---------------------------------------------------------------------------
// Native plugin host ABI
// ---------------------------------------------------------------------------

#[repr(C)]
pub struct SwHostApi {
    pub struct_size: u32,
    pub api_version: u32,
    pub set_clipboard_text: Option<unsafe extern "system" fn(*const u16) -> i32>,
    pub log: Option<unsafe extern "system" fn(i32, *const u16)>,
}

unsafe extern "system" fn host_set_clipboard_text(text: *const u16) -> i32 {
    if text.is_null() {
        return 0;
    }
    let mut len = 0usize;
    unsafe {
        while len < 65_536 && *text.add(len) != 0 {
            len += 1;
        }
        let slice = std::slice::from_raw_parts(text, len);
        let value = String::from_utf16_lossy(slice);
        if actions::set_clipboard_text(&value) { 1 } else { 0 }
    }
}

unsafe extern "system" fn host_log(level: i32, message: *const u16) {
    if message.is_null() {
        return;
    }
    let mut len = 0usize;
    unsafe {
        while len < 8_192 && *message.add(len) != 0 {
            len += 1;
        }
        let slice = std::slice::from_raw_parts(message, len);
        let text = format!("[plugin] {}", String::from_utf16_lossy(slice));
        if level <= 1 {
            logging::error(&text);
        } else {
            logging::info(&text);
        }
    }
}

type VersionFn = unsafe extern "system" fn() -> u32;
type ExecuteFn = unsafe extern "system" fn(
    action_id: *const u16,
    params_json: *const u16,
    host: *const SwHostApi,
    error_buf: *mut u16,
    error_buf_len: usize,
) -> i32;

/// Pure file-integrity gate run before loading any native plugin DLL.
fn verify_approved_files(info: &PluginInfo, dll_path: &Path) -> Result<(), String> {
    if !dll_path.is_file() {
        return Err(format!("找不到插件 DLL：{}", dll_path.display()));
    }
    if info.entry.as_deref() != Some(dll_path) {
        return Err("插件入口文件与已批准路径不一致，请重新启用".into());
    }
    // Re-verify on disk at execution time: a file replaced after scanning must
    // never run under a previously approved hash.
    let manifest_bytes = std::fs::read(info.dir.join("plugin.json"))
        .map_err(|e| format!("读取插件清单失败：{e}"))?;
    let current_hash = compute_hash(&manifest_bytes, Some(dll_path));
    if current_hash != info.hash {
        return Err("插件清单或 DLL 已变更，请到“插件”页重新加载并启用".into());
    }
    Ok(())
}

fn proc_address(module: HMODULE, name: &[u8]) -> Option<unsafe extern "system" fn() -> isize> {
    unsafe { GetProcAddress(module, PCSTR(name.as_ptr())) }
}

/// Load a native plugin only when one of its actions runs, call its C ABI
/// entry point, and unload it again so idle memory stays flat.
pub fn execute_native(
    plugin_id: &str,
    dll_path: &Path,
    action_id: &str,
    params: &Value,
) -> Result<(), String> {
    let Some(info) = find_plugin(plugin_id) else {
        return Err(format!("找不到插件：{plugin_id}"));
    };
    if !info.effective {
        return Err("插件未启用或文件已变更，请到“插件”页重新启用".into());
    }
    verify_approved_files(&info, dll_path)?;
    let path_w = to_wide(&dll_path.to_string_lossy());
    let module = unsafe {
        LoadLibraryExW(
            PCWSTR(path_w.as_ptr()),
            None,
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
        )
    }
    .map_err(|e| format!("加载插件 DLL 失败：{e}"))?;

    let result = (|| -> Result<(), String> {
        let version_proc = proc_address(module, b"sw_plugin_api_version\0")
            .ok_or_else(|| "插件缺少 sw_plugin_api_version 导出".to_string())?;
        let execute_proc = proc_address(module, b"sw_plugin_execute\0")
            .ok_or_else(|| "插件缺少 sw_plugin_execute 导出".to_string())?;
        let version_fn: VersionFn = unsafe { std::mem::transmute(version_proc) };
        let execute_fn: ExecuteFn = unsafe { std::mem::transmute(execute_proc) };
        let version = unsafe { version_fn() };
        if version != PLUGIN_API_VERSION {
            return Err(format!(
                "插件 ABI 版本不匹配：插件为 {version}，宿主为 {PLUGIN_API_VERSION}"
            ));
        }

        let action_w = to_wide(action_id);
        let params_json = serde_json::to_string(params).map_err(|e| format!("序列化参数失败：{e}"))?;
        let params_w = to_wide(&params_json);
        let host = SwHostApi {
            struct_size: std::mem::size_of::<SwHostApi>() as u32,
            api_version: PLUGIN_API_VERSION,
            set_clipboard_text: Some(host_set_clipboard_text),
            log: Some(host_log),
        };
        let mut error_buf = [0u16; 512];
        let code = unsafe {
            execute_fn(
                action_w.as_ptr(),
                params_w.as_ptr(),
                &host,
                error_buf.as_mut_ptr(),
                error_buf.len(),
            )
        };
        if code != 0 {
            Ok(())
        } else {
            let len = error_buf.iter().position(|&c| c == 0).unwrap_or(error_buf.len());
            let message = String::from_utf16_lossy(&error_buf[..len]);
            Err(if message.is_empty() {
                "插件执行失败（未返回错误信息）".into()
            } else {
                message
            })
        }
    })();

    unsafe {
        let _ = FreeLibrary(module);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_validation() {
        assert!(valid_id("sample.pack"));
        assert!(valid_id("com.example_date-1"));
        assert!(!valid_id(""));
        assert!(!valid_id("bad id"));
        assert!(!valid_id("../escape"));
    }

    #[test]
    fn declarative_pack_scans_and_builds_actions() {
        let dir = std::env::temp_dir().join(format!("sidewheel-test-{}", std::process::id()));
        let pack = dir.join("pack");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&pack).unwrap();
        std::fs::write(
            pack.join("plugin.json"),
            r#"{
              "id": "test.pack",
              "name": "测试扩展包",
              "version": "1.0.0",
              "apiVersion": 1,
              "actions": [
                {"id": "open-downloads", "name": "打开下载", "icon": "folder", "type": "open", "target": "shell:Downloads"},
                {"id": "save-all", "name": "保存全部", "type": "hotkey", "target": "Ctrl+Shift+S"}
              ]
            }"#,
        )
        .unwrap();
        let scanned = scan_one(&pack).unwrap();
        assert!(scanned.info.error.is_none(), "{:?}", scanned.info.error);
        assert!(!scanned.info.native);
        assert_eq!(scanned.info.actions_count, 2);
        let list = build_actions(scanned.manifest.as_ref().unwrap(), &scanned.info).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].id, "plugin.test.pack.open-downloads");
        assert!(matches!(list[0].executor, Executor::Open { .. }));
        assert!(matches!(list[1].executor, Executor::Keys(_)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn native_manifest_requires_existing_entry() {
        let dir = std::env::temp_dir().join(format!("sidewheel-test-native-{}", std::process::id()));
        let pack = dir.join("native");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&pack).unwrap();
        std::fs::write(
            pack.join("plugin.json"),
            r#"{"id":"test.native","name":"Native","version":"1","apiVersion":1,"entry":"missing.dll","actions":[]}"#,
        )
        .unwrap();
        let scanned = scan_one(&pack).unwrap();
        assert!(scanned.info.error.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn native_manifest_rejects_duplicate_param_keys() {
        let dir = std::env::temp_dir().join(format!("sidewheel-test-params-{}", std::process::id()));
        let pack = dir.join("dup-param");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&pack).unwrap();
        std::fs::write(pack.join("dummy.dll"), b"not a dll").unwrap();
        std::fs::write(
            pack.join("plugin.json"),
            r#"{
              "id":"test.dupparam","name":"Dup","version":"1","apiVersion":1,"entry":"dummy.dll",
              "actions":[{
                "id":"act","name":"Act","type":"","params":[
                  {"key":"text","label":"A","type":"text"},
                  {"key":"text","label":"B","type":"text"}
                ]
              }]
            }"#,
        )
        .unwrap();
        let scanned = scan_one(&pack).unwrap();
        let error = scanned.info.error.expect("duplicate param key should fail");
        assert!(error.contains("重复"), "{error}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn native_plugin_hash_gate_rejects_tampered_files() {
        let dir = std::env::temp_dir().join(format!("sidewheel-test-hash-{}", std::process::id()));
        let pack = dir.join("hash-check");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&pack).unwrap();
        let dll = pack.join("entry.dll");
        std::fs::write(&dll, b"original bytes").unwrap();
        std::fs::write(
            pack.join("plugin.json"),
            r#"{"id":"test.hash","name":"Hash","version":"1","apiVersion":1,"entry":"entry.dll","actions":[]}"#,
        )
        .unwrap();
        let scanned = scan_one(&pack).unwrap();
        let info = scanned.info;

        assert!(verify_approved_files(&info, &dll).is_ok());

        // Replacing the DLL after approval must be rejected before LoadLibraryExW.
        std::fs::write(&dll, b"tampered bytes").unwrap();
        assert!(verify_approved_files(&info, &dll).is_err());
        std::fs::write(&dll, b"original bytes").unwrap();
        assert!(verify_approved_files(&info, &dll).is_ok());

        // A different entry path must also be rejected.
        let other = pack.join("other.dll");
        std::fs::write(&other, b"original bytes").unwrap();
        assert!(verify_approved_files(&info, &other).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
