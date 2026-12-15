use crate::config::{verify_switch_password, AppConfig};
use crate::env_io::{
    atomic_write_checked, backup_folder_for_project, backup_for_project,
    backup_manual_for_project, deduplicate_auto_backups, delete_backup_file,
    list_backup_files_sorted, load_backup_meta, read_bytes, sha256_hex, validate_backup_filename,
    IoError,
};
use crate::evaluator::{classify, display_value, normalize, parse_env, EnvLevel};
use chrono::{DateTime, Local, NaiveDateTime};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupItem {
    pub filename: String,
    pub created_at: String,
    pub size_bytes: u64,
    pub db_value: String,
    pub level: EnvLevel,
    pub badge: String,
    pub is_current_same: bool,
    #[serde(default)]
    pub is_manual: bool,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub is_duplicate: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateBackupResult {
    pub filename: String,
    pub promoted_existing: bool,
    pub updated_note: bool,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupDiffPreview {
    pub filename: String,
    pub current_db: String,
    pub backup_db: String,
    pub backup_level: EnvLevel,
    pub backup_badge: String,
    pub changed_keys: Vec<String>,
    pub added_keys: Vec<String>,
    pub removed_keys: Vec<String>,
    pub is_identical: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RollbackPreparation {
    pub ok: bool,
    pub already_same: bool,
    pub needs_password: bool,
    pub missing_password_config: bool,
    pub snapshot_hash: String,
    pub message: String,
    pub filename: String,
    pub current_db: String,
    pub target_db: String,
    pub target_level: EnvLevel,
    pub target_badge: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RollbackResult {
    pub ok: bool,
    pub invalid_password: bool,
    pub message: String,
    pub pre_rollback_backup: Option<String>,
}

fn resolve_backup_path(
    data_dir: &Path,
    project_name: &str,
    project_path: &str,
    filename: &str,
) -> Result<PathBuf, String> {
    validate_backup_filename(filename)?;
    let folder = backup_folder_for_project(data_dir, project_name, project_path);
    let target = folder.join(filename);
    if !target.is_file() {
        return Err("找不到指定的备份文件".to_string());
    }
    Ok(target)
}

fn format_backup_time(filename: &str, path: &Path) -> String {
    // Expected format: `.env.YYYYMMDD-HHMMSS-ffffff`
    // Use `.get(..15)` so multi-byte Unicode filenames never panic on non-char boundaries.
    if let Some(rest) = filename.strip_prefix(".env.") {
        if let Some(prefix) = rest.get(..15) {
            if let Ok(dt) = NaiveDateTime::parse_from_str(prefix, "%Y%m%d-%H%M%S") {
                return dt.format("%Y-%m-%d %H:%M:%S").to_string();
            }
        }
    }
    if let Ok(meta) = fs::metadata(path) {
        if let Ok(modified) = meta.modified() {
            let dt: DateTime<Local> = modified.into();
            return dt.format("%Y-%m-%d %H:%M:%S").to_string();
        }
    }
    filename.to_string()
}

pub fn count_backups(config: &AppConfig, data_dir: &Path) -> usize {
    let project_name = if config.project.name.trim().is_empty() {
        "MyApp"
    } else {
        config.project.name.as_str()
    };
    let folder = backup_folder_for_project(data_dir, project_name, &config.project.path);
    let Ok(entries) = fs::read_dir(&folder) else {
        return 0;
    };
    entries
        .filter_map(|e| e.ok())
        .filter(|entry| {
            entry
                .file_type()
                .map(|ft| ft.is_file())
                .unwrap_or(false)
                && entry
                    .file_name()
                    .to_str()
                    .map(|n| n.starts_with(".env."))
                    .unwrap_or(false)
        })
        .count()
}

fn project_name_or_default(config: &AppConfig) -> &str {
    if config.project.name.trim().is_empty() {
        "MyApp"
    } else {
        config.project.name.as_str()
    }
}

fn sanitize_note(note: Option<&str>) -> Option<String> {
    let raw = note?;
    let cleaned: String = raw
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.chars().take(80).collect())
    }
}

pub fn create_manual_backup(
    config: &AppConfig,
    data_dir: &Path,
    note: Option<&str>,
) -> Result<CreateBackupResult, String> {
    let project = &config.project;
    let project_name = project_name_or_default(config);
    let env_path = Path::new(&project.path).join(".env");
    let current = read_bytes(&env_path);
    if current.missing {
        return Err("找不到当前 .env 文件，无法创建快照".to_string());
    }
    if let Some(err) = current.error {
        return Err(format!("读取当前 .env 失败：{}", err));
    }
    let Some(bytes) = current.data else {
        return Err("无法读取当前 .env 内容".to_string());
    };

    let clean_note = sanitize_note(note);
    let outcome =
        backup_manual_for_project(data_dir, project_name, &project.path, &bytes, clean_note)?;
    let filename = outcome
        .path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_string();

    let message = if outcome.already_manual {
        if outcome.updated_note {
            "当前 .env 已有相同手动快照，已更新备注".to_string()
        } else {
            "当前 .env 已存在相同的手动快照".to_string()
        }
    } else if outcome.promoted_existing {
        "已将当前 .env 标记为手动快照".to_string()
    } else {
        "已保存当前 .env 手动快照".to_string()
    };

    Ok(CreateBackupResult {
        filename,
        promoted_existing: outcome.promoted_existing,
        updated_note: outcome.updated_note,
        message,
    })
}

pub fn delete_backup(config: &AppConfig, data_dir: &Path, filename: &str) -> Result<(), String> {
    validate_backup_filename(filename)?;
    let project_name = project_name_or_default(config);
    let folder = backup_folder_for_project(data_dir, project_name, &config.project.path);
    delete_backup_file(&folder, filename)
}

pub fn deduplicate_backups(config: &AppConfig, data_dir: &Path) -> usize {
    let project_name = project_name_or_default(config);
    let folder = backup_folder_for_project(data_dir, project_name, &config.project.path);
    deduplicate_auto_backups(&folder)
}

pub fn list_backups(config: &AppConfig, data_dir: &Path) -> Vec<BackupItem> {
    let project = &config.project;
    let project_name = project_name_or_default(config);
    let folder = backup_folder_for_project(data_dir, project_name, &project.path);
    let paths = list_backup_files_sorted(&folder);
    if paths.is_empty() {
        return Vec::new();
    }

    let env_path = Path::new(&project.path).join(".env");
    let current_bytes = read_bytes(&env_path).data;
    let meta_map = load_backup_meta(&folder);

    struct LoadedBackup {
        filename: String,
        size_bytes: u64,
        created_at: String,
        is_manual: bool,
        note: Option<String>,
        bytes: Option<Vec<u8>>,
    }

    // Pre-read files once so we can accurately flag legacy auto duplicates with the same rules as `prune_backups`.
    let mut loaded: Vec<LoadedBackup> = Vec::with_capacity(paths.len());
    let mut seen_hashes: HashSet<String> = HashSet::new();

    for path in paths {
        let Some(filename) = path.file_name().and_then(|n| n.to_str()).map(String::from) else {
            continue;
        };
        let size_bytes = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let created_at = format_backup_time(&filename, &path);
        let (is_manual, note) = meta_map
            .get(&filename)
            .map(|m| (m.manual, m.note.clone()))
            .unwrap_or((false, None));
        let bytes = fs::read(&path).ok();
        if is_manual {
            if let Some(ref b) = bytes {
                seen_hashes.insert(sha256_hex(b));
            }
        }
        loaded.push(LoadedBackup {
            filename,
            size_bytes,
            created_at,
            is_manual,
            note,
            bytes,
        });
    }

    let mut items = Vec::with_capacity(loaded.len());
    for entry in loaded {
        let LoadedBackup {
            filename,
            size_bytes,
            created_at,
            is_manual,
            note,
            bytes: bytes_opt,
        } = entry;
        match bytes_opt {
            Some(bytes) => {
                let is_duplicate = if is_manual {
                    false
                } else {
                    !seen_hashes.insert(sha256_hex(&bytes))
                };
                let is_current_same = current_bytes
                    .as_ref()
                    .map(|curr| curr == &bytes)
                    .unwrap_or(false);
                let parsed = parse_env(&bytes);
                if let Some(env) = parsed.env {
                    let eval = classify(&env, project, false);
                    items.push(BackupItem {
                        filename,
                        created_at,
                        size_bytes,
                        db_value: display_value(Some(&eval.value)),
                        level: eval.level,
                        badge: eval.badge,
                        is_current_same,
                        is_manual,
                        note,
                        is_duplicate,
                    });
                } else {
                    items.push(BackupItem {
                        filename,
                        created_at,
                        size_bytes,
                        db_value: "(解析失败)".to_string(),
                        level: EnvLevel::Error,
                        badge: "损坏/非UTF-8".to_string(),
                        is_current_same,
                        is_manual,
                        note,
                        is_duplicate,
                    });
                }
            }
            None => {
                items.push(BackupItem {
                    filename,
                    created_at,
                    size_bytes,
                    db_value: "(读取失败)".to_string(),
                    level: EnvLevel::Error,
                    badge: "不可读".to_string(),
                    is_current_same: false,
                    is_manual,
                    note,
                    is_duplicate: false,
                });
            }
        }
    }

    items
}

pub fn preview_backup_diff(
    config: &AppConfig,
    data_dir: &Path,
    filename: &str,
) -> Result<BackupDiffPreview, String> {
    let project = &config.project;
    let project_name = if project.name.trim().is_empty() {
        "MyApp"
    } else {
        project.name.as_str()
    };
    let backup_path = resolve_backup_path(data_dir, project_name, &project.path, filename)?;
    let backup_bytes = fs::read(&backup_path).map_err(|e| format!("读取备份失败：{}", e))?;

    let env_path = Path::new(&project.path).join(".env");
    let current_bytes = read_bytes(&env_path).data.unwrap_or_default();

    let is_identical = current_bytes == backup_bytes;
    let field = if project.env_field.trim().is_empty() {
        "DB_DATABASE"
    } else {
        project.env_field.trim()
    };

    let current_map = parse_env(&current_bytes).env.unwrap_or_default();
    let backup_parsed = parse_env(&backup_bytes);
    let backup_map = backup_parsed.env.unwrap_or_default();

    let current_db = display_value(Some(&normalize(
        current_map.get(field).map(String::as_str),
    )));
    let backup_eval = classify(&backup_map, project, false);
    let backup_db = display_value(Some(&backup_eval.value));

    let all_keys: BTreeSet<String> = current_map
        .keys()
        .chain(backup_map.keys())
        .cloned()
        .collect();

    let mut changed_keys = Vec::new();
    let mut added_keys = Vec::new();
    let mut removed_keys = Vec::new();

    for key in all_keys {
        match (current_map.get(&key), backup_map.get(&key)) {
            (Some(curr_v), Some(bak_v)) => {
                if curr_v != bak_v {
                    changed_keys.push(key);
                }
            }
            (None, Some(_)) => added_keys.push(key),
            (Some(_), None) => removed_keys.push(key),
            (None, None) => {}
        }
    }

    Ok(BackupDiffPreview {
        filename: filename.to_string(),
        current_db,
        backup_db,
        backup_level: backup_eval.level,
        backup_badge: backup_eval.badge,
        changed_keys,
        added_keys,
        removed_keys,
        is_identical,
    })
}

pub fn prepare_rollback(
    config: &AppConfig,
    data_dir: &Path,
    filename: &str,
) -> RollbackPreparation {
    let project = &config.project;
    let project_name = if project.name.trim().is_empty() {
        "MyApp"
    } else {
        project.name.as_str()
    };
    let backup_path = match resolve_backup_path(data_dir, project_name, &project.path, filename) {
        Ok(p) => p,
        Err(msg) => {
            return RollbackPreparation {
                ok: false,
                already_same: false,
                needs_password: false,
                missing_password_config: false,
                snapshot_hash: String::new(),
                message: msg,
                filename: filename.to_string(),
                current_db: String::new(),
                target_db: String::new(),
                target_level: EnvLevel::Error,
                target_badge: "错误".to_string(),
            };
        }
    };

    let backup_bytes = match fs::read(&backup_path) {
        Ok(b) => b,
        Err(e) => {
            return RollbackPreparation {
                ok: false,
                already_same: false,
                needs_password: false,
                missing_password_config: false,
                snapshot_hash: String::new(),
                message: format!("读取备份失败：{}", e),
                filename: filename.to_string(),
                current_db: String::new(),
                target_db: String::new(),
                target_level: EnvLevel::Error,
                target_badge: "错误".to_string(),
            };
        }
    };

    let env_path = Path::new(&project.path).join(".env");
    let current = read_bytes(&env_path);
    if current.error.is_some() && !current.missing {
        return RollbackPreparation {
            ok: false,
            already_same: false,
            needs_password: false,
            missing_password_config: false,
            snapshot_hash: String::new(),
            message: format!(
                "当前 .env 读取失败：{}",
                current.error.unwrap_or_default()
            ),
            filename: filename.to_string(),
            current_db: String::new(),
            target_db: String::new(),
            target_level: EnvLevel::Error,
            target_badge: "错误".to_string(),
        };
    }

    let current_bytes = current.data.unwrap_or_default();
    let snapshot_hash = sha256_hex(&current_bytes);
    let field = if project.env_field.trim().is_empty() {
        "DB_DATABASE"
    } else {
        project.env_field.trim()
    };

    let current_db = parse_env(&current_bytes)
        .env
        .map(|env| display_value(Some(&normalize(env.get(field).map(String::as_str)))))
        .unwrap_or_else(|| "(无法解析)".to_string());

    let backup_parsed = parse_env(&backup_bytes);
    let (target_level, target_db, target_badge) = match backup_parsed.env {
        Some(env) => {
            let eval = classify(&env, project, false);
            (eval.level, display_value(Some(&eval.value)), eval.badge)
        }
        None => (EnvLevel::Unknown, "(无法解析)".to_string(), "未识别环境".to_string()),
    };

    if !current.missing && current_bytes == backup_bytes {
        return RollbackPreparation {
            ok: true,
            already_same: true,
            needs_password: false,
            missing_password_config: false,
            snapshot_hash,
            message: "当前 .env 已与该备份完全一致".to_string(),
            filename: filename.to_string(),
            current_db,
            target_db,
            target_level,
            target_badge,
        };
    }

    let needs_password = target_level == EnvLevel::Prod;
    if needs_password && !config.has_password() {
        return RollbackPreparation {
            ok: false,
            already_same: false,
            needs_password: true,
            missing_password_config: true,
            snapshot_hash,
            message: "该备份为生产环境，请先在设置中配置生产切换密码。".to_string(),
            filename: filename.to_string(),
            current_db,
            target_db,
            target_level,
            target_badge,
        };
    }

    RollbackPreparation {
        ok: true,
        already_same: false,
        needs_password,
        missing_password_config: false,
        snapshot_hash,
        message: String::new(),
        filename: filename.to_string(),
        current_db,
        target_db,
        target_level,
        target_badge,
    }
}

pub fn execute_rollback(
    config: &AppConfig,
    data_dir: &Path,
    filename: &str,
    password: Option<&str>,
    expected_hash: &str,
) -> RollbackResult {
    let project = &config.project;
    let project_name = if project.name.trim().is_empty() {
        "MyApp"
    } else {
        project.name.as_str()
    };

    let backup_path = match resolve_backup_path(data_dir, project_name, &project.path, filename) {
        Ok(p) => p,
        Err(msg) => {
            return RollbackResult {
                ok: false,
                invalid_password: false,
                message: msg,
                pre_rollback_backup: None,
            };
        }
    };

    let backup_bytes = match fs::read(&backup_path) {
        Ok(b) => b,
        Err(e) => {
            return RollbackResult {
                ok: false,
                invalid_password: false,
                message: format!("读取备份失败：{}", e),
                pre_rollback_backup: None,
            };
        }
    };

    let backup_level = parse_env(&backup_bytes)
        .env
        .map(|env| classify(&env, project, false).level)
        .unwrap_or(EnvLevel::Unknown);

    // Security guard: rolling back to a production backup MUST verify switch password.
    if backup_level == EnvLevel::Prod {
        if !config.has_password() {
            return RollbackResult {
                ok: false,
                invalid_password: true,
                message: "该备份为生产环境，请先配置生产切换密码".to_string(),
                pre_rollback_backup: None,
            };
        }
        let pwd = password.unwrap_or("");
        if pwd.is_empty() || !verify_switch_password(config, pwd) {
            return RollbackResult {
                ok: false,
                invalid_password: true,
                message: "密码错误".to_string(),
                pre_rollback_backup: None,
            };
        }
    }

    let env_path = Path::new(&project.path).join(".env");
    let current = read_bytes(&env_path);
    if current.error.is_some() && !current.missing {
        return RollbackResult {
            ok: false,
            invalid_password: false,
            message: "当前 .env 读取失败，请重试".to_string(),
            pre_rollback_backup: None,
        };
    }

    let current_bytes = current.data.unwrap_or_default();
    if !expected_hash.is_empty() && sha256_hex(&current_bytes) != expected_hash {
        return RollbackResult {
            ok: false,
            invalid_password: false,
            message: ".env 在确认期间被修改，请重试".to_string(),
            pre_rollback_backup: None,
        };
    }

    // Safety net: back up current `.env` before overwriting so rollback itself is reversible.
    let pre_backup_path = if !current.missing {
        match backup_for_project(data_dir, project_name, &project.path, &current_bytes) {
            Ok(p) => Some(p),
            Err(e) => {
                return RollbackResult {
                    ok: false,
                    invalid_password: false,
                    message: format!("回滚前备份当前 .env 失败：{}", e),
                    pre_rollback_backup: None,
                };
            }
        }
    } else {
        None
    };

    let pre_backup_str = pre_backup_path.as_ref().map(|p| p.display().to_string());

    // Final pre-commit TOCTOU re-verification right before replacing `.env`.
    let pre_commit = read_bytes(&env_path);
    let unchanged = if current.missing {
        pre_commit.missing
    } else {
        !pre_commit.missing
            && pre_commit.error.is_none()
            && pre_commit.data.as_deref() == Some(current_bytes.as_slice())
    };
    if !unchanged {
        return RollbackResult {
            ok: false,
            invalid_password: false,
            message: ".env 在写入前被外部修改，已中止回滚以保留外部版本".to_string(),
            pre_rollback_backup: pre_backup_str,
        };
    }

    let expected_opt = if current.missing {
        Some(None)
    } else {
        Some(Some(current_bytes.as_slice()))
    };
    match atomic_write_checked(&env_path, &backup_bytes, expected_opt) {
        Ok(()) => RollbackResult {
            ok: true,
            invalid_password: false,
            message: format!("已回滚到备份 {}", filename),
            pre_rollback_backup: pre_backup_str,
        },
        Err(IoError::ExternalModified) => RollbackResult {
            ok: false,
            invalid_password: false,
            message: ".env 在写入前被外部修改，已中止回滚以保留外部版本".to_string(),
            pre_rollback_backup: pre_backup_str,
        },
        Err(IoError::ReadBackMismatch(_)) => RollbackResult {
            ok: false,
            invalid_password: false,
            message: "回滚后检测到 .env 被外部修改，已保留当前文件".to_string(),
            pre_rollback_backup: pre_backup_str,
        },
        Err(err) => RollbackResult {
            ok: false,
            invalid_password: false,
            message: format!("回滚写入失败：{}", err),
            pre_rollback_backup: pre_backup_str,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{default_config, set_switch_password};
    use tempfile::tempdir;

    #[test]
    fn test_backup_list_and_secure_rollback() {
        let dir = tempdir().unwrap();
        let proj_dir = dir.path().join("project");
        let data_dir = dir.path().join("data");
        fs::create_dir_all(&proj_dir).unwrap();
        fs::write(proj_dir.join(".env"), b"DB_DATABASE=app_dev\n").unwrap();

        let mut cfg = default_config(&proj_dir.display().to_string());
        cfg.project.name = "MyApp".into();
        set_switch_password(&mut cfg, "secret123");

        // Create a prod backup
        let prod_bak = backup_for_project(
            &data_dir,
            "MyApp",
            &cfg.project.path,
            b"DB_DATABASE=app_prod\nAPP_ENV=prod\n",
        )
        .unwrap();
        let prod_name = prod_bak.file_name().unwrap().to_string_lossy().to_string();

        let items = list_backups(&cfg, &data_dir);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].level, EnvLevel::Prod);
        assert_eq!(items[0].db_value, "app_prod");

        // Diff preview must detect changed/added keys
        let diff = preview_backup_diff(&cfg, &data_dir, &prod_name).unwrap();
        assert_eq!(diff.current_db, "app_dev");
        assert_eq!(diff.backup_db, "app_prod");
        assert!(diff.changed_keys.contains(&"DB_DATABASE".to_string()));
        assert!(diff.added_keys.contains(&"APP_ENV".to_string()));

        // Rolling back to a prod backup must require password
        let prep = prepare_rollback(&cfg, &data_dir, &prod_name);
        assert!(prep.ok);
        assert!(prep.needs_password);

        let wrong = execute_rollback(&cfg, &data_dir, &prod_name, Some("bad"), &prep.snapshot_hash);
        assert!(!wrong.ok);
        assert!(wrong.invalid_password);

        let ok = execute_rollback(
            &cfg,
            &data_dir,
            &prod_name,
            Some("secret123"),
            &prep.snapshot_hash,
        );
        assert!(ok.ok);
        assert!(ok.pre_rollback_backup.is_some());
        assert_eq!(
            fs::read(proj_dir.join(".env")).unwrap(),
            b"DB_DATABASE=app_prod\nAPP_ENV=prod\n"
        );
        // Pre-rollback backup should have saved the dev .env, so now there are 2 backups
        assert_eq!(list_backups(&cfg, &data_dir).len(), 2);
    }

    #[test]
    fn test_path_traversal_rejected() {
        let dir = tempdir().unwrap();
        let cfg = default_config(&dir.path().display().to_string());
        let res = preview_backup_diff(&cfg, dir.path(), "../config.json");
        assert!(res.is_err());
    }

    #[test]
    fn test_count_backups_matches_list_without_reading_contents() {
        let dir = tempdir().unwrap();
        let proj_dir = dir.path().join("project");
        let data_dir = dir.path().join("data");
        fs::create_dir_all(&proj_dir).unwrap();
        fs::write(proj_dir.join(".env"), b"DB_DATABASE=app_dev\n").unwrap();

        let mut cfg = default_config(&proj_dir.display().to_string());
        cfg.project.name = "MyApp".into();
        assert_eq!(count_backups(&cfg, &data_dir), 0);

        backup_for_project(&data_dir, "MyApp", &cfg.project.path, b"DB_DATABASE=app_dev\n").unwrap();
        backup_for_project(&data_dir, "MyApp", &cfg.project.path, b"DB_DATABASE=app_prod\n").unwrap();
        // Unrelated file in backup folder must not be counted
        fs::write(
            backup_folder_for_project(&data_dir, "MyApp", &cfg.project.path).join("notes.txt"),
            b"x",
        )
        .unwrap();

        assert_eq!(count_backups(&cfg, &data_dir), 2);
        assert_eq!(list_backups(&cfg, &data_dir).len(), 2);
    }

    #[test]
    fn test_unicode_backup_filename_does_not_panic() {
        let dir = tempdir().unwrap();
        let proj_dir = dir.path().join("project");
        let data_dir = dir.path().join("data");
        fs::create_dir_all(&proj_dir).unwrap();
        fs::write(proj_dir.join(".env"), b"DB_DATABASE=app_dev\n").unwrap();
        let mut cfg = default_config(&proj_dir.display().to_string());
        cfg.project.name = "MyApp".into();

        let folder = backup_folder_for_project(&data_dir, "MyApp", &cfg.project.path);
        fs::create_dir_all(&folder).unwrap();
        // Byte 15 falls inside a 3-byte Chinese character
        fs::write(folder.join(".env.手动归档测试备份文件"), b"DB_DATABASE=app_dev\n").unwrap();

        let items = list_backups(&cfg, &data_dir);
        assert_eq!(items.len(), 1);
    }

    #[test]
    fn test_manual_backup_promote_update_delete_and_legacy_dedup() {
        let dir = tempdir().unwrap();
        let proj_dir = dir.path().join("project");
        let data_dir = dir.path().join("data");
        fs::create_dir_all(&proj_dir).unwrap();
        fs::write(proj_dir.join(".env"), b"DB_DATABASE=app_dev\nAPP_ENV=local\n").unwrap();

        let mut cfg = default_config(&proj_dir.display().to_string());
        cfg.project.name = "MyApp".into();

        // Simulate legacy duplicate auto backup files on disk
        let folder = backup_folder_for_project(&data_dir, "MyApp", &cfg.project.path);
        fs::create_dir_all(&folder).unwrap();
        fs::write(
            folder.join(".env.20261215-100001-000001"),
            b"DB_DATABASE=app_dev\nAPP_ENV=local\n",
        )
        .unwrap();
        fs::write(
            folder.join(".env.20261215-100002-000001"),
            b"DB_DATABASE=app_dev\nAPP_ENV=local\n",
        )
        .unwrap();
        fs::write(
            folder.join(".env.20261215-100003-000001"),
            b"DB_DATABASE=app_prod\nAPP_ENV=production\n",
        )
        .unwrap();

        let before = list_backups(&cfg, &data_dir);
        assert_eq!(before.len(), 3);
        assert_eq!(before.iter().filter(|i| i.is_duplicate).count(), 1);

        let removed = deduplicate_backups(&cfg, &data_dir);
        assert_eq!(removed, 1);
        let after_dedup = list_backups(&cfg, &data_dir);
        assert_eq!(after_dedup.len(), 2);
        assert_eq!(after_dedup.iter().filter(|i| i.is_duplicate).count(), 0);

        // Creating manual snapshot when identical auto backup exists promotes it without duplicating
        let created = create_manual_backup(&cfg, &data_dir, Some("  联调\n支付前  ")).unwrap();
        assert!(created.promoted_existing);
        let list = list_backups(&cfg, &data_dir);
        assert_eq!(list.len(), 2);
        let pinned = list.iter().find(|i| i.filename == created.filename).unwrap();
        assert!(pinned.is_manual);
        assert_eq!(pinned.note.as_deref(), Some("联调 支付前"));

        // Creating again with empty note keeps existing note intact
        let same_empty = create_manual_backup(&cfg, &data_dir, Some("   ")).unwrap();
        assert!(!same_empty.updated_note);
        let list2 = list_backups(&cfg, &data_dir);
        assert_eq!(
            list2
                .iter()
                .find(|i| i.filename == created.filename)
                .unwrap()
                .note
                .as_deref(),
            Some("联调 支付前")
        );

        // Creating again with a new note updates the note in place
        let updated = create_manual_backup(&cfg, &data_dir, Some("支付回归基线")).unwrap();
        assert!(updated.updated_note);
        assert_eq!(updated.filename, created.filename);

        // Path traversal on delete must fail
        assert!(delete_backup(&cfg, &data_dir, "../config.json").is_err());

        // Delete manual snapshot and verify cleanup
        delete_backup(&cfg, &data_dir, &created.filename).unwrap();
        assert_eq!(list_backups(&cfg, &data_dir).len(), 1);
    }

    #[test]
    fn test_deduplicate_only_removes_duplicates_not_unique_over_retention() {
        let dir = tempdir().unwrap();
        let proj_dir = dir.path().join("project");
        let data_dir = dir.path().join("data");
        fs::create_dir_all(&proj_dir).unwrap();
        fs::write(proj_dir.join(".env"), b"DB_DATABASE=app_dev\n").unwrap();

        let mut cfg = default_config(&proj_dir.display().to_string());
        cfg.project.name = "MyApp".into();
        let folder = backup_folder_for_project(&data_dir, "MyApp", &cfg.project.path);
        fs::create_dir_all(&folder).unwrap();

        // Create 22 unique backups (above BACKUP_KEEP=20) plus 2 exact duplicates
        for idx in 0..22 {
            fs::write(
                folder.join(format!(".env.20261215-1100{:02}-000001", idx)),
                format!("DB_DATABASE=unique_{}\n", idx).as_bytes(),
            )
            .unwrap();
        }
        fs::write(
            folder.join(".env.20261215-100001-000001"),
            b"DB_DATABASE=unique_0\n",
        )
        .unwrap();
        fs::write(
            folder.join(".env.20261215-100002-000001"),
            b"DB_DATABASE=unique_1\n",
        )
        .unwrap();

        let before = list_backups(&cfg, &data_dir);
        assert_eq!(before.len(), 24);
        assert_eq!(before.iter().filter(|i| i.is_duplicate).count(), 2);

        // `deduplicate_backups` must remove ONLY the 2 duplicates, keeping all 22 unique files
        let removed = deduplicate_backups(&cfg, &data_dir);
        assert_eq!(removed, 2);
        let after = list_backups(&cfg, &data_dir);
        assert_eq!(after.len(), 22);
        assert_eq!(after.iter().filter(|i| i.is_duplicate).count(), 0);
    }
}
