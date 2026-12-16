use crate::backup::{
    count_backups, create_manual_backup, deduplicate_backups, delete_backup, execute_rollback,
    list_backups, prepare_rollback, preview_backup_diff, BackupDiffPreview, BackupItem,
    CreateBackupResult, RollbackPreparation, RollbackResult,
};
use crate::config::{
    default_config, find_laravel_roots, normalize_trusted_host, normalize_trusted_hosts,
    same_project_path, save_config, set_switch_password, verify_switch_password, AppConfig,
};
use crate::env_io::{backup_folder_for_project, read_bytes};
use crate::evaluator::{display_value, normalize, parse_env, EnvLevel};
use crate::log::{log_rollback, log_switch};
use crate::panel::{do_hide_to_taskbar, sync_dashboard_topmost};
use crate::runner::parse_wsl_path;
use crate::state::{
    AlertSettingsPayload, AppState, DetectResponse, DetectedProject, EnvSnapshot, InnerState,
    SettingsPayload, TaskbarSettingsPayload,
};
use crate::switcher::{execute_switch, prepare_switch, SwitchPreparation, SwitchResult};
use crate::tray::MENU_TOGGLE_ALERT;
use crate::watcher::evaluate_once;
use crate::{
    apply_autostart, apply_global_shortcut, do_exit_app, emit_toast, handle_native_menu_action,
    open_system_folder, restart_watcher, spawn_config_clear_command, spawn_post_switch_commands,
    sync_side_effects_and_emit, trigger_watcher_refresh,
};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Manager, State};

/// Update index 0 of a configured DB list while preserving any additional user-configured values
/// from `config.json` (deduplicated).
fn merge_primary_value(existing: &[String], primary: String) -> Vec<String> {
    let mut out = vec![primary.clone()];
    for item in existing.iter().skip(1) {
        let trimmed = item.trim();
        if !trimmed.is_empty() && trimmed != primary && !out.iter().any(|v| v == trimmed) {
            out.push(trimmed.to_string());
        }
    }
    out
}

#[tauri::command]
pub fn get_initial_state(state: State<'_, Arc<AppState>>) -> EnvSnapshot {
    state.build_snapshot()
}

#[tauri::command]
pub async fn detect_laravel_projects(path: String) -> DetectResponse {
    tokio::task::spawn_blocking(move || detect_laravel_projects_sync(&path))
        .await
        .unwrap_or_else(|e| DetectResponse {
            ok: false,
            message: format!("检测失败：{}", e),
            candidates: Vec::new(),
        })
}

fn detect_laravel_projects_sync(path: &str) -> DetectResponse {
    let raw = path.trim();
    if raw.is_empty() {
        return DetectResponse {
            ok: false,
            message: "请选择 Laravel 项目目录。".to_string(),
            candidates: Vec::new(),
        };
    }
    let root = Path::new(raw);
    if !root.is_dir() {
        return DetectResponse {
            ok: false,
            message: "目录不存在或无法访问。".to_string(),
            candidates: Vec::new(),
        };
    }

    let roots = if root.join(".env").is_file() {
        vec![root.to_path_buf()]
    } else {
        find_laravel_roots(root)
    };

    if roots.is_empty() {
        return DetectResponse {
            ok: false,
            message: "当前目录及一级子目录未发现 .env 或 artisan；请选择 Laravel 项目根目录。"
                .to_string(),
            candidates: Vec::new(),
        };
    }

    let mut candidates = Vec::new();
    for cand in roots {
        let name = cand
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("MyApp")
            .to_string();
        let path_str = cand.display().to_string();
        let read = read_bytes(&cand.join(".env"));
        let (current_db, env_status) = match (read.missing, read.data.as_deref()) {
            (false, Some(bytes)) => {
                let parsed = parse_env(bytes);
                if let Some(env) = parsed.env {
                    let db = normalize(env.get("DB_DATABASE").map(String::as_str));
                    (display_value(Some(&db)), "ok".to_string())
                } else {
                    (
                        "(解析失败)".to_string(),
                        parsed.error.unwrap_or_else(|| "解析失败".to_string()),
                    )
                }
            }
            _ => (
                "(缺失)".to_string(),
                read.error.unwrap_or_else(|| "找不到 .env".to_string()),
            ),
        };
        candidates.push(DetectedProject {
            name,
            path: path_str.clone(),
            current_db,
            env_status,
            is_wsl: parse_wsl_path(&path_str).is_some(),
        });
    }

    let msg = if candidates.len() == 1 {
        format!("已定位项目：{}", candidates[0].name)
    } else {
        format!("检测到 {} 个 Laravel 项目，请点击选择：", candidates.len())
    };

    DetectResponse {
        ok: true,
        message: msg,
        candidates,
    }
}

