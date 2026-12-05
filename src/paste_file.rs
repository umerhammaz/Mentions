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
const FILE_PREFIX: &str = "pasted-";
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

pub fn pastes_dir() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        PathBuf::from(local).join("Mentions").join("pastes")
    } else if let Ok(home) = std::env::var("USERPROFILE") {
        PathBuf::from(home)
            .join("AppData")
            .join("Local")
            .join("Mentions")
            .join("pastes")
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join("mentions-pastes")
    }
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
    let secs = crate::store::now_secs();
    for attempt in 0..MAX_NAME_ATTEMPTS {
        let path = dir.join(build_file_name(lines, secs, attempt));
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
        if !name_str.starts_with(FILE_PREFIX) || !name_str.ends_with(FILE_EXT) {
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

fn ensure_safe_dir(dir: &Path) -> Result<(), String> {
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

fn is_reparse_or_symlink(meta: &fs::Metadata) -> bool {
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

fn build_file_name(lines: usize, utc_secs: u64, attempt: u32) -> String {
    let stamp = format_utc_stamp(utc_secs);
    if attempt == 0 {
        format!("{}{}-lines-{}{}", FILE_PREFIX, lines, stamp, FILE_EXT)
    } else {
        format!(
            "{}{}-lines-{}-{}{}",
            FILE_PREFIX, lines, stamp, attempt, FILE_EXT
        )
    }
}

fn format_utc_stamp(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}",
        year,
        m,
        d,
        rem / 3_600,
        (rem % 3_600) / 60,
        rem % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_stamp_formats_epoch_and_leap_day() {
        assert_eq!(format_utc_stamp(0), "19700101-000000");
        assert_eq!(format_utc_stamp(1_709_164_800), "20240229-000000");
    }

    #[test]
    fn line_counts_match_text() {
        assert_eq!(count_lines(""), 0);
        assert_eq!(count_lines("one"), 1);
        assert_eq!(count_lines("a\nb"), 2);
        assert_eq!(count_lines("a\nb\n"), 2);
        assert_eq!(count_lines("a\r\nb\r\n"), 2);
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