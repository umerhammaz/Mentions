use crate::translate::{self, ParsedShortcut};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const MAX_CLIPBOARD_BYTES: usize = 64 * 1024 * 1024;
pub const MIN_RETENTION_HOURS: u32 = 1;
pub const MAX_RETENTION_HOURS: u32 = 168;

const MAX_FOLDER_BYTES: u64 = 200 * 1024 * 1024;
const MAX_NAME_ATTEMPTS: u32 = 100;
const DROPFILES_HEADER_BYTES: u32 = 20;
const NAME_SCAN_MAX_BYTES: usize = 8 * 1024;
const NAME_SCAN_MAX_LINES: usize = 24;
const MAX_SLUG_CHARS: usize = 28;
const MAX_SLUG_TOKENS: usize = 4;
const MAX_MANAGED_NAME_LEN: usize = 80;
const FILE_EXT: &str = ".txt";
#[cfg(windows)]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;

pub fn parse_shortcut(raw: &str) -> Option<ParsedShortcut> {
    match translate::parse_shortcut(raw)? {
        chord @ ParsedShortcut::Chord { .. } => Some(chord),
        ParsedShortcut::DoubleCtrlC => None,
    }
}

pub fn normalize_shortcut(raw: &str) -> Option<String> {
    let _ = parse_shortcut(raw)?;
    translate::normalize_shortcut(raw)
}

pub fn is_valid_fallback(mode: &str) -> bool {
    matches!(mode, "atpath" | "path" | "none")
}

pub(crate) fn app_local_dir() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        PathBuf::from(local).join("Mentions")
    } else if let Ok(home) = std::env::var("USERPROFILE") {
        PathBuf::from(home)
            .join("AppData")
            .join("Local")
            .join("Mentions")
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join("mentions-local")
    }
}

pub fn pastes_dir() -> PathBuf {
    app_local_dir().join("pastes")
}

