use chrono::Local;
use rand::RngCore;
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, SystemTime};
use thiserror::Error;

pub const MAX_ENV_BYTES: u64 = 2 * 1024 * 1024;
pub const BACKUP_KEEP: usize = 20;

#[derive(Debug, Clone)]
pub struct ReadResult {
    pub data: Option<Vec<u8>>,
    pub error: Option<String>,
    pub missing: bool,
}

#[derive(Debug, Error)]
pub enum IoError {
    #[error("无法替换 .env：{0}")]
    AtomicReplace(String),
    #[error(".env 在写入前被外部修改")]
    ExternalModified,
    #[error("读回校验不一致：{0}")]
    ReadBackMismatch(String),
    #[error("文件读写失败：{0}")]
    Other(String),
}

/// Resolve symlink chain without forcing `\\?\` prefix on Windows UNC/WSL paths.
pub fn resolve_real_path(path: &Path) -> PathBuf {
    let mut current = path.to_path_buf();
    for _ in 0..16 {
        match fs::symlink_metadata(&current) {
            Ok(meta) if meta.file_type().is_symlink() => match fs::read_link(&current) {
                Ok(target) => {
                    current = if target.is_absolute() {
                        target
                    } else {
                        current
                            .parent()
                            .map(|p| p.join(&target))
                            .unwrap_or(target)
                    };
                }
                Err(_) => break,
            },
            _ => break,
        }
    }
    current
}

fn meta_signature(meta: &fs::Metadata) -> (u64, Option<SystemTime>) {
    (meta.len(), meta.modified().ok())
}

/// Read a stable snapshot; retries up to 3 times if the file changes mid-read.
pub fn read_bytes(path: &Path) -> ReadResult {
    let real = resolve_real_path(path);
    let mut last_err: Option<String> = None;

    for _attempt in 0..4 {
        match fs::metadata(&real) {
            Ok(before) => {
                if before.len() > MAX_ENV_BYTES {
                    return ReadResult {
                        data: None,
                        error: Some("文件过大（>2 MiB）".to_string()),
                        missing: false,
                    };
                }
                match fs::read(&real) {
                    Ok(data) => match fs::metadata(&real) {
                        Ok(after) => {
                            if meta_signature(&before) == meta_signature(&after) {
                                return ReadResult {
                                    data: Some(data),
                                    error: None,
                                    missing: false,
                                };
                            }
                        }
                        Err(e) if e.kind() == io::ErrorKind::NotFound => {
                            return ReadResult {
                                data: None,
                                error: Some("找不到 .env".to_string()),
                                missing: true,
                            };
                        }
                        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                            last_err = Some("权限不足或文件被占用".to_string());
                        }
                        Err(_) => {
                            last_err = Some("读取失败（系统错误）".to_string());
                        }
                    },
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {
                        return ReadResult {
                            data: None,
                            error: Some("找不到 .env".to_string()),
                            missing: true,
                        };
                    }
                    Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                        last_err = Some("权限不足或文件被占用".to_string());
                    }
                    Err(_) => {
                        last_err = Some("读取失败（系统错误）".to_string());
                    }
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return ReadResult {
                    data: None,
                    error: Some("找不到 .env".to_string()),
                    missing: true,
                };
            }
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                last_err = Some("权限不足或文件被占用".to_string());
            }
            Err(_) => {
                last_err = Some("读取失败（系统错误）".to_string());
            }
        }
        thread::sleep(Duration::from_millis(50));
    }

    ReadResult {
        data: None,
        error: Some(last_err.unwrap_or_else(|| "文件正在变化，请稍后".to_string())),
        missing: false,
    }
}

#[cfg(target_os = "windows")]
fn is_remote_windows_path(path: &Path) -> bool {
    let s = path.to_string_lossy();
    let lower = s.to_lowercase();
    if lower.starts_with("\\\\?\\unc\\") || lower.starts_with("//?/unc/") {
        return true;
    }
    // Extended local device paths (`\\?\C:\...` or `\\.\...`) are local, NOT remote
    if s.starts_with("\\\\?\\") || s.starts_with("\\\\.\\") {
        return false;
    }
    s.starts_with("\\\\") || s.starts_with("//")
}

