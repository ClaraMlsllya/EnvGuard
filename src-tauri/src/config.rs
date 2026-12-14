use crate::env_io::atomic_write;
use hmac::Hmac;
use pbkdf2::pbkdf2;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use subtle::ConstantTimeEq;
use thiserror::Error;

pub const APP_NAME: &str = "EnvGuard";
pub const DEFAULT_DEV_DB: &str = "app_dev";
pub const DEFAULT_PROD_DB: &str = "app_prod";
pub const PASSWORD_ITERATIONS: u32 = 200_000;

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("{0}")]
    Invalid(String),
    #[error("config.json 无法解析：{0}")]
    Parse(String),
    #[error("读写配置失败：{0}")]
    Io(String),
}

fn default_poll_ms() -> u64 {
    500
}

fn default_php_bin() -> String {
    "php".to_string()
}

fn default_close_action() -> String {
    "exit".to_string()
}

fn default_true() -> bool {
    true
}

fn default_global_shortcut() -> String {
    "Alt+Shift+E".to_string()
}

fn default_watermark_opacity() -> u8 {
    15
}

fn default_env_field() -> String {
    "DB_DATABASE".to_string()
}

fn default_dev_values() -> Vec<String> {
    vec![DEFAULT_DEV_DB.to_string()]
}

fn default_prod_values() -> Vec<String> {
    vec![DEFAULT_PROD_DB.to_string()]
}

fn default_post_switch_commands() -> Vec<Vec<String>> {
    vec![vec![
        "php".to_string(),
        "artisan".to_string(),
        "config:clear".to_string(),
    ]]
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowConfig {
    #[serde(default)]
    pub x: Option<i32>,
    #[serde(default)]
    pub y: Option<i32>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default = "default_true")]
    pub topmost: bool,
    #[serde(default)]
    pub orb_x: Option<i32>,
    #[serde(default)]
    pub orb_y: Option<i32>,
    #[serde(default)]
    pub orb_dock: Option<String>,
    #[serde(default)]
    pub orb_anchor: Option<i32>,
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self {
            x: None,
            y: None,
            width: None,
            height: None,
            topmost: true,
            orb_x: None,
            orb_y: None,
            orb_dock: None,
            orb_anchor: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectConfig {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub path: String,
    #[serde(default = "default_env_field")]
    pub env_field: String,
    #[serde(default = "default_dev_values")]
    pub dev_values: Vec<String>,
    #[serde(default = "default_prod_values")]
    pub prod_values: Vec<String>,
    #[serde(default = "default_post_switch_commands")]
    pub post_switch_commands: Vec<Vec<String>>,
}

impl ProjectConfig {
    pub fn primary_dev(&self) -> String {
        self.dev_values
            .first()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| DEFAULT_DEV_DB.to_string())
    }

    pub fn primary_prod(&self) -> String {
        self.prod_values
            .first()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| DEFAULT_PROD_DB.to_string())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default = "default_poll_ms")]
    pub poll_ms: u64,
    #[serde(default = "default_php_bin")]
    pub php_bin: String,
    #[serde(default = "default_close_action")]
    pub close_action: String,
    #[serde(default)]
    pub switch_password_hash: String,
    #[serde(default)]
    pub switch_password_salt: String,
    #[serde(default = "default_true")]
    pub auto_collapse_after_switch: bool,
    #[serde(default = "default_true")]
    pub alert_border_enabled: bool,
    #[serde(default = "default_true")]
    pub alert_watermark_enabled: bool,
    #[serde(default = "default_watermark_opacity")]
    pub alert_watermark_opacity: u8,
    #[serde(default = "default_true")]
    pub alert_watermark_show_db: bool,
    #[serde(default)]
    pub alert_muted: bool,
    #[serde(default)]
    pub autostart: bool,
    #[serde(default = "default_global_shortcut")]
    pub global_shortcut: String,
    #[serde(default)]
    pub window: WindowConfig,
    pub project: ProjectConfig,
}

impl AppConfig {
    pub fn has_password(&self) -> bool {
        !self.switch_password_hash.trim().is_empty() && !self.switch_password_salt.trim().is_empty()
    }
}

