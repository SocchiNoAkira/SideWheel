use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const CONFIG_VERSION: u32 = 1;
pub const MIN_ITEMS: usize = 1;
pub const MAX_ITEMS: usize = 8;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AppConfig {
    pub version: u32,
    pub enabled: bool,
    pub autostart: bool,
    pub trigger: TriggerConfig,
    pub wheel: WheelConfig,
    pub items: Vec<WheelItem>,
    pub blocking: BlockingConfig,
    pub plugins: PluginConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            version: CONFIG_VERSION,
            enabled: true,
            autostart: false,
            trigger: TriggerConfig::default(),
            wheel: WheelConfig::default(),
            items: default_items(),
            blocking: BlockingConfig::default(),
            plugins: PluginConfig::default(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct TriggerConfig {
    pub chord_window_ms: u16,
}

impl Default for TriggerConfig {
    fn default() -> Self {
        Self {
            chord_window_ms: 150,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct WheelConfig {
    pub diameter: u16,
}

impl Default for WheelConfig {
    fn default() -> Self {
        Self { diameter: 360 }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct WheelItem {
    pub id: String,
    pub label: String,
    pub icon: String,
    pub action_id: String,
    pub params: Value,
}

impl Default for WheelItem {
    fn default() -> Self {
        Self {
            id: String::new(),
            label: String::new(),
            icon: String::new(),
            action_id: String::new(),
            params: json!({}),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct BlockingConfig {
    pub fullscreen: bool,
    pub apps: Vec<BlockedApp>,
}

impl Default for BlockingConfig {
    fn default() -> Self {
        Self {
            fullscreen: true,
            apps: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct BlockedApp {
    pub name: String,
    pub path: String,
    pub enabled: bool,
}

impl Default for BlockedApp {
    fn default() -> Self {
        Self {
            name: String::new(),
            path: String::new(),
            enabled: true,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct PluginConfig {
    pub enabled: Vec<String>,
    /// Hash approved when the user enabled the plugin. A changed manifest or
    /// native DLL no longer matches and must be explicitly re-enabled.
    pub approved_hashes: BTreeMap<String, String>,
}

fn default_items() -> Vec<WheelItem> {
    vec![
        WheelItem {
            id: "item-copy".into(),
            label: "复制".into(),
            icon: "copy".into(),
            action_id: "builtin.copy".into(),
            params: json!({}),
        },
        WheelItem {
            id: "item-paste".into(),
            label: "粘贴".into(),
            icon: "paste".into(),
            action_id: "builtin.paste".into(),
            params: json!({}),
        },
        WheelItem {
            id: "item-screenshot".into(),
            label: "截图".into(),
            icon: "screenshot".into(),
            action_id: "builtin.screenshot".into(),
            params: json!({}),
        },
        WheelItem {
            id: "item-show-desktop".into(),
            label: "显示桌面".into(),
            icon: "desktop".into(),
            action_id: "builtin.show-desktop".into(),
            params: json!({}),
        },
    ]
}

pub fn app_data_dir() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("SideWheel")
}

pub fn local_data_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("SideWheel")
}

pub fn config_path() -> PathBuf {
    app_data_dir().join("config.json")
}

impl AppConfig {
    /// Keep persisted values inside the ranges the UI and runtime rely on.
    pub fn normalize(&mut self) {
        self.version = CONFIG_VERSION;
        self.trigger.chord_window_ms = self.trigger.chord_window_ms.clamp(80, 300);
        self.wheel.diameter = self.wheel.diameter.clamp(280, 480);

        if self.items.len() < MIN_ITEMS {
            self.items = default_items();
        }
        if self.items.len() > MAX_ITEMS {
            self.items.truncate(MAX_ITEMS);
        }

        let seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);

        for (index, item) in self.items.iter_mut().enumerate() {
            if item.id.trim().is_empty() {
                item.id = format!("item-{seed:x}-{index}");
            }
            if item.label.trim().is_empty() {
                item.label = format!("选项 {}", index + 1);
            }
            if item.label.chars().count() > 12 {
                item.label = item.label.chars().take(12).collect();
            }
            if item.icon.trim().is_empty() {
                item.icon = "circle".into();
            }
            if item.action_id.trim().is_empty() {
                item.action_id = "builtin.copy".into();
            }
            if item.params.is_null() {
                item.params = json!({});
            }
        }

        // IDs must be unique: later duplicates get a stable suffix.
        for index in 0..self.items.len() {
            let mut candidate = self.items[index].id.clone();
            let mut suffix = 1;
            while self.items[..index].iter().any(|other| other.id == candidate) {
                candidate = format!("{}-{suffix}", self.items[index].id);
                suffix += 1;
            }
            self.items[index].id = candidate;
        }

        for app in &mut self.blocking.apps {
            app.name = app.name.trim().to_string();
            app.path = app.path.trim().to_string();
        }
        self.blocking.apps.retain(|app| !app.name.is_empty());
    }
}

/// Load config, recovering from a corrupt file without discarding its contents.
pub fn load_or_default(path: &Path) -> AppConfig {
    if !path.exists() {
        let cfg = AppConfig::default();
        if let Err(error) = save(path, &cfg) {
            crate::logging::error(&format!("create default config failed: {error}"));
        } else {
            crate::logging::info("default config created");
        }
        return cfg;
    }

    match fs::read_to_string(path) {
        Ok(text) => match serde_json::from_str::<AppConfig>(&text) {
            Ok(mut cfg) => {
                cfg.normalize();
                cfg
            }
            Err(error) => {
                backup_corrupt(path, &text);
                crate::logging::error(&format!(
                    "config parse failed ({error}); backup kept and defaults restored"
                ));
                let cfg = AppConfig::default();
                let _ = save(path, &cfg);
                cfg
            }
        },
        Err(error) => {
            crate::logging::error(&format!(
                "config read failed ({error}); running with defaults"
            ));
            AppConfig::default()
        }
    }
}

fn backup_corrupt(path: &Path, text: &str) {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let backup = path.with_file_name(format!("config.corrupt-{stamp}.json"));
    if let Err(error) = fs::write(&backup, text) {
        crate::logging::error(&format!("could not back up corrupt config: {error}"));
    }
}

/// Atomic write: temp file, flush, then replace the destination.
pub fn save(path: &Path, cfg: &AppConfig) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "config path has no parent".to_string())?;
    fs::create_dir_all(parent).map_err(|e| format!("create config dir: {e}"))?;

    let json = serde_json::to_string_pretty(cfg).map_err(|e| format!("serialize config: {e}"))?;
    let tmp = path.with_extension("json.tmp");

    let mut file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&tmp)
        .map_err(|e| format!("open temp config: {e}"))?;
    file.write_all(json.as_bytes())
        .map_err(|e| format!("write temp config: {e}"))?;
    file.write_all(b"\n")
        .map_err(|e| format!("write temp config: {e}"))?;
    file.sync_all().map_err(|e| format!("flush temp config: {e}"))?;
    drop(file);

    fs::rename(&tmp, path).map_err(|e| format!("replace config: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_valid() {
        let mut cfg = AppConfig::default();
        cfg.normalize();
        assert_eq!(cfg.items.len(), 4);
        assert!(cfg.enabled);
        assert!(cfg.blocking.fullscreen);
        assert_eq!(cfg.trigger.chord_window_ms, 150);
        assert_eq!(cfg.wheel.diameter, 360);
    }

    #[test]
    fn normalization_clamps_and_limits() {
        let mut cfg = AppConfig {
            trigger: TriggerConfig {
                chord_window_ms: 999,
            },
            wheel: WheelConfig { diameter: 10 },
            items: (0..12)
                .map(|_| WheelItem {
                    id: "same".into(),
                    label: "x".repeat(30),
                    icon: String::new(),
                    action_id: String::new(),
                    params: Value::Null,
                })
                .collect(),
            ..AppConfig::default()
        };
        cfg.normalize();
        assert_eq!(cfg.trigger.chord_window_ms, 300);
        assert_eq!(cfg.wheel.diameter, 280);
        assert_eq!(cfg.items.len(), MAX_ITEMS);
        assert_eq!(cfg.items[0].label.chars().count(), 12);
        assert_eq!(cfg.items[0].icon, "circle");
        assert_eq!(cfg.items[0].params, json!({}));
        let unique: std::collections::HashSet<_> = cfg.items.iter().map(|i| &i.id).collect();
        assert_eq!(unique.len(), MAX_ITEMS);
    }

    #[test]
    fn empty_items_fall_back_to_defaults() {
        let mut cfg = AppConfig {
            items: Vec::new(),
            ..AppConfig::default()
        };
        cfg.normalize();
        assert_eq!(cfg.items.len(), 4);
        assert_eq!(cfg.items[0].action_id, "builtin.copy");
    }

    #[test]
    fn missing_fields_use_defaults() {
        let cfg: AppConfig = serde_json::from_str(r#"{"enabled":false}"#).unwrap();
        assert!(!cfg.enabled);
        assert_eq!(cfg.items.len(), 4);
        assert_eq!(cfg.trigger.chord_window_ms, 150);
    }
}
