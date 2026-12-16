pub mod backup;
pub mod commands;
pub mod config;
pub mod env_io;
pub mod evaluator;
pub mod log;
pub mod panel;
pub mod runner;
pub mod state;
pub mod switcher;
pub mod tray;
pub mod updater;
pub mod watcher;
pub mod win_native;

use crate::backup::count_backups;
use crate::config::{data_dir, save_config, AppConfig};
use crate::env_io::backup_folder_for_project;
use crate::evaluator::EnvLevel;
use crate::log::{log_poll_error, log_post, log_switch};
use crate::panel::{
    do_hide_to_taskbar, do_show_dashboard, handle_main_focus_lost, handle_taskbar_left_click,
    toggle_panel_visibility,
};
use crate::runner::{build_commands, run_post_commands};
use crate::state::{AppState, ToastPayload, WindowMode};
use crate::switcher::{execute_switch, prepare_switch};
use crate::tray::{
    init_tray, refresh_tray_metrics, update_tray, MENU_OPEN_BACKUPS, MENU_QUICK_DEV, MENU_QUIT,
    MENU_SHOW_MAIN, MENU_TOGGLE_ALERT,
};
use crate::updater::{spawn_startup_update_check, PendingUpdateState};
use crate::watcher::{evaluate_once, spawn_watcher};
use crate::win_native::monitor::monitor_work_area_for_point;
use crate::win_native::screen_alert::AlertStyle;
use crate::win_native::taskbar::{TaskbarEvent, TaskbarPillState};
use chrono::Local;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, RunEvent, WindowEvent};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt as AutostartExt};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};
use tokio::sync::mpsc;

pub(crate) fn emit_toast(app: &AppHandle, text: impl Into<String>, kind: &str) {
    let _ = app.emit(
        "toast-message",
        ToastPayload {
            text: text.into(),
            kind: kind.to_string(),
        },
    );
}

pub(crate) fn sync_side_effects_and_emit(app: &AppHandle) {
    let state = app.state::<Arc<AppState>>();
    let exiting = state.exiting.load(Ordering::SeqCst);
    let (
        level,
        db_display,
        alert_muted,
        prod_cache_sticky,
        dashboard_visible,
        alert_style,
        taskbar_state,
    ) = {
        let g = state.inner.lock().unwrap();
        let (lvl, db, has_risk) = g
            .last_poll
            .as_ref()
            .map(|p| {
                (
                    p.level,
                    p.db_display.clone(),
                    !p.risk_warnings.is_empty() || p.config_cached || g.prod_cache_sticky,
                )
            })
            .unwrap_or((EnvLevel::Unknown, "—".to_string(), g.prod_cache_sticky));
        let style = if let Some(ref cfg) = g.config {
            AlertStyle {
                border_enabled: cfg.alert_border_enabled,
                watermark_enabled: cfg.alert_watermark_enabled,
                watermark_opacity: cfg.alert_watermark_opacity,
                watermark_text: "生产环境".to_string(),
                watermark_subtext: if cfg.alert_watermark_show_db && !db.is_empty() && db != "—" {
                    Some(db.clone())
                } else {
                    None
                },
            }
        } else {
            AlertStyle::default()
        };
        let dash_vis = g.window_mode == WindowMode::Dashboard && g.main_visible;
        let tb = if let Some(ref cfg) = g.config {
            let (mode, position, density, offset_x) = if let Some(ref pv) = g.widget_preview {
                (
                    pv.mode.clone(),
                    pv.position.clone(),
                    pv.density.clone(),
                    pv.offset_x,
                )
            } else {
                (
                    cfg.widget_mode.clone(),
                    cfg.taskbar_position.clone(),
                    cfg.taskbar_density.clone(),
                    cfg.taskbar_offset_x,
                )
            };
            TaskbarPillState {
                mode,
                level: lvl,
                db_display: db.clone(),
                position,
                density,
                offset_x,
                orb_x: cfg.window.orb_x,
                orb_y: cfg.window.orb_y,
                has_risk,
                alert_muted: g.alert_muted,
                dashboard_visible: dash_vis,
            }
        } else {
            TaskbarPillState {
                mode: "taskbar".to_string(),
                level: EnvLevel::Unknown,
                db_display: "未配置".to_string(),
                position: "right".to_string(),
                density: "standard".to_string(),
                offset_x: 0,
                orb_x: None,
                orb_y: None,
                has_risk: false,
                alert_muted: false,
                dashboard_visible: dash_vis,
            }
        };
        (lvl, db, g.alert_muted, g.prod_cache_sticky, dash_vis, style, tb)
    };

    if !exiting {
        // Keep full-screen red alert / watermark active in PROD — AND while leaving PROD with
        // stale Laravel config cache still on disk (B06) — unless muted or disabled by user.
        if (level == EnvLevel::Prod || prod_cache_sticky)
            && !alert_muted
            && alert_style.has_any_visual()
        {
            state.alert.show(alert_style);
        } else {
            state.alert.hide();
        }
        state.taskbar.update(taskbar_state);
    }

    // Update main window title for taskbar clarity
    if let Some(main_win) = app.get_webview_window("main") {
        let title = match level {
            EnvLevel::Prod => "[PROD] EnvGuard",
            EnvLevel::Dev => "[DEV] EnvGuard",
            EnvLevel::Unknown => "[UNKNOWN] EnvGuard",
            EnvLevel::Error => "[ERROR] EnvGuard",
        };
        let _ = main_win.set_title(title);
    }

    update_tray(app, level, &db_display, alert_muted, dashboard_visible);

    let snapshot = state.build_snapshot();
    let _ = app.emit("env-state-changed", &snapshot);
}