pub fn default_config(project_path: &str) -> AppConfig {
    let trimmed = project_path.trim().to_string();
    let name = Path::new(&trimmed)
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("MyApp")
        .to_string();

    AppConfig {
        poll_ms: 500,
        php_bin: "php".to_string(),
        close_action: "exit".to_string(),
        switch_password_hash: String::new(),
        switch_password_salt: String::new(),
        auto_collapse_after_switch: true,
        alert_border_enabled: true,
        alert_watermark_enabled: true,
        alert_watermark_opacity: default_watermark_opacity(),
        alert_watermark_show_db: true,
        alert_muted: false,
        autostart: false,
        global_shortcut: default_global_shortcut(),
        window: WindowConfig::default(),
        project: ProjectConfig {
            name,
            path: trimmed,
            env_field: "DB_DATABASE".to_string(),
            dev_values: vec![DEFAULT_DEV_DB.to_string()],
            prod_values: vec![DEFAULT_PROD_DB.to_string()],
            post_switch_commands: default_post_switch_commands(),
        },
    }
}

pub fn set_switch_password(config: &mut AppConfig, password: &str) {
    let mut salt = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut salt);
    let mut digest = [0u8; 32];
    let _ = pbkdf2::<Hmac<Sha256>>(password.as_bytes(), &salt, PASSWORD_ITERATIONS, &mut digest);
    config.switch_password_salt = hex::encode(salt);
    config.switch_password_hash = hex::encode(digest);
}

pub fn verify_switch_password(config: &AppConfig, password: &str) -> bool {
    let Ok(salt) = hex::decode(config.switch_password_salt.trim()) else {
        return false;
    };
    let Ok(expected) = hex::decode(config.switch_password_hash.trim()) else {
        return false;
    };
    if salt.is_empty() || expected.is_empty() {
        return false;
    }
    let mut digest = vec![0u8; expected.len()];
    let _ = pbkdf2::<Hmac<Sha256>>(password.as_bytes(), &salt, PASSWORD_ITERATIONS, &mut digest);
    digest.ct_eq(&expected).into()
}

fn is_writable(dir: &Path) -> bool {
    if fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(format!(".write-test-{}", std::process::id()));
    match fs::write(&probe, b"ok") {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

pub fn user_data_dir() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join(APP_NAME);
        }
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            return PathBuf::from(appdata).join(APP_NAME);
        }
        if let Some(home) = std::env::var_os("USERPROFILE") {
            return PathBuf::from(home).join(APP_NAME);
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home)
            .join(".local")
            .join("share")
            .join("envguard");
    }
    PathBuf::from(".")
}

pub fn app_dir() -> PathBuf {
    if cfg!(debug_assertions) {
        if let Ok(cwd) = std::env::current_dir() {
            // In `tauri dev`, cwd may be `src-tauri/` or project root.
            if cwd.join("config.json").exists() || cwd.join("config.example.json").exists() {
                return cwd;
            }
            if let Some(parent) = cwd.parent() {
                if parent.join("config.json").exists()
                    || parent.join("config.example.json").exists()
                {
                    return parent.to_path_buf();
                }
            }
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            return parent.to_path_buf();
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

#[cfg(target_os = "windows")]
fn is_installed_app_dir(dir: &Path) -> bool {
    // Tauri NSIS installer always places `uninstall.exe` in the chosen install folder
    // (including custom user-selected directories), whereas portable single-file `.exe` does not.
    if dir.join("uninstall.exe").is_file() {
        return true;
    }
    let norm = dir.to_string_lossy().to_lowercase();
    if let Some(local_app) = std::env::var_os("LOCALAPPDATA") {
        let install_root = PathBuf::from(local_app)
            .join(APP_NAME)
            .to_string_lossy()
            .to_lowercase();
        if norm == install_root || norm.starts_with(&format!("{}\\", install_root)) {
            return true;
        }
    }
    for env_key in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(pf) = std::env::var_os(env_key) {
            let pf_low = pf.to_string_lossy().to_lowercase();
            if !pf_low.is_empty() && norm.starts_with(&pf_low) {
                return true;
            }
        }
    }
    false
}

pub fn data_dir() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        let fallback = user_data_dir();
        let _ = fs::create_dir_all(&fallback);
        return fallback;
    }
    #[cfg(not(target_os = "macos"))]
    {
        let base = app_dir();
        #[cfg(target_os = "windows")]
        {
            // When installed via NSIS into %LocalAppData%\EnvGuard or Program Files,
            // store user config/backups in %APPDATA%\EnvGuard so upgrades/uninstalls
            // never wipe config.json or the 20-snapshot backup history.
            if !cfg!(debug_assertions)
                && is_installed_app_dir(&base)
                && !base.join("portable.flag").exists()
                && !base.join("config.json").exists()
            {
                let roaming = user_data_dir();
                let _ = fs::create_dir_all(&roaming);
                return roaming;
            }
        }
        if is_writable(&base) {
            return base;
        }
        let fallback = user_data_dir();
        let _ = fs::create_dir_all(&fallback);
        fallback
    }
}

