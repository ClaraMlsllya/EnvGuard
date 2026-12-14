use chrono::Local;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

pub const LOG_ROTATE_BYTES: u64 = 1024 * 1024;

fn clean(value: &str, limit: usize) -> String {
    let collapsed = value
        .replace(['\r', '\n'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let count = collapsed.chars().count();
    if count > limit {
        let cut: String = collapsed.chars().take(limit - 1).collect();
        format!("{}…", cut)
    } else {
        collapsed
    }
}

pub fn write_line(
    log_path: &Path,
    project: &str,
    source: &str,
    target: &str,
    result: &str,
    note: &str,
) {
    if let Some(parent) = log_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(meta) = fs::metadata(log_path) {
        if meta.len() > LOG_ROTATE_BYTES {
            let rotated = log_path.with_file_name(format!(
                "{}.1",
                log_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("switch.log")
            ));
            let _ = fs::rename(log_path, rotated);
        }
    }
    let timestamp = Local::now().format("%Y-%m-%dT%H:%M:%S%:z").to_string();
    let line = format!(
        "{} | {} | {} -> {} | {} | {}\n",
        timestamp,
        clean(project, 64),
        clean(source, 64),
        clean(target, 64),
        clean(result, 64),
        clean(note, 96)
    );
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(log_path) {
        let _ = file.write_all(line.as_bytes());
    }
}

pub fn log_switch(log_path: &Path, project: &str, source: &str, target: &str, ok: bool, note: &str) {
    write_line(
        log_path,
        project,
        source,
        target,
        if ok { "OK" } else { "FAIL" },
        note,
    );
}

pub fn log_rollback(log_path: &Path, project: &str, backup_name: &str, ok: bool, note: &str) {
    write_line(
        log_path,
        project,
        "backup",
        backup_name,
        if ok { "ROLLBACK_OK" } else { "ROLLBACK_FAIL" },
        note,
    );
}

pub fn log_poll_error(log_path: &Path, project: &str, reason: &str) {
    write_line(log_path, project, "poll", "poll", "ERROR", reason);
}

pub fn log_post(log_path: &Path, project: &str, ok: bool, note: &str) {
    write_line(
        log_path,
        project,
        "post",
        "post",
        if ok { "OK" } else { "FAIL" },
        note,
    );
}