pub(crate) fn restart_watcher(app: &AppHandle) {
    let state = app.state::<Arc<AppState>>();
    let (cfg, cfg_gen) = {
        let mut g = state.inner.lock().unwrap();
        if let Some(handle) = g.watcher_handle.take() {
            handle.abort();
        }
        g.watcher_force_tx = None;
        (g.config.clone(), g.config_gen)
    };

    let Some(cfg) = cfg else {
        sync_side_effects_and_emit(app);
        return;
    };

    let (force_tx, force_rx) = mpsc::channel::<()>(8);
    let app_clone = app.clone();
    let handle = spawn_watcher(cfg.clone(), force_rx, move |outcome, changed| {
        let state = app_clone.state::<Arc<AppState>>();
        let mut should_emit = changed;
        let cfg_to_persist = {
            let mut g = state.inner.lock().unwrap();
            // Discard stale poll results from a previous project/config generation (B08)
            if g.config_gen != cfg_gen {
                return;
            }
            if let Some(ref err) = outcome.error_reason {
                let project_name = g
                    .config
                    .as_ref()
                    .map(|c| c.project.name.clone())
                    .unwrap_or_else(|| "MyApp".to_string());
                let sig = (project_name.clone(), err.clone());
                if g.last_error_sig.as_ref() != Some(&sig) {
                    log_poll_error(&state.log_path, &project_name, err);
                    g.last_error_sig = Some(sig);
                }
            } else {
                g.last_error_sig = None;
            }
            if g.last_poll.is_none() {
                should_emit = true;
            } else if let Some(ref prev) = g.last_poll {
                // Compare against live `AppState.last_poll` (not only watcher's private last_bytes),
                // so Prod -> manual Dev -> external restore of exact same Prod bytes always emits (R2-6).
                if prev.level != outcome.level
                    || prev.db_value != outcome.db_value
                    || prev.config_cached != outcome.config_cached
                    || prev.warnings != outcome.warnings
                    || prev.risk_warnings != outcome.risk_warnings
                    || prev.raw_bytes != outcome.raw_bytes
                {
                    should_emit = true;
                }
            }
            g.apply_poll_outcome(outcome)
        };
        if let Some(cfg_save) = cfg_to_persist {
            let _cfg_io = state.config_io_lock.lock().unwrap();
            let current_cfg = {
                let g = state.inner.lock().unwrap();
                if g.config_gen == cfg_gen {
                    g.config.clone()
                } else {
                    None
                }
            };
            if let Some(latest) = current_cfg {
                let _ = save_config(&latest, None);
            } else {
                let _ = cfg_save;
            }
        }
        if should_emit {
            sync_side_effects_and_emit(&app_clone);
        }
    });

    let mut g = state.inner.lock().unwrap();
    g.watcher_handle = Some(handle);
    g.watcher_force_tx = Some(force_tx);
}

