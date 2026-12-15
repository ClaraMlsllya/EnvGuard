use crate::config::{is_installed_edition, save_config};
use crate::panel::do_show_dashboard;
use crate::state::{AppState, WindowMode};
use crate::tray::{init_tray, reset_tray_sig, TRAY_ID};
use crate::{
    apply_dashboard_geometry, emit_toast, restart_watcher, sample_main_window_geometry,
    sync_side_effects_and_emit,
};
use serde::{Deserialize, Serialize};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_updater::{Error as UpdaterError, Update, Updater, UpdaterExt};
use tokio::sync::Mutex as AsyncMutex;

const REPO_RELEASES_BASE: &str = "https://github.com/ClaraMlsllya/EnvGuard/releases";
const CHECK_TIMEOUT: Duration = Duration::from_secs(15);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const READ_TIMEOUT: Duration = Duration::from_secs(30);
const PROGRESS_THROTTLE: Duration = Duration::from_millis(80);
const STARTUP_UPDATE_DELAY: Duration = Duration::from_secs(4);
const PERIODIC_UPDATE_INTERVAL: Duration = Duration::from_secs(60 * 60);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateInfo {
    pub available: bool,
    pub current_version: String,
    pub latest_version: Option<String>,
    pub notes: Option<String>,
    pub pub_date: Option<String>,
    pub release_url: String,
    pub can_auto_install: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateProgressPayload {
    pub downloaded: u64,
    pub total: Option<u64>,
    pub percent: Option<u8>,
    pub phase: String, // "downloading" | "verifying" | "installing"
}

pub struct PendingUpdateState {
    pending: AsyncMutex<Option<Update>>,
    cached_info: AsyncMutex<Option<UpdateInfo>>,
    busy: AsyncMutex<()>,
}

impl PendingUpdateState {
    pub fn new() -> Self {
        Self {
            pending: AsyncMutex::new(None),
            cached_info: AsyncMutex::new(None),
            busy: AsyncMutex::new(()),
        }
    }
}

impl Default for PendingUpdateState {
    fn default() -> Self {
        Self::new()
    }
}

fn sanitize_version_tag(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    if trimmed.is_empty()
        || trimmed.len() > 64
        || trimmed.starts_with('.')
        || trimmed.ends_with('.')
        || trimmed.contains("..")
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
    {
        return None;
    }
    Some(format!("v{}", trimmed))
}

fn build_release_url(version: Option<&str>) -> String {
    if let Some(tag) = version.and_then(sanitize_version_tag) {
        format!("{}/tag/{}", REPO_RELEASES_BASE, tag)
    } else {
        format!("{}/latest", REPO_RELEASES_BASE)
    }
}

fn format_updater_error(err: &UpdaterError) -> String {
    match err {
        UpdaterError::ReleaseNotFound => {
            "未找到更新清单（当前 Release 可能尚未发布签名更新包）".to_string()
        }
        UpdaterError::TargetNotFound(_) | UpdaterError::TargetsNotFound(_) => {
            "当前更新清单中未包含适用于 Windows x64 的安装包".to_string()
        }
        UpdaterError::Minisign(_)
        | UpdaterError::Base64(_)
        | UpdaterError::SignatureUtf8(_)
        | UpdaterError::SignedVersionMismatch { .. }
        | UpdaterError::MissingSignedVersion => {
            "更新包签名校验失败，已拒绝安装以保障安全".to_string()
        }
        UpdaterError::Reqwest(req_err) => {
            if req_err.is_timeout() {
                "连接 GitHub 超时，请检查网络或代理设置".to_string()
            } else if req_err.is_connect() {
                "无法连接到 GitHub 更新服务器，请检查网络".to_string()
            } else {
                format!("下载或请求更新失败：{}", req_err)
            }
        }
        UpdaterError::Network(msg) => format!("下载更新包失败：{}", msg),
        UpdaterError::Io(io_err) => format!("启动安装程序失败（{}）", io_err),
        other => format!("检查或安装更新失败：{}", other),
    }
}

fn build_updater(app: &AppHandle) -> Result<Updater, String> {
    app.updater_builder()
        .configure_client(|client| {
            client
                .connect_timeout(CONNECT_TIMEOUT)
                .read_timeout(READ_TIMEOUT)
        })
        .build()
        .map_err(|e| format_updater_error(&e))
}

async fn check_update_with_timeout(updater: &Updater) -> Result<Option<Update>, String> {
    match tokio::time::timeout(CHECK_TIMEOUT, updater.check()).await {
        Ok(Ok(opt)) => Ok(opt),
        Ok(Err(err)) => Err(format_updater_error(&err)),
        Err(_) => Err("连接 GitHub 超时，请检查网络或代理设置".to_string()),
    }
}

async fn run_check_update_inner(
    app: &AppHandle,
    pending_state: &PendingUpdateState,
) -> Result<UpdateInfo, String> {
    let current_version = app.package_info().version.to_string();
    let can_auto_install = is_installed_edition();

    let updater = build_updater(app)?;
    let update_opt = check_update_with_timeout(&updater).await?;

    if let Some(update) = update_opt {
        let latest_version = update.version.clone();
        let notes = update.body.clone();
        let pub_date = update.date.map(|d| d.to_string());
        let release_url = build_release_url(Some(&latest_version));
        let info = UpdateInfo {
            available: true,
            current_version,
            latest_version: Some(latest_version),
            notes,
            pub_date,
            release_url,
            can_auto_install,
        };
        *pending_state.pending.lock().await = Some(update);
        *pending_state.cached_info.lock().await = Some(info.clone());
        let _ = app.emit_to("main", "update-available", &info);
        Ok(info)
    } else {
        *pending_state.pending.lock().await = None;
        *pending_state.cached_info.lock().await = None;
        let info = UpdateInfo {
            available: false,
            current_version,
            latest_version: None,
            notes: None,
            pub_date: None,
            release_url: build_release_url(None),
            can_auto_install,
        };
        let _ = app.emit_to("main", "update-available", &info);
        Ok(info)
    }
}

#[tauri::command]
pub async fn cmd_get_pending_update(
    pending_state: State<'_, Arc<PendingUpdateState>>,
) -> Result<Option<UpdateInfo>, String> {
    Ok(pending_state.cached_info.lock().await.clone())
}

#[tauri::command]
pub async fn cmd_check_update(
    app: AppHandle,
    pending_state: State<'_, Arc<PendingUpdateState>>,
) -> Result<UpdateInfo, String> {
    let Ok(_guard) = pending_state.busy.try_lock() else {
        return Err("更新检查或下载正在进行中，请稍候。".to_string());
    };
    run_check_update_inner(&app, &pending_state).await
}

fn recover_after_install_failure(app: &AppHandle, state: &Arc<AppState>) {
    state.exiting.store(false, Ordering::SeqCst);

    // `tauri-plugin-updater` on Windows calls `cleanup_before_exit()` before `ShellExecuteW`,
    // which destroys tray icons and hides all windows. Rebuild the tray and re-show the main
    // window so the app never becomes a headless ghost process when UAC/AV cancels the installer.
    if app.tray_by_id(TRAY_ID).is_none() {
        reset_tray_sig();
        let _ = init_tray(app);
    }

    do_show_dashboard(app);
    sync_side_effects_and_emit(app);
    restart_watcher(app);
}

#[tauri::command]
pub async fn cmd_install_update(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    pending_state: State<'_, Arc<PendingUpdateState>>,
) -> Result<(), String> {
    if !is_installed_edition() {
        return Err(
            "当前为绿色便携版，不支持应用内覆盖安装，请前往 Release 页面下载新版单文件。"
                .to_string(),
        );
    }
    let Ok(_guard) = pending_state.busy.try_lock() else {
        return Err("更新检查或下载正在进行中，请稍候。".to_string());
    };

    let mut update_opt = pending_state.pending.lock().await.take();
    if update_opt.is_none() {
        let updater = build_updater(&app)?;
        update_opt = check_update_with_timeout(&updater).await?;
    }

    let Some(update) = update_opt else {
        *pending_state.cached_info.lock().await = None;
        let _ = app.emit_to(
            "main",
            "update-available",
            &UpdateInfo {
                available: false,
                current_version: app.package_info().version.to_string(),
                latest_version: None,
                notes: None,
                pub_date: None,
                release_url: build_release_url(None),
                can_auto_install: is_installed_edition(),
            },
        );
        return Err("当前已是最新版本。".to_string());
    };

    let _ = app.emit_to(
        "main",
        "update-progress",
        UpdateProgressPayload {
            downloaded: 0,
            total: None,
            percent: Some(0),
            phase: "downloading".to_string(),
        },
    );

    let app_dl = app.clone();
    let app_verify = app.clone();
    let mut downloaded_acc: u64 = 0;
    let mut last_emit = Instant::now() - PROGRESS_THROTTLE;
    let mut last_percent: Option<u8> = Some(0);

    let bytes = update
        .download(
            move |chunk_len, content_len| {
                downloaded_acc = downloaded_acc.saturating_add(chunk_len as u64);
                let percent = content_len.and_then(|total| {
                    downloaded_acc
                        .saturating_mul(100)
                        .checked_div(total)
                        .map(|p| p.min(100) as u8)
                });
                let should_emit = last_emit.elapsed() >= PROGRESS_THROTTLE
                    || percent != last_percent
                    || content_len.is_some_and(|t| downloaded_acc >= t);
                if should_emit {
                    last_emit = Instant::now();
                    last_percent = percent;
                    let _ = app_dl.emit_to(
                        "main",
                        "update-progress",
                        UpdateProgressPayload {
                            downloaded: downloaded_acc,
                            total: content_len,
                            percent,
                            phase: "downloading".to_string(),
                        },
                    );
                }
            },
            move || {
                // `on_download_finish` runs BEFORE `update.verify(&buffer)`.
                let _ = app_verify.emit_to(
                    "main",
                    "update-progress",
                    UpdateProgressPayload {
                        downloaded: 0,
                        total: None,
                        percent: Some(100),
                        phase: "verifying".to_string(),
                    },
                );
            },
        )
        .await
        .map_err(|e| format_updater_error(&e))?;

    // Signature verification succeeded inside `update.download()`.
    let _ = app.emit_to(
        "main",
        "update-progress",
        UpdateProgressPayload {
            downloaded: bytes.len() as u64,
            total: Some(bytes.len() as u64),
            percent: Some(100),
            phase: "installing".to_string(),
        },
    );

    // Serialize with `.env` switch / rollback / settings writes so installation never
    // interrupts an in-flight file mutation.
    let _write_guard = state.write_lock.lock().await;

    // Abort if an app exit is already in progress while the download was running.
    if state.exiting.swap(true, Ordering::SeqCst) {
        return Ok(());
    }
    state.panel_gen.fetch_add(1, Ordering::SeqCst);

    let should_sample = {
        let g = state.inner.lock().unwrap();
        g.applied_window_mode == WindowMode::Dashboard
    };
    let sampled_geo = if should_sample {
        sample_main_window_geometry(&app)
    } else {
        None
    };

    {
        let _cfg_io = state.config_io_lock.lock().unwrap();
        let cfg_save = {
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
        if let Some(cfg) = cfg_save {
            let _ = save_config(&cfg, None);
        }
    }
    state.alert.hide();
    state.taskbar.hide_temporarily();

    let install_res = tokio::task::spawn_blocking(move || update.install(bytes)).await;
    match install_res {
        Ok(Ok(())) => {
            // On Windows passive NSIS mode, `install` launches the installer and calls
            // `std::process::exit(0)`; `app.restart()` is a fallback for non-exiting platforms.
            app.restart();
        }
        Ok(Err(err)) => {
            recover_after_install_failure(&app, state.inner());
            let msg = format_updater_error(&err);
            emit_toast(&app, msg.clone(), "error");
            Err(msg)
        }
        Err(join_err) => {
            recover_after_install_failure(&app, state.inner());
            let msg = format!("启动安装程序线程异常：{}", join_err);
            emit_toast(&app, msg.clone(), "error");
            Err(msg)
        }
    }
}

#[tauri::command]
pub fn cmd_open_release_page(version: Option<String>) -> Result<(), String> {
    let url = build_release_url(version.as_deref());
    #[cfg(target_os = "windows")]
    {
        use windows::core::{w, PCWSTR};
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::Shell::ShellExecuteW;
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

        let url_w: Vec<u16> = url.encode_utf16().chain(std::iter::once(0)).collect();
        let res = unsafe {
            ShellExecuteW(
                HWND::default(),
                w!("open"),
                PCWSTR(url_w.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            )
        };
        if (res.0 as isize) <= 32 {
            return Err(format!("无法打开浏览器（错误码 {}）", res.0 as isize));
        }
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(&url)
            .spawn()
            .map_err(|e| format!("无法打开浏览器：{}", e))?;
        Ok(())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(&url)
            .spawn()
            .map_err(|e| format!("无法打开浏览器：{}", e))?;
        Ok(())
    }
}

/// Silently check for updates shortly after startup and periodically every hour while resident
/// when `auto_check_updates` is enabled. Network failures during background checks are silent.
pub(crate) fn spawn_startup_update_check(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(STARTUP_UPDATE_DELAY).await;
        loop {
            let state = app.state::<Arc<AppState>>();
            // Skip checks during transient exit/install state without terminating the loop,
            // because UAC cancellation resets `exiting` back to `false`.
            if !state.exiting.load(Ordering::SeqCst) {
                let enabled = state
                    .inner
                    .lock()
                    .unwrap()
                    .config
                    .as_ref()
                    .map(|c| c.auto_check_updates)
                    .unwrap_or(true);
                if enabled {
                    let pending_state = app.state::<Arc<PendingUpdateState>>();
                    let maybe_guard = pending_state.busy.try_lock();
                    if let Ok(_guard) = maybe_guard {
                        let _ = run_check_update_inner(&app, &pending_state).await;
                    }
                }
            }
            tokio::time::sleep(PERIODIC_UPDATE_INTERVAL).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_build_release_url_sanitizes_versions() {
        assert_eq!(
            build_release_url(Some("0.2.0")),
            "https://github.com/ClaraMlsllya/EnvGuard/releases/tag/v0.2.0"
        );
        assert_eq!(
            build_release_url(Some("v0.2.0-beta.1")),
            "https://github.com/ClaraMlsllya/EnvGuard/releases/tag/v0.2.0-beta.1"
        );
        // Reject unsafe characters / shell metacharacters / path traversal
        assert_eq!(
            build_release_url(Some("0.2.0 & calc.exe")),
            "https://github.com/ClaraMlsllya/EnvGuard/releases/latest"
        );
        assert_eq!(
            build_release_url(Some("../0.2.0")),
            "https://github.com/ClaraMlsllya/EnvGuard/releases/latest"
        );
        assert_eq!(
            build_release_url(Some("0.2.0.")),
            "https://github.com/ClaraMlsllya/EnvGuard/releases/latest"
        );
        assert_eq!(
            build_release_url(None),
            "https://github.com/ClaraMlsllya/EnvGuard/releases/latest"
        );
    }

    #[test]
    fn test_format_updater_error_variants() {
        assert!(format_updater_error(&UpdaterError::ReleaseNotFound).contains("未找到更新清单"));
        assert!(format_updater_error(&UpdaterError::MissingSignedVersion).contains("签名校验失败"));
        assert!(
            format_updater_error(&UpdaterError::SignedVersionMismatch {
                signed: "0.1.0".into(),
                announced: "0.2.0".into(),
            })
            .contains("签名校验失败")
        );
        assert!(
            format_updater_error(&UpdaterError::TargetNotFound("windows-x86_64".into()))
                .contains("Windows x64")
        );
    }
}
