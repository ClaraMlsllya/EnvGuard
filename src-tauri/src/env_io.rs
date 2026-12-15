use chrono::Local;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::thread;
use std::time::{Duration, SystemTime};
use thiserror::Error;

pub const MAX_ENV_BYTES: u64 = 2 * 1024 * 1024;
pub const BACKUP_KEEP: usize = 20;
pub const MANUAL_BACKUP_KEEP: usize = 50;
pub const BACKUP_META_FILE: &str = ".meta.json";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupMetaEntry {
    #[serde(default)]
    pub manual: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

pub type BackupMetaMap = BTreeMap<String, BackupMetaEntry>;

#[derive(Debug, Clone)]
pub struct ManualBackupOutcome {
    pub path: PathBuf,
    pub promoted_existing: bool,
    pub updated_note: bool,
    pub already_manual: bool,
}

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

/// Validate a single-segment `.env.*` backup filename, rejecting traversal, path separators,
/// Windows ADS (`:`), and NUL bytes.
pub fn validate_backup_filename(filename: &str) -> Result<(), String> {
    if filename.is_empty()
        || !filename.starts_with(".env.")
        || filename.contains('/')
        || filename.contains('\\')
        || filename.contains("..")
        || filename.contains(':')
        || filename.contains('\0')
    {
        return Err("无效的备份文件名".to_string());
    }
    let mut comps = Path::new(filename).components();
    match (comps.next(), comps.next()) {
        (Some(Component::Normal(_)), None) => Ok(()),
        _ => Err("无效的备份文件名".to_string()),
    }
}

/// Fail-closed metadata loader: returns empty map ONLY when `.meta.json` does not exist;
/// retries briefly on transient Windows `PermissionDenied` locks; returns `Err` on any other
/// I/O or JSON parse error so callers never wipe manual notes or misclassify manual snapshots.
pub fn try_load_backup_meta(folder: &Path) -> Result<BackupMetaMap, String> {
    let meta_path = folder.join(BACKUP_META_FILE);
    let mut last_err: Option<io::Error> = None;

    for attempt in 0..4 {
        match fs::read_to_string(&meta_path) {
            Ok(text) => {
                return serde_json::from_str::<BackupMetaMap>(&text)
                    .map_err(|e| format!("备份元数据损坏（.meta.json）：{}", e));
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Ok(BackupMetaMap::new());
            }
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                last_err = Some(e);
                if attempt < 3 {
                    thread::sleep(Duration::from_millis(50));
                }
            }
            Err(e) => {
                return Err(format!("读取备份元数据失败：{}", e));
            }
        }
    }

    Err(format!(
        "备份元数据被占用，请稍后重试：{}",
        last_err.map(|e| e.to_string()).unwrap_or_default()
    ))
}

/// Read-only best-effort metadata loader for UI listing. Mutating paths MUST use `try_load_backup_meta`.
pub fn load_backup_meta(folder: &Path) -> BackupMetaMap {
    try_load_backup_meta(folder).unwrap_or_default()
}

pub fn save_backup_meta(folder: &Path, meta: &BackupMetaMap) -> Result<(), String> {
    let meta_path = folder.join(BACKUP_META_FILE);
    if meta.is_empty() {
        if meta_path.exists() {
            fs::remove_file(&meta_path).map_err(|e| format!("清理备份元数据失败：{}", e))?;
        }
        return Ok(());
    }
    let json = serde_json::to_string_pretty(meta).map_err(|e| e.to_string())?;
    atomic_write(&meta_path, json.as_bytes()).map_err(|e| format!("保存备份元数据失败：{}", e))
}

pub fn list_backup_files_sorted(folder: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(folder) else {
        return Vec::new();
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
    files
}

fn ensure_backup_folder(folder: &Path, origin_key: Option<&str>) -> Result<(), String> {
    fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    if let Some(origin) = origin_key {
        let origin_file = folder.join(".origin");
        if !origin_file.exists() {
            let _ = fs::write(&origin_file, format!("{}\n", origin));
        }
    }
    Ok(())
}

fn generate_unique_backup_path(folder: &Path) -> Result<PathBuf, String> {
    let base = Local::now().format(".env.%Y%m%d-%H%M%S-%6f").to_string();
    for index in 0..1000 {
        let name = if index == 0 {
            base.clone()
        } else {
            format!("{}-{}", base, index)
        };
        let path = folder.join(name);
        if !path.exists() {
            return Ok(path);
        }
    }
    Err("无法生成备份文件名".to_string())
}

fn find_matching_backups(
    folder: &Path,
    meta: &BackupMetaMap,
    data: &[u8],
) -> (Option<PathBuf>, Option<PathBuf>) {
    let target_len = data.len() as u64;
    let mut matched_manual: Option<PathBuf> = None;
    let mut matched_auto: Option<PathBuf> = None;

    for path in list_backup_files_sorted(folder) {
        let Ok(file_meta) = fs::metadata(&path) else {
            continue;
        };
        if file_meta.len() != target_len {
            continue;
        }
        let Ok(existing_bytes) = fs::read(&path) else {
            continue;
        };
        if existing_bytes.as_slice() != data {
            continue;
        }
        let is_manual = path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| meta.get(n))
            .map(|m| m.manual)
            .unwrap_or(false);
        if is_manual {
            if matched_manual.is_none() {
                matched_manual = Some(path);
                break;
            }
        } else if matched_auto.is_none() {
            matched_auto = Some(path);
        }
    }

    (matched_manual, matched_auto)
}