pub(crate) fn trigger_watcher_refresh(app: &AppHandle) {
    let state = app.state::<Arc<AppState>>();
    let tx = state.inner.lock().unwrap().watcher_force_tx.clone();
    if let Some(tx) = tx {
        let _ = tx.try_send(());
    }
}

fn spawn_commands_with_feedback(
    app: AppHandle,
    commands: Vec<Vec<String>>,
    project_path: String,
    project_name: String,
    ok_log: &'static str,
    ok_toast: &'static str,
    fail_prefix: &'static str,
) {
    if commands.is_empty() {
        return;
    }
    let state = app.state::<Arc<AppState>>();
    let lp = state.log_path.clone();

    tauri::async_runtime::spawn(async move {
        let failures = run_post_commands(&commands, &project_path).await;
        if failures.is_empty() {
            log_post(&lp, &project_name, true, ok_log);
            emit_toast(&app, ok_toast, "success");
        } else {
            let detail = failures
                .iter()
                .map(|f| format!("{}：{}", f.program, f.reason))
                .collect::<Vec<_>>()
                .join("；");
            log_post(&lp, &project_name, false, &detail);
            // If config cache still exists and UI was collapsed/hidden, expand main panel
            // so the user cannot miss the cache-clear failure warning (B06).
            let cache_still_present = Path::new(&project_path)
                .join("bootstrap")
                .join("cache")
                .join("config.php")
                .is_file();
            if cache_still_present {
                let needs_dashboard = {
                    let st = app.state::<Arc<AppState>>();
                    let g = st.inner.lock().unwrap();
                    g.window_mode != WindowMode::Dashboard || !g.main_visible
                };
                if needs_dashboard {
                    do_show_dashboard(&app);
                }
            }
            emit_toast(&app, format!("⚠ {}（{}）", fail_prefix, detail), "warning");
        }
        trigger_watcher_refresh(&app);
    });
}

pub(crate) fn spawn_post_switch_commands(app: AppHandle, cfg: AppConfig) {
    let commands = build_commands(&cfg.project, &cfg.php_bin);
    let runs_config_clear = commands
        .iter()
        .any(|c| c.iter().any(|arg| arg == "config:clear"));
    spawn_commands_with_feedback(
        app,
        commands,
        cfg.project.path,
        cfg.project.name,
        if runs_config_clear {
            "config:clear"
        } else {
            "post_commands"
        },
        if runs_config_clear {
            "已清除 Laravel 配置缓存"
        } else {
            "已执行切换后置命令"
        },
        "后置命令执行失败",
    );
}