#[cfg(target_os = "windows")]
fn replace_preserving_acl(tmp: &Path, target: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED};
    use windows::Win32::Storage::FileSystem::{ReplaceFileW, REPLACE_FILE_FLAGS};

    let is_remote = is_remote_windows_path(target);

    if !is_remote && target.exists() {
        let target_w: Vec<u16> = target
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let tmp_w: Vec<u16> = tmp
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        // Use REPLACE_FILE_FLAGS(0) so NTFS never silently drops the target's explicit DACL (R2-4).
        let res = unsafe {
            ReplaceFileW(
                PCWSTR(target_w.as_ptr()),
                PCWSTR(tmp_w.as_ptr()),
                PCWSTR::null(),
                REPLACE_FILE_FLAGS(0),
                None,
                None,
            )
        };
        match res {
            Ok(()) => return Ok(()),
            Err(err) => {
                let code = (err.code().0 as u32) & 0xFFFF;
                let unsupported =
                    code == ERROR_INVALID_FUNCTION.0 || code == ERROR_NOT_SUPPORTED.0;
                if !unsupported {
                    return Err(io::Error::from_raw_os_error(code as i32));
                }
            }
        }
    }
    // Fallback only for brand-new files or UNC/WSL 9P filesystems that don't support ReplaceFileW
    fs::rename(tmp, target)
}

#[cfg(not(target_os = "windows"))]
fn replace_preserving_acl(tmp: &Path, target: &Path) -> io::Result<()> {
    fs::rename(tmp, target)
}

/// Write atomically via same-directory temp file + fsync + ACL-preserving replace + read-back verification.
pub fn atomic_write(path: &Path, data: &[u8]) -> Result<(), IoError> {
    atomic_write_checked(path, data, None)
}

/// Same as `atomic_write`, plus re-verifying `expected_current` (Some(bytes) for existing file,
/// None to skip) immediately before EVERY replace attempt so retry loops never clobber concurrent
/// external edits made while the target handle was briefly locked (R2-3).
pub fn atomic_write_checked(
    path: &Path,
    data: &[u8],
    expected_current: Option<Option<&[u8]>>,
) -> Result<(), IoError> {
    let real = resolve_real_path(path);
    let parent = real
        .parent()
        .ok_or_else(|| IoError::Other("无效的目标路径".to_string()))?;
    let file_name = real
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(".env");

    let mut rand_bytes = [0u8; 4];
    rand::thread_rng().fill_bytes(&mut rand_bytes);
    let tmp = parent.join(format!(
        "{}.tmp-{}-{}",
        file_name,
        std::process::id(),
        hex::encode(rand_bytes)
    ));

    let write_res = (|| -> Result<(), IoError> {
        #[cfg(unix)]
        let existing_mode = fs::metadata(&real).ok().map(|m| {
            use std::os::unix::fs::PermissionsExt;
            m.permissions().mode()
        });

        {
            let mut file =
                File::create(&tmp).map_err(|e| IoError::Other(e.to_string()))?;
            file.write_all(data)
                .map_err(|e| IoError::Other(e.to_string()))?;
            file.flush()
                .map_err(|e| IoError::Other(e.to_string()))?;
            file.sync_all()
                .map_err(|e| IoError::Other(e.to_string()))?;
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = existing_mode.unwrap_or(0o600);
            let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(mode));
        }

        let mut last_replace_err = None;
        for attempt in 0..5 {
            if let Some(expected) = expected_current {
                // Ensure symlink target has not been retargeted since pre-write resolution (R3-3)
                if resolve_real_path(path) != real {
                    return Err(IoError::ExternalModified);
                }
                match expected {
                    Some(exp_bytes) => match fs::read(&real) {
                        Ok(cur) if cur.as_slice() == exp_bytes => {}
                        Ok(_) => return Err(IoError::ExternalModified),
                        Err(e) if e.kind() == io::ErrorKind::NotFound => {
                            return Err(IoError::ExternalModified);
                        }
                        Err(e) => {
                            // Never attempt replace without first verifying target bytes
                            last_replace_err = Some(e);
                            if attempt < 4 {
                                thread::sleep(Duration::from_millis(100));
                            }
                            continue;
                        }
                    },
                    None => {
                        if real.exists() {
                            return Err(IoError::ExternalModified);
                        }
                    }
                }
            }
            match replace_preserving_acl(&tmp, &real) {
                Ok(_) => {
                    last_replace_err = None;
                    break;
                }
                Err(e) => {
                    last_replace_err = Some(e);
                    if attempt < 4 {
                        thread::sleep(Duration::from_millis(100));
                    }
                }
            }
        }
        if let Some(err) = last_replace_err {
            return Err(IoError::AtomicReplace(err.to_string()));
        }

        let read_back = fs::read(&real).map_err(|e| IoError::Other(e.to_string()))?;
        if read_back != data {
            return Err(IoError::ReadBackMismatch(real.display().to_string()));
        }
        Ok(())
    })();

    if tmp.exists() {
        let _ = fs::remove_file(&tmp);
    }

    write_res
}

