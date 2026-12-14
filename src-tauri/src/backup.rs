use crate::config::{verify_switch_password, AppConfig};
use crate::env_io::{
    atomic_write_checked, backup_folder_for_project, backup_for_project, read_bytes, sha256_hex,
    IoError,
};
use crate::evaluator::{classify, display_value, normalize, parse_env, EnvLevel};
use chrono::{DateTime, Local, NaiveDateTime};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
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

fn validate_backup_filename(filename: &str) -> Result<(), String> {
    if filename.is_empty()
        || !filename.starts_with(".env.")
        || filename.contains('/')
        || filename.contains('\\')
        || filename.contains("..")
    {
        return Err("无效的备份文件名".to_string());
    }
    Ok(())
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

pub fn list_backups(config: &AppConfig, data_dir: &Path) -> Vec<BackupItem> {
    let project = &config.project;
    let project_name = if project.name.trim().is_empty() {
        "MyApp"
    } else {
        project.name.as_str()
    };
    let folder = backup_folder_for_project(data_dir, project_name, &project.path);
    let Ok(entries) = fs::read_dir(&folder) else {
        return Vec::new();
    };

    let env_path = Path::new(&project.path).join(".env");
    let current_bytes = read_bytes(&env_path).data;

    let mut paths: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|entry| entry.path()))
        .filter(|p| {
            p.is_file()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| n.starts_with(".env."))
                    .unwrap_or(false)
        })
        .collect();

    paths.sort_by(|a, b| {
        let na = a.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let nb = b.file_name().and_then(|n| n.to_str()).unwrap_or("");
        nb.cmp(na)
    });

    let mut items = Vec::with_capacity(paths.len());
    for path in paths {
        let Some(filename) = path.file_name().and_then(|n| n.to_str()).map(String::from) else {
            continue;
        };
        let size_bytes = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let created_at = format_backup_time(&filename, &path);

        match fs::read(&path) {
            Ok(bytes) => {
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
                    });
                }
            }
            Err(_) => {
                items.push(BackupItem {
                    filename,
                    created_at,
                    size_bytes,
                    db_value: "(读取失败)".to_string(),
                    level: EnvLevel::Error,
                    badge: "不可读".to_string(),
                    is_current_same: false,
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
}
