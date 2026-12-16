use crate::config::ProjectConfig;
use regex::RegexBuilder;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

pub const MAX_DISPLAY_CHARS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EnvLevel {
    Dev,
    Prod,
    Unknown,
    Error,
}

impl EnvLevel {
    pub fn as_str(&self) -> &'static str {
        match self {
            EnvLevel::Dev => "dev",
            EnvLevel::Prod => "prod",
            EnvLevel::Unknown => "unknown",
            EnvLevel::Error => "error",
        }
    }

    pub fn short_label(&self) -> &'static str {
        match self {
            EnvLevel::Dev => "开发",
            EnvLevel::Prod => "生产",
            EnvLevel::Unknown => "未知",
            EnvLevel::Error => "错误",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ParseResult {
    pub env: Option<HashMap<String, String>>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvMetaPreview {
    pub app_env: Option<String>,
    pub app_debug: Option<String>,
    pub db_host: Option<String>,
    pub db_port: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvalResult {
    pub level: EnvLevel,
    pub value: String,
    pub badge: String,
    pub warnings: Vec<String>,
    pub risk_warnings: Vec<String>,
    pub meta: EnvMetaPreview,
}

pub fn normalize(value: Option<&str>) -> String {
    value.unwrap_or("").trim().to_string()
}

/// Treat an inline `#` comment as a comment even without preceding whitespace.
pub fn clean_db_value(value: Option<&str>) -> String {
    let text = normalize(value);
    if let Some((before, _)) = text.split_once('#') {
        before.trim().to_string()
    } else {
        text
    }
}

pub fn display_value(value: Option<&str>) -> String {
    let text = normalize(value)
        .replace("\r\n", "\\n")
        .replace('\n', "\\n");
    if text.is_empty() {
        return "(空)".to_string();
    }
    let char_count = text.chars().count();
    if char_count > MAX_DISPLAY_CHARS {
        let truncated: String = text.chars().take(MAX_DISPLAY_CHARS - 1).collect();
        format!("{}…", truncated)
    } else {
        text
    }
}

/// Parse `.env` bytes cleanly without interpolation, properly handling multiline quoted values,
/// inline `#` comments on unquoted values, and preserving `#` inside quoted values.
pub fn parse_env(data: &[u8]) -> ParseResult {
    let raw_str = match std::str::from_utf8(data) {
        Ok(s) => s,
        Err(_) => {
            return ParseResult {
                env: None,
                error: Some("编码错误（需 UTF-8）".to_string()),
            };
        }
    };
    let text = raw_str.strip_prefix('\u{feff}').unwrap_or(raw_str);
    let mut env = HashMap::new();
    let lines = split_lines_keepends(text);
    let mut idx = 0;

    while idx < lines.len() {
        let raw_line = &lines[idx];
        let body = strip_line_ending(raw_line);
        let trimmed = body.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            idx += 1;
            continue;
        }
        let stripped = trimmed
            .strip_prefix("export ")
            .or_else(|| trimmed.strip_prefix("export\t"))
            .map(str::trim_start)
            .unwrap_or(trimmed);

        if let Some((key_raw, val_raw)) = stripped.split_once('=') {
            let key = unquote_env_key(key_raw.trim());
            if key.is_empty() {
                idx += 1;
                continue;
            }
            let rhs = val_raw.trim_start();
            let (val, consumed) = parse_value_multiline(rhs, &lines, idx);
            env.insert(key.to_string(), val);
            idx += consumed;
        } else {
            let key = unquote_env_key(stripped.split('#').next().unwrap_or("").trim());
            if !key.is_empty() {
                env.insert(key.to_string(), String::new());
            }
            idx += 1;
        }
    }

    ParseResult {
        env: Some(env),
        error: None,
    }
}

/// Strip matching surrounding single or double quotes from `.env` keys (matching Laravel phpdotenv).
fn unquote_env_key(raw: &str) -> &str {
    if raw.len() >= 2
        && ((raw.starts_with('"') && raw.ends_with('"'))
            || (raw.starts_with('\'') && raw.ends_with('\'')))
    {
        &raw[1..raw.len() - 1]
    } else {
        raw
    }
}

fn strip_line_ending(line: &str) -> &str {
    line.strip_suffix("\r\n")
        .or_else(|| line.strip_suffix('\n'))
        .or_else(|| line.strip_suffix('\r'))
        .unwrap_or(line)
}

fn parse_value_multiline(rhs: &str, lines: &[String], start_idx: usize) -> (String, usize) {
    if rhs.is_empty() {
        return (String::new(), 1);
    }
    if let Some(rest) = rhs.strip_prefix('"') {
        if let Some(end_idx) = find_closing_quote(rest, '"') {
            return (unescape_double_quoted(&rest[..end_idx]), 1);
        }
        // Multiline double-quoted value
        let mut combined = String::from(rest);
        let mut cur = start_idx + 1;
        while cur < lines.len() {
            combined.push('\n');
            let next_body = strip_line_ending(&lines[cur]);
            if let Some(end_idx) = find_closing_quote(next_body, '"') {
                combined.push_str(&next_body[..end_idx]);
                return (unescape_double_quoted(&combined), cur - start_idx + 1);
            }
            combined.push_str(next_body);
            cur += 1;
        }
        return (unescape_double_quoted(&combined), lines.len() - start_idx);
    }
    if let Some(rest) = rhs.strip_prefix('\'') {
        if let Some(end_idx) = rest.find('\'') {
            return (rest[..end_idx].to_string(), 1);
        }
        // Multiline single-quoted value
        let mut combined = String::from(rest);
        let mut cur = start_idx + 1;
        while cur < lines.len() {
            combined.push('\n');
            let next_body = strip_line_ending(&lines[cur]);
            if let Some(end_idx) = next_body.find('\'') {
                combined.push_str(&next_body[..end_idx]);
                return (combined, cur - start_idx + 1);
            }
            combined.push_str(next_body);
            cur += 1;
        }
        return (combined, lines.len() - start_idx);
    }
    // Unquoted value: strip inline `# comment` (even without preceding space to match existing DB clean rule)
    if let Some((before, _)) = rhs.split_once('#') {
        return (before.trim_end().to_string(), 1);
    }
    (rhs.trim_end().to_string(), 1)
}

fn find_closing_quote(s: &str, quote: char) -> Option<usize> {
    let mut escaped = false;
    for (idx, ch) in s.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == quote {
            return Some(idx);
        }
    }
    None
}

fn unescape_double_quoted(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some('"') => out.push('"'),
                Some('$') => out.push('$'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn split_lines_keepends(text: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let bytes = text.as_bytes();
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\r' {
            if i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                lines.push(text[start..=i + 1].to_string());
                i += 2;
                start = i;
                continue;
            }
            lines.push(text[start..=i].to_string());
            i += 1;
            start = i;
            continue;
        }
        if bytes[i] == b'\n' {
            lines.push(text[start..=i].to_string());
            i += 1;
            start = i;
            continue;
        }
        i += 1;
    }
    if start < bytes.len() {
        lines.push(text[start..].to_string());
    }
    lines
}