pub fn safe_name(name: &str) -> String {
    let invalid = ['<', '>', ':', '"', '/', '\\', '|', '?', '*'];
    let mut out = String::with_capacity(name.len());
    for ch in name.chars() {
        if invalid.contains(&ch) || (ch as u32) < 32 {
            out.push('_');
        } else {
            out.push(ch);
        }
    }
    let trimmed = out.trim_matches(|c| c == ' ' || c == '.').to_string();
    if trimmed.is_empty() {
        "project".to_string()
    } else {
        trimmed
    }
}

pub fn backup_folder(data_dir: &Path, project_name: &str) -> PathBuf {
    data_dir.join("backups").join(safe_name(project_name))
}

fn normalize_project_path_key(project_path: &str) -> String {
    let unified = project_path.trim().replace('/', "\\");
    let trimmed = unified.trim_end_matches('\\');
    let lower = trimmed.to_lowercase();
    // Preserve case for Linux path components inside WSL (`\\wsl.localhost\<distro>\<linux_path>`
    // or `\\wsl$\<distro>\<linux_path>`) because WSL filesystems are case-sensitive (R2-2).
    for prefix in ["\\\\wsl.localhost\\", "\\\\wsl$\\"] {
        if lower.starts_with(prefix) {
            let rest = &trimmed[prefix.len()..];
            let mut parts = rest.splitn(2, '\\');
            let distro = parts.next().unwrap_or("").to_lowercase();
            let tail = parts.next().unwrap_or("");
            return format!("{}{}\\{}", prefix, distro, tail);
        }
    }
    lower
}

/// Resolve an isolated backup folder scoped by canonical project path to prevent two projects
/// sharing the same leaf folder name (e.g. `work1/api` and `work2/api`) from sharing backups.
/// Preserves backward compatibility by safely claiming an existing legacy `backups/<name>/` folder
/// only when its `.origin` marker is absent (`NotFound`) and claim write succeeds, or matches this path.
pub fn backup_folder_for_project(data_dir: &Path, project_name: &str, project_path: &str) -> PathBuf {
    let norm = normalize_project_path_key(project_path);
    if norm.is_empty() {
        return backup_folder(data_dir, project_name);
    }

    let legacy = backup_folder(data_dir, project_name);
    if legacy.is_dir() {
        let origin_file = legacy.join(".origin");
        match fs::read_to_string(&origin_file) {
            Ok(stored) => {
                if stored.trim() == norm {
                    return legacy;
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let has_legacy_snapshots = fs::read_dir(&legacy)
                    .ok()
                    .map(|entries| {
                        entries.filter_map(|e| e.ok()).any(|e| {
                            e.file_name()
                                .to_str()
                                .map(|n| n.starts_with(".env."))
                                .unwrap_or(false)
                        })
                    })
                    .unwrap_or(false);
                if has_legacy_snapshots {
                    // Atomically claim legacy folder via create_new; if locked/raced/failed, do NOT reuse legacy.
                    if let Ok(mut f) = OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(&origin_file)
                    {
                        if f.write_all(format!("{}\n", norm).as_bytes()).is_ok() {
                            return legacy;
                        }
                    }
                }
            }
            // Any read error (e.g. exclusive lock by another process) must NOT be treated as unclaimed!
            Err(_) => {}
        }
    }

    let path_hash = &sha256_hex(norm.as_bytes())[..8];
    data_dir
        .join("backups")
        .join(format!("{}-{}", safe_name(project_name), path_hash))
}

fn prune_backups(folder: &Path) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|entry| entry.path()))
        .filter(|p| {
            p.is_file()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| n.starts_with(".env."))
                    .unwrap_or(false)
        })
        .collect();
    files.sort_by(|a, b| {
        let na = a.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let nb = b.file_name().and_then(|n| n.to_str()).unwrap_or("");
        nb.cmp(na)
    });
    for old in files.into_iter().skip(BACKUP_KEEP) {
        let _ = fs::remove_file(old);
    }
}

pub fn backup(data_dir: &Path, project_name: &str, data: &[u8]) -> Result<PathBuf, String> {
    let folder = backup_folder(data_dir, project_name);
    backup_to_folder(&folder, None, data)
}