pub fn count_lines(text: &str) -> usize {
    if text.is_empty() {
        return 0;
    }
    let newlines = text.bytes().filter(|&b| b == b'\n').count();
    if text.ends_with('\n') {
        newlines
    } else {
        newlines + 1
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn format_fallback_text(path: &Path, mode: &str) -> Option<String> {
    let raw = path.to_string_lossy();
    let quoted = if raw.contains(' ') {
        format!("\"{}\"", raw)
    } else {
        raw.into_owned()
    };
    match mode {
        "atpath" => Some(format!("@{}", quoted)),
        "path" => Some(quoted),
        _ => None,
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn build_dropfiles_bytes(path: &Path) -> Vec<u8> {
    let mut wide: Vec<u16> = Vec::new();
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        wide.extend(path.as_os_str().encode_wide());
    }
    #[cfg(not(windows))]
    {
        wide.extend(path.to_string_lossy().encode_utf16());
    }

    // Win32 DROPFILES (20 bytes): pFiles=20, pt=(0,0), fNC=0, fWide=1, followed by double-NUL UTF-16LE paths.
    let mut buf = Vec::with_capacity(DROPFILES_HEADER_BYTES as usize + (wide.len() + 2) * 2);
    buf.extend_from_slice(&DROPFILES_HEADER_BYTES.to_le_bytes());
    buf.extend_from_slice(&0i32.to_le_bytes());
    buf.extend_from_slice(&0i32.to_le_bytes());
    buf.extend_from_slice(&0i32.to_le_bytes());
    buf.extend_from_slice(&1i32.to_le_bytes());
    for unit in wide {
        buf.extend_from_slice(&unit.to_le_bytes());
    }
    buf.extend_from_slice(&[0u8; 4]);
    buf
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn write_paste_file(text: &str) -> Result<(PathBuf, usize), String> {
    write_paste_file_in(&pastes_dir(), text)
}

pub fn write_paste_file_in(dir: &Path, text: &str) -> Result<(PathBuf, usize), String> {
    ensure_safe_dir(dir)?;
    let lines = count_lines(text);
    for attempt in 0..MAX_NAME_ATTEMPTS {
        let path = dir.join(build_smart_file_name(text, lines, attempt));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                if let Err(err) = file.write_all(text.as_bytes()).and_then(|()| file.flush()) {
                    drop(file);
                    let _ = fs::remove_file(&path);
                    return Err(format!("Failed to write paste file: {}", err));
                }
                return Ok((path, lines));
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(format!("Failed to create paste file: {}", err)),
        }
    }
    Err("Could not allocate a unique paste filename".to_string())
}

pub fn cleanup_pastes(retention_hours: u32) -> usize {
    cleanup_pastes_in(&pastes_dir(), retention_hours)
}

pub fn cleanup_pastes_in(dir: &Path, retention_hours: u32) -> usize {
    let Ok(dir_meta) = fs::symlink_metadata(dir) else {
        return 0;
    };
    if is_reparse_or_symlink(&dir_meta) || !dir_meta.is_dir() {
        return 0;
    }

    let max_age = Duration::from_secs(
        u64::from(retention_hours.clamp(MIN_RETENTION_HOURS, MAX_RETENTION_HOURS)) * 3600,
    );
    let now = SystemTime::now();
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };

    let mut removed = 0usize;
    let mut kept: Vec<(SystemTime, u64, PathBuf)> = Vec::new();

    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if !is_managed_paste_filename(name_str) {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if is_reparse_or_symlink(&meta) || !meta.is_file() {
            continue;
        }
        let modified = meta.modified().unwrap_or(UNIX_EPOCH);
        if now.duration_since(modified).unwrap_or_default() >= max_age {
            if fs::remove_file(&path).is_ok() {
                removed += 1;
            }
        } else {
            kept.push((modified, meta.len(), path));
        }
    }

    let mut total_bytes: u64 = kept.iter().map(|(_, len, _)| *len).sum();
    if total_bytes > MAX_FOLDER_BYTES {
        kept.sort_by_key(|(modified, _, _)| *modified);
        for (_, len, path) in kept {
            if total_bytes <= MAX_FOLDER_BYTES {
                break;
            }
            if fs::remove_file(&path).is_ok() {
                total_bytes = total_bytes.saturating_sub(len);
                removed += 1;
            }
        }
    }

    removed
}

pub(crate) fn ensure_safe_dir(dir: &Path) -> Result<(), String> {
    if let Some(parent) = dir.parent() {
        if let Ok(meta) = fs::symlink_metadata(parent) {
            if is_reparse_or_symlink(&meta) || !meta.is_dir() {
                return Err("Paste directory parent is not a safe directory".to_string());
            }
        }
    }
    match fs::symlink_metadata(dir) {
        Ok(meta) => {
            if is_reparse_or_symlink(&meta) || !meta.is_dir() {
                return Err("Paste directory is a link or non-directory".to_string());
            }
        }
        Err(_) => {
            fs::create_dir_all(dir)
                .map_err(|e| format!("Failed to create paste directory: {}", e))?;
            let meta = fs::symlink_metadata(dir)
                .map_err(|e| format!("Failed to verify paste directory: {}", e))?;
            if is_reparse_or_symlink(&meta) || !meta.is_dir() {
                return Err("Paste directory is a link or non-directory".to_string());
            }
        }
    }
    Ok(())
}

pub(crate) fn is_reparse_or_symlink(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return true;
        }
    }
    false
}