/// Split the RHS of `KEY=value # comment` into the raw value and optional trailing comment,
/// respecting single/double quotes so `#` inside quotes is never mistaken for a comment.
fn split_trailing_comment(rhs: &str) -> &str {
    let bytes = rhs.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if i >= bytes.len() {
        return "";
    }
    if bytes[i] == b'"' {
        i += 1;
        let mut escaped = false;
        while i < bytes.len() {
            if escaped {
                escaped = false;
                i += 1;
                continue;
            }
            if bytes[i] == b'\\' {
                escaped = true;
                i += 1;
                continue;
            }
            if bytes[i] == b'"' {
                i += 1;
                break;
            }
            i += 1;
        }
        let after_quote = &rhs[i..];
        if let Some(hash_idx) = after_quote.find('#') {
            let ws_start = after_quote[..hash_idx].trim_end().len();
            return &after_quote[ws_start..];
        }
        return "";
    }
    if bytes[i] == b'\'' {
        i += 1;
        while i < bytes.len() {
            if bytes[i] == b'\'' {
                i += 1;
                break;
            }
            i += 1;
        }
        let after_quote = &rhs[i..];
        if let Some(hash_idx) = after_quote.find('#') {
            let ws_start = after_quote[..hash_idx].trim_end().len();
            return &after_quote[ws_start..];
        }
        return "";
    }
    if let Some(hash_idx) = rhs[i..].find('#') {
        let abs_hash = i + hash_idx;
        let ws_start = rhs[..abs_hash].trim_end().len();
        return &rhs[ws_start..];
    }
    ""
}