#[tauri::command]
pub async fn save_settings(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    payload: SettingsPayload,
) -> Result<EnvSnapshot, String> {
    let raw_path = payload.project_path.trim().to_string();
    if raw_path.is_empty() {
        return Err("请选择 Laravel 项目目录。".to_string());
    }

    let dev_db = payload.dev_db.trim().to_string();
    let prod_db = payload.prod_db.trim().to_string();
    if dev_db.is_empty() || prod_db.is_empty() {
        return Err("开发库名和生产库名不能为空。".to_string());
    }
    if dev_db == prod_db {
        return Err("开发库名和生产库名不能相同。".to_string());
    }

    // Run potentially slow WSL/network filesystem validation on the blocking pool
    let resolved_root = tokio::task::spawn_blocking(move || -> Result<PathBuf, String> {
        let root = Path::new(&raw_path);
        if !root.is_dir() {
            return Err("目录不存在。".to_string());
        }
        let resolved = if root.join(".env").is_file() {
            root.to_path_buf()
        } else {
            let candidates = find_laravel_roots(root);
            if candidates.len() == 1 {
                candidates[0].clone()
            } else if candidates.len() > 1 {
                return Err("检测到多个 Laravel 项目，请先在检测列表中选择一个具体目录。".to_string());
            } else {
                return Err("所选目录下未找到 .env 或 artisan。".to_string());
            }
        };

        let read = read_bytes(&resolved.join(".env"));
        if read.missing || read.error.is_some() || read.data.is_none() {
            return Err(format!(
                "当前 .env 不可用：{}",
                read.error.unwrap_or_else(|| "找不到 .env".to_string())
            ));
        }
        let parsed = parse_env(read.data.as_ref().unwrap());
        if parsed.error.is_some() || parsed.env.is_none() {
            return Err(format!(
                "当前 .env 无法解析：{}",
                parsed.error.unwrap_or_else(|| "解析失败".to_string())
            ));
        }
        Ok(resolved)
    })
    .await
    .map_err(|e| format!("校验项目目录失败：{}", e))??;

    // Serialize project/settings updates against in-flight .env switch/rollback operations (B08)
    let _write_guard = state.write_lock.lock().await;

    let mut next_cfg = {
        let g = state.inner.lock().unwrap();
        g.config
            .clone()
            .unwrap_or_else(|| default_config(&resolved_root.display().to_string()))
    };

    let project_name = resolved_root
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("MyApp")
        .to_string();

    next_cfg.project.name = project_name;
    next_cfg.project.path = resolved_root.display().to_string();
    // Preserve custom `env_field` configured in config.json; only default when empty.
    if next_cfg.project.env_field.trim().is_empty() {
        next_cfg.project.env_field = "DB_DATABASE".to_string();
    }
    // Preserve any extra dev_values / prod_values beyond index 0 configured in config.json.
    let next_dev_values = merge_primary_value(&next_cfg.project.dev_values, dev_db);
    let next_prod_values = merge_primary_value(&next_cfg.project.prod_values, prod_db);
    let dev_set: HashSet<&str> = next_dev_values.iter().map(String::as_str).collect();
    if next_prod_values.iter().any(|p| dev_set.contains(p.as_str())) {
        return Err("开发库名列表与生产库名列表存在重叠，请检查。".to_string());
    }
    next_cfg.project.dev_values = next_dev_values;
    next_cfg.project.prod_values = next_prod_values;

    let existing_pwd = next_cfg.has_password();
    if payload.password.is_empty() && payload.password_confirm.is_empty() {
        if !existing_pwd {
            return Err("首次使用请设置生产切换密码（至少 4 位）。".to_string());
        }
    } else {
        if existing_pwd {
            if payload.current_password.is_empty() {
                return Err("修改已有切换密码前，请先输入当前密码。".to_string());
            }
            if !verify_switch_password(&next_cfg, &payload.current_password) {
                return Err("当前切换密码不正确。".to_string());
            }
        }
        if payload.password != payload.password_confirm {
            return Err("两次输入的新切换密码不一致。".to_string());
        }
        if payload.password.chars().count() < 4 {
            return Err("切换密码至少 4 位。".to_string());
        }
        set_switch_password(&mut next_cfg, &payload.password);
    }

    next_cfg.close_action = if payload.close_action == "minimize" {
        "minimize".to_string()
    } else {
        "exit".to_string()
    };
    next_cfg.window.topmost = payload.topmost;
    next_cfg.poll_ms = payload.poll_ms.clamp(100, 5000);
    next_cfg.php_bin = if payload.php_bin.trim().is_empty() {
        "php".to_string()
    } else {
        payload.php_bin.trim().to_string()
    };
    next_cfg.auto_hide_after_switch = payload.auto_hide_after_switch;
    next_cfg.auto_check_updates = payload.auto_check_updates;
    next_cfg.autostart = payload.autostart;
    next_cfg.global_shortcut = payload.global_shortcut.trim().to_string();
    if let Some(v) = payload.alert_border_enabled {
        next_cfg.alert_border_enabled = v;
    }
    if let Some(v) = payload.alert_watermark_enabled {
        next_cfg.alert_watermark_enabled = v;
    }
    if let Some(v) = payload.alert_watermark_opacity {
        next_cfg.alert_watermark_opacity = v.clamp(5, 40);
    }
    if let Some(v) = payload.alert_watermark_show_db {
        next_cfg.alert_watermark_show_db = v;
    }
    if let Some(ref mode_raw) = payload.theme_mode {
        next_cfg.theme_mode = crate::config::normalize_theme_mode(mode_raw);
    }
    if let Some(ref mode_raw) = payload.widget_mode {
        next_cfg.widget_mode = crate::config::normalize_widget_mode(mode_raw);
        next_cfg.taskbar_enabled = next_cfg.widget_mode == "taskbar";
    } else if let Some(v) = payload.taskbar_enabled {
        next_cfg.widget_mode = if v {
            "taskbar".to_string()
        } else {
            "none".to_string()
        };
        next_cfg.taskbar_enabled = v;
    }
    if let Some(ref v) = payload.taskbar_position {
        next_cfg.taskbar_position = if v.trim().eq_ignore_ascii_case("left") {
            "left".to_string()
        } else {
            "right".to_string()
        };
    }
    if let Some(ref v) = payload.taskbar_density {
        next_cfg.taskbar_density = if v.trim().eq_ignore_ascii_case("compact") {
            "compact".to_string()
        } else {
            "standard".to_string()
        };
    }
    if let Some(v) = payload.taskbar_offset_x {
        next_cfg.taskbar_offset_x = v.clamp(-600, 600);
    }

    // Serialize all config.json persistence with tray/topmost/taskbar/alert saves via `config_io_lock`.
    let backup_count = count_backups(&next_cfg, &state.data_dir);
    let _cfg_io = state.config_io_lock.lock().unwrap();
    let same_project = {
        let mut g = state.inner.lock().unwrap();
        if let Some(handle) = g.watcher_handle.take() {
            handle.abort();
        }
        g.watcher_force_tx = None;
        g.config_gen = g.config_gen.wrapping_add(1);
        next_cfg.alert_muted = g.alert_muted;
        if let Some(ref prev) = g.config {
            next_cfg.window.x = prev.window.x;
            next_cfg.window.y = prev.window.y;
            next_cfg.window.width = prev.window.width;
            next_cfg.window.height = prev.window.height;
            next_cfg.window.orb_x = prev.window.orb_x;
            next_cfg.window.orb_y = prev.window.orb_y;
            // Preserve live quick-alert and widget preferences when omitted by SettingsDrawer
            if payload.alert_border_enabled.is_none() {
                next_cfg.alert_border_enabled = prev.alert_border_enabled;
            }
            if payload.alert_watermark_enabled.is_none() {
                next_cfg.alert_watermark_enabled = prev.alert_watermark_enabled;
            }
            if payload.alert_watermark_opacity.is_none() {
                next_cfg.alert_watermark_opacity = prev.alert_watermark_opacity;
            }
            if payload.alert_watermark_show_db.is_none() {
                next_cfg.alert_watermark_show_db = prev.alert_watermark_show_db;
            }
            if payload.widget_mode.is_none() && payload.taskbar_enabled.is_none() {
                next_cfg.widget_mode = prev.widget_mode.clone();
                next_cfg.taskbar_enabled = prev.widget_mode == "taskbar";
            }
            if payload.taskbar_position.is_none() {
                next_cfg.taskbar_position = prev.taskbar_position.clone();
            }
            if payload.taskbar_density.is_none() {
                next_cfg.taskbar_density = prev.taskbar_density.clone();
            }
            if payload.taskbar_offset_x.is_none() {
                next_cfg.taskbar_offset_x = prev.taskbar_offset_x;
            }
            if let Some(ref hosts) = payload.trusted_dev_hosts {
                next_cfg.project.trusted_dev_hosts = normalize_trusted_hosts(hosts);
            } else if same_project_path(&prev.project.path, &next_cfg.project.path) {
                next_cfg.project.trusted_dev_hosts = prev.project.trusted_dev_hosts.clone();
            } else {
                next_cfg.project.trusted_dev_hosts = Vec::new();
            }
        } else if let Some(ref hosts) = payload.trusted_dev_hosts {
            next_cfg.project.trusted_dev_hosts = normalize_trusted_hosts(hosts);
        }
        g.config
            .as_ref()
            .map(|c| same_project_path(&c.project.path, &next_cfg.project.path))
            .unwrap_or(false)
    };

    if let Err(err) = save_config(&next_cfg, None) {
        drop(_cfg_io);
        restart_watcher(&app);
        return Err(format!("保存配置失败：{}", err));
    }

    {
        let mut g = state.inner.lock().unwrap();
        g.config = Some(next_cfg.clone());
        g.widget_preview = None;
        g.config_error = None;
        g.last_poll = None;
        g.last_error_sig = None;
        if !same_project {
            g.prod_cache_sticky = false;
            g.last_known_level = None;
        }
        g.backup_count = backup_count;
    }
    drop(_cfg_io);

    sync_dashboard_topmost(&app, next_cfg.window.topmost);

    // Apply OS-level side effects only AFTER `config.json` has been persisted and committed
    let shortcut_err = apply_global_shortcut(&app, &next_cfg.global_shortcut);
    if let Err(err) = apply_autostart(&app, next_cfg.autostart) {
        emit_toast(&app, format!("⚠ 开机自启设置失败：{}", err), "warning");
    }

    restart_watcher(&app);
    sync_side_effects_and_emit(&app);
    if let Some(err) = shortcut_err {
        emit_toast(&app, format!("配置已保存，但快捷键未生效：{}", err), "warning");
    } else {
        emit_toast(&app, "配置已保存", "success");
    }
    Ok(state.build_snapshot())
}

