use crate::hook;
use crate::injector::{self, ClipboardSnapshot};
#[cfg(windows)]
use crate::sound::{self, Cue};
use crate::store::AppState;
use crate::suggest::{self, TranslatePopupAction};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

const TRANSLATE_HOST: &str = "google-translate-api-ruddy.vercel.app";
const TRANSLATE_PATH: &str = "/api/translate";
const MAX_SINGLE_CHUNK_UTF16: usize = 5000;
const TARGET_CHUNK_UTF16: usize = 4500;
const HARD_CHUNK_SPLIT_UTF16: usize = 4850;
const MIN_CHUNK_SPLIT_UTF16: usize = 1800;
const MAX_TOTAL_TRANSLATE_UTF16: usize = 30_000;
const MULTI_CHUNK_PACE_MS: u64 = 50;
const MAX_RESPONSE_BYTES: usize = 64 * 1024;
const LRU_MAX_ENTRIES: usize = 64;
const LRU_MAX_BYTES: usize = 512 * 1024;
const LRU_TTL: Duration = Duration::from_secs(600);
const RATE_LIMIT_COOLDOWN: Duration = Duration::from_secs(3);
const TRANSIENT_RETRY_DELAY_MS: u64 = 150;
const DOUBLE_COPY_SETTLE_MS: u64 = 25;
const PILL_INFO_MS: u32 = 1600;
const PILL_ERROR_MS: u32 = 2400;