/// Format a `.env` value so whitespace, `#`, `$`, quotes, or newlines produce valid Laravel dotenv syntax
/// without unintended `${VAR}` interpolation.
fn format_env_value(value: &str) -> String {
    let needs_quotes = value.chars().any(|c| {
        c.is_whitespace() || matches!(c, '#' | '"' | '\'' | '\\' | '$' | '\n' | '\r')
    });
    if !needs_quotes {
        return value.to_string();
    }
    // Laravel phpdotenv treats single-quoted values literally (no `$` interpolation).
    if value.contains('$') && !value.contains('\'') && !value.contains('\n') && !value.contains('\r')
    {
        return format!("'{}'", value);
    }
    let mut escaped = String::with_capacity(value.len() + 2);
    escaped.push('"');
    for ch in value.chars() {
        match ch {
            '\\' => escaped.push_str("\\\\"),
            '"' => escaped.push_str("\\\""),
            '$' => escaped.push_str("\\$"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            other => escaped.push(other),
        }
    }
    escaped.push('"');
    escaped
}

/// Find how many lines a quoted RHS spans (1 for single-line, >1 for multiline quoted values),
/// plus the trailing comment on the closing line (if any).
fn scan_value_span<'a>(rhs: &'a str, lines: &'a [String], start_idx: usize) -> (usize, &'a str) {
    let trimmed = rhs.trim_start();
    if let Some(rest) = trimmed.strip_prefix('"') {
        if let Some(end_idx) = find_closing_quote(rest, '"') {
            let after = &rest[end_idx + 1..];
            return (1, extract_comment(after));
        }
        let mut cur = start_idx + 1;
        while cur < lines.len() {
            let body = strip_line_ending(&lines[cur]);
            if let Some(end_idx) = find_closing_quote(body, '"') {
                let after = &body[end_idx + 1..];
                return (cur - start_idx + 1, extract_comment(after));
            }
            cur += 1;
        }
        return (lines.len() - start_idx, "");
    }
    if let Some(rest) = trimmed.strip_prefix('\'') {
        if let Some(end_idx) = rest.find('\'') {
            let after = &rest[end_idx + 1..];
            return (1, extract_comment(after));
        }
        let mut cur = start_idx + 1;
        while cur < lines.len() {
            let body = strip_line_ending(&lines[cur]);
            if let Some(end_idx) = body.find('\'') {
                let after = &body[end_idx + 1..];
                return (cur - start_idx + 1, extract_comment(after));
            }
            cur += 1;
        }
        return (lines.len() - start_idx, "");
    }
    (1, split_trailing_comment(rhs))
}

fn extract_comment(after_quote: &str) -> &str {
    if let Some(hash_idx) = after_quote.find('#') {
        let ws_start = after_quote[..hash_idx].trim_end().len();
        return &after_quote[ws_start..];
    }
    ""
}