#[tauri::command]
pub async fn cmd_trust_dev_host(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    host: String,
) -> Result<EnvSnapshot, String> {
    let norm = normalize_trusted_host(&host).ok_or_else(|| "无效的主机地址".to_string())?;
    let state_bg = Arc::clone(state.inner());
    let norm_bg = norm.clone();
    let (still_current, changed) =
        tokio::task::spawn_blocking(move || -> Result<(bool, bool), String> {
            let _cfg_io = state_bg.config_io_lock.lock().unwrap();
            let (mut cfg, cfg_gen) = {
                let g = state_bg.inner.lock().unwrap();
                let cfg = g.config.clone().ok_or_else(|| "尚未配置项目".to_string())?;
                (cfg, g.config_gen)
            };
            let (next_cfg, next_gen, changed) = if !cfg
                .project
                .trusted_dev_hosts
                .iter()
                .any(|h| h.eq_ignore_ascii_case(&norm_bg))
            {
                if cfg.project.trusted_dev_hosts.len() >= 64 {
                    return Err("信任主机数量已达上限（64 个），请先在设置中移除旧项".to_string());
                }
                cfg.project.trusted_dev_hosts.push(norm_bg.clone());
                let updated_hosts = normalize_trusted_hosts(&cfg.project.trusted_dev_hosts);
                cfg.project.trusted_dev_hosts = updated_hosts.clone();
                save_config(&cfg, None).map_err(|e| format!("保存信任主机失败：{}", e))?;
                let mut g = state_bg.inner.lock().unwrap();
                if g.config_gen == cfg_gen {
                    if let Some(handle) = g.watcher_handle.take() {
                        handle.abort();
                    }
                    g.watcher_force_tx = None;
                    g.config_gen = g.config_gen.wrapping_add(1);
                    // Mutate only `trusted_dev_hosts` in place to avoid clobbering concurrent window/mute edits.
                    if let Some(ref mut live_cfg) = g.config {
                        live_cfg.project.trusted_dev_hosts = updated_hosts;
                        (live_cfg.clone(), g.config_gen, true)
                    } else {
                        (cfg, g.config_gen, false)
                    }
                } else {
                    (cfg, cfg_gen, false)
                }
            } else {
                (cfg, cfg_gen, false)
            };

            let outcome = evaluate_once(&next_cfg);
            let (still_current, persist_cfg) = {
                let mut g = state_bg.inner.lock().unwrap();
                if g.config_gen == next_gen {
                    let persist_cfg = g.apply_poll_outcome(outcome);
                    (true, persist_cfg)
                } else {
                    (false, None)
                }
            };
            if let Some(cfg_save) = persist_cfg {
                let _ = save_config(&cfg_save, None);
            }
            Ok((still_current, changed))
        })
        .await
        .map_err(|e| e.to_string())??;

    if still_current {
        if changed {
            restart_watcher(&app);
        } else {
            trigger_watcher_refresh(&app);
        }
    }
    sync_side_effects_and_emit(&app);
    emit_toast(
        &app,
        format!("已信任 {}（可在设置中移除）", norm),
        "success",
    );
    Ok(state.build_snapshot())
}