fn is_managed_paste_filename(name: &str) -> bool {
    if name.len() > MAX_MANAGED_NAME_LEN {
        return false;
    }
    let Some(stem) = name.strip_suffix(FILE_EXT) else {
        return false;
    };
    !stem.is_empty()
        && stem
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn slice_utf8_prefix(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn short_content_hash(total_len: usize, sample: &[u8]) -> u16 {
    let mut h: u32 = 0x811C_9DC5;
    for b in (total_len as u64).to_le_bytes() {
        h ^= u32::from(b);
        h = h.wrapping_mul(0x0100_0193);
    }
    for &b in sample {
        h ^= u32::from(b);
        h = h.wrapping_mul(0x0100_0193);
    }
    ((h ^ (h >> 16)) & 0xFFFF) as u16
}

fn format_compact_lines(lines: usize) -> String {
    if lines >= 1_000 {
        format!("{}k", (lines + 500) / 1_000)
    } else {
        format!("{}l", lines)
    }
}

fn build_smart_file_name(text: &str, lines: usize, attempt: u32) -> String {
    let sample = slice_utf8_prefix(text, NAME_SCAN_MAX_BYTES);
    let slug = extract_smart_slug(sample);
    let line_tag = format_compact_lines(lines);
    let hash4 = short_content_hash(text.len(), sample.as_bytes());
    if attempt == 0 {
        format!("{}-{}-{:04x}{}", slug, line_tag, hash4, FILE_EXT)
    } else {
        format!(
            "{}-{}-{:04x}-{}{}",
            slug, line_tag, hash4, attempt, FILE_EXT
        )
    }
}

fn extract_smart_slug(sample: &str) -> String {
    let lines: Vec<&str> = sample
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(NAME_SCAN_MAX_LINES)
        .collect();
    if lines.is_empty() {
        return "clip".to_string();
    }

    if let Some(slug) = extract_file_header_slug(&lines) {
        return slug;
    }
    if let Some(slug) = extract_markdown_heading_slug(&lines) {
        return slug;
    }
    if let Some(slug) = extract_error_slug(&lines) {
        return slug;
    }
    if let Some(slug) = extract_code_or_sql_slug(&lines) {
        return slug;
    }
    if let Some(slug) = extract_structured_slug(sample, &lines) {
        return slug;
    }
    for line in &lines {
        let slug = sanitize_slug(line, MAX_SLUG_TOKENS, true);
        if !slug.is_empty() {
            return slug;
        }
    }
    "clip".to_string()
}

fn extract_file_header_slug(lines: &[&str]) -> Option<String> {
    for line in lines.iter().take(10) {
        if let Some(rest) = line.strip_prefix("Repos:") {
            let repo = rest.split('|').next().unwrap_or(rest).trim();
            let slug = sanitize_slug(repo, 2, false);
            if !slug.is_empty() {
                return Some(join_bounded(&[&slug, "context"]));
            }
        }
        let path_part = line
            .strip_prefix("File:")
            .or_else(|| line.strip_prefix("--- File:"))
            .or_else(|| line.strip_prefix("+++ b/"))
            .or_else(|| line.strip_prefix("--- a/"))
            .or_else(|| {
                line.strip_prefix("diff --git a/")
                    .and_then(|s| s.split_whitespace().next())
            });
        if let Some(raw) = path_part {
            let cleaned = raw.trim().trim_end_matches("---").trim();
            let base = cleaned
                .rsplit(['/', '\\'])
                .find(|seg| !seg.is_empty())
                .unwrap_or(cleaned);
            let slug = sanitize_slug(base, 3, false);
            if !slug.is_empty() {
                return Some(slug);
            }
        }
    }
    None
}

fn extract_markdown_heading_slug(lines: &[&str]) -> Option<String> {
    for line in lines.iter().take(10) {
        let trimmed = line.trim_start_matches('#');
        if trimmed.len() < line.len() && trimmed.starts_with(' ') {
            let slug = sanitize_slug(trimmed, MAX_SLUG_TOKENS, true);
            if !slug.is_empty() {
                return Some(slug);
            }
        }
    }
    None
}

fn extract_error_slug(lines: &[&str]) -> Option<String> {
    for line in lines {
        let lower = line.to_ascii_lowercase();
        let is_err = lower.contains("error:")
            || lower.contains("exception:")
            || lower.contains("panicked at")
            || lower.contains("traceback")
            || lower.contains("err_")
            || lower.starts_with("failed");
        if is_err {
            let slug = sanitize_slug(line, MAX_SLUG_TOKENS, true);
            if !slug.is_empty() {
                return Some(slug);
            }
        }
    }
    None
}

fn extract_code_or_sql_slug(lines: &[&str]) -> Option<String> {
    for line in lines {
        let lower = line.to_ascii_lowercase();
        for kw in [
            "create table ",
            "alter table ",
            "drop table ",
            "insert into ",
            "update ",
        ] {
            if let Some(idx) = lower.find(kw) {
                let after = line[idx + kw.len()..]
                    .trim_start()
                    .strip_prefix("if not exists ")
                    .or_else(|| line[idx + kw.len()..].trim_start().strip_prefix("IF NOT EXISTS "))
                    .unwrap_or(line[idx + kw.len()..].trim_start());
                let ident = sanitize_slug(after, 2, false);
                if !ident.is_empty() {
                    return Some(join_bounded(&["sql", &ident]));
                }
            }
        }
        for (prefix, tag) in [
            ("pub async fn ", "fn"),
            ("pub fn ", "fn"),
            ("async fn ", "fn"),
            ("fn ", "fn"),
            ("pub struct ", "struct"),
            ("struct ", "struct"),
            ("pub enum ", "enum"),
            ("enum ", "enum"),
            ("export default function ", "fn"),
            ("export async function ", "fn"),
            ("export function ", "fn"),
            ("async function ", "fn"),
            ("function ", "fn"),
            ("export class ", "class"),
            ("class ", "class"),
            ("export interface ", "iface"),
            ("interface ", "iface"),
            ("def ", "def"),
        ] {
            if let Some(rest) = line.strip_prefix(prefix) {
                let ident = rest
                    .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                    .next()
                    .unwrap_or("");
                let slug = sanitize_slug(ident, 3, false);
                if !slug.is_empty() {
                    return Some(join_bounded(&[tag, &slug]));
                }
            }
        }
    }
    None
}

fn extract_structured_slug(sample: &str, lines: &[&str]) -> Option<String> {
    let first = lines[0];
    let first_lower = first.to_ascii_lowercase();
    if first_lower.starts_with("<!doctype") || first_lower.starts_with("<html") {
        let sample_lower = sample.to_ascii_lowercase();
        if let (Some(a), Some(b)) = (sample_lower.find("<title>"), sample_lower.find("</title>")) {
            if b > a + 7 {
                let slug = sanitize_slug(&sample[a + 7..b], 3, true);
                if !slug.is_empty() {
                    return Some(join_bounded(&["html", &slug]));
                }
            }
        }
        return Some("html-page".to_string());
    }
    if first_lower.starts_with("http://") || first_lower.starts_with("https://") {
        let no_scheme = first.split_once("://").map(|(_, r)| r).unwrap_or(first);
        let no_query = no_scheme.split(['?', '#']).next().unwrap_or(no_scheme);
        let slug = sanitize_slug(no_query, 3, false);
        if !slug.is_empty() {
            return Some(join_bounded(&["url", &slug]));
        }
    }
    if first.starts_with('{') || first.starts_with('[') {
        let mut keys: Vec<String> = Vec::new();
        let bytes = sample.as_bytes();
        let mut i = 0;
        while i < bytes.len() && keys.len() < 3 {
            if bytes[i] == b'"' {
                let start = i + 1;
                let mut j = start;
                while j < bytes.len() && bytes[j] != b'"' && bytes[j] != b'\n' && j - start < 40 {
                    if bytes[j] == b'\\' {
                        j += 2;
                        continue;
                    }
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b'"' {
                    let mut k = j + 1;
                    while k < bytes.len() && bytes[k].is_ascii_whitespace() {
                        k += 1;
                    }
                    if k < bytes.len() && bytes[k] == b':' {
                        let key = sanitize_slug(&sample[start..j], 1, false);
                        if !key.is_empty() && !keys.contains(&key) {
                            keys.push(key);
                        }
                    }
                    i = j + 1;
                    continue;
                }
            }
            i += 1;
        }
        if !keys.is_empty() {
            let mut parts: Vec<&str> = Vec::with_capacity(keys.len() + 1);
            parts.push("json");
            for k in &keys {
                parts.push(k.as_str());
            }
            return Some(join_bounded(&parts));
        }
        return Some("json-data".to_string());
    }
    None
}

fn is_secret_key_label(tok: &str) -> bool {
    matches!(
        tok,
        "password"
            | "passwd"
            | "secret"
            | "token"
            | "apikey"
            | "authorization"
            | "bearer"
            | "privatekey"
            | "credential"
    )
}

fn looks_like_secret_token(raw: &str) -> bool {
    let lower = raw.to_ascii_lowercase();
    for prefix in [
        "aiza", "ghp_", "gho_", "ghu_", "glpat", "xoxb", "xoxp", "eyj", "akia", "sk-", "pk-",
        "mnt_",
    ] {
        if lower.starts_with(prefix) {
            return true;
        }
    }
    if raw.len() >= 20 {
        let has_alpha = raw.bytes().any(|b| b.is_ascii_alphabetic());
        let has_digit = raw.bytes().any(|b| b.is_ascii_digit());
        if has_alpha && has_digit {
            return true;
        }
    }
    false
}

fn is_stopword(tok: &str) -> bool {
    matches!(
        tok,
        "a" | "an"
            | "the"
            | "and"
            | "or"
            | "for"
            | "of"
            | "to"
            | "in"
            | "on"
            | "at"
            | "by"
            | "is"
            | "it"
            | "as"
            | "be"
            | "this"
            | "that"
            | "with"
            | "from"
            | "www"
            | "com"
            | "http"
            | "https"
    )
}

fn is_reserved_windows_name(slug: &str) -> bool {
    matches!(
        slug,
        "con"
            | "prn"
            | "aux"
            | "nul"
            | "com1"
            | "com2"
            | "com3"
            | "com4"
            | "com5"
            | "com6"
            | "com7"
            | "com8"
            | "com9"
            | "lpt1"
            | "lpt2"
            | "lpt3"
            | "lpt4"
            | "lpt5"
            | "lpt6"
            | "lpt7"
            | "lpt8"
            | "lpt9"
    )
}

fn sanitize_slug(raw: &str, max_tokens: usize, drop_stopwords: bool) -> String {
    let mut out_tokens: Vec<String> = Vec::with_capacity(max_tokens);
    let mut skip_next_secret_value = false;

    for chunk in raw.split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-') {
        if chunk.is_empty() {
            continue;
        }
        if looks_like_secret_token(chunk) {
            skip_next_secret_value = false;
            continue;
        }
        // Split underscores/hyphens and camelCase boundaries cleanly.
        let mut sub_tokens: Vec<String> = Vec::new();
        let mut cur = String::new();
        let mut prev_lower = false;
        for ch in chunk.chars() {
            if !ch.is_ascii_alphanumeric() {
                if !cur.is_empty() {
                    sub_tokens.push(std::mem::take(&mut cur));
                }
                prev_lower = false;
                continue;
            }
            if ch.is_ascii_uppercase() && prev_lower && !cur.is_empty() {
                sub_tokens.push(std::mem::take(&mut cur));
            }
            cur.push(ch.to_ascii_lowercase());
            prev_lower = ch.is_ascii_lowercase();
        }
        if !cur.is_empty() {
            sub_tokens.push(cur);
        }

        let joined_chunk_key: String = sub_tokens.concat();
        if is_secret_key_label(&joined_chunk_key) {
            skip_next_secret_value = true;
            continue;
        }
        if skip_next_secret_value {
            skip_next_secret_value = false;
            continue;
        }

        for tok in sub_tokens {
            if tok.len() < 2 || looks_like_secret_token(&tok) {
                continue;
            }
            if drop_stopwords && is_stopword(&tok) {
                continue;
            }
            if out_tokens.last().map(|s| s.as_str()) == Some(tok.as_str()) {
                continue;
            }
            out_tokens.push(tok);
            if out_tokens.len() >= max_tokens {
                break;
            }
        }
        if out_tokens.len() >= max_tokens {
            break;
        }
    }

    let refs: Vec<&str> = out_tokens.iter().map(String::as_str).collect();
    let slug = join_bounded(&refs);
    if slug.is_empty() || is_reserved_windows_name(&slug) {
        String::new()
    } else {
        slug
    }
}

fn join_bounded(parts: &[&str]) -> String {
    let mut out = String::new();
    for part in parts {
        if part.is_empty() {
            continue;
        }
        let add_len = if out.is_empty() {
            part.len()
        } else {
            part.len() + 1
        };
        if out.len() + add_len > MAX_SLUG_CHARS {
            if out.is_empty() {
                out.push_str(&part[..MAX_SLUG_CHARS.min(part.len())]);
            }
            break;
        }
        if !out.is_empty() {
            out.push('-');
        }
        out.push_str(part);
    }
    out.trim_matches('-').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_counts_match_text() {
        assert_eq!(count_lines(""), 0);
        assert_eq!(count_lines("one"), 1);
        assert_eq!(count_lines("a\nb"), 2);
        assert_eq!(count_lines("a\nb\n"), 2);
        assert_eq!(count_lines("a\r\nb\r\n"), 2);
    }

    #[test]
    fn smart_names_identify_distinct_content() {
        assert!(build_smart_file_name("File: src/hook.rs\nfn main() {}", 42, 0)
            .starts_with("hook-rs-42l-"));
        assert!(build_smart_file_name("# Quarterly Revenue Plan\nDetails", 120, 0)
            .starts_with("quarterly-revenue-plan-120l-"));
        assert!(build_smart_file_name("TypeError: cannot read property foo", 15, 0)
            .starts_with("type-error-cannot-read-15l-"));
        assert!(build_smart_file_name("{\"settings\": {}, \"commands\": []}", 80, 0)
            .starts_with("json-settings-commands-80l-"));
        assert!(build_smart_file_name("CREATE TABLE user_orders (id INT);", 12, 0)
            .starts_with("sql-user-orders-12l-"));
    }

    #[test]
    fn smart_names_block_secrets_and_traversal() {
        let secret_name = build_smart_file_name("API_KEY=AIzaSyDummySecretKey1234567890", 1, 0);
        assert!(!secret_name.contains("aiza"));
        assert!(!secret_name.contains("dummy"));
        let evil = build_smart_file_name("File: ../../..\\CON\u{202E}.exe\nhello", 3, 0);
        assert!(is_managed_paste_filename(&evil));
        assert!(!evil.contains(".."));
        assert!(!evil.contains('\\'));
        assert!(!evil.contains('/'));
        assert!(evil.ends_with(".txt"));
    }

    #[test]
    fn cleanup_filter_accepts_legacy_and_smart_names() {
        assert!(is_managed_paste_filename("pasted-12-lines-20261205-081500.txt"));
        assert!(is_managed_paste_filename("hook-rs-42l-3a7f.txt"));
        assert!(!is_managed_paste_filename("notes.md"));
        assert!(!is_managed_paste_filename("User Notes.txt"));
    }

    #[test]
    fn dropfiles_layout_is_valid() {
        let bytes = build_dropfiles_bytes(Path::new("C:\\a.txt"));
        assert_eq!(u32::from_le_bytes(bytes[0..4].try_into().unwrap()), 20);
        assert_eq!(i32::from_le_bytes(bytes[16..20].try_into().unwrap()), 1);
        let units: Vec<u16> = bytes[20..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        let expected: Vec<u16> = "C:\\a.txt\0\0".encode_utf16().collect();
        assert_eq!(units, expected);
    }

    #[test]
    fn fallback_quotes_paths_with_spaces_only() {
        let plain = Path::new("C:\\pastes\\pasted.txt");
        let spaced = Path::new("C:\\My Files\\pasted.txt");
        assert_eq!(
            format_fallback_text(plain, "atpath").as_deref(),
            Some("@C:\\pastes\\pasted.txt")
        );
        assert_eq!(
            format_fallback_text(spaced, "atpath").as_deref(),
            Some("@\"C:\\My Files\\pasted.txt\"")
        );
        assert_eq!(
            format_fallback_text(spaced, "path").as_deref(),
            Some("\"C:\\My Files\\pasted.txt\"")
        );
        assert_eq!(format_fallback_text(plain, "none"), None);
    }
}