/// Replace one key's assignment(s) in `.env` bytes, preserving BOM, newline style, export prefix,
/// comments, and safely skipping lines inside other variables' multiline quoted values.
pub fn set_env_value(data: &[u8], key: &str, value: &str) -> Result<Vec<u8>, String> {
    let has_bom = data.starts_with(b"\xef\xbb\xbf");
    let raw_str = std::str::from_utf8(data).map_err(|_| "编码错误（需 UTF-8）".to_string())?;
    let text = raw_str.strip_prefix('\u{feff}').unwrap_or(raw_str);
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };

    let lines = split_lines_keepends(text);
    let formatted_value = format_env_value(value);
    let pattern_str = format!(
        r#"^(\s*(?:export\s+)?(?:{k}|"{k}"|'{k}')\s*=\s*)(.*)$"#,
        k = regex::escape(key)
    );
    let pattern = RegexBuilder::new(&pattern_str)
        .build()
        .map_err(|e| e.to_string())?;

    let mut out_lines: Vec<String> = Vec::with_capacity(lines.len() + 1);
    let mut changed = false;
    let mut idx = 0;

    while idx < lines.len() {
        let raw_line = &lines[idx];
        let (body, ending) = if let Some(b) = raw_line.strip_suffix("\r\n") {
            (b, "\r\n")
        } else if let Some(b) = raw_line.strip_suffix('\n') {
            (b, "\n")
        } else if let Some(b) = raw_line.strip_suffix('\r') {
            (b, "\r")
        } else {
            (raw_line.as_str(), "")
        };

        if let Some(caps) = pattern.captures(body) {
            let prefix = caps.get(1).map(|m| m.as_str()).unwrap_or("");
            let rhs = caps.get(2).map(|m| m.as_str()).unwrap_or("");
            let (span, comment_raw) = scan_value_span(rhs, &lines, idx);
            let last_line_ending = if span > 1 {
                let last_raw = &lines[idx + span - 1];
                if last_raw.ends_with("\r\n") {
                    "\r\n"
                } else if last_raw.ends_with('\n') {
                    "\n"
                } else if last_raw.ends_with('\r') {
                    "\r"
                } else {
                    ""
                }
            } else {
                ending
            };
            let comment = if comment_raw.starts_with('#') {
                format!(" {}", comment_raw)
            } else {
                comment_raw.to_string()
            };
            out_lines.push(format!(
                "{}{}{}{}",
                prefix, formatted_value, comment, last_line_ending
            ));
            changed = true;
            idx += span;
            continue;
        }

        // Preserve any other assignment's multiline quoted block intact (including quoted keys
        // like `"CERT"='...'` supported by Laravel phpdotenv) so lines inside are never rewritten.
        let trimmed_body = body.trim_start();
        if !trimmed_body.is_empty() && !trimmed_body.starts_with('#') {
            if let Some((lhs, rhs)) = body.split_once('=') {
                if !lhs.trim().is_empty() {
                    let (span, _) = scan_value_span(rhs, &lines, idx);
                    for line in &lines[idx..idx + span] {
                        out_lines.push(line.clone());
                    }
                    idx += span;
                    continue;
                }
            }
        }

        out_lines.push(raw_line.clone());
        idx += 1;
    }

    if !changed {
        if let Some(last) = out_lines.last_mut() {
            if !last.ends_with('\n') && !last.ends_with('\r') {
                last.push_str(newline);
            }
        }
        out_lines.push(format!("{}={}{}", key, formatted_value, newline));
    }

    let joined = out_lines.concat();
    let mut out = Vec::with_capacity(joined.len() + 3);
    if has_bom {
        out.extend_from_slice(b"\xef\xbb\xbf");
    }
    out.extend_from_slice(joined.as_bytes());

    // Semantic verification: ensure the generated `.env` parses back to the exact expected value
    let verified = parse_env(&out);
    let parsed_val = verified
        .env
        .as_ref()
        .and_then(|m| m.get(key))
        .map(String::as_str);
    if verified.error.is_some() || parsed_val != Some(value) {
        return Err("生成的 .env 语义校验失败".to_string());
    }

    Ok(out)
}

fn value_set(values: &[String]) -> HashSet<String> {
    values
        .iter()
        .map(|s| normalize(Some(s)))
        .filter(|s| !s.is_empty())
        .collect()
}

fn normalize_host_for_match(host: &str) -> String {
    let trimmed = host.trim();
    trimmed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(trimmed)
        .trim()
        .to_lowercase()
}

fn is_local_db_host(host: &str) -> bool {
    let h = normalize_host_for_match(host);
    if h.is_empty() {
        return true;
    }
    matches!(
        h.as_str(),
        "127.0.0.1"
            | "localhost"
            | "::1"
            | "0.0.0.0"
            | "mysql"
            | "db"
            | "mariadb"
            | "postgres"
            | "postgresql"
            | "pgsql"
            | "database"
            | "host.docker.internal"
    ) || h.ends_with(".local")
        || h.ends_with(".test")
}

fn sanitize_host_value(raw: &str) -> Option<String> {
    let v = normalize(Some(raw));
    if v.is_empty() {
        return None;
    }
    let clean = v.replace('\r', "\\r").replace('\n', "\\n");
    if clean.chars().count() > 255 {
        let truncated: String = clean.chars().take(254).collect();
        Some(format!("{}…", truncated))
    } else {
        Some(clean)
    }
}

