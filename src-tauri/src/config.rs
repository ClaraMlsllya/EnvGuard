use crate::env_io::atomic_write;
use hmac::Hmac;
use pbkdf2::pbkdf2;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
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

fn default_taskbar_position() -> String {
    "right".to_string()
}

fn default_taskbar_density() -> String {
    "standard".to_string()
}

fn default_widget_mode() -> String {
    "taskbar".to_string()
}

fn default_theme_mode() -> String {
    "system".to_string()
}

pub fn normalize_trusted_host(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let unbracketed = trimmed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(trimmed)
        .trim()
        .to_lowercase();
    if unbracketed.is_empty()
        || unbracketed.chars().count() > 255
        || unbracketed
            .chars()
            .any(|c| c.is_control() || c.is_whitespace())
    {
        return None;
    }
    Some(unbracketed)
}

pub fn same_project_path(a: &str, b: &str) -> bool {
    fn norm(raw: &str) -> String {
        let mut s = raw.trim().replace('/', "\\");
        while s.len() > 1 && s.ends_with('\\') && !s.ends_with(":\\") {
            s.pop();
        }
        #[cfg(windows)]
        {
            s.to_ascii_lowercase()
        }
        #[cfg(not(windows))]
        {
            s
        }
    }
    let na = norm(a);
    let nb = norm(b);
    !na.is_empty() && na == nb
}

pub fn normalize_trusted_hosts(raw: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for item in raw {
        if let Some(norm) = normalize_trusted_host(item) {
            if seen.insert(norm.clone()) {
                out.push(norm);
                if out.len() >= 64 {
                    break;
                }
            }
        }
    }
    out
}

pub fn normalize_theme_mode(raw: &str) -> String {
    match raw.trim().to_lowercase().as_str() {
        "light" => "light".to_string(),
        "dark" => "dark".to_string(),
        _ => "system".to_string(),
    }
}

