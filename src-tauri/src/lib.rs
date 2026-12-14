pub mod backup;
pub mod commands;
pub mod config;
pub mod env_io;
pub mod evaluator;
pub mod log;
pub mod orb;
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
use crate::orb::{
    do_collapse_to_orb, do_expand_from_orb, do_hide_to_tray, spawn_orb_hover_task,
    toggle_panel_visibility,
};
use crate::runner::{build_commands, run_post_commands};
use crate::state::{AppState, ToastPayload};
use crate::switcher::{execute_switch, prepare_switch};
use crate::tray::{
    init_tray, update_tray, MENU_OPEN_BACKUPS, MENU_QUICK_DEV, MENU_QUIT, MENU_SHOW_MAIN,
    MENU_TOGGLE_ALERT, MENU_TOGGLE_ORB,
};
use crate::updater::{spawn_startup_update_check, PendingUpdateState};
use crate::watcher::{evaluate_once, spawn_watcher};
use crate::win_native::monitor::monitor_work_area_for_point;
use crate::win_native::screen_alert::AlertStyle;
use chrono::Local;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Listener, LogicalSize, Manager, PhysicalPosition, RunEvent, WindowEvent};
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
    let (level, db_display, alert_muted, prod_cache_sticky, collapsed, alert_style) = {
        let g = state.inner.lock().unwrap();
        let (lvl, db) = g
            .last_poll
            .as_ref()
            .map(|p| (p.level, p.db_display.clone()))
            .unwrap_or((EnvLevel::Unknown, "—".to_string()));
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
        (lvl, db, g.alert_muted, g.prod_cache_sticky, g.collapsed, style)
    };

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

    update_tray(app, level, &db_display, alert_muted, collapsed);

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
                let main_visible = app
                    .get_webview_window("main")
                    .and_then(|w| w.is_visible().ok())
                    .unwrap_or(false);
                if !main_visible {
                    do_expand_from_orb(&app);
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

pub(crate) fn snapshot_main_window_geometry(app: &AppHandle, cfg: &mut AppConfig) {
    if let Some(main_win) = app.get_webview_window("main") {
        if let Ok(pos) = main_win.outer_position() {
            if pos.x > -10000 && pos.y > -10000 {
                cfg.window.x = Some(pos.x);
                cfg.window.y = Some(pos.y);
            }
        }
        if let (Ok(size), Ok(scale)) = (main_win.inner_size(), main_win.scale_factor()) {
            if scale > 0.0 && size.width > 100 && size.height > 100 {
                let lw = ((size.width as f64) / scale).round() as u32;
                let lh = ((size.height as f64) / scale).round() as u32;
                if (480..=3840).contains(&lw) && (480..=2160).contains(&lh) {
                    cfg.window.width = Some(lw);
                    cfg.window.height = Some(lh);
                }
            }
        }
    }
}

pub(crate) fn do_exit_app(app: &AppHandle) {
    let state = app.state::<Arc<AppState>>();
    if state.exiting.swap(true, Ordering::SeqCst) {
        return;
    }
    state.orb_gen.fetch_add(1, Ordering::SeqCst);
    state.wake_orb_hover();

    // Abort background watcher
    let _cfg_io = state.config_io_lock.lock().unwrap();
    let cfg_to_save = {
        let mut g = state.inner.lock().unwrap();
        if let Some(handle) = g.watcher_handle.take() {
            handle.abort();
        }
        g.watcher_force_tx = None;

        if let Some(ref mut cfg) = g.config {
            snapshot_main_window_geometry(app, cfg);
            Some(cfg.clone())
        } else {
            None
        }
    };

    if let Some(cfg) = cfg_to_save {
        let _ = save_config(&cfg, None);
    }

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
            do_expand_from_orb(app);
        }
        MENU_TOGGLE_ORB => {
            let collapsed = app.state::<Arc<AppState>>().inner.lock().unwrap().collapsed;
            if collapsed {
                do_expand_from_orb(app);
            } else {
                do_collapse_to_orb(app);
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
            do_expand_from_orb(app);
        }))
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(app_state)
        .manage(pending_update)
        .setup(|app| {
            let handle = app.handle().clone();
            init_tray(&handle)?;

            // Restore saved window position, size, topmost, autostart, and global shortcut
            let state = handle.state::<Arc<AppState>>();
            let (saved_pos, saved_size, topmost, autostart, shortcut) = {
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
                    )
                } else {
                    (None, None, true, false, "Alt+Shift+E".to_string())
                }
            };

            let _ = apply_autostart(&handle, autostart);
            let _ = apply_global_shortcut(&handle, &shortcut);

            if let Some(main_win) = handle.get_webview_window("main") {
                let _ = main_win.set_always_on_top(topmost);
                if let Some((w, h)) = saved_size {
                    let _ = main_win.set_size(LogicalSize::new(w as f64, h as f64));
                }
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
            }

            // Listen for tray left-click restore event
            let restore_handle = handle.clone();
            app.listen("tray-restore-requested", move |_| {
                do_expand_from_orb(&restore_handle);
            });

            restart_watcher(&handle);
            spawn_orb_hover_task(handle.clone());
            spawn_startup_update_check(handle);
            Ok(())
        })
        .on_menu_event(|app, event| {
            handle_native_menu_action(app, event.id().as_ref());
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == "orb" {
                    api.prevent_close();
                    do_expand_from_orb(window.app_handle());
                    return;
                }
                if window.label() == "main" {
                    let app = window.app_handle();
                    let state = app.state::<Arc<AppState>>();
                    let close_action = state
                        .inner
                        .lock()
                        .unwrap()
                        .config
                        .as_ref()
                        .map(|c| c.close_action.clone())
                        .unwrap_or_else(|| "exit".to_string());
                    api.prevent_close();
                    if close_action == "minimize" {
                        do_hide_to_tray(app);
                    } else {
                        do_exit_app(app);
                    }
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_initial_state,
            commands::detect_laravel_projects,
            commands::save_settings,
            commands::cmd_prepare_switch,
            commands::cmd_execute_switch,
            commands::cmd_run_config_clear,
            commands::cmd_list_backups,
            commands::cmd_preview_backup,
            commands::cmd_prepare_rollback,
            commands::cmd_execute_rollback,
            commands::cmd_open_folder,
            commands::cmd_toggle_topmost,
            commands::cmd_update_alert_settings,
            commands::cmd_toggle_alert_mute,
            orb::cmd_collapse_to_orb,
            orb::cmd_expand_from_orb,
            orb::cmd_orb_drag_start,
            orb::cmd_orb_drag_move,
            orb::cmd_orb_drag_end,
            orb::cmd_orb_context_menu,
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