#[tauri::command]
pub async fn cmd_prepare_switch(
    state: State<'_, Arc<AppState>>,
    target_kind: String,
) -> Result<SwitchPreparation, String> {
    let cfg = state
        .inner
        .lock()
        .unwrap()
        .config
        .clone()
        .ok_or_else(|| "尚未配置项目".to_string())?;
    let res = tokio::task::spawn_blocking(move || prepare_switch(&cfg, &target_kind))
        .await
        .map_err(|e| e.to_string())?;
    Ok(res)
}

#[tauri::command]
pub async fn cmd_execute_switch(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    target_kind: String,
    password: Option<String>,
    expected_hash: String,
) -> Result<SwitchResult, String> {
    let _guard = state.write_lock.lock().await;
    let (cfg, cfg_gen) = {
        let mut g = state.inner.lock().unwrap();
        let cfg = g.config.clone().ok_or_else(|| "尚未配置项目".to_string())?;
        g.busy = true;
        (cfg, g.config_gen)
    };
    sync_side_effects_and_emit(&app);

    let cfg_exec = cfg.clone();
    let target_exec = target_kind.clone();
    let dir = state.data_dir.clone();
    let (res, next_outcome, next_backup_count) = tokio::task::spawn_blocking(move || {
        let res = execute_switch(
            &cfg_exec,
            &target_exec,
            password.as_deref(),
            &expected_hash,
            &dir,
        );
        let outcome = if res.ok {
            Some(evaluate_once(&cfg_exec))
        } else {
            None
        };
        let bcount = count_backups(&cfg_exec, &dir);
        (res, outcome, bcount)
    })
    .await
    .map_err(|e| e.to_string())?;

    let post_switch_cached = next_outcome
        .as_ref()
        .map(|o| o.config_cached)
        .unwrap_or(false);
    let needs_persist = {
        let mut g = state.inner.lock().unwrap();
        g.busy = false;
        if g.config_gen == cfg_gen {
            g.backup_count = next_backup_count;
            next_outcome
                .and_then(|outcome| g.apply_poll_outcome(outcome))
                .is_some()
        } else {
            false
        }
    };
    if needs_persist {
        let _cfg_io = state.config_io_lock.lock().unwrap();
        let latest = {
            let g = state.inner.lock().unwrap();
            if g.config_gen == cfg_gen {
                g.config.clone()
            } else {
                None
            }
        };
        if let Some(cfg_save) = latest {
            let _ = save_config(&cfg_save, None);
        }
    }

    let label = if target_kind == "prod" { "生产" } else { "开发" };
    log_switch(
        &state.log_path,
        &cfg.project.name,
        "当前 .env",
        label,
        res.ok,
        &res.message,
    );

    sync_side_effects_and_emit(&app);

    if res.ok {
        emit_toast(&app, format!("已切换到 {} 环境", label), "success");
        // Always refresh watcher baseline even when post_switch_commands is empty (R3-6)
        trigger_watcher_refresh(&app);
        spawn_post_switch_commands(app.clone(), cfg.clone());
        // If Laravel config cache is still present, keep main window open so cache-clear status
        // or failures are clearly visible instead of hiding behind the taskbar (B06).
        if cfg.auto_hide_after_switch && !post_switch_cached {
            let app_hide = app.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(Duration::from_millis(260)).await;
                let can_hide = {
                    let st = app_hide.state::<Arc<AppState>>();
                    let g = st.inner.lock().unwrap();
                    !st.exiting.load(Ordering::SeqCst)
                        && !g.busy
                        && g.main_visible
                        && !g.prod_cache_sticky
                        && g.last_poll
                            .as_ref()
                            .map(|p| p.level != EnvLevel::Error && !p.config_cached)
                            .unwrap_or(false)
                };
                if can_hide {
                    do_hide_to_taskbar(&app_hide);
                }
            });
        }
    }

    Ok(res)
}