/// Dedicated `php artisan config:clear` runner for the manual "立即清除" button (B14),
/// independent of custom or empty `post_switch_commands`.
pub(crate) fn spawn_config_clear_command(app: AppHandle, cfg: AppConfig) {
    let php = if cfg.php_bin.trim().is_empty() {
        "php".to_string()
    } else {
        cfg.php_bin.trim().to_string()
    };
    let commands = vec![vec![php, "artisan".to_string(), "config:clear".to_string()]];
    spawn_commands_with_feedback(
        app,
        commands,
        cfg.project.path,
        cfg.project.name,
        "config:clear",
        "已清除 Laravel 配置缓存",
        "配置缓存未清除",
    );
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct DashboardGeometry {
    pub x: Option<i32>,
    pub y: Option<i32>,
    pub width: u32,
    pub height: u32,
}

/// Sample Dashboard window geometry WITHOUT holding `AppState::inner` or `config_io_lock`,
/// because `tauri-runtime-wry` window getters synchronously dispatch to the main UI thread.
pub(crate) fn sample_main_window_geometry(app: &AppHandle) -> Option<DashboardGeometry> {
    let main_win = app.get_webview_window("main")?;
    if main_win.is_minimized().unwrap_or(false) || !main_win.is_visible().unwrap_or(false) {
        return None;
    }
    let (size, scale) = (main_win.inner_size().ok()?, main_win.scale_factor().ok()?);
    if scale <= 0.0 || size.width <= 100 || size.height <= 100 {
        return None;
    }
    let lw = ((size.width as f64) / scale).round() as u32;
    let lh = ((size.height as f64) / scale).round() as u32;
    if !(panel::DASHBOARD_MIN_W_U32..=panel::DASHBOARD_MAX_W_U32).contains(&lw)
        || !(panel::DASHBOARD_MIN_H_U32..=panel::DASHBOARD_MAX_H_U32).contains(&lh)
    {
        return None;
    }
    let (x, y) = match main_win.outer_position() {
        Ok(pos) if pos.x > -10000 && pos.y > -10000 => (Some(pos.x), Some(pos.y)),
        _ => (None, None),
    };
    Some(DashboardGeometry {
        x,
        y,
        width: lw,
        height: lh,
    })
}

/// Apply a pre-sampled valid Dashboard geometry into `cfg.window`.
pub(crate) fn apply_dashboard_geometry(cfg: &mut AppConfig, geo: DashboardGeometry) {
    cfg.window.width = Some(geo.width);
    cfg.window.height = Some(geo.height);
    if let (Some(x), Some(y)) = (geo.x, geo.y) {
        cfg.window.x = Some(x);
        cfg.window.y = Some(y);
    }
}

pub(crate) fn do_exit_app(app: &AppHandle) {
    let state = app.state::<Arc<AppState>>();
    if state.exiting.swap(true, Ordering::SeqCst) {
        return;
    }
    state.panel_gen.fetch_add(1, Ordering::SeqCst);

    // Sample window geometry BEFORE acquiring config_io_lock / state.inner to prevent
    // AB-BA deadlock with the Tauri main UI thread.
    let should_sample = {
        let g = state.inner.lock().unwrap();
        g.applied_window_mode == WindowMode::Dashboard
    };
    let sampled_geo = if should_sample {
        sample_main_window_geometry(app)
    } else {
        None
    };

    // Abort background watcher and persist last valid Dashboard geometry
    let _cfg_io = state.config_io_lock.lock().unwrap();
    let cfg_to_save = {
        let mut g = state.inner.lock().unwrap();
        if let Some(handle) = g.watcher_handle.take() {
            handle.abort();
        }
        g.watcher_force_tx = None;

        let is_applied_dashboard = g.applied_window_mode == WindowMode::Dashboard;
        if let Some(ref mut cfg) = g.config {
            if is_applied_dashboard {
                if let Some(geo) = sampled_geo {
                    apply_dashboard_geometry(cfg, geo);
                }
            }
            Some(cfg.clone())
        } else {
            None
        }
    };

    if let Some(cfg) = cfg_to_save {
        let _ = save_config(&cfg, None);
    }

    state.taskbar.shutdown();
    state.alert.shutdown();
    app.exit(0);
}

pub(crate) fn open_system_folder(path: &Path) -> Result<(), String> {
    if !path.exists() {
        let _ = std::fs::create_dir_all(path);
    }
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer.exe")
            .arg(path)
            .spawn()
            .map_err(|e| format!("无法打开文件夹：{}", e))?;
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(path)
            .spawn()
            .map_err(|e| format!("无法打开文件夹：{}", e))?;
        Ok(())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(path)
            .spawn()
            .map_err(|e| format!("无法打开文件夹：{}", e))?;
        Ok(())
    }
}

