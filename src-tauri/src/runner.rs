use crate::config::ProjectConfig;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;

pub const POST_TIMEOUT_SECONDS: u64 = 30;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WslPathInfo {
    pub distro: String,
    pub linux_path: String,
}

/// Detect Windows UNC WSL paths (`\\wsl.localhost\<distro>\...` or `\\wsl$\<distro>\...`).
pub fn parse_wsl_path(raw: &str) -> Option<WslPathInfo> {
    let normalized = raw.trim().replace('/', "\\");
    let lower = normalized.to_lowercase();
    let rest = if lower.starts_with("\\\\wsl.localhost\\") {
        &normalized["\\\\wsl.localhost\\".len()..]
    } else if lower.starts_with("\\\\wsl$\\") {
        &normalized["\\\\wsl$\\".len()..]
    } else {
        return None;
    };

    let mut parts = rest.splitn(2, '\\');
    let distro = parts.next()?.trim();
    if distro.is_empty() {
        return None;
    }
    let tail = parts.next().unwrap_or("").trim_matches('\\');
    let linux_path = if tail.is_empty() {
        "/".to_string()
    } else {
        format!("/{}", tail.replace('\\', "/"))
    };
    Some(WslPathInfo {
        distro: distro.to_string(),
        linux_path,
    })
}

pub fn is_unc_or_wsl_path(path: &str) -> bool {
    let trimmed = path.trim();
    trimmed.starts_with("\\\\") || trimmed.starts_with("//")
}

pub fn build_commands(project: &ProjectConfig, php_bin: &str) -> Vec<Vec<String>> {
    let mut commands = Vec::new();
    for raw in &project.post_switch_commands {
        if raw.is_empty() {
            continue;
        }
        let mut cmd = raw.clone();
        if cmd[0] == "php" && !php_bin.trim().is_empty() {
            cmd[0] = php_bin.trim().to_string();
        }
        commands.push(cmd);
    }
    commands
}

#[derive(Debug, Clone)]
pub struct CommandFailure {
    pub program: String,
    pub reason: String,
}

/// Inside WSL, fall back to `php` if the user configured a Windows-specific PHP executable
/// (e.g. `C:\php\php.exe`), while still allowing explicit Linux paths like `/usr/bin/php8.3`.
pub fn resolve_wsl_program(program: &str) -> &str {
    let trimmed = program.trim();
    if trimmed.is_empty() {
        return "php";
    }
    let looks_windows =
        trimmed.contains('\\') || trimmed.contains(':') || trimmed.to_ascii_lowercase().ends_with(".exe");
    if looks_windows && trimmed.to_ascii_lowercase().contains("php") {
        "php"
    } else {
        trimmed
    }
}

fn summarize_stderr(stderr: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(stderr);
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())?;
    let max_chars = 120;
    if line.chars().count() > max_chars {
        let cut: String = line.chars().take(max_chars - 1).collect();
        Some(format!("{}…", cut))
    } else {
        Some(line.to_string())
    }
}

pub async fn run_post_commands(
    commands: &[Vec<String>],
    project_path: &str,
) -> Vec<CommandFailure> {
    let mut failures = Vec::new();
    let wsl_info = parse_wsl_path(project_path);

    for cmd_parts in commands {
        if cmd_parts.is_empty() {
            continue;
        }
        let display_prog = if wsl_info.is_some() {
            resolve_wsl_program(&cmd_parts[0]).to_string()
        } else {
            cmd_parts[0].clone()
        };
        let mut cmd = if let Some(ref wsl) = wsl_info {
            let mut c = Command::new("wsl.exe");
            c.arg("-d")
                .arg(&wsl.distro)
                .arg("--cd")
                .arg(&wsl.linux_path)
                .arg("--exec")
                .arg(resolve_wsl_program(&cmd_parts[0]));
            for part in &cmd_parts[1..] {
                c.arg(part);
            }
            c
        } else {
            let mut c = Command::new(&cmd_parts[0]);
            for arg in &cmd_parts[1..] {
                c.arg(arg);
            }
            c.current_dir(Path::new(project_path));
            c
        };

        cmd.stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        #[cfg(target_os = "windows")]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let child = match cmd.spawn() {
            Ok(child) => child,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                failures.push(CommandFailure {
                    program: display_prog,
                    reason: "找不到可执行文件".to_string(),
                });
                continue;
            }
            Err(_) => {
                failures.push(CommandFailure {
                    program: display_prog,
                    reason: "启动失败".to_string(),
                });
                continue;
            }
        };

        match tokio::time::timeout(
            Duration::from_secs(POST_TIMEOUT_SECONDS),
            child.wait_with_output(),
        )
        .await
        {
            Ok(Ok(output)) => {
                if !output.status.success() {
                    let code = output
                        .status
                        .code()
                        .map(|c| format!("退出码 {}", c))
                        .unwrap_or_else(|| "异常终止".to_string());
                    let reason = match summarize_stderr(&output.stderr) {
                        Some(detail) => format!("{}（{}）", code, detail),
                        None => code,
                    };
                    failures.push(CommandFailure {
                        program: display_prog,
                        reason,
                    });
                }
            }
            Ok(Err(_)) => {
                failures.push(CommandFailure {
                    program: display_prog,
                    reason: "执行失败".to_string(),
                });
            }
            Err(_) => {
                failures.push(CommandFailure {
                    program: display_prog,
                    reason: "超时".to_string(),
                });
            }
        }
    }

    failures
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_wsl_localhost_path() {
        let info = parse_wsl_path(
            r"\\wsl.localhost\Ubuntu-22.04\home\dev\projects\my-laravel-app",
        )
        .unwrap();
        assert_eq!(info.distro, "Ubuntu-22.04");
        assert_eq!(info.linux_path, "/home/dev/projects/my-laravel-app");
    }

    #[test]
    fn test_parse_wsl_dollar_path() {
        let info = parse_wsl_path(r"\\wsl$\Debian\var\www\app").unwrap();
        assert_eq!(info.distro, "Debian");
        assert_eq!(info.linux_path, "/var/www/app");
    }

    #[test]
    fn test_parse_non_wsl_path() {
        assert!(parse_wsl_path(r"C:\projects\my-laravel-app").is_none());
    }

    #[test]
    fn test_build_commands_replaces_php() {
        let project = ProjectConfig {
            name: "MyApp".into(),
            path: "/tmp".into(),
            env_field: "DB_DATABASE".into(),
            dev_values: vec!["dev".into()],
            prod_values: vec!["prod".into()],
            post_switch_commands: vec![vec!["php".into(), "artisan".into(), "config:clear".into()]],
            trusted_dev_hosts: vec![],
        };
        assert_eq!(
            build_commands(&project, "/usr/bin/php"),
            vec![vec!["/usr/bin/php", "artisan", "config:clear"]]
        );
    }

    #[test]
    fn test_resolve_wsl_program_falls_back_for_windows_php() {
        assert_eq!(resolve_wsl_program(r"C:\php\php.exe"), "php");
        assert_eq!(resolve_wsl_program("php.exe"), "php");
        assert_eq!(resolve_wsl_program("/usr/bin/php8.3"), "/usr/bin/php8.3");
        assert_eq!(resolve_wsl_program("php"), "php");
    }

    #[test]
    fn test_summarize_stderr_picks_first_non_empty_line() {
        assert_eq!(
            summarize_stderr(b"\n  Could not open input file: artisan \nsecond line"),
            Some("Could not open input file: artisan".to_string())
        );
        assert_eq!(summarize_stderr(b"   \n\t "), None);
    }
}