#[tauri::command]
pub async fn cmd_run_config_clear(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
) -> Result<(), String> {
    let cfg = state
        .inner
        .lock()
        .unwrap()
        .config
        .clone()
        .ok_or_else(|| "尚未配置项目".to_string())?;
    emit_toast(&app, "正在执行 php artisan config:clear…", "info");
    spawn_config_clear_command(app, cfg);
    Ok(())
}

#[tauri::command]
pub async fn cmd_list_backups(state: State<'_, Arc<AppState>>) -> Result<Vec<BackupItem>, String> {
    let _guard = state.write_lock.lock().await;
    let (cfg, cfg_gen) = {
        let g = state.inner.lock().unwrap();
        let cfg = g.config.clone().ok_or_else(|| "尚未配置项目".to_string())?;
        (cfg, g.config_gen)
    };
    let dir = state.data_dir.clone();
    let items = tokio::task::spawn_blocking(move || list_backups(&cfg, &dir))
        .await
        .map_err(|e| e.to_string())?;
    {
        let mut g = state.inner.lock().unwrap();
        if g.config_gen == cfg_gen {
            g.backup_count = items.len();
        }
    }
    Ok(items)
}

#[tauri::command]
pub async fn cmd_create_manual_backup(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    note: Option<String>,
) -> Result<CreateBackupResult, String> {
    let _guard = state.write_lock.lock().await;
    let (cfg, cfg_gen) = {
        let g = state.inner.lock().unwrap();
        let cfg = g.config.clone().ok_or_else(|| "尚未配置项目".to_string())?;
        (cfg, g.config_gen)
    };
    let dir = state.data_dir.clone();
    let cfg_exec = cfg.clone();
    let (res, next_backup_count) = tokio::task::spawn_blocking(move || {
        let res = create_manual_backup(&cfg_exec, &dir, note.as_deref());
        let bcount = count_backups(&cfg_exec, &dir);
        (res, bcount)
    })
    .await
    .map_err(|e| e.to_string())?;

    {
        let mut g = state.inner.lock().unwrap();
        if g.config_gen == cfg_gen {
            g.backup_count = next_backup_count;
        }
    }
    sync_side_effects_and_emit(&app);
    res
}

#[tauri::command]
pub async fn cmd_delete_backup(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    filename: String,
) -> Result<(), String> {
    let _guard = state.write_lock.lock().await;
    let (cfg, cfg_gen) = {
        let g = state.inner.lock().unwrap();
        let cfg = g.config.clone().ok_or_else(|| "尚未配置项目".to_string())?;
        (cfg, g.config_gen)
    };
    let dir = state.data_dir.clone();
    let cfg_exec = cfg.clone();
    let (res, next_backup_count) = tokio::task::spawn_blocking(move || {
        let res = delete_backup(&cfg_exec, &dir, &filename);
        let bcount = count_backups(&cfg_exec, &dir);
        (res, bcount)
    })
    .await
    .map_err(|e| e.to_string())?;

    {
        let mut g = state.inner.lock().unwrap();
        if g.config_gen == cfg_gen {
            g.backup_count = next_backup_count;
        }
    }
    sync_side_effects_and_emit(&app);
    res
}

#[tauri::command]
pub async fn cmd_deduplicate_backups(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
) -> Result<usize, String> {
    let _guard = state.write_lock.lock().await;
    let (cfg, cfg_gen) = {
        let g = state.inner.lock().unwrap();
        let cfg = g.config.clone().ok_or_else(|| "尚未配置项目".to_string())?;
        (cfg, g.config_gen)
    };
    let dir = state.data_dir.clone();
    let cfg_exec = cfg.clone();
    let (removed, next_backup_count) = tokio::task::spawn_blocking(move || {
        let removed = deduplicate_backups(&cfg_exec, &dir);
        let bcount = count_backups(&cfg_exec, &dir);
        (removed, bcount)
    })
    .await
    .map_err(|e| e.to_string())?;

    {
        let mut g = state.inner.lock().unwrap();
        if g.config_gen == cfg_gen {
            g.backup_count = next_backup_count;
        }
    }
    sync_side_effects_and_emit(&app);
    Ok(removed)
}