pub(crate) fn handle_native_menu_action(app: &AppHandle, id: &str) {
    match id {
        MENU_SHOW_MAIN => {
            let dash_visible = {
                let st = app.state::<Arc<AppState>>();
                let g = st.inner.lock().unwrap();
                g.window_mode == WindowMode::Dashboard && g.main_visible
            };
            if dash_visible {
                do_hide_to_taskbar(app);
            } else {
                do_show_dashboard(app);
            }
        }
        MENU_QUICK_DEV => {
            let app_clone = app.clone();
            tauri::async_runtime::spawn(async move {
                let state = app_clone.state::<Arc<AppState>>();
                let _lock = state.write_lock.lock().await;
                let (cfg, cfg_gen) = {
                    let mut g = state.inner.lock().unwrap();
                    let Some(c) = g.config.clone() else {
                        return;
                    };
                    g.busy = true;
                    (c, g.config_gen)
                };
                sync_side_effects_and_emit(&app_clone);

                let cfg_exec = cfg.clone();
                let dir = state.data_dir.clone();
                let outcome_tuple = tokio::task::spawn_blocking(move || {
                    let prep = prepare_switch(&cfg_exec, "dev");
                    if !prep.ok || prep.already_current {
                        return None;
                    }
                    let res = execute_switch(&cfg_exec, "dev", None, &prep.snapshot_hash, &dir);
                    let next_poll = if res.ok {
                        Some(evaluate_once(&cfg_exec))
                    } else {
                        None
                    };
                    let bcount = count_backups(&cfg_exec, &dir);
                    Some((res, next_poll, bcount))
                })
                .await
                .ok()
                .flatten();

                let Some((res, next_poll, bcount)) = outcome_tuple else {
                    state.inner.lock().unwrap().busy = false;
                    sync_side_effects_and_emit(&app_clone);
                    return;
                };

                log_switch(
                    &state.log_path,
                    &cfg.project.name,
                    "当前 .env",
                    "开发",
                    res.ok,
                    &res.message,
                );

                let cfg_to_persist = {
                    let mut g = state.inner.lock().unwrap();
                    g.busy = false;
                    if g.config_gen == cfg_gen {
                        g.backup_count = bcount;
                        next_poll.and_then(|outcome| g.apply_poll_outcome(outcome))
                    } else {
                        None
                    }
                };
                if cfg_to_persist.is_some() {
                    let _cfg_io = state.config_io_lock.lock().unwrap();
                    let latest = {
                        let g = state.inner.lock().unwrap();
                        if g.config_gen == cfg_gen {
                            g.config.clone()
                        } else {
                            None
                        }
                    };
                    if let Some(c) = latest {
                        let _ = save_config(&c, None);
                    }
                }

                if res.ok {
                    sync_side_effects_and_emit(&app_clone);
                    emit_toast(&app_clone, "已快速切回开发环境", "success");
                    trigger_watcher_refresh(&app_clone);
                    spawn_post_switch_commands(app_clone.clone(), cfg);
                } else {
                    sync_side_effects_and_emit(&app_clone);
                    emit_toast(&app_clone, format!("切换失败：{}", res.message), "error");
                }
            });
        }
        MENU_TOGGLE_ALERT => {
            let state = app.state::<Arc<AppState>>();
            let _cfg_io = state.config_io_lock.lock().unwrap();
            let result = {
                let mut g = state.inner.lock().unwrap();
                let alerts_enabled = g
                    .config
                    .as_ref()
                    .map(|c| c.alert_border_enabled || c.alert_watermark_enabled)
                    .unwrap_or(true);
                if !alerts_enabled {
                    None
                } else {
                    g.alert_muted = !g.alert_muted;
                    let muted = g.alert_muted;
                    let cfg_clone = if let Some(ref mut cfg) = g.config {
                        cfg.alert_muted = muted;
                        Some(cfg.clone())
                    } else {
                        None
                    };
                    Some((muted, cfg_clone))
                }
            };
            let Some((new_muted, cfg_save)) = result else {
                drop(_cfg_io);
                emit_toast(app, "当前已关闭全屏警示，可在主界面重新开启", "info");
                return;
            };
            if let Some(cfg) = cfg_save {
                let _ = save_config(&cfg, None);
            }
            drop(_cfg_io);
            sync_side_effects_and_emit(app);
            emit_toast(
                app,
                if new_muted {
                    "已暂停生产全屏警示"
                } else {
                    "已恢复生产全屏警示"
                },
                "info",
            );
        }
        MENU_OPEN_BACKUPS => {
            let state = app.state::<Arc<AppState>>();
            let (project_name, project_path) = state
                .inner
                .lock()
                .unwrap()
                .config
                .as_ref()
                .map(|c| (c.project.name.clone(), c.project.path.clone()))
                .unwrap_or_else(|| ("MyApp".to_string(), String::new()));
            let folder = backup_folder_for_project(&state.data_dir, &project_name, &project_path);
            let _ = open_system_folder(&folder);
        }
        MENU_QUIT => {
            do_exit_app(app);
        }
        _ => {}
    }
}