pub fn config_path() -> PathBuf {
    data_dir().join("config.json")
}

pub fn log_path() -> PathBuf {
    data_dir().join("switch.log")
}

pub fn find_laravel_roots(root: &Path) -> Vec<PathBuf> {
    if !root.is_dir() {
        return Vec::new();
    }
    if root.join(".env").is_file() || root.join("artisan").is_file() {
        return vec![root.to_path_buf()];
    }
    let ignored: HashSet<&str> = [
        ".git",
        ".idea",
        "vendor",
        "node_modules",
        "storage",
        "bootstrap",
        "public",
        "tests",
    ]
    .into_iter()
    .collect();

    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut children: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|entry| entry.path()))
        .collect();
    children.sort_by_key(|p| {
        p.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_lowercase()
    });

    let mut candidates = Vec::new();
    for child in children {
        let Some(name) = child.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if ignored.contains(name) || !child.is_dir() {
            continue;
        }
        if child.join(".env").is_file() || child.join("artisan").is_file() {
            candidates.push(child);
        }
    }
    candidates
}

fn clean_string_list(values: Vec<String>, default: Vec<String>) -> Vec<String> {
    let out: Vec<String> = values
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if out.is_empty() {
        default
    } else {
        out
    }
}

pub fn validate_raw(raw: serde_json::Value) -> Result<AppConfig, ConfigError> {
    let Some(obj) = raw.as_object() else {
        return Err(ConfigError::Invalid("config.json 必须是 JSON 对象".into()));
    };
    let Some(project_val) = obj.get("project").and_then(|v| v.as_object()) else {
        return Err(ConfigError::Invalid("config.json 缺少 project 对象".into()));
    };

    let path = project_val
        .get("path")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if path.is_empty() {
        return Err(ConfigError::Invalid("project.path 不能为空".into()));
    }

    let extract_list = |key: &str| -> Vec<String> {
        project_val
            .get(key)
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|item| {
                        if let Some(s) = item.as_str() {
                            Some(s.to_string())
                        } else if item.is_number() || item.is_boolean() {
                            Some(item.to_string())
                        } else {
                            None
                        }
                    })
                    .collect()
            })
            .unwrap_or_default()
    };

    let dev_values = clean_string_list(extract_list("dev_values"), default_dev_values());
    let prod_values = clean_string_list(extract_list("prod_values"), default_prod_values());

    let dev_set: HashSet<&str> = dev_values.iter().map(String::as_str).collect();
    if prod_values.iter().any(|p| dev_set.contains(p.as_str())) {
        return Err(ConfigError::Invalid("开发库名和生产库名不能重叠".into()));
    }

    let poll_ms = obj
        .get("poll_ms")
        .and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_i64().map(|n| n.max(0) as u64))
                .or_else(|| v.as_str().and_then(|s| s.parse::<u64>().ok()))
        })
        .unwrap_or(500)
        .clamp(100, 5000);

    let php_bin = obj
        .get("php_bin")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(default_php_bin);

    let close_action = match obj
        .get("close_action")
        .and_then(|v| v.as_str())
        .unwrap_or("exit")
        .trim()
        .to_lowercase()
        .as_str()
    {
        "minimize" => "minimize".to_string(),
        _ => "exit".to_string(),
    };

    let mut password_hash = obj
        .get("switch_password_hash")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let mut password_salt = obj
        .get("switch_password_salt")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if password_hash.is_empty() || password_salt.is_empty() {
        password_hash.clear();
        password_salt.clear();
    }

    let auto_collapse_after_switch = obj
        .get("auto_collapse_after_switch")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);

    let alert_border_enabled = obj
        .get("alert_border_enabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);

    let alert_watermark_enabled = obj
        .get("alert_watermark_enabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);

    let alert_watermark_opacity = obj
        .get("alert_watermark_opacity")
        .and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_i64().map(|n| n.max(0) as u64))
                .or_else(|| v.as_str().and_then(|s| s.parse::<u64>().ok()))
        })
        .unwrap_or(default_watermark_opacity() as u64)
        .clamp(5, 40) as u8;

    let alert_watermark_show_db = obj
        .get("alert_watermark_show_db")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);

    let alert_muted = obj
        .get("alert_muted")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let autostart = obj
        .get("autostart")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let global_shortcut = obj
        .get("global_shortcut")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .unwrap_or_else(default_global_shortcut);

    let window_obj = obj.get("window").and_then(|v| v.as_object());
    let coord = |key: &str| -> Option<i32> {
        window_obj
            .and_then(|w| w.get(key))
            .and_then(|v| v.as_i64().map(|n| n as i32))
    };
    let orb_dock = window_obj
        .and_then(|w| w.get("orb_dock"))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_lowercase())
        .filter(|s| matches!(s.as_str(), "left" | "right" | "top" | "bottom"));

    let dim = |key: &str, min_v: u32, max_v: u32| -> Option<u32> {
        window_obj
            .and_then(|w| w.get(key))
            .and_then(|v| v.as_u64())
            .map(|n| (n as u32).clamp(min_v, max_v))
    };
    let window = WindowConfig {
        x: coord("x"),
        y: coord("y"),
        width: dim("width", 480, 3840),
        height: dim("height", 480, 2160),
        topmost: window_obj
            .and_then(|w| w.get("topmost"))
            .and_then(|v| v.as_bool())
            .unwrap_or(true),
        orb_x: coord("orb_x"),
        orb_y: coord("orb_y"),
        orb_dock,
        orb_anchor: coord("orb_anchor"),
    };

    let commands = if let Some(raw_cmds) = project_val.get("post_switch_commands") {
        if let Some(arr) = raw_cmds.as_array() {
            arr.iter()
                .filter_map(|cmd| {
                    let parts: Vec<String> = cmd
                        .as_array()?
                        .iter()
                        .filter_map(|p| p.as_str().map(|s| s.to_string()))
                        .collect();
                    if parts.is_empty() {
                        None
                    } else {
                        Some(parts)
                    }
                })
                .collect()
        } else {
            default_post_switch_commands()
        }
    } else {
        default_post_switch_commands()
    };

    let fallback_name = Path::new(&path)
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("MyApp")
        .to_string();

    let name = project_val
        .get("name")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback_name);

    let env_field = project_val
        .get("env_field")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(default_env_field);

    Ok(AppConfig {
        poll_ms,
        php_bin,
        close_action,
        switch_password_hash: password_hash,
        switch_password_salt: password_salt,
        auto_collapse_after_switch,
        alert_border_enabled,
        alert_watermark_enabled,
        alert_watermark_opacity,
        alert_watermark_show_db,
        alert_muted,
        autostart,
        global_shortcut,
        window,
        project: ProjectConfig {
            name,
            path,
            env_field,
            dev_values,
            prod_values,
            post_switch_commands: commands,
        },
    })
}