/// Remove only duplicate auto backups (matching a manual snapshot or a newer auto snapshot)
/// without enforcing retention caps, matching `list_backups`'s `is_duplicate` semantics 1:1.
pub fn deduplicate_auto_backups(folder: &Path) -> usize {
    prune_backups_with_options(folder, false, None)
}

/// Deduplicate identical auto backups (keeping the newest unique copy and protecting manual
/// snapshots) and enforce retention caps (`BACKUP_KEEP` for auto, `MANUAL_BACKUP_KEEP` for manual).
/// Returns the number of removed backup files.
pub fn prune_backups(folder: &Path) -> usize {
    prune_backups_with_options(folder, true, None)
}

fn prune_backups_with_options(
    folder: &Path,
    enforce_retention: bool,
    protected: Option<&str>,
) -> usize {
    // Fail-closed: if `.meta.json` cannot be read/parsed (locked or corrupted), skip pruning
    // completely so manual snapshots are never misclassified or wiped.
    let Ok(original_meta) = try_load_backup_meta(folder) else {
        return 0;
    };

    let files = list_backup_files_sorted(folder);
    if files.is_empty() {
        let meta_path = folder.join(BACKUP_META_FILE);
        if meta_path.exists() {
            let _ = fs::remove_file(meta_path);
        }
        return 0;
    }

    let mut meta = original_meta.clone();

    let mut manual_files = Vec::new();
    let mut auto_files = Vec::new();
    for path in files {
        let is_manual = path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| meta.get(n))
            .map(|m| m.manual)
            .unwrap_or(false);
        if is_manual {
            manual_files.push(path);
        } else {
            auto_files.push(path);
        }
    }

    let mut removed = 0usize;
    let mut seen_hashes: HashSet<String> = HashSet::new();
    let mut kept_filenames: HashSet<String> = HashSet::new();

    for (idx, path) in manual_files.into_iter().enumerate() {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        let is_protected = protected == Some(name.as_str());
        if enforce_retention
            && !is_protected
            && idx >= MANUAL_BACKUP_KEEP
            && fs::remove_file(&path).is_ok()
        {
            removed += 1;
            meta.remove(&name);
            continue;
        }
        if let Ok(bytes) = fs::read(&path) {
            seen_hashes.insert(sha256_hex(&bytes));
        }
        kept_filenames.insert(name);
    }

    let mut kept_auto = 0usize;
    for path in auto_files {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        let is_protected = protected == Some(name.as_str());
        if let Ok(bytes) = fs::read(&path) {
            let hash = sha256_hex(&bytes);
            if !seen_hashes.insert(hash) && !is_protected && fs::remove_file(&path).is_ok() {
                removed += 1;
                meta.remove(&name);
                continue;
            }
        }
        if enforce_retention
            && !is_protected
            && kept_auto >= BACKUP_KEEP
            && fs::remove_file(&path).is_ok()
        {
            removed += 1;
            meta.remove(&name);
            continue;
        }
        kept_auto += 1;
        kept_filenames.insert(name);
    }

    meta.retain(|k, v| v.manual && kept_filenames.contains(k));
    let meta_path = folder.join(BACKUP_META_FILE);
    if meta != original_meta || (meta.is_empty() && meta_path.exists()) {
        let _ = save_backup_meta(folder, &meta);
    }

    removed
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