fn extract_meta_preview(env: &HashMap<String, String>) -> EnvMetaPreview {
    let pick = |key: &str| -> Option<String> {
        let v = normalize(env.get(key).map(String::as_str));
        if v.is_empty() {
            None
        } else {
            Some(display_value(Some(&v)))
        }
    };
    EnvMetaPreview {
        app_env: pick("APP_ENV"),
        app_debug: pick("APP_DEBUG"),
        // Preserve full RFC hostname (up to 255 chars) without 64-char ellipsis truncation so
        // risk evaluation, trusted_dev_hosts matching, and copy-host all use the exact host.
        db_host: env.get("DB_HOST").and_then(|s| sanitize_host_value(s)),
        db_port: pick("DB_PORT"),
    }
}

fn is_trusted_dev_host(host: &str, trusted_dev_hosts: &[String]) -> bool {
    let h = normalize_host_for_match(host);
    if h.is_empty() {
        return false;
    }
    trusted_dev_hosts
        .iter()
        .any(|t| normalize_host_for_match(t) == h)
}

pub fn detect_risk_warnings(
    level: EnvLevel,
    meta: &EnvMetaPreview,
    trusted_dev_hosts: &[String],
) -> Vec<String> {
    let mut risks = Vec::new();
    match level {
        EnvLevel::Dev => {
            if let Some(ref host) = meta.db_host {
                if !is_local_db_host(host) && !is_trusted_dev_host(host, trusted_dev_hosts) {
                    risks.push(format!(
                        "⚠ 高危混配：开发库名但 DB_HOST 指向远程地址 ({})",
                        host
                    ));
                }
            }
            if let Some(ref app_env) = meta.app_env {
                let low = app_env.to_lowercase();
                if matches!(low.as_str(), "production" | "prod") {
                    risks.push(format!(
                        "⚠ 配置冲突：当前为开发库，但 APP_ENV={}",
                        app_env
                    ));
                }
            }
        }
        EnvLevel::Prod => {
            if let Some(ref debug) = meta.app_debug {
                let low = debug.to_lowercase();
                if matches!(low.as_str(), "true" | "1" | "on" | "yes") {
                    risks.push(
                        "⚠ 高危混配：生产环境开启了 APP_DEBUG=true，存在密钥与堆栈泄露风险"
                            .to_string(),
                    );
                }
            }
            if let Some(ref app_env) = meta.app_env {
                let low = app_env.to_lowercase();
                if matches!(low.as_str(), "local" | "dev" | "development" | "testing") {
                    risks.push(format!(
                        "⚠ 配置冲突：当前为生产库，但 APP_ENV={}",
                        app_env
                    ));
                }
            }
        }
        _ => {}
    }
    risks
}