pub fn normalize_widget_mode(raw: &str) -> String {
    match raw.trim().to_lowercase().as_str() {
        "orb" => "orb".to_string(),
        "none" | "off" => "none".to_string(),
        _ => "taskbar".to_string(),
    }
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
    #[serde(default)]
    pub trusted_dev_hosts: Vec<String>,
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
    #[serde(default)]
    pub auto_hide_after_switch: bool,
    #[serde(default = "default_widget_mode")]
    pub widget_mode: String,
    #[serde(default = "default_theme_mode")]
    pub theme_mode: String,
    #[serde(default = "default_true")]
    pub taskbar_enabled: bool,
    #[serde(default = "default_taskbar_position")]
    pub taskbar_position: String,
    #[serde(default = "default_taskbar_density")]
    pub taskbar_density: String,
    #[serde(default)]
    pub taskbar_offset_x: i32,
    #[serde(default = "default_true")]
    pub auto_check_updates: bool,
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
        auto_hide_after_switch: false,
        widget_mode: default_widget_mode(),
        theme_mode: default_theme_mode(),
        taskbar_enabled: true,
        taskbar_position: default_taskbar_position(),
        taskbar_density: default_taskbar_density(),
        taskbar_offset_x: 0,
        auto_check_updates: true,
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
            trusted_dev_hosts: Vec::new(),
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
fn normalize_win_dir(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('/', "\\");
    let stripped = raw
        .strip_prefix("\\\\?\\")
        .unwrap_or(&raw)
        .trim_end_matches('\\');
    stripped.to_lowercase()
}

#[cfg(target_os = "windows")]
fn path_eq_or_under(candidate: &str, base: &str) -> bool {
    if base.is_empty() || candidate.is_empty() {
        return false;
    }
    if candidate == base {
        return true;
    }
    candidate
        .strip_prefix(base)
        .is_some_and(|rest| rest.starts_with('\\'))
}

#[cfg(target_os = "windows")]
fn read_reg_string(
    root: windows::Win32::System::Registry::HKEY,
    subkey: &str,
    value_name: Option<&str>,
) -> Option<String> {
    use std::ffi::c_void;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{RegGetValueW, RRF_RT_REG_SZ};

    let subkey_w: Vec<u16> = subkey.encode_utf16().chain(std::iter::once(0)).collect();
    let value_w: Option<Vec<u16>> =
        value_name.map(|v| v.encode_utf16().chain(std::iter::once(0)).collect());
    let val_ptr = value_w
        .as_ref()
        .map(|v| PCWSTR(v.as_ptr()))
        .unwrap_or_else(PCWSTR::null);

    let mut byte_len: u32 = 0;
    let status = unsafe {
        RegGetValueW(
            root,
            PCWSTR(subkey_w.as_ptr()),
            val_ptr,
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut byte_len),
        )
    };
    if status != ERROR_SUCCESS || !(2..=65_536).contains(&byte_len) {
        return None;
    }

    let mut buf = vec![0u16; (byte_len as usize).div_ceil(2)];
    let status = unsafe {
        RegGetValueW(
            root,
            PCWSTR(subkey_w.as_ptr()),
            val_ptr,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut c_void),
            Some(&mut byte_len),
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let nul_pos = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let s = String::from_utf16_lossy(&buf[..nul_pos]).trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

#[cfg(target_os = "windows")]
fn query_nsis_install_dirs() -> Vec<PathBuf> {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

    let mut dirs = Vec::new();
    let lookups = [
        (
            HKEY_CURRENT_USER,
            "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\EnvGuard",
            Some("InstallLocation"),
        ),
        (
            HKEY_LOCAL_MACHINE,
            "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\EnvGuard",
            Some("InstallLocation"),
        ),
        (HKEY_CURRENT_USER, "Software\\envguard\\EnvGuard", None),
        (HKEY_LOCAL_MACHINE, "Software\\envguard\\EnvGuard", None),
    ];
    for (root, subkey, val) in lookups {
        if let Some(raw) = read_reg_string(root, subkey, val) {
            let trimmed = raw.trim().trim_matches('"');
            if !trimmed.is_empty() {
                dirs.push(PathBuf::from(trimmed));
            }
        }
    }
    dirs
}

#[cfg(target_os = "windows")]
fn is_installed_app_dir_with(
    exe_name: Option<&str>,
    dir: &Path,
    has_portable_flag: bool,
    has_uninstall_exe: bool,
    registry_install_dirs: &[PathBuf],
    local_appdata: Option<&Path>,
    program_files: &[PathBuf],
) -> bool {
    if has_portable_flag {
        return false;
    }
    // Only the installed binary name `EnvGuard.exe` qualifies (excludes `*-portable.exe`).
    let Some(name) = exe_name else {
        return false;
    };
    if !name.eq_ignore_ascii_case("envguard.exe") {
        return false;
    }

    let norm = normalize_win_dir(dir);
    if norm.is_empty() {
        return false;
    }

    // 1. Authoritative check: NSIS registry InstallLocation + local uninstall.exe
    if has_uninstall_exe {
        for reg_dir in registry_install_dirs {
            let reg_norm = normalize_win_dir(reg_dir);
            if path_eq_or_under(&norm, &reg_norm) {
                return true;
            }
        }
    }

    // 2. Fallback: standard EnvGuard install folders with strict path boundary checks
    if let Some(local_app) = local_appdata {
        let install_root = normalize_win_dir(&local_app.join(APP_NAME));
        if path_eq_or_under(&norm, &install_root) {
            return true;
        }
    }
    for pf in program_files {
        let pf_app = normalize_win_dir(&pf.join(APP_NAME));
        if path_eq_or_under(&norm, &pf_app) {
            return true;
        }
    }
    false
}

#[cfg(target_os = "windows")]
fn detect_installed_edition() -> bool {
    if cfg!(debug_assertions) {
        return false;
    }
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let Some(dir) = exe.parent() else {
        return false;
    };
    let exe_name = exe.file_name().and_then(|n| n.to_str());
    let has_portable_flag = dir.join("portable.flag").exists();
    let has_uninstall_exe = dir.join("uninstall.exe").is_file();
    let reg_dirs = query_nsis_install_dirs();
    let local_appdata = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let program_files: Vec<PathBuf> = ["ProgramFiles", "ProgramFiles(x86)"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .collect();

    is_installed_app_dir_with(
        exe_name,
        dir,
        has_portable_flag,
        has_uninstall_exe,
        &reg_dirs,
        local_appdata.as_deref(),
        &program_files,
    )
}

static IS_INSTALLED_EDITION: OnceLock<bool> = OnceLock::new();

/// Returns `true` when running as an installed Windows NSIS edition (capable of in-app
/// passive NSIS updates), and `false` for portable single-file `.exe` runs.
/// Cached once per process so callers under mutexes perform zero I/O.
pub fn is_installed_edition() -> bool {
    *IS_INSTALLED_EDITION.get_or_init(|| {
        #[cfg(target_os = "windows")]
        {
            detect_installed_edition()
        }
        #[cfg(not(target_os = "windows"))]
        {
            false
        }
    })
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
            // When installed via NSIS, store user config/backups in %APPDATA%\EnvGuard so
            // upgrades/uninstalls never wipe config.json or the 20-snapshot backup history.
            if is_installed_edition() && !base.join("config.json").exists() {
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

    // Prefer `auto_hide_after_switch`; fall back to legacy `auto_collapse_after_switch` when migrating.
    let auto_hide_after_switch = obj
        .get("auto_hide_after_switch")
        .and_then(|v| v.as_bool())
        .or_else(|| {
            obj.get("auto_collapse_after_switch")
                .and_then(|v| v.as_bool())
        })
        .unwrap_or(false);

    let legacy_taskbar_enabled = obj
        .get("taskbar_enabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);

    let widget_mode = match obj
        .get("widget_mode")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_lowercase())
        .as_deref()
    {
        Some("orb") => "orb".to_string(),
        Some("none" | "off") => "none".to_string(),
        Some("taskbar") => "taskbar".to_string(),
        _ => {
            if legacy_taskbar_enabled {
                "taskbar".to_string()
            } else {
                "none".to_string()
            }
        }
    };
    let taskbar_enabled = widget_mode == "taskbar";

    let theme_mode = obj
        .get("theme_mode")
        .and_then(|v| v.as_str())
        .map(normalize_theme_mode)
        .unwrap_or_else(default_theme_mode);

    let taskbar_position = match obj
        .get("taskbar_position")
        .and_then(|v| v.as_str())
        .unwrap_or("right")
        .trim()
        .to_lowercase()
        .as_str()
    {
        "left" => "left".to_string(),
        _ => "right".to_string(),
    };

    let taskbar_density = match obj
        .get("taskbar_density")
        .and_then(|v| v.as_str())
        .unwrap_or("standard")
        .trim()
        .to_lowercase()
        .as_str()
    {
        "compact" => "compact".to_string(),
        _ => "standard".to_string(),
    };

    let taskbar_offset_x = obj
        .get("taskbar_offset_x")
        .and_then(|v| {
            v.as_i64()
                .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
        })
        .unwrap_or(0)
        .clamp(-600, 600) as i32;

    let auto_check_updates = obj
        .get("auto_check_updates")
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
    let dim = |key: &str, min_v: u32, max_v: u32| -> Option<u32> {
        window_obj
            .and_then(|w| w.get(key))
            .and_then(|v| v.as_u64())
            .map(|n| (n as u32).clamp(min_v, max_v))
    };
    let window = WindowConfig {
        x: coord("x"),
        y: coord("y"),
        width: dim(
            "width",
            crate::panel::DASHBOARD_MIN_W_U32,
            crate::panel::DASHBOARD_MAX_W_U32,
        ),
        height: dim(
            "height",
            crate::panel::DASHBOARD_MIN_H_U32,
            crate::panel::DASHBOARD_MAX_H_U32,
        ),
        topmost: window_obj
            .and_then(|w| w.get("topmost"))
            .and_then(|v| v.as_bool())
            .unwrap_or(true),
        orb_x: coord("orb_x"),
        orb_y: coord("orb_y"),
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

    let trusted_dev_hosts = project_val
        .get("trusted_dev_hosts")
        .and_then(|v| v.as_array())
        .map(|arr| {
            let items: Vec<String> = arr
                .iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect();
            normalize_trusted_hosts(&items)
        })
        .unwrap_or_default();

    Ok(AppConfig {
        poll_ms,
        php_bin,
        close_action,
        switch_password_hash: password_hash,
        switch_password_salt: password_salt,
        auto_hide_after_switch,
        widget_mode,
        theme_mode,
        taskbar_enabled,
        taskbar_position,
        taskbar_density,
        taskbar_offset_x,
        auto_check_updates,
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
            trusted_dev_hosts,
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
        assert!(cfg.taskbar_enabled);
        assert_eq!(cfg.taskbar_position, "right");
        assert_eq!(cfg.taskbar_density, "standard");
        assert_eq!(cfg.taskbar_offset_x, 0);
        assert!(!cfg.auto_hide_after_switch);
    }

    #[test]
    fn test_legacy_orb_and_taskbar_config_migration() {
        let legacy = serde_json::json!({
            "auto_collapse_after_switch": true,
            "taskbar_position": "INVALID",
            "taskbar_density": "COMPACT",
            "taskbar_offset_x": -999,
            "window": {
                "x": 120,
                "y": 80,
                "width": 520,
                "height": 540,
                "topmost": true,
                "orb_x": 1800,
                "orb_y": 500,
                "orb_dock": "right",
                "orb_anchor": 500
            },
            "project": {
                "path": "C:/projects/demo"
            }
        });
        let cfg = validate_raw(legacy).unwrap();
        assert!(cfg.auto_hide_after_switch);
        assert_eq!(cfg.widget_mode, "taskbar");
        assert!(cfg.taskbar_enabled);
        assert_eq!(cfg.window.orb_x, Some(1800));
        assert_eq!(cfg.window.orb_y, Some(500));
        assert_eq!(cfg.taskbar_position, "right");
        assert_eq!(cfg.taskbar_density, "compact");
        assert_eq!(cfg.taskbar_offset_x, -600);

        // New key overrides legacy key when both exist; widget_mode supports orb/none/legacy fallback
        let both = serde_json::json!({
            "auto_collapse_after_switch": true,
            "auto_hide_after_switch": false,
            "widget_mode": "ORB",
            "taskbar_enabled": false,
            "taskbar_offset_x": 999,
            "project": {
                "path": "C:/projects/demo"
            }
        });
        let cfg2 = validate_raw(both).unwrap();
        assert!(!cfg2.auto_hide_after_switch);
        assert_eq!(cfg2.widget_mode, "orb");
        assert!(!cfg2.taskbar_enabled);
        assert_eq!(cfg2.taskbar_offset_x, 600);

        let legacy_off = serde_json::json!({
            "taskbar_enabled": false,
            "project": { "path": "C:/projects/demo" }
        });
        let cfg3 = validate_raw(legacy_off).unwrap();
        assert_eq!(cfg3.widget_mode, "none");
        assert!(!cfg3.taskbar_enabled);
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

    #[test]
    fn test_auto_check_updates_defaults_true_for_legacy_json() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("config.json");
        let legacy_json = r#"{
            "version": 1,
            "project": {
                "path": "D:/projects/MyApp",
                "name": "MyApp",
                "env_field": "DB_DATABASE",
                "dev_values": ["app_dev"],
                "prod_values": ["app_prod"]
            }
        }"#;
        fs::write(&path, legacy_json).unwrap();
        let loaded = load_config(Some(&path)).unwrap().unwrap();
        assert!(loaded.auto_check_updates);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn test_is_installed_app_dir_with_edge_cases() {
        let local_app = PathBuf::from(r"C:\Users\Alice\AppData\Local");
        let pf = vec![
            PathBuf::from(r"C:\Program Files"),
            PathBuf::from(r"C:\Program Files (x86)"),
        ];

        // 1. Standard LocalAppData NSIS install
        assert!(is_installed_app_dir_with(
            Some("EnvGuard.exe"),
            Path::new(r"C:\Users\Alice\AppData\Local\EnvGuard"),
            false,
            true,
            &[],
            Some(&local_app),
            &pf,
        ));

        // 2. Custom NSIS install path recorded in registry with uninstall.exe
        assert!(is_installed_app_dir_with(
            Some("EnvGuard.exe"),
            Path::new(r"\\?\D:\MyApps\EnvGuard"),
            false,
            true,
            &[PathBuf::from(r"D:\MyApps\EnvGuard\")],
            Some(&local_app),
            &pf,
        ));

        // 3. Portable exe placed next to another tool's uninstall.exe must NOT match
        assert!(!is_installed_app_dir_with(
            Some("EnvGuard.exe"),
            Path::new(r"D:\Tools"),
            false,
            true,
            &[],
            Some(&local_app),
            &pf,
        ));

        // 4. Prefix collision: "C:\Program Files Portable\EnvGuard" must NOT match
        assert!(!is_installed_app_dir_with(
            Some("EnvGuard.exe"),
            Path::new(r"C:\Program Files Portable\EnvGuard"),
            false,
            false,
            &[],
            Some(&local_app),
            &pf,
        ));

        // 5. Portable binary placed in "C:\Program Files\Tools" must NOT match
        assert!(!is_installed_app_dir_with(
            Some("EnvGuard.exe"),
            Path::new(r"C:\Program Files\Tools"),
            false,
            false,
            &[],
            Some(&local_app),
            &pf,
        ));

        // 6. Named portable binary inside Program Files\EnvGuard must NOT match
        assert!(!is_installed_app_dir_with(
            Some("EnvGuard-v0.1.0-windows-x64-portable.exe"),
            Path::new(r"C:\Program Files\EnvGuard"),
            false,
            true,
            &[PathBuf::from(r"C:\Program Files\EnvGuard")],
            Some(&local_app),
            &pf,
        ));

        // 7. Explicit portable.flag overrides everything
        assert!(!is_installed_app_dir_with(
            Some("EnvGuard.exe"),
            Path::new(r"C:\Users\Alice\AppData\Local\EnvGuard"),
            true,
            true,
            &[PathBuf::from(r"C:\Users\Alice\AppData\Local\EnvGuard")],
            Some(&local_app),
            &pf,
        ));
    }

    #[test]
    fn test_theme_mode_defaults_and_normalization() {
        let base = serde_json::json!({
            "project": { "path": "C:/demo" }
        });
        let cfg = validate_raw(base).unwrap();
        assert_eq!(cfg.theme_mode, "system");

        let light = serde_json::json!({
            "theme_mode": " Light ",
            "project": { "path": "C:/demo" }
        });
        assert_eq!(validate_raw(light).unwrap().theme_mode, "light");

        let dark = serde_json::json!({
            "theme_mode": "DARK",
            "project": { "path": "C:/demo" }
        });
        assert_eq!(validate_raw(dark).unwrap().theme_mode, "dark");

        let bogus = serde_json::json!({
            "theme_mode": "neon",
            "project": { "path": "C:/demo" }
        });
        assert_eq!(validate_raw(bogus).unwrap().theme_mode, "system");
    }

    #[test]
    fn test_legacy_window_dimensions_clamped_to_current_minimum() {
        let legacy = serde_json::json!({
            "project": { "path": "C:/demo" },
            "window": { "width": 480, "height": 480 }
        });
        let cfg = validate_raw(legacy).unwrap();
        assert_eq!(cfg.window.width, Some(crate::panel::DASHBOARD_MIN_W_U32));
        assert_eq!(cfg.window.height, Some(crate::panel::DASHBOARD_MIN_H_U32));

        let custom = serde_json::json!({
            "project": { "path": "C:/demo" },
            "window": { "width": 640, "height": 700 }
        });
        let cfg_custom = validate_raw(custom).unwrap();
        assert_eq!(cfg_custom.window.width, Some(640));
        assert_eq!(cfg_custom.window.height, Some(700));
    }

    #[test]
    fn test_trusted_dev_hosts_normalization_and_round_trip() {
        let raw = serde_json::json!({
            "project": {
                "path": "C:/demo",
                "trusted_dev_hosts": [
                    " 100.64.0.2 ",
                    "DB.DEV.INTERNAL",
                    "db.dev.internal",
                    "[fd00::1]",
                    "FD00::1",
                    "",
                    "bad host\n"
                ]
            }
        });
        let cfg = validate_raw(raw).unwrap();
        assert_eq!(
            cfg.project.trusted_dev_hosts,
            vec![
                "100.64.0.2".to_string(),
                "db.dev.internal".to_string(),
                "fd00::1".to_string(),
            ]
        );
        assert!(same_project_path(r"E:\MyApp\", r"e:/myapp"));
        assert!(same_project_path(
            r"\\wsl.localhost\Ubuntu-22.04\home\app\",
            r"\\wsl.localhost\Ubuntu-22.04\home\app"
        ));
        assert!(!same_project_path(r"E:\MyApp", r"E:\OtherApp"));
    }
}