pub fn backup_manual_for_project(
    data_dir: &Path,
    project_name: &str,
    project_path: &str,
    data: &[u8],
    note: Option<String>,
) -> Result<ManualBackupOutcome, String> {
    let folder = backup_folder_for_project(data_dir, project_name, project_path);
    let norm = normalize_project_path_key(project_path);
    let origin = if norm.is_empty() { None } else { Some(norm.as_str()) };
    ensure_backup_folder(&folder, origin)?;

    let mut meta = try_load_backup_meta(&folder)?;
    let (matched_manual, matched_auto) = find_matching_backups(&folder, &meta, data);

    if let Some(manual_path) = matched_manual {
        let fname = manual_path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| "无效的快照文件名".to_string())?
            .to_string();
        let mut updated_note = false;
        if note.is_some() {
            let entry = meta
                .entry(fname.clone())
                .or_insert_with(|| BackupMetaEntry {
                    manual: true,
                    note: None,
                });
            entry.manual = true;
            if entry.note != note {
                entry.note = note;
                save_backup_meta(&folder, &meta)?;
                updated_note = true;
            }
        }
        prune_backups_with_options(&folder, true, Some(&fname));
        return Ok(ManualBackupOutcome {
            path: manual_path,
            promoted_existing: false,
            updated_note,
            already_manual: true,
        });
    }

    if let Some(auto_path) = matched_auto {
        let old_name = auto_path
            .file_name()
            .and_then(|n| n.to_str())
            .map(String::from);
        let final_path = match generate_unique_backup_path(&folder) {
            Ok(new_path) if fs::rename(&auto_path, &new_path).is_ok() => new_path,
            _ => auto_path,
        };
        if let Some(old) = old_name {
            meta.remove(&old);
        }
        let fname = final_path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| "无效的快照文件名".to_string())?
            .to_string();
        meta.insert(
            fname.clone(),
            BackupMetaEntry {
                manual: true,
                note,
            },
        );
        save_backup_meta(&folder, &meta)?;
        prune_backups_with_options(&folder, true, Some(&fname));
        return Ok(ManualBackupOutcome {
            path: final_path,
            promoted_existing: true,
            updated_note: false,
            already_manual: false,
        });
    }

    let path = write_new_backup_file(&folder, data)?;
    let fname = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "无效的快照文件名".to_string())?
        .to_string();
    meta.insert(
        fname.clone(),
        BackupMetaEntry {
            manual: true,
            note,
        },
    );
    save_backup_meta(&folder, &meta)?;
    prune_backups_with_options(&folder, true, Some(&fname));
    Ok(ManualBackupOutcome {
        path,
        promoted_existing: false,
        updated_note: false,
        already_manual: false,
    })
}

pub fn delete_backup_file(folder: &Path, filename: &str) -> Result<(), String> {
    validate_backup_filename(filename)?;
    let target = folder.join(filename);
    if !target.is_file() {
        return Err("找不到指定的备份文件".to_string());
    }
    fs::remove_file(&target).map_err(|e| format!("删除备份失败：{}", e))?;
    if let Ok(mut meta) = try_load_backup_meta(folder) {
        if meta.remove(filename).is_some() {
            let _ = save_backup_meta(folder, &meta);
        }
    }
    Ok(())
}