#[cfg(windows)]
const PASSWORD_VAULT_EXES: &[&str] = &[
    "keepass.exe",
    "keepassxc.exe",
    "1password.exe",
    "bitwarden.exe",
    "dashlane.exe",
    "lastpass.exe",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParsedShortcut {
    Chord {
        ctrl: bool,
        alt: bool,
        shift: bool,
        win: bool,
        vk: u32,
    },
    DoubleCtrlC,
}

#[derive(Clone, Debug)]
pub struct TranslateResult {
    pub translated_text: String,
    pub from: String,
    pub to: String,
    pub cached: bool,
    pub latency_ms: u64,
}

#[derive(Clone)]
struct TranslateJob {
    id: u64,
    target_hwnd: isize,
    last_click: Option<(isize, i32, i32)>,
    input_gen: u64,
    already_copied: bool,
}

#[derive(Clone)]
struct CacheEntry {
    key: (String, String, String),
    translated_text: String,
    detected_from: String,
    stored_at: Instant,
    byte_size: usize,
}

struct LruCache {
    entries: VecDeque<CacheEntry>,
    total_bytes: usize,
}

impl LruCache {
    fn new() -> Self {
        Self {
            entries: VecDeque::with_capacity(LRU_MAX_ENTRIES),
            total_bytes: 0,
        }
    }

    fn get(&mut self, from: &str, to: &str, text: &str) -> Option<(String, String)> {
        let now = Instant::now();
        let pos = self
            .entries
            .iter()
            .position(|e| e.key.0 == from && e.key.1 == to && e.key.2 == text)?;
        let entry = self.entries.remove(pos)?;
        if now.duration_since(entry.stored_at) > LRU_TTL {
            self.total_bytes = self.total_bytes.saturating_sub(entry.byte_size);
            return None;
        }
        let out = (entry.translated_text.clone(), entry.detected_from.clone());
        self.entries.push_front(entry);
        Some(out)
    }

    fn insert(&mut self, from: &str, to: &str, text: &str, translated: &str, detected_from: &str) {
        let byte_size = text.len() + translated.len() + from.len() + to.len() + detected_from.len();
        if byte_size > LRU_MAX_BYTES / 2 {
            return;
        }
        if let Some(pos) = self
            .entries
            .iter()
            .position(|e| e.key.0 == from && e.key.1 == to && e.key.2 == text)
        {
            if let Some(old) = self.entries.remove(pos) {
                self.total_bytes = self.total_bytes.saturating_sub(old.byte_size);
            }
        }
        while self.entries.len() >= LRU_MAX_ENTRIES || self.total_bytes + byte_size > LRU_MAX_BYTES
        {
            let Some(evicted) = self.entries.pop_back() else {
                break;
            };
            self.total_bytes = self.total_bytes.saturating_sub(evicted.byte_size);
        }
        self.total_bytes += byte_size;
        self.entries.push_front(CacheEntry {
            key: (from.to_string(), to.to_string(), text.to_string()),
            translated_text: translated.to_string(),
            detected_from: detected_from.to_string(),
            stored_at: Instant::now(),
            byte_size,
        });
    }
}

static APP_STATE: OnceLock<Arc<Mutex<AppState>>> = OnceLock::new();
static WORKER: OnceLock<Arc<(Mutex<Option<TranslateJob>>, Condvar)>> = OnceLock::new();
static CACHE: OnceLock<Mutex<LruCache>> = OnceLock::new();
static COOLDOWN_UNTIL: OnceLock<Mutex<Option<Instant>>> = OnceLock::new();
static JOB_SEQ: AtomicU64 = AtomicU64::new(0);
static BUSY: AtomicBool = AtomicBool::new(false);

pub fn start_translate_engine(state: Arc<Mutex<AppState>>) {
    let _ = APP_STATE.set(state);
    let _ = CACHE.get_or_init(|| Mutex::new(LruCache::new()));
    let _ = COOLDOWN_UNTIL.get_or_init(|| Mutex::new(None));

    #[cfg(windows)]
    {
        let _ = WORKER.get_or_init(|| {
            let pair = Arc::new((Mutex::new(None), Condvar::new()));
            let worker_pair = Arc::clone(&pair);
            thread::spawn(move || unsafe {
                run_translate_worker(worker_pair);
            });
            pair
        });
    }
}

pub fn is_busy() -> bool {
    BUSY.load(Ordering::Acquire)
}

pub fn is_job_current(job_id: u64) -> bool {
    JOB_SEQ.load(Ordering::Acquire) == job_id
}

pub fn cancel_active_translation() {
    JOB_SEQ.fetch_add(1, Ordering::AcqRel);
    suggest::hide_translate_overlay();
}

pub fn trigger_translate_selection(
    target_hwnd: isize,
    last_click: Option<(isize, i32, i32)>,
    input_gen: u64,
    already_copied: bool,
) {
    #[cfg(windows)]
    {
        let id = JOB_SEQ.fetch_add(1, Ordering::AcqRel) + 1;
        let Some(pair) = WORKER.get() else {
            return;
        };
        let (lock, cvar) = &**pair;
        if let Ok(mut slot) = lock.lock() {
            *slot = Some(TranslateJob {
                id,
                target_hwnd,
                last_click,
                input_gen,
                already_copied,
            });
            cvar.notify_all();
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (target_hwnd, last_click, input_gen, already_copied);
    }
}

pub fn is_valid_mode(mode: &str) -> bool {
    matches!(mode, "smart" | "replace" | "popup")
}

pub fn is_valid_lang_code(code: &str) -> bool {
    let trimmed = code.trim();
    if trimmed == "auto" {
        return true;
    }
    let bytes = trimmed.as_bytes();
    if bytes.len() < 2 || bytes.len() > 10 {
        return false;
    }
    bytes
        .iter()
        .all(|&b| b.is_ascii_alphabetic() || b == b'-')
}

pub fn parse_shortcut(raw: &str) -> Option<ParsedShortcut> {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("DoubleCtrlC")
        || trimmed.eq_ignore_ascii_case("Ctrl+C+C")
    {
        return Some(ParsedShortcut::DoubleCtrlC);
    }

    let mut ctrl = false;
    let mut alt = false;
    let mut shift = false;
    let mut win = false;
    let mut key_vk: Option<u32> = None;

    for part in trimmed.split('+') {
        let token = part.trim();
        if token.is_empty() {
            return None;
        }
        match token.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => ctrl = true,
            "alt" => alt = true,
            "shift" => shift = true,
            "win" | "meta" | "super" => win = true,
            other => {
                if key_vk.is_some() {
                    return None;
                }
                key_vk = parse_key_vk(other);
                key_vk?;
            }
        }
    }

    let vk = key_vk?;
    let is_fn_key = (0x70..=0x87).contains(&vk) || vk == 0x13 || matches!(vk, 0x04 | 0x05 | 0x06);
    let has_primary_mod = ctrl || alt || win;

    // Reject bare printable keys and Shift+<printable> so normal typing/capitals are never broken.
    if !is_fn_key && !has_primary_mod {
        return None;
    }
    // Reject essential clipboard/undo/select-all chords.
    if ctrl && !alt && !shift && !win && matches!(vk, 0x41 | 0x43 | 0x56 | 0x58 | 0x5A) {
        return None;
    }
    // Reject OS-locked combos (Win+L, Ctrl+Alt+Del).
    if (win && !ctrl && !alt && !shift && vk == 0x4C)
        || (ctrl && alt && vk == 0x2E)
    {
        return None;
    }

    Some(ParsedShortcut::Chord {
        ctrl,
        alt,
        shift,
        win,
        vk,
    })
}

pub fn normalize_shortcut(raw: &str) -> Option<String> {
    let parsed = parse_shortcut(raw)?;
    match parsed {
        ParsedShortcut::DoubleCtrlC => Some("DoubleCtrlC".to_string()),
        ParsedShortcut::Chord {
            ctrl,
            alt,
            shift,
            win,
            vk,
        } => {
            let mut parts: Vec<&str> = Vec::with_capacity(5);
            if ctrl {
                parts.push("Ctrl");
            }
            if alt {
                parts.push("Alt");
            }
            if shift {
                parts.push("Shift");
            }
            if win {
                parts.push("Win");
            }
            let key_label = vk_to_label(vk)?;
            let mut out = parts.join("+");
            if !out.is_empty() {
                out.push('+');
            }
            out.push_str(&key_label);
            Some(out)
        }
    }
}

fn parse_key_vk(lower: &str) -> Option<u32> {
    if lower.len() == 1 {
        let b = lower.as_bytes()[0];
        if b.is_ascii_lowercase() {
            return Some((b - b'a' + 0x41) as u32);
        }
        if b.is_ascii_digit() {
            return Some(b as u32);
        }
    }
    if let Some(num) = lower.strip_prefix('f') {
        if let Ok(n) = num.parse::<u32>() {
            if (1..=24).contains(&n) {
                return Some(0x6F + n);
            }
        }
    }
    match lower {
        "space" => Some(0x20),
        "pause" => Some(0x13),
        "insert" | "ins" => Some(0x2D),
        "delete" | "del" => Some(0x2E),
        "mouse3" | "mbutton" | "middleclick" => Some(0x04),
        "mouse4" | "xbutton1" | "mouseback" => Some(0x05),
        "mouse5" | "xbutton2" | "mouseforward" => Some(0x06),
        _ => None,
    }
}

fn vk_to_label(vk: u32) -> Option<String> {
    match vk {
        0x41..=0x5A => Some(((vk as u8) as char).to_string()),
        0x30..=0x39 => Some(((vk as u8) as char).to_string()),
        0x70..=0x87 => Some(format!("F{}", vk - 0x6F)),
        0x20 => Some("Space".to_string()),
        0x13 => Some("Pause".to_string()),
        0x2D => Some("Insert".to_string()),
        0x2E => Some("Delete".to_string()),
        0x04 => Some("Mouse3".to_string()),
        0x05 => Some("Mouse4".to_string()),
        0x06 => Some("Mouse5".to_string()),
        _ => None,
    }
}

fn split_whitespace_frame(raw: &str) -> (&str, &str, &str) {
    let trimmed_start = raw.trim_start();
    let leading_len = raw.len() - trimmed_start.len();
    let core = trimmed_start.trim_end();
    let trailing_start = leading_len + core.len();
    (&raw[..leading_len], core, &raw[trailing_start..])
}

fn is_bidi_override(ch: char) -> bool {
    matches!(ch, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

fn sanitize_translation(source_core: &str, raw_translated: &str) -> String {
    let source_has_newlines = source_core.contains('\n') || source_core.contains('\r');
    let source_has_bidi = source_core.chars().any(is_bidi_override);
    let mut out = String::with_capacity(raw_translated.len());
    let mut prev_was_cr = false;

    for ch in raw_translated.chars() {
        if !source_has_bidi && is_bidi_override(ch) {
            continue;
        }
        if ch == '\r' || ch == '\n' {
            if source_has_newlines {
                out.push(ch);
            } else if !(ch == '\n' && prev_was_cr) {
                out.push(' ');
            }
            prev_was_cr = ch == '\r';
            continue;
        }
        prev_was_cr = false;
        let code = ch as u32;
        if (code < 0x20 && ch != '\t') || code == 0x7F {
            continue;
        }
        out.push(ch);
    }
    out
}

fn is_sentence_terminator(ch: char) -> bool {
    matches!(
        ch,
        '.' | '!' | '?' | '\u{0964}' | '\u{0965}' | '\u{06D4}' | '\u{061F}' | '\u{3002}' | '\u{FF01}' | '\u{FF1F}'
    )
}

fn is_clause_punct(ch: char) -> bool {
    matches!(
        ch,
        ',' | ';' | ':' | '\u{060C}' | '\u{061B}' | '\u{2014}' | '\u{3001}' | '\u{FF0C}' | '\u{FF1B}' | '\u{FF1A}'
    )
}

fn is_combining_mark(ch: char) -> bool {
    let u = ch as u32;
    matches!(
        u,
        0x0300..=0x036F
            | 0x064B..=0x065F
            | 0x0670
            | 0x06D6..=0x06ED
            | 0x0900..=0x0903
            | 0x093A..=0x094F
            | 0x0951..=0x0957
            | 0x0962..=0x0963
            | 0x200C..=0x200D
            | 0xFE00..=0xFE0F
    )
}

fn split_into_chunks(core: &str) -> Vec<(&str, &str)> {
    if core.encode_utf16().count() <= MAX_SINGLE_CHUNK_UTF16 {
        return vec![(core, "")];
    }

    let mut out = Vec::new();
    let mut rem = core;

    while !rem.is_empty() {
        let mut utf16_len = 0usize;
        let mut fits_whole = true;
        let mut best_para: Option<usize> = None;
        let mut best_line: Option<usize> = None;
        let mut best_sent: Option<usize> = None;
        let mut best_clause: Option<usize> = None;
        let mut best_space: Option<usize> = None;
        let mut last_safe_char = 0usize;
        let mut last_any_char = 0usize;
        let mut prev = '\0';

        for (idx, ch) in rem.char_indices() {
            let ch_utf16 = ch.len_utf16();
            if idx > 0 {
                last_any_char = idx;
                if !is_combining_mark(ch) {
                    last_safe_char = idx;
                }
                if utf16_len >= MIN_CHUNK_SPLIT_UTF16 {
                    let prefix = &rem[..idx];
                    if prefix.ends_with("\n\n") || prefix.ends_with("\r\n\r\n") {
                        best_para = Some(idx);
                    }
                    if prev == '\n' {
                        best_line = Some(idx);
                    }
                    if is_sentence_terminator(prev)
                        && (ch.is_whitespace() || matches!(ch, '"' | '\'' | ')' | ']' | '\u{201D}' | '\u{2019}'))
                    {
                        best_sent = Some(idx);
                    }
                    if is_clause_punct(prev) && ch.is_whitespace() {
                        best_clause = Some(idx);
                    }
                    if ch.is_whitespace() && !prev.is_whitespace() {
                        best_space = Some(idx);
                    }
                }
                if utf16_len >= TARGET_CHUNK_UTF16 && (best_para.is_some() || best_line.is_some() || best_sent.is_some()) {
                    fits_whole = false;
                    break;
                }
                if utf16_len + ch_utf16 > HARD_CHUNK_SPLIT_UTF16 {
                    fits_whole = false;
                    break;
                }
            }
            utf16_len += ch_utf16;
            prev = ch;
        }

        if fits_whole && utf16_len <= MAX_SINGLE_CHUNK_UTF16 {
            out.push((rem, ""));
            break;
        }

        let fallback_char = if last_safe_char > 0 { last_safe_char } else { last_any_char };
        let split_at = best_para
            .or(best_line)
            .or(best_sent)
            .or(best_clause)
            .or(best_space)
            .unwrap_or(fallback_char);

        if split_at == 0 {
            out.push((rem, ""));
            break;
        }

        let raw_piece = &rem[..split_at];
        let piece_core = raw_piece.trim_end();
        let after = &rem[split_at..];
        let after_trimmed = after.trim_start();
        let leading_in_after = after.len() - after_trimmed.len();
        let sep = &rem[piece_core.len()..split_at + leading_in_after];

        if !piece_core.is_empty() {
            out.push((piece_core, sep));
        }
        rem = after_trimmed;
    }

    out
}

fn translate_single_chunk(
    chunk_core: &str,
    from: &str,
    to: &str,
) -> Result<(String, String, String, bool), String> {
    if let Some(cache_cell) = CACHE.get() {
        if let Ok(mut cache) = cache_cell.lock() {
            if let Some((cached_core, detected_from)) = cache.get(from, to, chunk_core) {
                return Ok((cached_core, detected_from, to.to_string(), true));
            }
        }
    }

    if let Some(cd_cell) = COOLDOWN_UNTIL.get() {
        if let Ok(guard) = cd_cell.lock() {
            if let Some(until) = *guard {
                if Instant::now() < until {
                    return Err("Rate limited — try again in a moment".to_string());
                }
            }
        }
    }

    let (raw_translated, detected_from, detected_to) =
        call_translate_api_with_retry(chunk_core, from, to)?;
    let clean_core = sanitize_translation(chunk_core, &raw_translated);

    if let Some(cache_cell) = CACHE.get() {
        if let Ok(mut cache) = cache_cell.lock() {
            cache.insert(from, to, chunk_core, &clean_core, &detected_from);
        }
    }

    Ok((clean_core, detected_from, detected_to, false))
}

fn translate_text_with_progress<F>(
    text: &str,
    from: &str,
    to: &str,
    mut on_chunk: F,
) -> Result<TranslateResult, String>
where
    F: FnMut(usize, usize) -> bool,
{
    let started = Instant::now();
    let (leading, core, trailing) = split_whitespace_frame(text);
    if core.is_empty() {
        return Err("No text to translate".to_string());
    }
    let total_utf16 = core.encode_utf16().count();
    if total_utf16 > MAX_TOTAL_TRANSLATE_UTF16 {
        return Err("Selected text exceeds 30,000 characters".to_string());
    }
    if !is_valid_lang_code(from) || !is_valid_lang_code(to) {
        return Err("Invalid language code".to_string());
    }

    let chunks = split_into_chunks(core);
    let total_chunks = chunks.len();
    let mut assembled = String::with_capacity(text.len() + 64);
    assembled.push_str(leading);

    let mut first_from: Option<String> = None;
    let mut final_to = to.to_string();
    let mut all_cached = true;
    let mut uncached_calls = 0usize;

    for (idx, (chunk_core, sep)) in chunks.iter().enumerate() {
        if !on_chunk(idx + 1, total_chunks) {
            return Err("Translation canceled".to_string());
        }
        if uncached_calls >= 2 {
            thread::sleep(Duration::from_millis(MULTI_CHUNK_PACE_MS));
        }
        let (clean_chunk, det_from, det_to, cached) =
            translate_single_chunk(chunk_core, from, to)?;
        if !cached {
            all_cached = false;
            uncached_calls += 1;
        }
        if first_from.is_none() {
            first_from = Some(det_from);
            final_to = det_to;
        }
        assembled.push_str(&clean_chunk);
        if !sep.is_empty() {
            assembled.push_str(sep);
        } else if idx + 1 < total_chunks
            && chunk_core
                .chars()
                .last()
                .is_some_and(|c| is_sentence_terminator(c) || is_clause_punct(c))
        {
            assembled.push(' ');
        }
    }

    assembled.push_str(trailing);

    Ok(TranslateResult {
        translated_text: assembled,
        from: first_from.unwrap_or_else(|| from.to_string()),
        to: final_to,
        cached: all_cached,
        latency_ms: started.elapsed().as_millis() as u64,
    })
}

pub fn translate_text_sync(text: &str, from: &str, to: &str) -> Result<TranslateResult, String> {
    translate_text_with_progress(text, from, to, |_, _| true)
}

fn call_translate_api_with_retry(
    text: &str,
    from: &str,
    to: &str,
) -> Result<(String, String, String), String> {
    match call_translate_api_once(text, from, to) {
        Ok(res) => Ok(res),
        Err(ApiCallError::Transient(msg)) => {
            thread::sleep(Duration::from_millis(TRANSIENT_RETRY_DELAY_MS));
            call_translate_api_once(text, from, to).map_err(|e| e.into_message(msg))
        }
        Err(ApiCallError::RateLimited) => {
            if let Some(cd_cell) = COOLDOWN_UNTIL.get() {
                if let Ok(mut guard) = cd_cell.lock() {
                    *guard = Some(Instant::now() + RATE_LIMIT_COOLDOWN);
                }
            }
            Err("Rate limited — try again shortly".to_string())
        }
        Err(ApiCallError::Fatal(msg)) => Err(msg),
    }
}

enum ApiCallError {
    Transient(String),
    RateLimited,
    Fatal(String),
}

impl ApiCallError {
    fn into_message(self, fallback: String) -> String {
        match self {
            ApiCallError::Transient(m) | ApiCallError::Fatal(m) => m,
            ApiCallError::RateLimited => {
                if let Some(cd_cell) = COOLDOWN_UNTIL.get() {
                    if let Ok(mut guard) = cd_cell.lock() {
                        *guard = Some(Instant::now() + RATE_LIMIT_COOLDOWN);
                    }
                }
                let _ = fallback;
                "Rate limited — try again shortly".to_string()
            }
        }
    }
}

#[cfg(windows)]
struct SharedWinHttpSession(*mut core::ffi::c_void);

#[cfg(windows)]
unsafe impl Send for SharedWinHttpSession {}
#[cfg(windows)]
unsafe impl Sync for SharedWinHttpSession {}

#[cfg(windows)]
static WINHTTP_SESSION: OnceLock<SharedWinHttpSession> = OnceLock::new();

#[cfg(windows)]
struct WinHttpHandle(*mut core::ffi::c_void);

#[cfg(windows)]
impl Drop for WinHttpHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                windows_sys::Win32::Networking::WinHttp::WinHttpCloseHandle(self.0);
            }
        }
    }
}