pub fn classify(
    env: &HashMap<String, String>,
    project: &ProjectConfig,
    config_cached: bool,
) -> EvalResult {
    let field = if project.env_field.trim().is_empty() {
        "DB_DATABASE"
    } else {
        project.env_field.trim()
    };
    let value = normalize(env.get(field).map(String::as_str));
    let prod_values = value_set(&project.prod_values);
    let dev_values = value_set(&project.dev_values);
    let meta = extract_meta_preview(env);

    let mut warnings = Vec::new();
    if config_cached {
        warnings.push("⚠ 配置已缓存，.env 不生效（需 config:clear）".to_string());
    }

    let (level, badge) = if value.is_empty() {
        (EnvLevel::Unknown, "未识别环境".to_string())
    } else if prod_values.contains(&value) {
        (EnvLevel::Prod, "生产环境".to_string())
    } else if dev_values.contains(&value) {
        (EnvLevel::Dev, "开发环境".to_string())
    } else {
        (EnvLevel::Unknown, "未识别环境".to_string())
    };

    let risk_warnings = detect_risk_warnings(level, &meta, &project.trusted_dev_hosts);

    EvalResult {
        level,
        value,
        badge,
        warnings,
        risk_warnings,
        meta,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_project() -> ProjectConfig {
        ProjectConfig {
            name: "MyApp".into(),
            path: "/tmp".into(),
            env_field: "DB_DATABASE".into(),
            dev_values: vec!["app_dev".into()],
            prod_values: vec!["app_prod".into()],
            post_switch_commands: vec![],
            trusted_dev_hosts: vec![],
        }
    }

    #[test]
    fn test_parse_env_handles_bom_crlf_and_comments() {
        let res = parse_env(b"\xef\xbb\xbfDB_DATABASE=app_dev\r\n# comment\r\nAPP_ENV=local\r\n");
        assert!(res.error.is_none());
        let env = res.env.unwrap();
        assert_eq!(env.get("DB_DATABASE").unwrap(), "app_dev");
        assert_eq!(env.get("APP_ENV").unwrap(), "local");
    }

    #[test]
    fn test_parse_env_bare_key_becomes_empty() {
        let res = parse_env(b"DB_DATABASE\n");
        assert!(res.error.is_none());
        assert_eq!(res.env.unwrap().get("DB_DATABASE").unwrap(), "");
    }

    #[test]
    fn test_parse_env_invalid_utf8() {
        let res = parse_env(b"\xff\xfe\x00");
        assert!(res.error.is_some());
        assert!(res.env.is_none());
    }

    #[test]
    fn test_classify_dev_prod_unknown_and_missing() {
        let proj = sample_project();
        let mut map = HashMap::new();
        map.insert("DB_DATABASE".into(), "app_dev".into());
        let dev = classify(&map, &proj, false);
        assert_eq!(dev.level, EnvLevel::Dev);
        assert_eq!(dev.badge, "开发环境");

        map.insert("DB_DATABASE".into(), "app_prod".into());
        let prod = classify(&map, &proj, false);
        assert_eq!(prod.level, EnvLevel::Prod);
        assert_eq!(prod.badge, "生产环境");

        map.insert("DB_DATABASE".into(), "other_db".into());
        let unknown = classify(&map, &proj, false);
        assert_eq!(unknown.level, EnvLevel::Unknown);
        assert_eq!(unknown.badge, "未识别环境");

        let missing = classify(&HashMap::new(), &proj, false);
        assert_eq!(missing.level, EnvLevel::Unknown);
        assert_eq!(missing.value, "");
    }

    #[test]
    fn test_classify_config_cache_warning() {
        let proj = sample_project();
        let mut map = HashMap::new();
        map.insert("DB_DATABASE".into(), "app_dev".into());
        let res = classify(&map, &proj, true);
        assert_eq!(res.level, EnvLevel::Dev);
        assert!(res.warnings.iter().any(|w| w.contains("配置已缓存")));
    }

    #[test]
    fn test_display_value_newlines_and_empty() {
        assert_eq!(display_value(Some("a\nb")), "a\\nb");
        assert_eq!(display_value(Some("")), "(空)");
        assert!(display_value(Some(&"x".repeat(100))).ends_with('…'));
    }

    #[test]
    fn test_set_env_value_preserves_bom_crlf_comments_and_export() {
        let data = b"\xef\xbb\xbfDB_DATABASE=app_dev\r\nAPP_ENV=local\r\n";
        let res = set_env_value(data, "DB_DATABASE", "app_prod").unwrap();
        assert!(res.starts_with(b"\xef\xbb\xbf"));
        assert!(String::from_utf8_lossy(&res).contains("DB_DATABASE=app_prod\r\n"));
        assert!(String::from_utf8_lossy(&res).contains("APP_ENV=local\r\n"));

        assert_eq!(
            set_env_value(b"DB_DATABASE=old # keep\n", "DB_DATABASE", "new").unwrap(),
            b"DB_DATABASE=new # keep\n"
        );
        assert_eq!(
            set_env_value(b"DB_DATABASE=old# note\n", "DB_DATABASE", "new").unwrap(),
            b"DB_DATABASE=new # note\n"
        );
        assert_eq!(
            set_env_value(b"export DB_DATABASE=old\n", "DB_DATABASE", "new").unwrap(),
            b"export DB_DATABASE=new\n"
        );
        assert_eq!(
            set_env_value(b"DB_DATABASE=old", "DB_DATABASE", "new").unwrap(),
            b"DB_DATABASE=new"
        );
        let dup = set_env_value(
            b"DB_DATABASE=one\nMID=1\nDB_DATABASE=two\n",
            "DB_DATABASE",
            "new",
        )
        .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&dup).matches("DB_DATABASE=new").count(),
            2
        );
        let appended = set_env_value(b"APP_ENV=local\n", "DB_DATABASE", "new").unwrap();
        assert!(appended.ends_with(b"DB_DATABASE=new\n"));
    }

    #[test]
    fn test_clean_db_value_strips_inline_comment_without_space() {
        assert_eq!(clean_db_value(Some("app_dev# test")), "app_dev");
    }

    #[test]
    fn test_set_env_value_quoted_hash_does_not_leak_into_comment() {
        assert_eq!(
            set_env_value(b"DB_DATABASE=\"old#1\"\n", "DB_DATABASE", "new_db").unwrap(),
            b"DB_DATABASE=new_db\n"
        );
        assert_eq!(
            set_env_value(
                b"DB_DATABASE=\"old#1\" # keep real comment\n",
                "DB_DATABASE",
                "new_db"
            )
            .unwrap(),
            b"DB_DATABASE=new_db # keep real comment\n"
        );
        assert_eq!(
            set_env_value(b"DB_DATABASE='old#2' # note\n", "DB_DATABASE", "new_db").unwrap(),
            b"DB_DATABASE=new_db # note\n"
        );
    }

    #[test]
    fn test_env_multiline_quotes_and_special_values_round_trip() {
        // B01: DB_DATABASE inside another key's multiline quoted value must NOT be rewritten
        let raw = b"CERT=\"line1\nDB_DATABASE=do_not_touch\nline3\"\nDB_DATABASE=old_db\n";
        let updated = set_env_value(raw, "DB_DATABASE", "my prod#db").unwrap();
        let text = String::from_utf8(updated.clone()).unwrap();
        assert!(text.contains("CERT=\"line1\nDB_DATABASE=do_not_touch\nline3\"\n"));
        assert!(text.contains("DB_DATABASE=\"my prod#db\"\n"));

        // Parsing back preserves exact value including space and `#`
        let parsed = parse_env(&updated).env.unwrap();
        assert_eq!(parsed.get("DB_DATABASE").unwrap(), "my prod#db");
        assert_eq!(parsed.get("CERT").unwrap(), "line1\nDB_DATABASE=do_not_touch\nline3");

        // Classification recognizes quoted `#` DB name without stripping `#`
        let mut proj = sample_project();
        proj.prod_values = vec!["my prod#db".into()];
        let eval = classify(&parsed, &proj, false);
        assert_eq!(eval.level, EnvLevel::Prod);
        assert_eq!(eval.value, "my prod#db");

        // R2-1: Quoted keys like `"CERT"='...'` wrapping a fake DB_DATABASE line must stay untouched,
        // and `$` values must be single-quoted (or escaped) to avoid Laravel `${VAR}` expansion.
        let quoted_key_raw = b"\"CERT\"='line1\nDB_DATABASE=keep_inside\nline3'\nDB_DATABASE=old\n";
        let updated2 = set_env_value(quoted_key_raw, "DB_DATABASE", "db_${APP_NAME}").unwrap();
        let text2 = String::from_utf8(updated2.clone()).unwrap();
        assert!(text2.contains("\"CERT\"='line1\nDB_DATABASE=keep_inside\nline3'\n"));
        assert!(text2.contains("DB_DATABASE='db_${APP_NAME}'\n"));
        assert_eq!(
            parse_env(&updated2).env.unwrap().get("DB_DATABASE").unwrap(),
            "db_${APP_NAME}"
        );

        // R3-1: Quoted target key `"DB_DATABASE"=app_prod` must be recognized as Prod
        let quoted_target = parse_env(b"\"DB_DATABASE\"=app_prod\n").env.unwrap();
        assert_eq!(quoted_target.get("DB_DATABASE").unwrap(), "app_prod");
    }

    #[test]
    fn test_multi_field_risk_warnings_dev_remote_host_and_prod_env() {
        let proj = sample_project();
        let mut map = HashMap::new();
        map.insert("DB_DATABASE".into(), "app_dev".into());
        map.insert("DB_HOST".into(), "db.prod.example.com".into());
        map.insert("APP_ENV".into(), "production".into());
        let res = classify(&map, &proj, false);
        assert_eq!(res.level, EnvLevel::Dev);
        assert!(res.risk_warnings.iter().any(|w| w.contains("远程地址")));
        assert!(res.risk_warnings.iter().any(|w| w.contains("APP_ENV=production")));
    }

    #[test]
    fn test_multi_field_risk_warnings_dev_local_host_is_clean() {
        let proj = sample_project();
        let mut map = HashMap::new();
        map.insert("DB_DATABASE".into(), "app_dev".into());
        map.insert("DB_HOST".into(), "127.0.0.1".into());
        map.insert("APP_ENV".into(), "local".into());
        map.insert("APP_DEBUG".into(), "true".into());
        let res = classify(&map, &proj, false);
        assert_eq!(res.level, EnvLevel::Dev);
        assert!(res.risk_warnings.is_empty());
    }

    #[test]
    fn test_multi_field_risk_warnings_prod_debug_and_local_env() {
        let proj = sample_project();
        let mut map = HashMap::new();
        map.insert("DB_DATABASE".into(), "app_prod".into());
        map.insert("APP_DEBUG".into(), "true".into());
        map.insert("APP_ENV".into(), "local".into());
        let res = classify(&map, &proj, false);
        assert_eq!(res.level, EnvLevel::Prod);
        assert!(res.risk_warnings.iter().any(|w| w.contains("APP_DEBUG=true")));
        assert!(res.risk_warnings.iter().any(|w| w.contains("APP_ENV=local")));
    }

    #[test]
    fn test_trusted_dev_host_suppresses_remote_host_warning_only() {
        let mut proj = sample_project();
        proj.trusted_dev_hosts = vec!["100.64.0.2".into()];

        let mut dev_map = HashMap::new();
        dev_map.insert("DB_DATABASE".into(), "app_dev".into());
        dev_map.insert("DB_HOST".into(), "100.64.0.2".into());
        dev_map.insert("APP_ENV".into(), "local".into());
        let clean = classify(&dev_map, &proj, false);
        assert!(clean.risk_warnings.is_empty());

        // APP_ENV=production in dev must STILL warn even when host is trusted
        dev_map.insert("APP_ENV".into(), "production".into());
        let env_conflict = classify(&dev_map, &proj, false);
        assert_eq!(env_conflict.risk_warnings.len(), 1);
        assert!(env_conflict.risk_warnings[0].contains("APP_ENV=production"));

        // Prod APP_DEBUG=true must NEVER be suppressed by trusted_dev_hosts
        let mut prod_map = HashMap::new();
        prod_map.insert("DB_DATABASE".into(), "app_prod".into());
        prod_map.insert("DB_HOST".into(), "100.64.0.2".into());
        prod_map.insert("APP_DEBUG".into(), "true".into());
        let prod_res = classify(&prod_map, &proj, false);
        assert!(prod_res.risk_warnings.iter().any(|w| w.contains("APP_DEBUG=true")));
    }

    #[test]
    fn test_long_rds_hostname_and_bracketed_ipv6_host_matching() {
        let long_host =
            "dev-cluster-instance-01.c9akciq32apm.ap-northeast-1.rds.amazonaws.com.internal";
        assert!(long_host.len() > MAX_DISPLAY_CHARS);

        let mut proj = sample_project();
        let mut map = HashMap::new();
        map.insert("DB_DATABASE".into(), "app_dev".into());
        map.insert("DB_HOST".into(), long_host.into());
        map.insert("APP_ENV".into(), "local".into());

        // Untrusted long host preserves exact full hostname without 64-char truncation
        let untrusted = classify(&map, &proj, false);
        assert_eq!(untrusted.meta.db_host.as_deref(), Some(long_host));
        assert_eq!(untrusted.risk_warnings.len(), 1);

        // Trusting the exact long host suppresses the warning; a different suffix must still warn
        proj.trusted_dev_hosts = vec![long_host.into()];
        let trusted = classify(&map, &proj, false);
        assert!(trusted.risk_warnings.is_empty());

        let other_long_host =
            "dev-cluster-instance-01.c9akciq32apm.ap-northeast-1.rds.amazonaws.com.prod";
        map.insert("DB_HOST".into(), other_long_host.into());
        let other = classify(&map, &proj, false);
        assert_eq!(other.risk_warnings.len(), 1);

        // Bracketed IPv6 loopback `[::1]` is recognized as local
        map.insert("DB_HOST".into(), "[::1]".into());
        assert!(classify(&map, &proj, false).risk_warnings.is_empty());

        // Bracketed remote IPv6 matches unbracketed trusted host
        proj.trusted_dev_hosts = vec!["fd00::1".into()];
        map.insert("DB_HOST".into(), "[FD00::1]".into());
        assert!(classify(&map, &proj, false).risk_warnings.is_empty());
    }
}
