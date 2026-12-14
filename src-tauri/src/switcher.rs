use crate::config::{verify_switch_password, AppConfig, ProjectConfig};
use crate::env_io::{atomic_write_checked, backup_for_project, read_bytes, sha256_hex, IoError};
use crate::evaluator::{display_value, normalize, parse_env, set_env_value};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SwitchPreview {
    pub project_name: String,
    pub from_label: String,
    pub to_label: String,
    pub current_value: String,
    pub target_value: String,
    pub target_level: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SwitchPreparation {
    pub ok: bool,
    pub already_current: bool,
    pub needs_password: bool,
    pub missing_password_config: bool,
    pub snapshot_hash: String,
    pub message: String,
    pub preview: Option<SwitchPreview>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SwitchResult {
    pub ok: bool,
    pub invalid_password: bool,
    pub message: String,
    pub backup_path: Option<String>,
    pub target_label: Option<String>,
    #[serde(skip)]
    pub target_bytes: Option<Vec<u8>>,
}

fn value_set(values: &[String]) -> HashSet<String> {
    values
        .iter()
        .map(|s| normalize(Some(s)))
        .filter(|s| !s.is_empty())
        .collect()
}

pub fn resolve_target(project: &ProjectConfig, target_kind: &str) -> Option<(String, String, String)> {
    match target_kind {
        "prod" => Some((project.primary_prod(), "生产".to_string(), "prod".to_string())),
        "dev" => Some((project.primary_dev(), "开发".to_string(), "dev".to_string())),
        _ => None,
    }
}

pub fn prepare_switch(config: &AppConfig, target_kind: &str) -> SwitchPreparation {
    let project = &config.project;
    let Some((raw_target, target_label, level)) = resolve_target(project, target_kind) else {
        return SwitchPreparation {
            ok: false,
            already_current: false,
            needs_password: false,
            missing_password_config: false,
            snapshot_hash: String::new(),
            message: format!("未知的目标环境：{}", target_kind),
            preview: None,
        };
    };

    let target_value = normalize(Some(&raw_target));
    let prod_values = value_set(&project.prod_values);
    let dev_values = value_set(&project.dev_values);
    if !prod_values.contains(&target_value) && !dev_values.contains(&target_value) {
        return SwitchPreparation {
            ok: false,
            already_current: false,
            needs_password: false,
            missing_password_config: false,
            snapshot_hash: String::new(),
            message: format!(
                "目标值不在开发/生产清单：{}",
                display_value(Some(&target_value))
            ),
            preview: None,
        };
    }

    let env_path = Path::new(&project.path).join(".env");
    let current = read_bytes(&env_path);
    if current.missing || current.data.is_none() {
        return SwitchPreparation {
            ok: false,
            already_current: false,
            needs_password: false,
            missing_password_config: false,
            snapshot_hash: String::new(),
            message: current.error.unwrap_or_else(|| "找不到 .env".to_string()),
            preview: None,
        };
    }
    if let Some(err) = current.error {
        return SwitchPreparation {
            ok: false,
            already_current: false,
            needs_password: false,
            missing_password_config: false,
            snapshot_hash: String::new(),
            message: format!("当前 .env 读取失败：{}", err),
            preview: None,
        };
    }

    let data = current.data.unwrap();
    let hash = sha256_hex(&data);
    let parsed = parse_env(&data);
    let field = if project.env_field.trim().is_empty() {
        "DB_DATABASE"
    } else {
        project.env_field.trim()
    };
    let current_value = parsed
        .env
        .as_ref()
        .map(|env| normalize(env.get(field).map(String::as_str)))
        .unwrap_or_default();

    if current_value == target_value {
        return SwitchPreparation {
            ok: true,
            already_current: true,
            needs_password: false,
            missing_password_config: false,
            snapshot_hash: hash,
            message: "已是该环境".to_string(),
            preview: None,
        };
    }

    let needs_password = level == "prod";
    if needs_password && !config.has_password() {
        return SwitchPreparation {
            ok: false,
            already_current: false,
            needs_password: true,
            missing_password_config: true,
            snapshot_hash: hash,
            message: "请先在设置中配置生产切换密码。".to_string(),
            preview: None,
        };
    }

    let preview = SwitchPreview {
        project_name: if project.name.trim().is_empty() {
            "MyApp".to_string()
        } else {
            project.name.clone()
        },
        from_label: "当前 .env".to_string(),
        to_label: target_label,
        current_value: if parsed.env.is_some() {
            display_value(Some(&current_value))
        } else {
            "(当前 .env 无法解析)".to_string()
        },
        target_value: display_value(Some(&target_value)),
        target_level: level,
    };

    SwitchPreparation {
        ok: true,
        already_current: false,
        needs_password,
        missing_password_config: false,
        snapshot_hash: hash,
        message: String::new(),
        preview: Some(preview),
    }
}

pub fn execute_switch(
    config: &AppConfig,
    target_kind: &str,
    password: Option<&str>,
    expected_hash: &str,
    data_dir: &Path,
) -> SwitchResult {
    let project = &config.project;
    let Some((raw_target, target_label, level)) = resolve_target(project, target_kind) else {
        return SwitchResult {
            ok: false,
            invalid_password: false,
            message: format!("未知的目标环境：{}", target_kind),
            backup_path: None,
            target_label: None,
            target_bytes: None,
        };
    };

    let target_value = normalize(Some(&raw_target));
    let prod_values = value_set(&project.prod_values);
    let dev_values = value_set(&project.dev_values);
    if !prod_values.contains(&target_value) && !dev_values.contains(&target_value) {
        return SwitchResult {
            ok: false,
            invalid_password: false,
            message: format!(
                "目标值不在开发/生产清单：{}",
                display_value(Some(&target_value))
            ),
            backup_path: None,
            target_label: None,
            target_bytes: None,
        };
    }

    if level == "prod" {
        if !config.has_password() {
            return SwitchResult {
                ok: false,
                invalid_password: true,
                message: "请先在设置中配置生产切换密码".to_string(),
                backup_path: None,
                target_label: None,
                target_bytes: None,
            };
        }
        let pwd = password.unwrap_or("");
        if pwd.is_empty() || !verify_switch_password(config, pwd) {
            return SwitchResult {
                ok: false,
                invalid_password: true,
                message: "密码错误".to_string(),
                backup_path: None,
                target_label: None,
                target_bytes: None,
            };
        }
    }

    let env_path = Path::new(&project.path).join(".env");
    let current_after = read_bytes(&env_path);
    if current_after.error.is_some() || current_after.missing || current_after.data.is_none() {
        return SwitchResult {
            ok: false,
            invalid_password: false,
            message: "当前 .env 读取失败或已消失，请重试".to_string(),
            backup_path: None,
            target_label: None,
            target_bytes: None,
        };
    }

    let current_bytes = current_after.data.unwrap();
    // TOCTOU protection: abort if `.env` changed while confirm dialog was open.
    if !expected_hash.is_empty() && sha256_hex(&current_bytes) != expected_hash {
        return SwitchResult {
            ok: false,
            invalid_password: false,
            message: ".env 在确认期间被修改，请重试".to_string(),
            backup_path: None,
            target_label: None,
            target_bytes: None,
        };
    }

    let field = if project.env_field.trim().is_empty() {
        "DB_DATABASE"
    } else {
        project.env_field.trim()
    };

    let new_data = match set_env_value(&current_bytes, field, &target_value) {
        Ok(bytes) => bytes,
        Err(err) => {
            return SwitchResult {
                ok: false,
                invalid_password: false,
                message: format!("构造新 .env 失败：{}", err),
                backup_path: None,
                target_label: None,
                target_bytes: None,
            };
        }
    };

    let project_name = if project.name.trim().is_empty() {
        "MyApp"
    } else {
        project.name.as_str()
    };

    // Backup MUST succeed before modifying `.env`.
    let backup_path: PathBuf =
        match backup_for_project(data_dir, project_name, &project.path, &current_bytes) {
            Ok(p) => p,
            Err(err) => {
                return SwitchResult {
                    ok: false,
                    invalid_password: false,
                    message: format!("备份失败：{}", err),
                    backup_path: None,
                    target_label: None,
                    target_bytes: None,
                };
            }
        };

    let backup_str = Some(backup_path.display().to_string());

    // Final pre-commit TOCTOU re-verification right after backup to minimize the overwrite window.
    let pre_commit = read_bytes(&env_path);
    if pre_commit.missing
        || pre_commit.error.is_some()
        || pre_commit.data.as_deref() != Some(current_bytes.as_slice())
    {
        return SwitchResult {
            ok: false,
            invalid_password: false,
            message: ".env 在写入前被外部修改，已中止切换以保留外部版本".to_string(),
            backup_path: backup_str,
            target_label: None,
            target_bytes: None,
        };
    }

    match atomic_write_checked(&env_path, &new_data, Some(Some(&current_bytes))) {
        Ok(()) => SwitchResult {
            ok: true,
            invalid_password: false,
            message: format!("已切换到 {}", target_label),
            backup_path: backup_str,
            target_label: Some(target_label),
            target_bytes: Some(new_data),
        },
        Err(IoError::ExternalModified) => SwitchResult {
            ok: false,
            invalid_password: false,
            message: ".env 在写入前被外部修改，已中止切换以保留外部版本".to_string(),
            backup_path: backup_str,
            target_label: None,
            target_bytes: None,
        },
        Err(IoError::AtomicReplace(_)) => SwitchResult {
            ok: false,
            invalid_password: false,
            message: "写入失败：无法替换 .env".to_string(),
            backup_path: backup_str,
            target_label: None,
            target_bytes: None,
        },
        Err(IoError::ReadBackMismatch(_)) => SwitchResult {
            // Do NOT blindly overwrite with old backup: mismatch after atomic replace usually
            // means an external editor saved newer changes concurrently.
            ok: false,
            invalid_password: false,
            message: format!(
                "写入后检测到 .env 被外部修改，已保留当前文件；原备份：{}",
                backup_path.display()
            ),
            backup_path: backup_str,
            target_label: None,
            target_bytes: None,
        },
        Err(err) => SwitchResult {
            ok: false,
            invalid_password: false,
            message: format!("写入失败：{}", err),
            backup_path: backup_str,
            target_label: None,
            target_bytes: None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{default_config, set_switch_password};
    use std::fs;
    use tempfile::tempdir;

    const DEV_ENV: &[u8] = b"APP_ENV=local\nDB_DATABASE=app_dev\n# keep me\n";
    const PROD_ENV: &[u8] = b"APP_ENV=local\nDB_DATABASE=app_prod\n# keep me\n";

    fn setup_config(dir: &Path, env_bytes: &[u8]) -> AppConfig {
        let proj_dir = dir.join("project");
        fs::create_dir_all(&proj_dir).unwrap();
        fs::write(proj_dir.join(".env"), env_bytes).unwrap();
        let mut cfg = default_config(&proj_dir.display().to_string());
        cfg.project.name = "MyApp".into();
        cfg.project.post_switch_commands = vec![];
        set_switch_password(&mut cfg, "prod1234");
        cfg
    }

    #[test]
    fn test_switch_to_prod_edits_only_db_line() {
        let dir = tempdir().unwrap();
        let cfg = setup_config(dir.path(), DEV_ENV);
        let data_dir = dir.path().join("data");

        let prep = prepare_switch(&cfg, "prod");
        assert!(prep.ok);
        assert!(prep.needs_password);
        assert_eq!(prep.preview.unwrap().target_value, "app_prod");

        // Wrong password must fail without modifying .env
        let wrong = execute_switch(&cfg, "prod", Some("wrong"), &prep.snapshot_hash, &data_dir);
        assert!(!wrong.ok);
        assert!(wrong.invalid_password);
        assert_eq!(fs::read(Path::new(&cfg.project.path).join(".env")).unwrap(), DEV_ENV);

        // Correct password succeeds
        let res = execute_switch(
            &cfg,
            "prod",
            Some("prod1234"),
            &prep.snapshot_hash,
            &data_dir,
        );
        assert!(res.ok);
        let written = fs::read(Path::new(&cfg.project.path).join(".env")).unwrap();
        assert_eq!(written, PROD_ENV);
        assert!(res.backup_path.is_some());
    }

    #[test]
    fn test_switch_to_dev_does_not_need_password() {
        let dir = tempdir().unwrap();
        let cfg = setup_config(dir.path(), PROD_ENV);
        let data_dir = dir.path().join("data");

        let prep = prepare_switch(&cfg, "dev");
        assert!(prep.ok);
        assert!(!prep.needs_password);

        let res = execute_switch(&cfg, "dev", None, &prep.snapshot_hash, &data_dir);
        assert!(res.ok);
        assert_eq!(fs::read(Path::new(&cfg.project.path).join(".env")).unwrap(), DEV_ENV);
    }

    #[test]
    fn test_already_current() {
        let dir = tempdir().unwrap();
        let cfg = setup_config(dir.path(), DEV_ENV);
        let prep = prepare_switch(&cfg, "dev");
        assert!(prep.ok);
        assert!(prep.already_current);
    }

    #[test]
    fn test_missing_env_fails() {
        let dir = tempdir().unwrap();
        let cfg = setup_config(dir.path(), DEV_ENV);
        fs::remove_file(Path::new(&cfg.project.path).join(".env")).unwrap();
        let prep = prepare_switch(&cfg, "prod");
        assert!(!prep.ok);
        assert!(prep.message.contains("找不到 .env"));
    }

    #[test]
    fn test_toctou_aborts_when_changed_during_confirmation() {
        let dir = tempdir().unwrap();
        let cfg = setup_config(dir.path(), DEV_ENV);
        let data_dir = dir.path().join("data");
        let prep = prepare_switch(&cfg, "prod");
        assert!(prep.ok);

        let changed = b"APP_ENV=local\nDB_DATABASE=someone_changed_it\n";
        fs::write(Path::new(&cfg.project.path).join(".env"), changed).unwrap();

        let res = execute_switch(
            &cfg,
            "prod",
            Some("prod1234"),
            &prep.snapshot_hash,
            &data_dir,
        );
        assert!(!res.ok);
        assert!(res.message.contains("确认期间被修改"));
        assert_eq!(fs::read(Path::new(&cfg.project.path).join(".env")).unwrap(), changed);
    }

    #[test]
    fn test_backup_failure_aborts_before_write() {
        let dir = tempdir().unwrap();
        let cfg = setup_config(dir.path(), DEV_ENV);
        let bad_data_dir = dir.path().join("data-file");
        fs::write(&bad_data_dir, "not a directory").unwrap();

        let prep = prepare_switch(&cfg, "prod");
        let res = execute_switch(
            &cfg,
            "prod",
            Some("prod1234"),
            &prep.snapshot_hash,
            &bad_data_dir,
        );
        assert!(!res.ok);
        assert!(res.message.contains("备份失败"));
        assert_eq!(fs::read(Path::new(&cfg.project.path).join(".env")).unwrap(), DEV_ENV);
    }
}