#[cfg(windows)]
fn get_shared_session() -> Result<*mut core::ffi::c_void, ApiCallError> {
    use windows_sys::Win32::Networking::WinHttp::{
        WinHttpOpen, WinHttpSetTimeouts, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
    };

    if let Some(s) = WINHTTP_SESSION.get() {
        if !s.0.is_null() {
            return Ok(s.0);
        }
    }

    let agent: Vec<u16> = format!("Mentions-Daemon/{}\0", env!("CARGO_PKG_VERSION"))
        .encode_utf16()
        .collect();
    let ptr = unsafe {
        let h = WinHttpOpen(
            agent.as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            std::ptr::null(),
            std::ptr::null(),
            0,
        );
        if !h.is_null() {
            WinHttpSetTimeouts(h, 3_000, 4_000, 5_000, 8_000);
        }
        h
    };
    if ptr.is_null() {
        return Err(ApiCallError::Fatal("Could not open network session".to_string()));
    }
    let _ = WINHTTP_SESSION.set(SharedWinHttpSession(ptr));
    Ok(WINHTTP_SESSION.get().map(|s| s.0).unwrap_or(ptr))
}

#[cfg(windows)]
fn call_translate_api_once(
    text: &str,
    from: &str,
    to: &str,
) -> Result<(String, String, String), ApiCallError> {
    use windows_sys::Win32::Networking::WinHttp::{
        WinHttpConnect, WinHttpOpenRequest, WinHttpQueryDataAvailable, WinHttpQueryHeaders,
        WinHttpQueryOption, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
        WinHttpSetOption, INTERNET_DEFAULT_HTTPS_PORT, WINHTTP_FLAG_SECURE, WINHTTP_OPTION_URL,
        WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
    };

    const WINHTTP_OPTION_REDIRECT_POLICY: u32 = 88;
    const WINHTTP_OPTION_REDIRECT_POLICY_NEVER: u32 = 0;

    let session = get_shared_session()?;
    let payload = json!({ "text": text, "from": from, "to": to }).to_string();
    let body_bytes = payload.as_bytes();

    let host_w: Vec<u16> = format!("{}\0", TRANSLATE_HOST).encode_utf16().collect();
    let path_w: Vec<u16> = format!("{}\0", TRANSLATE_PATH).encode_utf16().collect();
    let verb_w: Vec<u16> = "POST\0".encode_utf16().collect();
    let headers_w: Vec<u16> = "Content-Type: application/json\r\nAccept: application/json\r\n\0"
        .encode_utf16()
        .collect();

    let (status, resp_bytes) = unsafe {
        let conn = WinHttpHandle(WinHttpConnect(
            session,
            host_w.as_ptr(),
            INTERNET_DEFAULT_HTTPS_PORT,
            0,
        ));
        if conn.0.is_null() {
            return Err(ApiCallError::Transient("Could not reach translation service".to_string()));
        }

        let req = WinHttpHandle(WinHttpOpenRequest(
            conn.0,
            verb_w.as_ptr(),
            path_w.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        ));
        if req.0.is_null() {
            return Err(ApiCallError::Fatal("Could not build translation request".to_string()));
        }

        let no_redirect: u32 = WINHTTP_OPTION_REDIRECT_POLICY_NEVER;
        let _ = WinHttpSetOption(
            req.0,
            WINHTTP_OPTION_REDIRECT_POLICY,
            (&no_redirect as *const u32).cast(),
            std::mem::size_of::<u32>() as u32,
        );

        let sent = WinHttpSendRequest(
            req.0,
            headers_w.as_ptr(),
            (headers_w.len() - 1) as u32,
            body_bytes.as_ptr().cast(),
            body_bytes.len() as u32,
            body_bytes.len() as u32,
            0,
        );
        if sent == 0 {
            return Err(ApiCallError::Transient("Translation request failed (offline?)".to_string()));
        }
        if WinHttpReceiveResponse(req.0, std::ptr::null_mut()) == 0 {
            return Err(ApiCallError::Transient("No response from translation service".to_string()));
        }

        let mut final_url = [0u16; 512];
        let mut url_bytes = (final_url.len() * 2) as u32;
        if WinHttpQueryOption(
            req.0,
            WINHTTP_OPTION_URL,
            final_url.as_mut_ptr().cast(),
            &mut url_bytes,
        ) != 0
        {
            let chars = (url_bytes as usize / 2).min(final_url.len());
            let resolved = String::from_utf16_lossy(&final_url[..chars]);
            let expected_prefix = format!("https://{}/", TRANSLATE_HOST);
            if !resolved.trim_end_matches('\0').starts_with(&expected_prefix) {
                return Err(ApiCallError::Fatal("Blocked unexpected redirect".to_string()));
            }
        }

        let mut status: u32 = 0;
        let mut status_len: u32 = 4;
        if WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            std::ptr::null(),
            (&mut status as *mut u32).cast(),
            &mut status_len,
            std::ptr::null_mut(),
        ) == 0
        {
            return Err(ApiCallError::Transient("Invalid translation response".to_string()));
        }

        let mut out = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            let mut avail: u32 = 0;
            if WinHttpQueryDataAvailable(req.0, &mut avail) == 0 {
                return Err(ApiCallError::Transient("Interrupted reading response".to_string()));
            }
            if avail == 0 {
                break;
            }
            let to_read = (avail as usize).min(chunk.len()) as u32;
            let mut read: u32 = 0;
            if WinHttpReadData(req.0, chunk.as_mut_ptr().cast(), to_read, &mut read) == 0 {
                return Err(ApiCallError::Transient("Failed reading translation data".to_string()));
            }
            if read == 0 {
                break;
            }
            if out.len() + read as usize > MAX_RESPONSE_BYTES {
                return Err(ApiCallError::Fatal("Translation response exceeded safety limit".to_string()));
            }
            out.extend_from_slice(&chunk[..read as usize]);
        }

        (status, out)
    };

    let parsed: Option<Value> = serde_json::from_slice(&resp_bytes).ok();

    if status == 429 {
        return Err(ApiCallError::RateLimited);
    }
    if status == 502 || status == 503 || status == 504 {
        return Err(ApiCallError::Transient(format!(
            "Translation service busy (HTTP {})",
            status
        )));
    }
    if status != 200 {
        let api_err = parsed
            .as_ref()
            .and_then(|v| v.get("error"))
            .and_then(|e| e.as_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("Translation failed (HTTP {})", status));
        return Err(ApiCallError::Fatal(api_err));
    }

    let Some(val) = parsed else {
        return Err(ApiCallError::Fatal("Invalid translation JSON".to_string()));
    };
    let Some(translated) = val.get("translatedText").and_then(|v| v.as_str()) else {
        return Err(ApiCallError::Fatal("Missing translated text in response".to_string()));
    };
    let detected_from = val
        .get("from")
        .and_then(|v| v.as_str())
        .unwrap_or(from)
        .to_string();
    let detected_to = val
        .get("to")
        .and_then(|v| v.as_str())
        .unwrap_or(to)
        .to_string();

    Ok((translated.to_string(), detected_from, detected_to))
}