/// Write backup via a hidden temp file + fsync + read-back verification before publishing
/// as `.env.*`, guaranteeing failed/partial writes never appear as valid rollback snapshots.
fn write_new_backup_file(folder: &Path, data: &[u8]) -> Result<PathBuf, String> {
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
            Ok(()) => return Ok(path),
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

/// Auto-backup with exact-content deduplication:
/// - If `.meta.json` cannot be read/parsed, fail-closed: write a new snapshot without renaming
///   or pruning any existing files so manual snapshots & notes are never risked.
/// - If an identical manual snapshot exists, preserve it untouched without duplicating.
/// - If an identical auto snapshot exists, bump its timestamp in place via rename.
/// - Otherwise atomically write a new snapshot and prune duplicates/oldest entries.
fn backup_to_folder(folder: &Path, origin_key: Option<&str>, data: &[u8]) -> Result<PathBuf, String> {
    ensure_backup_folder(folder, origin_key)?;

    let Ok(meta) = try_load_backup_meta(folder) else {
        // Metadata temporarily locked or corrupted: safely save new snapshot without pruning.
        return write_new_backup_file(folder, data);
    };
    let (matched_manual, matched_auto) = find_matching_backups(folder, &meta, data);

    if let Some(manual_path) = matched_manual {
        let protected = manual_path
            .file_name()
            .and_then(|n| n.to_str())
            .map(String::from);
        prune_backups_with_options(folder, true, protected.as_deref());
        return Ok(manual_path);
    }

    if let Some(auto_path) = matched_auto {
        let final_path = match generate_unique_backup_path(folder) {
            Ok(new_path) if fs::rename(&auto_path, &new_path).is_ok() => new_path,
            _ => auto_path,
        };
        let protected = final_path
            .file_name()
            .and_then(|n| n.to_str())
            .map(String::from);
        prune_backups_with_options(folder, true, protected.as_deref());
        return Ok(final_path);
    }

    let path = write_new_backup_file(folder, data)?;
    let protected = path
        .file_name()
        .and_then(|n| n.to_str())
        .map(String::from);
    prune_backups_with_options(folder, true, protected.as_deref());
    Ok(path)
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

    #[test]
    fn test_auto_backup_deduplicates_identical_contents() {
        let dir = tempdir().unwrap();
        for _ in 0..10 {
            backup(dir.path(), "MyApp", b"DB_DATABASE=app_dev\n").unwrap();
            backup(dir.path(), "MyApp", b"DB_DATABASE=app_prod\n").unwrap();
        }
        let folder = dir.path().join("backups").join("MyApp");
        let files = list_backup_files_sorted(&folder);
        assert_eq!(files.len(), 2);
        // No `.meta.json` created when there are only auto backups
        assert!(!folder.join(BACKUP_META_FILE).exists());
    }

    #[test]
    fn test_manual_backup_protected_from_auto_prune_and_preserves_note() {
        let dir = tempdir().unwrap();
        let proj = r"D:\work\myapp";
        let manual = backup_manual_for_project(
            dir.path(),
            "MyApp",
            proj,
            b"DB_DATABASE=pinned_baseline\n",
            Some("支付联调前基线".to_string()),
        )
        .unwrap();
        assert!(!manual.promoted_existing);
        assert!(!manual.already_manual);
        let manual_name = manual.path.file_name().unwrap().to_string_lossy().to_string();

        // Repeated auto backup with the exact same bytes as the manual snapshot must keep manual intact
        let auto_same = backup_for_project(
            dir.path(),
            "MyApp",
            proj,
            b"DB_DATABASE=pinned_baseline\n",
        )
        .unwrap();
        assert_eq!(auto_same, manual.path);

        // Fill more than BACKUP_KEEP distinct auto backups; manual snapshot must survive eviction
        for idx in 0..(BACKUP_KEEP + 5) {
            backup_for_project(
                dir.path(),
                "MyApp",
                proj,
                format!("DB_DATABASE=auto_{}\n", idx).as_bytes(),
            )
            .unwrap();
        }

        let folder = backup_folder_for_project(dir.path(), "MyApp", proj);
        let files = list_backup_files_sorted(&folder);
        assert_eq!(files.len(), BACKUP_KEEP + 1);
        assert!(folder.join(&manual_name).is_file());
        let meta = load_backup_meta(&folder);
        assert_eq!(
            meta.get(&manual_name).and_then(|m| m.note.as_deref()),
            Some("支付联调前基线")
        );
    }

    #[test]
    fn test_corrupted_meta_is_fail_closed_and_filename_validation_blocks_ads() {
        let dir = tempdir().unwrap();
        let proj = r"D:\work\failclosed";
        let folder = backup_folder_for_project(dir.path(), "MyApp", proj);
        fs::create_dir_all(&folder).unwrap();

        // Write 22 snapshots + a corrupted `.meta.json`
        for idx in 0..22 {
            fs::write(
                folder.join(format!(".env.20261215-1000{:02}-000001", idx)),
                format!("DB_DATABASE=v{}\n", idx).as_bytes(),
            )
            .unwrap();
        }
        let corrupt_payload = b"{not valid json";
        fs::write(folder.join(BACKUP_META_FILE), corrupt_payload).unwrap();

        // Prune & deduplicate must fail-closed (remove 0 files, never delete `.meta.json`)
        assert_eq!(prune_backups(&folder), 0);
        assert_eq!(deduplicate_auto_backups(&folder), 0);
        assert_eq!(list_backup_files_sorted(&folder).len(), 22);
        assert_eq!(fs::read(folder.join(BACKUP_META_FILE)).unwrap(), corrupt_payload);

        // Manual backup must return Err rather than overwriting `.meta.json`
        assert!(backup_manual_for_project(
            dir.path(),
            "MyApp",
            proj,
            b"DB_DATABASE=new\n",
            Some("note".to_string()),
        )
        .is_err());
        assert_eq!(fs::read(folder.join(BACKUP_META_FILE)).unwrap(), corrupt_payload);

        // Auto backup still saves the new snapshot without pruning or wiping `.meta.json`
        backup_for_project(dir.path(), "MyApp", proj, b"DB_DATABASE=auto_safe\n").unwrap();
        assert_eq!(list_backup_files_sorted(&folder).len(), 23);
        assert_eq!(fs::read(folder.join(BACKUP_META_FILE)).unwrap(), corrupt_payload);

        // Filename validation blocks Windows ADS (`:`), NUL bytes, and traversal even via `delete_backup_file`
        assert!(validate_backup_filename(".env.2026:stream").is_err());
        assert!(validate_backup_filename(".env.bad\0name").is_err());
        assert!(delete_backup_file(&folder, "../escape").is_err());
    }
}