pub(crate) fn apply_autostart(app: &AppHandle, enabled: bool) -> Result<(), String> {
    let mgr = app.autolaunch();
    if enabled {
        mgr.enable().map_err(|e| e.to_string())
    } else if mgr.is_enabled().unwrap_or(false) {
        mgr.disable().map_err(|e| e.to_string())
    } else {
        Ok(())
    }
}

/// Register (or clear) the global toggle shortcut cleanly without panicking on conflict.
pub(crate) fn apply_global_shortcut(app: &AppHandle, raw: &str) -> Option<String> {
    let state = app.state::<Arc<AppState>>();
    let gs = app.global_shortcut();
    let _ = gs.unregister_all();

    let trimmed = raw.trim();
    if trimmed.is_empty() {
        let mut g = state.inner.lock().unwrap();
        g.shortcut_active = false;
        g.shortcut_error = None;
        return None;
    }

    let parsed: Shortcut = match trimmed.parse() {
        Ok(s) => s,
        Err(err) => {
            let msg = format!("快捷键格式无效（{}）", err);
            let mut g = state.inner.lock().unwrap();
            g.shortcut_active = false;
            g.shortcut_error = Some(msg.clone());
            return Some(msg);
        }
    };

    match gs.on_shortcut(parsed, |app_handle, _shortcut, event| {
        if event.state() == ShortcutState::Pressed {
            toggle_panel_visibility(app_handle);
        }
    }) {
        Ok(()) => {
            let mut g = state.inner.lock().unwrap();
            g.shortcut_active = true;
            g.shortcut_error = None;
            None
        }
        Err(err) => {
            let msg = format!("注册失败（可能已被其它软件占用：{}）", err);
            let mut g = state.inner.lock().unwrap();
            g.shortcut_active = false;
            g.shortcut_error = Some(msg.clone());
            Some(msg)
        }
    }
}

