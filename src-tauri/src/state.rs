use crate::backup::count_backups;
use crate::config::{self, data_dir, load_config, log_path, AppConfig};
use crate::evaluator::{EnvLevel, EnvMetaPreview};
use crate::runner::{is_unc_or_wsl_path, parse_wsl_path};
use crate::watcher::PollOutcome;
use crate::win_native::monitor::ScreenRect;
use crate::win_native::screen_alert::ScreenAlertController;
use crate::win_native::taskbar::TaskbarController;
use chrono::Local;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::Mutex;
use std::time::Instant;
use tokio::sync::{mpsc, Mutex as AsyncMutex};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WindowMode {
    Dashboard,
    Flyout,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnvSnapshot {
    pub initialized: bool,
    pub config_error: Option<String>,
    pub level: EnvLevel,
    pub badge: String,
    pub db_value: String,
    pub db_display: String,
    pub warnings: Vec<String>,
    pub risk_warnings: Vec<String>,
    pub meta: EnvMetaPreview,
    pub config_cached: bool,
    pub error_reason: Option<String>,
    pub synced_at: String,
    pub is_wsl: bool,
    pub wsl_distro: Option<String>,
    pub watch_mode: String,
    pub busy: bool,
    pub window_mode: WindowMode,
    pub main_visible: bool,
    pub alert_muted: bool,
    pub alert_active: bool,
    pub alert_border_enabled: bool,
    pub alert_watermark_enabled: bool,
    pub alert_watermark_opacity: u8,
    pub alert_watermark_show_db: bool,
    pub project_name: String,
    pub project_path: String,
    pub env_field: String,
    pub dev_db: String,
    pub prod_db: String,
    pub trusted_dev_hosts: Vec<String>,
    pub has_password: bool,
    pub topmost: bool,
    pub close_action: String,
    pub poll_ms: u64,
    pub php_bin: String,
    pub auto_hide_after_switch: bool,
    pub theme_mode: String,
    pub system_dark: bool,
    pub widget_mode: String,
    pub taskbar_enabled: bool,
    pub taskbar_position: String,
    pub taskbar_density: String,
    pub taskbar_offset_x: i32,
    pub auto_check_updates: bool,
    pub app_version: String,
    pub is_portable: bool,
    pub autostart: bool,
    pub global_shortcut: String,
    pub shortcut_active: bool,
    pub shortcut_error: Option<String>,
    pub backup_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToastPayload {
    pub text: String,
    pub kind: String, // "info" | "success" | "warning" | "error"
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DetectedProject {
    pub name: String,
    pub path: String,
    pub current_db: String,
    pub env_status: String,
    pub is_wsl: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DetectResponse {
    pub ok: bool,
    pub message: String,
    pub candidates: Vec<DetectedProject>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlertSettingsPayload {
    pub border_enabled: bool,
    pub watermark_enabled: bool,
    pub watermark_opacity: u8,
    pub watermark_show_db: bool,
    #[serde(default = "default_settings_true")]
    pub persist: bool,
    #[serde(default)]
    pub unmute_if_enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskbarSettingsPayload {
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default = "default_settings_true")]
    pub enabled: bool,
    pub position: String,
    pub density: String,
    pub offset_x: i32,
    #[serde(default = "default_settings_true")]
    pub persist: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SettingsPayload {
    pub project_path: String,
    pub dev_db: String,
    pub prod_db: String,
    #[serde(default)]
    pub current_password: String,
    pub password: String,
    pub password_confirm: String,
    pub close_action: String,
    pub topmost: bool,
    pub poll_ms: u64,
    pub php_bin: String,
    #[serde(default, alias = "auto_collapse_after_switch")]
    pub auto_hide_after_switch: bool,
    #[serde(default = "default_settings_true")]
    pub auto_check_updates: bool,
    #[serde(default)]
    pub autostart: bool,
    #[serde(default)]
    pub global_shortcut: String,
    #[serde(default)]
    pub alert_border_enabled: Option<bool>,
    #[serde(default)]
    pub alert_watermark_enabled: Option<bool>,
    #[serde(default)]
    pub alert_watermark_opacity: Option<u8>,
    #[serde(default)]
    pub alert_watermark_show_db: Option<bool>,
    #[serde(default)]
    pub theme_mode: Option<String>,
    #[serde(default)]
    pub widget_mode: Option<String>,
    #[serde(default)]
    pub taskbar_enabled: Option<bool>,
    #[serde(default)]
    pub taskbar_position: Option<String>,
    #[serde(default)]
    pub taskbar_density: Option<String>,
    #[serde(default)]
    pub taskbar_offset_x: Option<i32>,
    #[serde(default)]
    pub trusted_dev_hosts: Option<Vec<String>>,
}

fn default_settings_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WidgetPreviewOverride {
    pub mode: String,
    pub position: String,
    pub density: String,
    pub offset_x: i32,
}

pub(crate) struct InnerState {
    pub config: Option<AppConfig>,
    pub widget_preview: Option<WidgetPreviewOverride>,
    pub config_error: Option<String>,
    pub config_gen: u64,
    pub last_poll: Option<PollOutcome>,
    pub last_known_level: Option<EnvLevel>,
    pub last_error_sig: Option<(String, String)>,
    pub backup_count: usize,
    pub busy: bool,
    pub window_mode: WindowMode,
    pub applied_window_mode: WindowMode,
    pub main_visible: bool,
    pub flyout_anchor: Option<ScreenRect>,
    pub flyout_from_tray: bool,
    pub flyout_logical_height: f64,
    pub flyout_blur_locked: bool,
    pub flyout_opened_at: Option<Instant>,
    pub last_flyout_hidden_at: Option<Instant>,
    pub alert_muted: bool,
    pub prod_cache_sticky: bool,
    pub shortcut_active: bool,
    pub shortcut_error: Option<String>,
    pub watcher_handle: Option<tauri::async_runtime::JoinHandle<()>>,
    pub watcher_force_tx: Option<mpsc::Sender<()>>,
}

impl InnerState {
    /// Unified state transition handler shared by watcher, manual switch, rollback, and tray quick-dev.
    /// Ensures:
    /// - Leaving Prod immediately clears `alert_muted` so re-entering Prod is never silently unguarded (B09/R2-5);
    /// - Leaving Prod while `bootstrap/cache/config.php` still exists keeps full-screen alert active
    ///   (`prod_cache_sticky = true`) until the cache is actually cleared (B06).
    pub(crate) fn apply_poll_outcome(&mut self, outcome: PollOutcome) -> Option<AppConfig> {
        let mut cfg_to_persist = None;
        if outcome.level == EnvLevel::Error {
            // Transient `.env` read errors must NOT clear sticky production cache alerts or
            // forget `last_known_level` (so `Prod(muted) -> Error -> Dev` still unmutes on recovery).
            if self.last_known_level == Some(EnvLevel::Prod) {
                self.prod_cache_sticky = true;
            }
            self.last_poll = Some(outcome);
            return None;
        }
        let prev_valid = self.last_known_level;
        self.last_known_level = Some(outcome.level);

        if outcome.level == EnvLevel::Prod {
            self.prod_cache_sticky = false;
        } else if prev_valid == Some(EnvLevel::Prod) {
            self.prod_cache_sticky = outcome.config_cached;
            if self.alert_muted {
                self.alert_muted = false;
                if let Some(ref mut c) = self.config {
                    c.alert_muted = false;
                    cfg_to_persist = Some(c.clone());
                }
            }
        } else if !outcome.config_cached && self.prod_cache_sticky {
            self.prod_cache_sticky = false;
        }
        self.last_poll = Some(outcome);
        cfg_to_persist
    }
}

pub struct AppState {
    pub(crate) inner: Mutex<InnerState>,
    pub(crate) config_io_lock: Mutex<()>,
    pub(crate) write_lock: AsyncMutex<()>,
    pub(crate) panel_lifecycle_lock: AsyncMutex<()>,
    pub(crate) panel_gen: AtomicU64,
    pub(crate) alert: ScreenAlertController,
    pub(crate) taskbar: TaskbarController,
    pub(crate) exiting: AtomicBool,
    pub(crate) data_dir: PathBuf,
    pub(crate) log_path: PathBuf,
}

impl AppState {
    pub(crate) fn new() -> Self {
        let dir = data_dir();
        let lp = log_path();
        let (cfg, cfg_err) = match load_config(None) {
            Ok(c) => (c, None),
            Err(e) => (None, Some(e.to_string())),
        };
        let initial_backup_count = cfg
            .as_ref()
            .map(|c| count_backups(c, &dir))
            .unwrap_or(0);
        let alert_muted = cfg.as_ref().map(|c| c.alert_muted).unwrap_or(false);

        Self {
            inner: Mutex::new(InnerState {
                config: cfg,
                widget_preview: None,
                config_error: cfg_err,
                config_gen: 0,
                last_poll: None,
                last_known_level: None,
                last_error_sig: None,
                backup_count: initial_backup_count,
                busy: false,
                window_mode: WindowMode::Dashboard,
                applied_window_mode: WindowMode::Dashboard,
                main_visible: false,
                flyout_anchor: None,
                flyout_from_tray: false,
                flyout_logical_height: 360.0,
                flyout_blur_locked: false,
                flyout_opened_at: None,
                last_flyout_hidden_at: None,
                alert_muted,
                prod_cache_sticky: false,
                shortcut_active: false,
                shortcut_error: None,
                watcher_handle: None,
                watcher_force_tx: None,
            }),
            write_lock: AsyncMutex::new(()),
            panel_lifecycle_lock: AsyncMutex::new(()),
            panel_gen: AtomicU64::new(0),
            config_io_lock: Mutex::new(()),
            alert: ScreenAlertController::new(),
            taskbar: TaskbarController::new(),
            exiting: AtomicBool::new(false),
            data_dir: dir,
            log_path: lp,
        }
    }

    /// Build a pure in-memory UI snapshot without performing any filesystem or WSL I/O under lock.
    pub(crate) fn build_snapshot(&self) -> EnvSnapshot {
        let guard = self.inner.lock().unwrap();
        let Some(ref cfg) = guard.config else {
            return EnvSnapshot {
                initialized: false,
                config_error: guard.config_error.clone(),
                level: EnvLevel::Unknown,
                badge: "首次配置".to_string(),
                db_value: String::new(),
                db_display: "—".to_string(),
                warnings: Vec::new(),
                risk_warnings: Vec::new(),
                meta: EnvMetaPreview::default(),
                config_cached: false,
                error_reason: guard.config_error.clone(),
                synced_at: Local::now().format("%H:%M:%S").to_string(),
                is_wsl: false,
                wsl_distro: None,
                watch_mode: "poll".to_string(),
                busy: guard.busy,
                window_mode: guard.window_mode,
                main_visible: guard.main_visible,
                alert_muted: guard.alert_muted,
                alert_active: self.alert.is_visible(),
                alert_border_enabled: true,
                alert_watermark_enabled: true,
                alert_watermark_opacity: 15,
                alert_watermark_show_db: true,
                project_name: "未配置项目".to_string(),
                project_path: String::new(),
                env_field: "DB_DATABASE".to_string(),
                dev_db: config::DEFAULT_DEV_DB.to_string(),
                prod_db: config::DEFAULT_PROD_DB.to_string(),
                trusted_dev_hosts: Vec::new(),
                has_password: false,
                topmost: true,
                close_action: "exit".to_string(),
                poll_ms: 500,
                php_bin: "php".to_string(),
                auto_hide_after_switch: false,
                theme_mode: "system".to_string(),
                system_dark: crate::win_native::taskbar::is_windows_app_dark_theme(),
                widget_mode: "taskbar".to_string(),
                taskbar_enabled: true,
                taskbar_position: "right".to_string(),
                taskbar_density: "standard".to_string(),
                taskbar_offset_x: 0,
                auto_check_updates: true,
                app_version: env!("CARGO_PKG_VERSION").to_string(),
                is_portable: !config::is_installed_edition(),
                autostart: false,
                global_shortcut: "Alt+Shift+E".to_string(),
                shortcut_active: guard.shortcut_active,
                shortcut_error: guard.shortcut_error.clone(),
                backup_count: 0,
            };
        };

        let wsl_info = parse_wsl_path(&cfg.project.path);
        let is_remote = is_unc_or_wsl_path(&cfg.project.path);

        let (
            level,
            badge,
            db_value,
            db_display,
            mut warnings,
            risk_warnings,
            meta,
            config_cached,
            error_reason,
            synced_at,
        ) = if let Some(ref poll) = guard.last_poll {
            (
                poll.level,
                poll.badge.clone(),
                poll.db_value.clone(),
                poll.db_display.clone(),
                poll.warnings.clone(),
                poll.risk_warnings.clone(),
                poll.meta.clone(),
                poll.config_cached,
                poll.error_reason.clone(),
                poll.synced_at.clone(),
            )
        } else {
            (
                EnvLevel::Unknown,
                "加载中…".to_string(),
                String::new(),
                "—".to_string(),
                Vec::new(),
                Vec::new(),
                EnvMetaPreview::default(),
                false,
                None,
                Local::now().format("%H:%M:%S").to_string(),
            )
        };

        if guard.prod_cache_sticky && level != EnvLevel::Prod {
            warnings.insert(
                0,
                "⚠ 离开生产后配置缓存仍未清除，Laravel 可能仍在连接生产库（警示保持中）"
                    .to_string(),
            );
        }

        EnvSnapshot {
            initialized: true,
            config_error: None,
            level,
            badge,
            db_value,
            db_display,
            warnings,
            risk_warnings,
            meta,
            config_cached,
            error_reason,
            synced_at,
            is_wsl: wsl_info.is_some(),
            wsl_distro: wsl_info.map(|w| w.distro),
            watch_mode: if is_remote {
                "poll".to_string()
            } else {
                "notify".to_string()
            },
            busy: guard.busy,
            window_mode: guard.window_mode,
            main_visible: guard.main_visible,
            alert_muted: guard.alert_muted,
            alert_active: self.alert.is_visible(),
            alert_border_enabled: cfg.alert_border_enabled,
            alert_watermark_enabled: cfg.alert_watermark_enabled,
            alert_watermark_opacity: cfg.alert_watermark_opacity,
            alert_watermark_show_db: cfg.alert_watermark_show_db,
            project_name: cfg.project.name.clone(),
            project_path: cfg.project.path.clone(),
            env_field: cfg.project.env_field.clone(),
            dev_db: cfg.project.primary_dev(),
            prod_db: cfg.project.primary_prod(),
            trusted_dev_hosts: cfg.project.trusted_dev_hosts.clone(),
            has_password: cfg.has_password(),
            topmost: cfg.window.topmost,
            close_action: cfg.close_action.clone(),
            poll_ms: cfg.poll_ms,
            php_bin: cfg.php_bin.clone(),
            auto_hide_after_switch: cfg.auto_hide_after_switch,
            theme_mode: cfg.theme_mode.clone(),
            system_dark: crate::win_native::taskbar::is_windows_app_dark_theme(),
            widget_mode: cfg.widget_mode.clone(),
            taskbar_enabled: cfg.widget_mode == "taskbar",
            taskbar_position: cfg.taskbar_position.clone(),
            taskbar_density: cfg.taskbar_density.clone(),
            taskbar_offset_x: cfg.taskbar_offset_x,
            auto_check_updates: cfg.auto_check_updates,
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            is_portable: !config::is_installed_edition(),
            autostart: cfg.autostart,
            global_shortcut: cfg.global_shortcut.clone(),
            shortcut_active: guard.shortcut_active,
            shortcut_error: guard.shortcut_error.clone(),
            backup_count: guard.backup_count,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::evaluator::EnvMetaPreview;

    fn sample_poll(level: EnvLevel, config_cached: bool) -> PollOutcome {
        PollOutcome {
            level,
            badge: level.short_label().to_string(),
            db_value: "db".to_string(),
            db_display: "db".to_string(),
            warnings: Vec::new(),
            risk_warnings: Vec::new(),
            meta: EnvMetaPreview::default(),
            config_cached,
            error_reason: None,
            synced_at: "12:00:00".to_string(),
            raw_bytes: None,
        }
    }

    fn blank_inner(alert_muted: bool) -> InnerState {
        InnerState {
            config: None,
            widget_preview: None,
            config_error: None,
            config_gen: 0,
            last_poll: None,
            last_known_level: None,
            last_error_sig: None,
            backup_count: 0,
            busy: false,
            window_mode: WindowMode::Dashboard,
            applied_window_mode: WindowMode::Dashboard,
            main_visible: true,
            flyout_anchor: None,
            flyout_from_tray: false,
            flyout_logical_height: 292.0,
            flyout_blur_locked: false,
            flyout_opened_at: None,
            last_flyout_hidden_at: None,
            alert_muted,
            prod_cache_sticky: false,
            shortcut_active: false,
            shortcut_error: None,
            watcher_handle: None,
            watcher_force_tx: None,
        }
    }

    #[test]
    fn test_leave_prod_auto_unmutes_alert_and_honors_sticky_config_cache() {
        // Case 1 (B09): Leaving Prod with no config cache immediately unmutes alert
        let mut s = blank_inner(true);
        s.apply_poll_outcome(sample_poll(EnvLevel::Prod, false));
        assert!(s.alert_muted);
        s.apply_poll_outcome(sample_poll(EnvLevel::Dev, false));
        assert!(!s.alert_muted);
        assert!(!s.prod_cache_sticky);

        // Case 2 (B06 + R2-5): Leaving Prod while muted AND config cache exists must immediately
        // unmute alert AND keep sticky alert active until cache clears.
        let mut s2 = blank_inner(true);
        s2.apply_poll_outcome(sample_poll(EnvLevel::Prod, true));
        s2.apply_poll_outcome(sample_poll(EnvLevel::Dev, true));
        assert!(!s2.alert_muted);
        assert!(s2.prod_cache_sticky);
        // Once config:clear removes bootstrap/cache/config.php, sticky alert clears
        s2.apply_poll_outcome(sample_poll(EnvLevel::Dev, false));
        assert!(!s2.prod_cache_sticky);

        // Case 3 (R3-5): Prod(muted) -> Error -> Dev must preserve sticky alert across Error
        // and still auto-unmute once recovering to Dev.
        let mut s3 = blank_inner(true);
        s3.apply_poll_outcome(sample_poll(EnvLevel::Prod, false));
        s3.apply_poll_outcome(sample_poll(EnvLevel::Error, false));
        assert!(s3.prod_cache_sticky);
        assert!(s3.alert_muted);
        s3.apply_poll_outcome(sample_poll(EnvLevel::Dev, false));
        assert!(!s3.alert_muted);
        assert!(!s3.prod_cache_sticky);
    }
}