pub fn backup_for_project(
    data_dir: &Path,
    project_name: &str,
    project_path: &str,
    data: &[u8],
) -> Result<PathBuf, String> {
    let folder = backup_folder_for_project(data_dir, project_name, project_path);
    let norm = normalize_project_path_key(project_path);
    let origin = if norm.is_empty() { None } else { Some(norm.as_str()) };
    backup_to_folder(&folder, origin, data)
}

/// Write backup via a hidden temp file + fsync + read-back verification before publishing
/// as `.env.*`, guaranteeing failed/partial writes never appear as valid rollback snapshots.
fn backup_to_folder(folder: &Path, origin_key: Option<&str>, data: &[u8]) -> Result<PathBuf, String> {
    fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    if let Some(origin) = origin_key {
        let origin_file = folder.join(".origin");
        if !origin_file.exists() {
            let _ = fs::write(&origin_file, format!("{}\n", origin));
        }
    }

    let mut rand_bytes = [0u8; 4];
    rand::thread_rng().fill_bytes(&mut rand_bytes);
    let tmp = folder.join(format!(
        ".tmp-backup-{}-{}",
        std::process::id(),
        hex::encode(rand_bytes)
    ));

    let write_tmp = (|| -> Result<(), String> {
        let mut handle = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(|e| e.to_string())?;
        handle.write_all(data).map_err(|e| e.to_string())?;
        handle.flush().map_err(|e| e.to_string())?;
        handle.sync_all().map_err(|e| e.to_string())?;
        drop(handle);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
        }

        let verified = fs::read(&tmp).map_err(|e| e.to_string())?;
        if verified != data {
            return Err("备份读回校验失败".to_string());
        }
        Ok(())
    })();

    if let Err(err) = write_tmp {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }

    let base = Local::now().format(".env.%Y%m%d-%H%M%S-%6f").to_string();
    for index in 0..1000 {
        let name = if index == 0 {
            base.clone()
        } else {
            format!("{}-{}", base, index)
        };
        let path = folder.join(name);
        if path.exists() {
            continue;
        }
        match fs::rename(&tmp, &path) {
            Ok(()) => {
                prune_backups(folder);
                return Ok(path);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                let _ = fs::remove_file(&tmp);
                return Err(e.to_string());
            }
        }
    }
    let _ = fs::remove_file(&tmp);
    Err("无法生成备份文件名".to_string())
}

pub fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hex::encode(hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_read_bytes_missing() {
        let dir = tempdir().unwrap();
        let res = read_bytes(&dir.path().join(".env"));
        assert!(res.missing);
        assert!(res.data.is_none());
    }

    #[test]
    fn test_atomic_write_round_trip() {
        let dir = tempdir().unwrap();
        let path = dir.path().join(".env");
        let data = b"DB_DATABASE=app_dev\n";
        atomic_write(&path, data).unwrap();
        assert_eq!(fs::read(&path).unwrap(), data);
    }

    #[test]
    fn test_backup_retention() {
        let dir = tempdir().unwrap();
        for index in 0..25 {
            backup(dir.path(), "MyApp", format!("value-{}", index).as_bytes()).unwrap();
        }
        let count = fs::read_dir(dir.path().join("backups").join("MyApp"))
            .unwrap()
            .count();
        assert_eq!(count, BACKUP_KEEP);
    }

    #[test]
    fn test_same_leaf_name_projects_have_isolated_backup_folders() {
        let dir = tempdir().unwrap();
        let f1 = backup_folder_for_project(dir.path(), "api", r"D:\work1\api");
        let f2 = backup_folder_for_project(dir.path(), "api", r"D:\work2\api");
        assert_ne!(f1, f2);
        backup_for_project(dir.path(), "api", r"D:\work1\api", b"DB_DATABASE=one\n").unwrap();
        backup_for_project(dir.path(), "api", r"D:\work2\api", b"DB_DATABASE=two\n").unwrap();
        assert_eq!(fs::read_dir(&f1).unwrap().filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().starts_with(".env.")).count(), 1);
        assert_eq!(fs::read_dir(&f2).unwrap().filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().starts_with(".env.")).count(), 1);

        // R2-2: WSL paths differing only in Linux path case must remain isolated
        let wsl1 = backup_folder_for_project(dir.path(), "api", r"\\wsl.localhost\Ubuntu-22.04\home\u\Work\api");
        let wsl2 = backup_folder_for_project(dir.path(), "api", r"\\wsl.localhost\Ubuntu-22.04\home\u\work\api");
        assert_ne!(wsl1, wsl2);
    }
}