#[tauri::command]
pub async fn cmd_preview_backup(
    state: State<'_, Arc<AppState>>,
    filename: String,
) -> Result<BackupDiffPreview, String> {
    let cfg = state
        .inner
        .lock()
        .unwrap()
        .config
        .clone()
        .ok_or_else(|| "尚未配置项目".to_string())?;
    let dir = state.data_dir.clone();
    tokio::task::spawn_blocking(move || preview_backup_diff(&cfg, &dir, &filename))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn cmd_prepare_rollback(
    state: State<'_, Arc<AppState>>,
    filename: String,
) -> Result<RollbackPreparation, String> {
    let cfg = state
        .inner
        .lock()
        .unwrap()
        .config
        .clone()
        .ok_or_else(|| "尚未配置项目".to_string())?;
    let dir = state.data_dir.clone();
    tokio::task::spawn_blocking(move || prepare_rollback(&cfg, &dir, &filename))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn cmd_execute_rollback(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    filename: String,
    password: Option<String>,
    expected_hash: String,
) -> Result<RollbackResult, String> {
    let _guard = state.write_lock.lock().await;
    let (cfg, cfg_gen) = {
        let mut g = state.inner.lock().unwrap();
        let cfg = g.config.clone().ok_or_else(|| "尚未配置项目".to_string())?;
        g.busy = true;
        (cfg, g.config_gen)
    };
    sync_side_effects_and_emit(&app);

    let cfg_exec = cfg.clone();
    let fname = filename.clone();
    let dir = state.data_dir.clone();
    let (res, next_outcome, next_backup_count) = tokio::task::spawn_blocking(move || {
        let res = execute_rollback(
            &cfg_exec,
            &dir,
            &fname,
            password.as_deref(),
            &expected_hash,
        );
        let outcome = if res.ok {
            Some(evaluate_once(&cfg_exec))
        } else {
            None
        };
        let bcount = count_backups(&cfg_exec, &dir);
        (res, outcome, bcount)
    })
    .await
    .map_err(|e| e.to_string())?;

    let needs_persist = {
        let mut g = state.inner.lock().unwrap();
        g.busy = false;
        if g.config_gen == cfg_gen {
            g.backup_count = next_backup_count;
            next_outcome
                .and_then(|outcome| g.apply_poll_outcome(outcome))
                .is_some()
        } else {
            false
        }
    };
    if needs_persist {
        let _cfg_io = state.config_io_lock.lock().unwrap();
        let latest = {
            let g = state.inner.lock().unwrap();
            if g.config_gen == cfg_gen {
                g.config.clone()
            } else {
                None
            }
        };
        if let Some(cfg_save) = latest {
            let _ = save_config(&cfg_save, None);
        }
    }

    log_rollback(&state.log_path, &cfg.project.name, &filename, res.ok, &res.message);
    sync_side_effects_and_emit(&app);

    if res.ok {
        emit_toast(&app, format!("已成功回滚至 {}", filename), "success");
        trigger_watcher_refresh(&app);
        spawn_post_switch_commands(app, cfg);
    }

    Ok(res)
}

#[tauri::command]
pub fn cmd_open_folder(state: State<'_, Arc<AppState>>, kind: String) -> Result<(), String> {
    let cfg = state
        .inner
        .lock()
        .unwrap()
        .config
        .clone()
        .ok_or_else(|| "尚未配置项目".to_string())?;
    let path = match kind.as_str() {
        "backups" => backup_folder_for_project(&state.data_dir, &cfg.project.name, &cfg.project.path),
        _ => PathBuf::from(&cfg.project.path),
    };
    open_system_folder(&path)
}

#[tauri::command]
pub fn cmd_toggle_topmost(app: AppHandle, state: State<'_, Arc<AppState>>) -> bool {
    let _cfg_io = state.config_io_lock.lock().unwrap();
    let (next, cfg_save) = {
        let mut g = state.inner.lock().unwrap();
        if let Some(ref mut cfg) = g.config {
            cfg.window.topmost = !cfg.window.topmost;
            (cfg.window.topmost, Some(cfg.clone()))
        } else {
            (true, None)
        }
    };
    if let Some(cfg) = cfg_save {
        let _ = save_config(&cfg, None);
    }
    drop(_cfg_io);
    sync_dashboard_topmost(&app, next);
    sync_side_effects_and_emit(&app);
    next
}

#[tauri::command]
pub async fn cmd_update_taskbar_settings(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    payload: TaskbarSettingsPayload,
) -> Result<EnvSnapshot, String> {
    let state_arc = Arc::clone(state.inner());
    let app_clone = app.clone();
    tokio::task::spawn_blocking(move || -> Result<EnvSnapshot, String> {
        let position = if payload.position.trim().eq_ignore_ascii_case("left") {
            "left".to_string()
        } else {
            "right".to_string()
        };
        let density = if payload.density.trim().eq_ignore_ascii_case("compact") {
            "compact".to_string()
        } else {
            "standard".to_string()
        };
        let widget_mode = match payload.mode.as_deref() {
            Some(m) => crate::config::normalize_widget_mode(m),
            None => {
                if payload.enabled {
                    "taskbar".to_string()
                } else {
                    "none".to_string()
                }
            }
        };
        let taskbar_enabled = widget_mode == "taskbar";
        let offset_x = payload.offset_x.clamp(-600, 600);

        let _cfg_io = state_arc.config_io_lock.lock().unwrap();
        let staged_cfg = {
            let g = state_arc.inner.lock().unwrap();
            let Some(ref cur) = g.config else {
                return Err("尚未配置项目".to_string());
            };
            let mut cloned = cur.clone();
            cloned.widget_mode = widget_mode.clone();
            cloned.taskbar_enabled = taskbar_enabled;
            cloned.taskbar_position = position.clone();
            cloned.taskbar_density = density.clone();
            cloned.taskbar_offset_x = offset_x;
            cloned.alert_muted = g.alert_muted;
            cloned
        };

        if payload.persist {
            if let Err(err) = save_config(&staged_cfg, None) {
                return Err(format!("保存状态组件设置失败：{}", err));
            }
            let mut g = state_arc.inner.lock().unwrap();
            g.widget_preview = None;
            if let Some(ref mut cur) = g.config {
                cur.widget_mode = widget_mode;
                cur.taskbar_enabled = taskbar_enabled;
                cur.taskbar_position = position;
                cur.taskbar_density = density;
                cur.taskbar_offset_x = offset_x;
            }
        } else {
            // Live preview NEVER mutates `g.config` so concurrent `OrbMoved` or exit saves
            // cannot accidentally persist an uncommitted preview mode to disk.
            let mut g = state_arc.inner.lock().unwrap();
            let matches_saved = g.config.as_ref().is_some_and(|cur| {
                cur.widget_mode == widget_mode
                    && cur.taskbar_position == position
                    && cur.taskbar_density == density
                    && cur.taskbar_offset_x == offset_x
            });
            g.widget_preview = if matches_saved {
                None
            } else {
                Some(crate::state::WidgetPreviewOverride {
                    mode: widget_mode,
                    position,
                    density,
                    offset_x,
                })
            };
        }
        drop(_cfg_io);

        sync_side_effects_and_emit(&app_clone);
        Ok(state_arc.build_snapshot())
    })
    .await
    .map_err(|e| format!("更新任务栏设置失败：{}", e))?
}

fn apply_alert_settings_to_config(
    cfg: &mut AppConfig,
    current_muted: bool,
    payload: &AlertSettingsPayload,
) -> bool {
    cfg.alert_border_enabled = payload.border_enabled;
    cfg.alert_watermark_enabled = payload.watermark_enabled;
    cfg.alert_watermark_opacity = payload.watermark_opacity.clamp(5, 40);
    cfg.alert_watermark_show_db = payload.watermark_show_db;
    let has_any = payload.border_enabled || payload.watermark_enabled;
    let next_muted = if !has_any || payload.unmute_if_enabled {
        false
    } else {
        current_muted
    };
    cfg.alert_muted = next_muted;
    next_muted
}

/// Commit updated alert fields into live `InnerState` once `staged_cfg.alert_muted` matches
/// the live `alert_muted` state. If a concurrent transition (e.g., watcher leaving PROD while
/// `save_config` was writing) changed `g.alert_muted` during a persisted write, returns
/// `Some(resave_cfg)` WITHOUT mutating `InnerState` so the caller can persist the updated
/// config first and abort cleanly if disk persistence fails.
fn commit_or_prepare_resave(
    g: &mut InnerState,
    staged_cfg: &AppConfig,
    payload: &AlertSettingsPayload,
) -> Option<AppConfig> {
    let has_any = staged_cfg.alert_border_enabled || staged_cfg.alert_watermark_enabled;
    let final_muted = if !has_any || payload.unmute_if_enabled {
        false
    } else {
        g.alert_muted
    };
    if payload.persist && final_muted != staged_cfg.alert_muted {
        let mut resave = staged_cfg.clone();
        resave.alert_muted = final_muted;
        return Some(resave);
    }
    if let Some(ref mut cur) = g.config {
        cur.alert_border_enabled = staged_cfg.alert_border_enabled;
        cur.alert_watermark_enabled = staged_cfg.alert_watermark_enabled;
        cur.alert_watermark_opacity = staged_cfg.alert_watermark_opacity;
        cur.alert_watermark_show_db = staged_cfg.alert_watermark_show_db;
        cur.alert_muted = final_muted;
    }
    g.alert_muted = final_muted;
    None
}

#[tauri::command]
pub async fn cmd_update_alert_settings(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    payload: AlertSettingsPayload,
) -> Result<EnvSnapshot, String> {
    let state_arc = Arc::clone(state.inner());
    let app_clone = app.clone();
    tokio::task::spawn_blocking(move || -> Result<EnvSnapshot, String> {
        let _cfg_io = state_arc.config_io_lock.lock().unwrap();
        let mut staged_cfg = {
            let g = state_arc.inner.lock().unwrap();
            let Some(ref cur) = g.config else {
                return Err("尚未配置项目".to_string());
            };
            let mut cloned = cur.clone();
            apply_alert_settings_to_config(&mut cloned, g.alert_muted, &payload);
            cloned
        };

        if payload.persist {
            if let Err(err) = save_config(&staged_cfg, None) {
                return Err(format!("保存提醒设置失败：{}", err));
            }
        }

        let mut committed = false;
        for _ in 0..2 {
            let retry_cfg = {
                let mut g = state_arc.inner.lock().unwrap();
                commit_or_prepare_resave(&mut g, &staged_cfg, &payload)
            };
            match retry_cfg {
                None => {
                    committed = true;
                    break;
                }
                Some(resave_cfg) => {
                    if let Err(err) = save_config(&resave_cfg, None) {
                        return Err(format!("保存提醒设置失败：{}", err));
                    }
                    staged_cfg = resave_cfg;
                }
            }
        }
        drop(_cfg_io);

        if !committed {
            return Err("保存提醒设置失败：状态发生并发变更，请重试".to_string());
        }

        sync_side_effects_and_emit(&app_clone);
        Ok(state_arc.build_snapshot())
    })
    .await
    .map_err(|e| format!("更新提醒设置失败：{}", e))?
}

pub(crate) fn apply_main_window_theme(app: &AppHandle, dark: bool, follow_system: bool) {
    if let Some(win) = app.get_webview_window("main") {
        let bg = if dark {
            tauri::window::Color(16, 18, 22, 255)
        } else {
            tauri::window::Color(247, 248, 251, 255)
        };
        let _ = win.set_background_color(Some(bg));
        // When following Windows system theme, pass `None` so WebView2's
        // `PreferredColorScheme` resets to Auto instead of remaining pinned
        // to an explicit Dark/Light override from an earlier preview.
        let theme = if follow_system {
            None
        } else if dark {
            Some(tauri::Theme::Dark)
        } else {
            Some(tauri::Theme::Light)
        };
        let _ = win.set_theme(theme);
    }
}

#[tauri::command]
pub fn cmd_sync_window_theme(app: AppHandle, dark: bool, follow_system: Option<bool>) {
    apply_main_window_theme(&app, dark, follow_system.unwrap_or(false));
}

#[tauri::command]
pub fn cmd_toggle_alert_mute(app: AppHandle) {
    handle_native_menu_action(&app, MENU_TOGGLE_ALERT);
}

#[tauri::command]
pub fn cmd_hide_to_tray(app: AppHandle) {
    do_hide_to_taskbar(&app);
}

#[tauri::command]
pub fn cmd_handle_close_button(app: AppHandle, state: State<'_, Arc<AppState>>) {
    let close_action = state
        .inner
        .lock()
        .unwrap()
        .config
        .as_ref()
        .map(|c| c.close_action.clone())
        .unwrap_or_else(|| "exit".to_string());
    if close_action == "minimize" {
        do_hide_to_taskbar(&app);
    } else {
        do_exit_app(&app);
    }
}

#[tauri::command]
pub fn cmd_exit_app(app: AppHandle) {
    do_exit_app(&app);
}

#[tauri::command]
pub fn cmd_refresh_now(app: AppHandle) {
    trigger_watcher_refresh(&app);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_merge_primary_value_preserves_extra_entries_without_duplicates() {
        let existing = vec![
            "old_dev".to_string(),
            "dev_extra_1".to_string(),
            "new_dev".to_string(),
            "dev_extra_2".to_string(),
        ];
        assert_eq!(
            merge_primary_value(&existing, "new_dev".to_string()),
            vec!["new_dev", "dev_extra_1", "dev_extra_2"]
        );
    }

    #[test]
    fn test_apply_alert_settings_clamps_opacity_and_handles_mute() {
        let mut cfg = default_config("C:\\projects\\demo");

        // Clamping lower/upper bounds and preserving mute when unmute_if_enabled is false
        let muted = apply_alert_settings_to_config(
            &mut cfg,
            true,
            &AlertSettingsPayload {
                border_enabled: true,
                watermark_enabled: true,
                watermark_opacity: 2,
                watermark_show_db: false,
                persist: false,
                unmute_if_enabled: false,
            },
        );
        assert!(muted);
        assert_eq!(cfg.alert_watermark_opacity, 5);
        assert!(!cfg.alert_watermark_show_db);
        assert!(cfg.alert_muted);

        // Selecting an active mode with unmute_if_enabled=true clears temporary pause
        let muted = apply_alert_settings_to_config(
            &mut cfg,
            true,
            &AlertSettingsPayload {
                border_enabled: true,
                watermark_enabled: false,
                watermark_opacity: 99,
                watermark_show_db: true,
                persist: true,
                unmute_if_enabled: true,
            },
        );
        assert!(!muted);
        assert_eq!(cfg.alert_watermark_opacity, 40);
        assert!(cfg.alert_border_enabled);
        assert!(!cfg.alert_watermark_enabled);
        assert!(!cfg.alert_muted);

        // Turning alert completely off also clears stale temporary mute flag
        let muted = apply_alert_settings_to_config(
            &mut cfg,
            true,
            &AlertSettingsPayload {
                border_enabled: false,
                watermark_enabled: false,
                watermark_opacity: 18,
                watermark_show_db: true,
                persist: true,
                unmute_if_enabled: false,
            },
        );
        assert!(!muted);
        assert!(!cfg.alert_border_enabled);
        assert!(!cfg.alert_watermark_enabled);
        assert!(!cfg.alert_muted);
    }

    #[test]
    fn test_commit_alert_settings_preserves_concurrent_watcher_unmute() {
        use crate::evaluator::EnvMetaPreview;
        use crate::state::WindowMode;
        use crate::watcher::PollOutcome;

        let mut cfg = default_config("C:\\projects\\demo");
        cfg.alert_muted = true;
        let mut inner = InnerState {
            config: Some(cfg.clone()),
            widget_preview: None,
            config_error: None,
            config_gen: 1,
            last_poll: None,
            last_known_level: Some(EnvLevel::Prod),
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
            alert_muted: true,
            prod_cache_sticky: false,
            shortcut_active: false,
            shortcut_error: None,
            watcher_handle: None,
            watcher_force_tx: None,
        };

        // 1. User adjusts watermark opacity while muted in PROD (staged_cfg has alert_muted = true)
        let payload = AlertSettingsPayload {
            border_enabled: true,
            watermark_enabled: true,
            watermark_opacity: 28,
            watermark_show_db: false,
            persist: true,
            unmute_if_enabled: false,
        };
        let mut staged = cfg.clone();
        apply_alert_settings_to_config(&mut staged, inner.alert_muted, &payload);
        assert!(staged.alert_muted);

        // 2. While save_config is writing, watcher observes PROD -> DEV and clears alert_muted
        let dev_outcome = PollOutcome {
            level: EnvLevel::Dev,
            badge: "开发环境".to_string(),
            db_value: "app_dev".to_string(),
            db_display: "app_dev".to_string(),
            warnings: Vec::new(),
            risk_warnings: Vec::new(),
            meta: EnvMetaPreview::default(),
            config_cached: false,
            error_reason: None,
            synced_at: "12:00:00".to_string(),
            raw_bytes: None,
        };
        let watcher_persist = inner.apply_poll_outcome(dev_outcome);
        assert!(watcher_persist.is_some());
        assert!(!inner.alert_muted);

        // 3. First commit attempt detects live `alert_muted` changed: returns `Some(resave_cfg)`
        //    WITHOUT mutating in-memory alert fields yet (so a failed re-save leaves memory clean).
        let resave = commit_or_prepare_resave(&mut inner, &staged, &payload);
        assert!(!inner.alert_muted);
        assert_eq!(inner.config.as_ref().unwrap().alert_watermark_opacity, 15);

        let resave_cfg = resave.expect("must request re-save when live alert_muted changed");
        assert!(!resave_cfg.alert_muted);
        assert_eq!(resave_cfg.alert_watermark_opacity, 28);
        assert!(!resave_cfg.alert_watermark_show_db);

        // 4. After re-saving `resave_cfg` succeeds, second commit attempt applies fields cleanly.
        let second = commit_or_prepare_resave(&mut inner, &resave_cfg, &payload);
        assert!(second.is_none());
        assert!(!inner.alert_muted);
        let live_cfg = inner.config.as_ref().unwrap();
        assert!(!live_cfg.alert_muted);
        assert_eq!(live_cfg.alert_watermark_opacity, 28);
        assert!(!live_cfg.alert_watermark_show_db);
    }
}
