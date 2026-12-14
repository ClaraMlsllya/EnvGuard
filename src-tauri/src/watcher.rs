use crate::config::AppConfig;
use crate::env_io::{read_bytes, resolve_real_path};
use crate::evaluator::{classify, display_value, parse_env, EnvLevel, EnvMetaPreview};
use crate::runner::is_unc_or_wsl_path;
use chrono::Local;
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use std::fs;
use std::path::Path;
use std::sync::mpsc as std_mpsc;
use std::time::{Duration, SystemTime};
use tokio::sync::mpsc;

#[derive(Debug, Clone)]
pub struct PollOutcome {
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
    pub raw_bytes: Option<Vec<u8>>,
}

/// Evaluate `.env` and `bootstrap/cache/config.php` once in a blocking context.
pub fn evaluate_once(config: &AppConfig) -> PollOutcome {
    let now = Local::now().format("%H:%M:%S").to_string();
    let project_path = Path::new(&config.project.path);
    if !project_path.is_dir() {
        return PollOutcome {
            level: EnvLevel::Error,
            badge: "读取错误".to_string(),
            db_value: String::new(),
            db_display: "—".to_string(),
            warnings: vec!["项目目录不存在：请点击 设置 修改".to_string()],
            risk_warnings: Vec::new(),
            meta: EnvMetaPreview::default(),
            config_cached: false,
            error_reason: Some("项目目录不存在：请点击 设置 修改".to_string()),
            synced_at: now,
            raw_bytes: None,
        };
    }

    let env_path = project_path.join(".env");
    let read = read_bytes(&env_path);
    if let Some(err) = read.error {
        return PollOutcome {
            level: EnvLevel::Error,
            badge: "读取错误".to_string(),
            db_value: String::new(),
            db_display: "—".to_string(),
            warnings: vec![err.clone()],
            risk_warnings: Vec::new(),
            meta: EnvMetaPreview::default(),
            config_cached: false,
            error_reason: Some(err),
            synced_at: now,
            raw_bytes: None,
        };
    }

    let Some(data) = read.data else {
        let reason = "找不到 .env".to_string();
        return PollOutcome {
            level: EnvLevel::Error,
            badge: "读取错误".to_string(),
            db_value: String::new(),
            db_display: "—".to_string(),
            warnings: vec![reason.clone()],
            risk_warnings: Vec::new(),
            meta: EnvMetaPreview::default(),
            config_cached: false,
            error_reason: Some(reason),
            synced_at: now,
            raw_bytes: None,
        };
    };

    let parsed = parse_env(&data);
    if parsed.error.is_some() || parsed.env.is_none() {
        let reason = parsed.error.unwrap_or_else(|| "解析失败".to_string());
        return PollOutcome {
            level: EnvLevel::Error,
            badge: "读取错误".to_string(),
            db_value: String::new(),
            db_display: "—".to_string(),
            warnings: vec![reason.clone()],
            risk_warnings: Vec::new(),
            meta: EnvMetaPreview::default(),
            config_cached: false,
            error_reason: Some(reason),
            synced_at: now,
            raw_bytes: None,
        };
    }

    let config_cached = project_path
        .join("bootstrap")
        .join("cache")
        .join("config.php")
        .is_file();

    let eval = classify(parsed.env.as_ref().unwrap(), &config.project, config_cached);
    let mut warnings = eval.warnings;
    if eval.level == EnvLevel::Prod {
        warnings.insert(0, "⚠ 生产环境 · 请谨慎操作".to_string());
    }
    let db_display = display_value(Some(&eval.value));

    PollOutcome {
        level: eval.level,
        badge: eval.badge,
        db_value: eval.value,
        db_display,
        warnings,
        risk_warnings: eval.risk_warnings,
        meta: eval.meta,
        config_cached,
        error_reason: None,
        synced_at: now,
        raw_bytes: Some(data),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FileFingerprint {
    exists: bool,
    len: u64,
    modified: Option<SystemTime>,
    config_cached: bool,
}

fn read_fingerprint(project_path: &Path) -> FileFingerprint {
    let env_path = resolve_real_path(&project_path.join(".env"));
    let config_cached = project_path
        .join("bootstrap")
        .join("cache")
        .join("config.php")
        .is_file();
    match fs::metadata(&env_path) {
        Ok(meta) => FileFingerprint {
            exists: true,
            len: meta.len(),
            modified: meta.modified().ok(),
            config_cached,
        },
        Err(_) => FileFingerprint {
            exists: false,
            len: 0,
            modified: None,
            config_cached,
        },
    }
}

/// Capture a consistent `(PollOutcome, Option<FileFingerprint>)` snapshot in one blocking pass:
/// if metadata changes mid-read, retry briefly up to 2 times so callers receive a stable version
/// instead of publishing an already-superseded snapshot (B07/R2-6).
fn evaluate_with_fingerprint(config: &AppConfig) -> (PollOutcome, Option<FileFingerprint>) {
    let project_path = Path::new(&config.project.path);
    for attempt in 0..3 {
        let fp_before = read_fingerprint(project_path);
        let outcome = evaluate_once(config);
        let fp_after = read_fingerprint(project_path);
        if fp_before == fp_after {
            return (outcome, Some(fp_after));
        }
        if attempt < 2 {
            std::thread::sleep(Duration::from_millis(50));
        } else {
            return (outcome, None);
        }
    }
    (evaluate_once(config), None)
}

/// Starts an async hybrid watcher task on Tauri's Tokio runtime (safe from any thread).
/// - Local paths: `notify` event-driven + 2s fallback heartbeat.
/// - WSL / UNC paths: low-overhead metadata polling at `config.poll_ms`.
pub fn spawn_watcher<F>(
    config: AppConfig,
    mut force_rx: mpsc::Receiver<()>,
    on_update: F,
) -> tauri::async_runtime::JoinHandle<()>
where
    F: Fn(PollOutcome, bool) + Send + Sync + 'static,
{
    tauri::async_runtime::spawn(async move {
        let is_remote = is_unc_or_wsl_path(&config.project.path);
        let project_path_buf = Path::new(&config.project.path).to_path_buf();

        // Optional local fs watcher
        let (fs_tx, mut fs_rx) = mpsc::channel::<()>(8);
        let _notify_guard: Option<RecommendedWatcher> = if !is_remote && project_path_buf.is_dir() {
            let (raw_tx, raw_rx) = std_mpsc::channel::<notify::Result<Event>>();
            if let Ok(mut watcher) = notify::recommended_watcher(raw_tx) {
                let _ = watcher.watch(&project_path_buf, RecursiveMode::NonRecursive);
                let cache_dir = project_path_buf.join("bootstrap").join("cache");
                if cache_dir.is_dir() {
                    let _ = watcher.watch(&cache_dir, RecursiveMode::NonRecursive);
                }
                let fs_tx_clone = fs_tx.clone();
                std::thread::Builder::new()
                    .name("envguard-notify-bridge".into())
                    .spawn(move || {
                        while let Ok(evt) = raw_rx.recv() {
                            if evt.is_ok() {
                                let _ = fs_tx_clone.try_send(());
                            }
                        }
                    })
                    .ok();
                Some(watcher)
            } else {
                None
            }
        } else {
            None
        };

        let mut last_fp: Option<FileFingerprint> = None;
        let mut last_bytes: Option<Vec<u8>> = None;
        let mut last_cached: Option<bool> = None;
        let mut in_error = false;

        // Initial immediate evaluation with atomic before/after fingerprint verification
        let cfg_clone = config.clone();
        if let Ok((outcome, stable_fp)) =
            tokio::task::spawn_blocking(move || evaluate_with_fingerprint(&cfg_clone)).await
        {
            in_error = outcome.level == EnvLevel::Error;
            last_bytes = outcome.raw_bytes.clone();
            last_cached = Some(outcome.config_cached);
            last_fp = stable_fp;
            on_update(outcome, true);
        }

        let tick_ms = if is_remote {
            config.poll_ms.clamp(100, 5000)
        } else {
            config.poll_ms.clamp(1500, 3000)
        };
        let mut interval = tokio::time::interval(Duration::from_millis(tick_ms));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

        loop {
            let forced = tokio::select! {
                _ = interval.tick() => false,
                Some(_) = fs_rx.recv() => {
                    // Brief debounce for atomic editor saves
                    tokio::time::sleep(Duration::from_millis(40)).await;
                    while fs_rx.try_recv().is_ok() {}
                    true
                }
                res = force_rx.recv() => {
                    if res.is_none() {
                        break;
                    }
                    true
                }
            };

            let p_clone = project_path_buf.clone();
            let fp = match tokio::task::spawn_blocking(move || read_fingerprint(&p_clone)).await {
                Ok(fp) => fp,
                Err(_) => continue,
            };

            let needs_read = forced || in_error || last_fp.as_ref() != Some(&fp);
            if !needs_read {
                // Heartbeat timestamp refresh without re-reading full file over WSL 9P
                continue;
            }

            let cfg_clone = config.clone();
            let (outcome, stable_fp) =
                match tokio::task::spawn_blocking(move || evaluate_with_fingerprint(&cfg_clone))
                    .await
                {
                    Ok(pair) => pair,
                    Err(_) => continue,
                };
            last_fp = stable_fp;

            let changed = outcome.level == EnvLevel::Error
                || in_error
                || outcome.raw_bytes != last_bytes
                || last_cached != Some(outcome.config_cached)
                || forced;

            in_error = outcome.level == EnvLevel::Error;
            last_bytes = outcome.raw_bytes.clone();
            last_cached = Some(outcome.config_cached);
            on_update(outcome, changed);
        }
    })
}