#[cfg(not(windows))]
fn call_translate_api_once(
    _text: &str,
    _from: &str,
    _to: &str,
) -> Result<(String, String, String), ApiCallError> {
    Err(ApiCallError::Fatal("Windows-only WinHTTP transport".to_string()))
}

#[cfg(windows)]
pub(crate) unsafe fn is_password_vault_window(target_hwnd: isize) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, HWND};
    use windows_sys::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;

    if target_hwnd == 0 {
        return false;
    }
    let mut pid: u32 = 0;
    GetWindowThreadProcessId(target_hwnd as HWND, &mut pid);
    if pid == 0 {
        return false;
    }
    let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
    if handle.is_null() {
        return false;
    }
    let mut buf = [0u16; 260];
    let mut len = buf.len() as u32;
    let ok = QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut len) != 0;
    CloseHandle(handle);
    if !ok || len == 0 {
        return false;
    }
    let full = String::from_utf16_lossy(&buf[..len as usize]);
    let exe_name = full
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    PASSWORD_VAULT_EXES.iter().any(|&v| v == exe_name)
}

#[cfg(windows)]
struct BusyReset;

#[cfg(windows)]
impl Drop for BusyReset {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::Release);
    }
}

#[cfg(windows)]
unsafe fn run_translate_worker(pair: Arc<(Mutex<Option<TranslateJob>>, Condvar)>) {
    use windows_sys::Win32::System::Com::{
        CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED,
    };

    let _ = CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
    let (lock, cvar) = &*pair;

    'worker: loop {
        let job = {
            let mut slot = match lock.lock() {
                Ok(g) => g,
                Err(_) => break 'worker,
            };
            while slot.is_none() {
                slot = match cvar.wait(slot) {
                    Ok(g) => g,
                    Err(_) => break 'worker,
                };
            }
            slot.take()
        };

        let Some(job) = job else {
            continue;
        };

        if !is_job_current(job.id) {
            continue;
        }

        BUSY.store(true, Ordering::Release);
        let _busy_guard = BusyReset;
        process_translate_job(job);
    }

    CoUninitialize();
}