pub fn run() {
    let crash_dir = data_dir();
    std::panic::set_hook(Box::new(move |info| {
        let log_file = crash_dir.join("crash.log");
        let ts = Local::now().format("%Y-%m-%d %H:%M:%S");
        let msg = format!("[{}] PANIC: {}\n", ts, info);
        let _ = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_file)
            .and_then(|mut f| std::io::Write::write_all(&mut f, msg.as_bytes()));
    }));

    let app_state = Arc::new(AppState::new());
    let pending_update = Arc::new(PendingUpdateState::new());

    tauri::Builder::default()
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            None,
        ))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            do_show_dashboard(app);
        }))
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(app_state)
        .manage(pending_update)
        .setup(|app| {
            let handle = app.handle().clone();
            init_tray(&handle)?;

            // Restore saved window position, size, topmost, autostart, and global shortcut
            let state = handle.state::<Arc<AppState>>();
            let (saved_pos, saved_size, topmost, autostart, shortcut, initial_theme_mode) = {
                let g = state.inner.lock().unwrap();
                if let Some(ref cfg) = g.config {
                    let pos = match (cfg.window.x, cfg.window.y) {
                        (Some(x), Some(y)) => Some((x, y)),
                        _ => None,
                    };
                    let size = match (cfg.window.width, cfg.window.height) {
                        (Some(w), Some(h)) => Some((w, h)),
                        _ => None,
                    };
                    (
                        pos,
                        size,
                        cfg.window.topmost,
                        cfg.autostart,
                        cfg.global_shortcut.clone(),
                        cfg.theme_mode.clone(),
                    )
                } else {
                    (
                        None,
                        None,
                        true,
                        false,
                        "Alt+Shift+E".to_string(),
                        "system".to_string(),
                    )
                }
            };

            let _ = apply_autostart(&handle, autostart);
            let _ = apply_global_shortcut(&handle, &shortcut);

            {
                let follow_system = initial_theme_mode == "system";
                let effective_dark = match initial_theme_mode.as_str() {
                    "dark" => true,
                    "light" => false,
                    _ => crate::win_native::taskbar::is_windows_app_dark_theme(),
                };
                commands::apply_main_window_theme(&handle, effective_dark, follow_system);
            }

            if let Some(main_win) = handle.get_webview_window("main") {
                #[cfg(target_os = "windows")]
                if let Ok(hwnd) = main_win.hwnd() {
                    state.alert.set_main_hwnd(hwnd.0 as isize);
                }
                let _ = main_win.set_always_on_top(topmost);
                if let Some((x, y)) = saved_pos {
                    let mon = monitor_work_area_for_point(x + 200, y + 180);
                    if x >= mon.x - 100
                        && x <= mon.right() - 80
                        && y >= mon.y - 40
                        && y <= mon.bottom() - 80
                    {
                        let _ = main_win.set_position(PhysicalPosition::new(x, y));
                    }
                }
                if let Some((w, h)) = saved_size {
                    let cw = w.clamp(panel::DASHBOARD_MIN_W_U32, panel::DASHBOARD_MAX_W_U32);
                    let ch = h.clamp(panel::DASHBOARD_MIN_H_U32, panel::DASHBOARD_MAX_H_U32);
                    let _ = main_win.set_size(LogicalSize::new(cw as f64, ch as f64));
                }
            }

            // Start native Win32 widget host (taskbar pill / desktop orb) after `tao` has
            // initialized PerMonitorV2 DPI awareness
            let (tb_tx, mut tb_rx) = mpsc::unbounded_channel::<TaskbarEvent>();
            let initial_tb = {
                let g = state.inner.lock().unwrap();
                if let Some(ref cfg) = g.config {
                    TaskbarPillState {
                        mode: cfg.widget_mode.clone(),
                        level: EnvLevel::Unknown,
                        db_display: "加载中".to_string(),
                        position: cfg.taskbar_position.clone(),
                        density: cfg.taskbar_density.clone(),
                        offset_x: cfg.taskbar_offset_x,
                        orb_x: cfg.window.orb_x,
                        orb_y: cfg.window.orb_y,
                        has_risk: false,
                        alert_muted: g.alert_muted,
                        dashboard_visible: true,
                    }
                } else {
                    TaskbarPillState {
                        mode: "taskbar".to_string(),
                        level: EnvLevel::Unknown,
                        db_display: "未配置".to_string(),
                        position: "right".to_string(),
                        density: "standard".to_string(),
                        offset_x: 0,
                        orb_x: None,
                        orb_y: None,
                        has_risk: false,
                        alert_muted: false,
                        dashboard_visible: true,
                    }
                }
            };
            let stopped_flag = state.taskbar.stopped_flag();
            let tb_app = handle.clone();
            let consumer_handle = tauri::async_runtime::spawn(async move {
                while let Some(event) = tb_rx.recv().await {
                    if stopped_flag.load(Ordering::SeqCst) {
                        break;
                    }
                    let st = tb_app.state::<Arc<AppState>>();
                    // Transient `exiting == true` during installer launch drops events without
                    // terminating the consumer so `recover_after_install_failure` stays clickable.
                    if st.exiting.load(Ordering::SeqCst) {
                        continue;
                    }
                    match event {
                        TaskbarEvent::LeftClick(anchor) => {
                            handle_taskbar_left_click(&tb_app, anchor);
                        }
                        TaskbarEvent::OpenDashboard => {
                            do_show_dashboard(&tb_app);
                        }
                        TaskbarEvent::OrbMoved(ox, oy) => {
                            let st_clone = Arc::clone(st.inner());
                            let _ = tokio::task::spawn_blocking(move || {
                                let _cfg_io = st_clone.config_io_lock.lock().unwrap();
                                let cfg_save = {
                                    let mut g = st_clone.inner.lock().unwrap();
                                    if let Some(ref mut cfg) = g.config {
                                        cfg.window.orb_x = Some(ox);
                                        cfg.window.orb_y = Some(oy);
                                        let mut cloned = cfg.clone();
                                        cloned.alert_muted = g.alert_muted;
                                        Some(cloned)
                                    } else {
                                        None
                                    }
                                };
                                if let Some(cfg) = cfg_save {
                                    let _ = save_config(&cfg, None);
                                }
                            })
                            .await;
                        }
                        TaskbarEvent::MenuAction(action_id) => {
                            handle_native_menu_action(&tb_app, action_id);
                        }
                        TaskbarEvent::TrayMetricsChanged => {
                            refresh_tray_metrics(&tb_app);
                        }
                        TaskbarEvent::SystemThemeChanged(sys_dark) => {
                            let is_system_mode = {
                                let g = st.inner.lock().unwrap();
                                g.config
                                    .as_ref()
                                    .map(|c| c.theme_mode == "system")
                                    .unwrap_or(true)
                            };
                            if is_system_mode {
                                commands::apply_main_window_theme(&tb_app, sys_dark, true);
                            }
                            let snapshot = st.build_snapshot();
                            let _ = tb_app.emit("env-state-changed", &snapshot);
                        }
                    }
                }
            });
            state.taskbar.set_consumer_handle(consumer_handle);
            state.taskbar.start(tb_tx, initial_tb);

            restart_watcher(&handle);
            spawn_startup_update_check(handle);
            Ok(())
        })
        .on_menu_event(|app, event| {
            handle_native_menu_action(app, event.id().as_ref());
        })
        .on_window_event(|window, event| {
            if window.label() != "main" {
                return;
            }
            match event {
                WindowEvent::Focused(false) => {
                    handle_main_focus_lost(window.app_handle());
                }
                WindowEvent::CloseRequested { api, .. } => {
                    let app = window.app_handle();
                    let state = app.state::<Arc<AppState>>();
                    let (is_flyout, close_action) = {
                        let g = state.inner.lock().unwrap();
                        let ca = g
                            .config
                            .as_ref()
                            .map(|c| c.close_action.clone())
                            .unwrap_or_else(|| "exit".to_string());
                        (g.window_mode == WindowMode::Flyout, ca)
                    };
                    api.prevent_close();
                    // Never exit the daemon when user presses Alt+F4 while Flyout is focused
                    if is_flyout || close_action == "minimize" {
                        do_hide_to_taskbar(app);
                    } else {
                        do_exit_app(app);
                    }
                }
                _ => {}
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_initial_state,
            commands::detect_laravel_projects,
            commands::save_settings,
            commands::cmd_trust_dev_host,
            commands::cmd_prepare_switch,
            commands::cmd_execute_switch,
            commands::cmd_run_config_clear,
            commands::cmd_list_backups,
            commands::cmd_create_manual_backup,
            commands::cmd_delete_backup,
            commands::cmd_deduplicate_backups,
            commands::cmd_preview_backup,
            commands::cmd_prepare_rollback,
            commands::cmd_execute_rollback,
            commands::cmd_open_folder,
            commands::cmd_toggle_topmost,
            commands::cmd_update_alert_settings,
            commands::cmd_update_taskbar_settings,
            commands::cmd_sync_window_theme,
            commands::cmd_toggle_alert_mute,
            panel::cmd_frontend_ready,
            panel::cmd_show_dashboard,
            panel::cmd_hide_to_taskbar,
            panel::cmd_resize_flyout,
            panel::cmd_set_flyout_blur_lock,
            commands::cmd_hide_to_tray,
            commands::cmd_handle_close_button,
            commands::cmd_exit_app,
            commands::cmd_refresh_now,
            updater::cmd_get_pending_update,
            updater::cmd_check_update,
            updater::cmd_install_update,
            updater::cmd_open_release_page,
        ])
        .build(tauri::generate_context!())
        .expect("error while building EnvGuard")
        .run(|app_handle, event| {
            if let RunEvent::ExitRequested { api, .. } = event {
                let state = app_handle.state::<Arc<AppState>>();
                if !state.exiting.load(Ordering::SeqCst) {
                    api.prevent_exit();
                }
            }
        });
}