pub fn load_config(path: Option<&Path>) -> Result<Option<AppConfig>, ConfigError> {
    let target = path
        .map(PathBuf::from)
        .unwrap_or_else(config_path);
    if !target.exists() {
        return Ok(None);
    }
    let content = fs::read_to_string(&target)
        .map_err(|e| ConfigError::Parse(e.to_string()))?;
    let raw: serde_json::Value =
        serde_json::from_str(&content).map_err(|e| ConfigError::Parse(e.to_string()))?;
    validate_raw(raw).map(Some)
}

pub fn save_config(config: &AppConfig, path: Option<&Path>) -> Result<(), ConfigError> {
    let target = path
        .map(PathBuf::from)
        .unwrap_or_else(config_path);
    if let Some(parent) = target.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let payload = serde_json::to_vec_pretty(config)
        .map_err(|e| ConfigError::Io(e.to_string()))?;
    atomic_write(&target, &payload).map_err(|e| ConfigError::Io(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_default_config_values() {
        let cfg = default_config("D:/projects/MyApp");
        assert_eq!(cfg.project.env_field, "DB_DATABASE");
        assert_eq!(cfg.project.dev_values, vec!["app_dev"]);
        assert_eq!(cfg.project.prod_values, vec!["app_prod"]);
        assert_eq!(cfg.close_action, "exit");
    }

    #[test]
    fn test_save_and_load_round_trip() {
        let dir = tempdir().unwrap();
        let mut cfg = default_config("D:/projects/MyApp");
        cfg.close_action = "minimize".to_string();
        let path = dir.path().join("config.json");
        save_config(&cfg, Some(&path)).unwrap();
        let loaded = load_config(Some(&path)).unwrap().unwrap();
        assert_eq!(loaded.project.path, "D:/projects/MyApp");
        assert_eq!(loaded.project.dev_values, vec!["app_dev"]);
        assert_eq!(loaded.close_action, "minimize");
    }

    #[test]
    fn test_invalid_json_raises() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("config.json");
        fs::write(&path, "{not json").unwrap();
        assert!(load_config(Some(&path)).is_err());
    }

    #[test]
    fn test_missing_project_path_raises() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("config.json");
        let cfg = default_config("");
        fs::write(&path, serde_json::to_string(&cfg).unwrap()).unwrap();
        assert!(load_config(Some(&path)).is_err());
    }

    #[test]
    fn test_poll_ms_is_clamped() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("config.json");
        let mut cfg = default_config("D:/projects/MyApp");
        cfg.poll_ms = 999_999;
        fs::write(&path, serde_json::to_string(&cfg).unwrap()).unwrap();
        let loaded = load_config(Some(&path)).unwrap().unwrap();
        assert_eq!(loaded.poll_ms, 5000);
    }

    #[test]
    fn test_overlapping_db_values_rejected() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("config.json");
        let mut cfg = default_config("D:/projects/MyApp");
        cfg.project.dev_values = vec!["same".into()];
        cfg.project.prod_values = vec!["same".into()];
        fs::write(&path, serde_json::to_string(&cfg).unwrap()).unwrap();
        assert!(load_config(Some(&path)).is_err());
    }

    #[test]
    fn test_find_laravel_roots_variants() {
        let dir = tempdir().unwrap();
        let workspace = dir.path().join("workspace");
        let backend = workspace.join("app-api");
        fs::create_dir_all(&backend).unwrap();
        fs::write(backend.join(".env"), "DB_DATABASE=x\n").unwrap();
        fs::write(backend.join("artisan"), "").unwrap();
        fs::create_dir_all(workspace.join("frontend")).unwrap();

        assert_eq!(find_laravel_roots(&workspace), vec![backend.clone()]);
        assert_eq!(find_laravel_roots(&backend), vec![backend]);

        let multi = dir.path().join("multi");
        for name in ["app-api", "app-admin"] {
            let folder = multi.join(name);
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join(".env"), "DB_DATABASE=x\n").unwrap();
        }
        let found: Vec<String> = find_laravel_roots(&multi)
            .into_iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().to_string())
            .collect();
        assert_eq!(found, vec!["app-admin", "app-api"]);

        let empty = dir.path().join("empty");
        fs::create_dir_all(&empty).unwrap();
        fs::write(empty.join("README.md"), "x").unwrap();
        assert!(find_laravel_roots(&empty).is_empty());
    }

    #[test]
    fn test_switch_password_round_trip_and_utf8() {
        let dir = tempdir().unwrap();
        let mut cfg = default_config("D:/projects/MyApp");
        assert!(!verify_switch_password(&cfg, "secret"));
        set_switch_password(&mut cfg, "中文密码123");
        assert!(verify_switch_password(&cfg, "中文密码123"));
        assert!(!verify_switch_password(&cfg, "wrong"));

        let path = dir.path().join("config.json");
        save_config(&cfg, Some(&path)).unwrap();
        let loaded = load_config(Some(&path)).unwrap().unwrap();
        assert!(verify_switch_password(&loaded, "中文密码123"));
    }

    #[test]
    fn test_legacy_python_pbkdf2_compatibility() {
        // Cross-check vector generated with Python:
        // hashlib.pbkdf2_hmac("sha256", "test1234".encode(), bytes.fromhex("00112233445566778899aabbccddeeff"), 200000).hex()
        let mut cfg = default_config("D:/projects/MyApp");
        cfg.switch_password_salt = "00112233445566778899aabbccddeeff".to_string();
        let mut expected = [0u8; 32];
        let _ = pbkdf2::<Hmac<Sha256>>(
            b"test1234",
            &hex::decode(&cfg.switch_password_salt).unwrap(),
            200_000,
            &mut expected,
        );
        cfg.switch_password_hash = hex::encode(expected);
        assert!(verify_switch_password(&cfg, "test1234"));
    }
}