#[cfg(windows)]
fn load_translate_prefs() -> (bool, String, String, bool, bool) {
    APP_STATE
        .get()
        .and_then(|s| s.lock().ok())
        .map(|s| {
            (
                !s.settings.paused && s.settings.translate_enabled,
                s.settings.translate_target_lang.clone(),
                s.settings.translate_mode.clone(),
                s.settings.restore_clipboard,
                s.settings.translate_show_feedback,
            )
        })
        .unwrap_or((false, "en".to_string(), "smart".to_string(), true, true))
}

#[cfg(windows)]
fn restore_if_captured(snapshot: Option<ClipboardSnapshot>, seq_after_copy: Option<u32>) {
    if let (Some(snap), Some(seq)) = (snapshot, seq_after_copy) {
        injector::restore_clipboard_if_unchanged(snap, seq);
    }
}

#[cfg(windows)]
unsafe fn process_translate_job(job: TranslateJob) {
    let (enabled, target_lang, mode, restore_clipboard, show_feedback) = load_translate_prefs();
    if !enabled || job.target_hwnd == 0 {
        return;
    }

    if is_password_vault_window(job.target_hwnd) {
        sound::play(Cue::Error);
        if show_feedback {
            suggest::show_translate_pill(
                "Translation blocked in password manager",
                job.target_hwnd,
                job.last_click,
                None,
                PILL_ERROR_MS,
            );
        }
        return;
    }

    let focus_hwnd = injector::focused_window_for(job.target_hwnd);
    let probe = suggest::probe_focused_selection(job.target_hwnd, job.last_click, true);
    if probe.is_password {
        sound::play(Cue::Error);
        if show_feedback {
            suggest::show_translate_pill(
                "Translation blocked in password field",
                job.target_hwnd,
                job.last_click,
                probe.anchor,
                PILL_ERROR_MS,
            );
        }
        return;
    }

    let is_terminal = injector::is_terminal_window(job.target_hwnd);
    let mut captured_text: Option<String> = None;
    let mut original_snapshot: Option<ClipboardSnapshot> = None;
    let mut seq_after_copy: Option<u32> = None;

    if job.already_copied {
        thread::sleep(Duration::from_millis(DOUBLE_COPY_SETTLE_MS));
        match injector::read_current_clipboard_selection(job.target_hwnd, restore_clipboard) {
            Ok(Some(cap)) => {
                captured_text = Some(cap.text);
                original_snapshot = cap.snapshot;
                seq_after_copy = cap.seq_after_copy;
            }
            Ok(None) => {}
            Err(msg) => {
                if show_feedback {
                    suggest::show_translate_pill(&msg, job.target_hwnd, job.last_click, probe.anchor, PILL_ERROR_MS);
                }
                return;
            }
        }
    } else if let Some(uia_text) = probe.selected_text.filter(|t| !t.trim().is_empty()) {
        captured_text = Some(uia_text);
    } else {
        match injector::capture_selection_sync(job.target_hwnd, is_terminal, restore_clipboard) {
            Ok(Some(cap)) => {
                captured_text = Some(cap.text);
                original_snapshot = cap.snapshot;
                seq_after_copy = cap.seq_after_copy;
            }
            Ok(None) => {}
            Err(msg) => {
                if show_feedback {
                    suggest::show_translate_pill(&msg, job.target_hwnd, job.last_click, probe.anchor, PILL_ERROR_MS);
                }
                return;
            }
        }
    }

    let Some(raw_text) = captured_text else {
        if show_feedback && is_job_current(job.id) {
            suggest::show_translate_pill(
                "No text selected",
                job.target_hwnd,
                job.last_click,
                probe.anchor,
                PILL_INFO_MS,
            );
        }
        return;
    };

    let (_, core, _) = split_whitespace_frame(&raw_text);
    if core.is_empty() {
        restore_if_captured(original_snapshot, seq_after_copy);
        return;
    }

    if core.encode_utf16().count() > MAX_TOTAL_TRANSLATE_UTF16 {
        restore_if_captured(original_snapshot, seq_after_copy);
        if show_feedback && is_job_current(job.id) {
            suggest::show_translate_pill(
                "Selection exceeds 30,000 characters",
                job.target_hwnd,
                job.last_click,
                probe.anchor,
                PILL_ERROR_MS,
            );
        }
        return;
    }

    if !is_job_current(job.id) || hook::input_generation() != job.input_gen {
        restore_if_captured(original_snapshot, seq_after_copy);
        return;
    }

    if show_feedback {
        suggest::show_translate_loading_delayed(job.id, job.target_hwnd, job.last_click, probe.anchor);
    }

    let result = match translate_text_with_progress(&raw_text, "auto", &target_lang, |idx, total| {
        if !is_job_current(job.id) || hook::input_generation() != job.input_gen {
            return false;
        }
        if show_feedback && total > 1 {
            suggest::show_translate_pill(
                &format!("Translating ({}/{})...", idx, total),
                job.target_hwnd,
                job.last_click,
                probe.anchor,
                0,
            );
        }
        true
    }) {
        Ok(r) => r,
        Err(err_msg) => {
            suggest::hide_translate_overlay();
            restore_if_captured(original_snapshot, seq_after_copy);
            if is_job_current(job.id) && err_msg != "Translation canceled" {
                sound::play(Cue::Error);
            }
            if show_feedback && is_job_current(job.id) && err_msg != "Translation canceled" {
                suggest::show_translate_pill(
                    &err_msg,
                    job.target_hwnd,
                    job.last_click,
                    probe.anchor,
                    PILL_ERROR_MS,
                );
            }
            return;
        }
    };

    if !is_job_current(job.id) {
        suggest::hide_translate_overlay();
        restore_if_captured(original_snapshot, seq_after_copy);
        return;
    }

    let (_, translated_core, _) = split_whitespace_frame(&result.translated_text);
    if result.from.eq_ignore_ascii_case(&result.to) && translated_core == core {
        suggest::hide_translate_overlay();
        restore_if_captured(original_snapshot, seq_after_copy);
        if show_feedback {
            suggest::show_translate_pill(
                &format!("Already in {}", result.to.to_ascii_uppercase()),
                job.target_hwnd,
                job.last_click,
                probe.anchor,
                PILL_INFO_MS,
            );
        }
        return;
    }

    let same_context = injector::is_same_target_window_pub(job.target_hwnd)
        && injector::focused_window_for(job.target_hwnd) == focus_hwnd
        && hook::input_generation() == job.input_gen;

    if !same_context {
        suggest::hide_translate_overlay();
        restore_if_captured(original_snapshot, seq_after_copy);
        return;
    }

    let use_popup = mode == "popup" || (mode == "smart" && probe.is_read_only);
    let badge = format!(
        "{} → {}",
        result.from.to_ascii_uppercase(),
        result.to.to_ascii_uppercase()
    );

    if use_popup {
        restore_if_captured(original_snapshot, seq_after_copy);
        let can_replace = !probe.is_read_only;
        sound::play(Cue::ActionTick);
        suggest::show_translate_popup(
            &badge,
            &result.translated_text,
            job.target_hwnd,
            job.last_click,
            probe.anchor,
            if can_replace {
                Some(TranslatePopupAction {
                    target_hwnd: job.target_hwnd,
                    expected_focus_hwnd: focus_hwnd,
                    use_shift_insert: is_terminal,
                    restore_clipboard,
                })
            } else {
                None
            },
        );
        return;
    }

    suggest::hide_translate_overlay();
    let replaced = injector::replace_selection_sync(
        job.id,
        result.translated_text,
        job.target_hwnd,
        focus_hwnd,
        job.input_gen,
        is_terminal,
        restore_clipboard,
        original_snapshot,
        seq_after_copy,
    );

    if replaced && is_job_current(job.id) {
        sound::play(Cue::ActionTick);
        if show_feedback {
            suggest::show_translate_pill(&badge, job.target_hwnd, job.last_click, probe.anchor, PILL_INFO_MS);
        }
    }
}