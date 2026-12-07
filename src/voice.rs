use crate::store::{self, AppState};
use crate::translate::{self, ParsedShortcut};
#[cfg(windows)]
use crate::injector;
#[cfg(windows)]
use crate::server::base64_encode;
#[cfg(windows)]
use crate::sound::{self, Cue};
#[cfg(windows)]
use crate::store::compact_preview;
#[cfg(windows)]
use crate::suggest::{self, TranslatePopupAction};
#[cfg(windows)]
use serde_json::{json, Value};
#[cfg(windows)]
use std::sync::atomic::AtomicIsize;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
#[cfg(windows)]
use std::sync::mpsc;
#[cfg(windows)]
use std::thread;
use std::time::{Duration, Instant};

#[cfg(windows)]
const GEMINI_HOST: &str = "generativelanguage.googleapis.com";
#[cfg(windows)]
const GEMINI_WS_PATH: &str =
    "/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent";
pub const MIN_SILENCE_RMS: u32 = 20;
pub const MAX_SILENCE_RMS: u32 = 1_500;
pub const MAX_TAIL_PAD_MS: u32 = 600;
const MAX_CUSTOM_PROMPT_CHARS: usize = 2_000;
#[cfg(windows)]
pub(crate) const DEFAULT_GEMINI_MODEL: &str = "gemini-4-live";

#[cfg(windows)]
const SAMPLE_RATE: u32 = 16_000;
#[cfg(windows)]
const CHANNELS: u16 = 1;
#[cfg(windows)]
const BITS_PER_SAMPLE: u16 = 16;
#[cfg(windows)]
const CHUNK_BYTES: usize = 3_200; // 100ms @ 16kHz 16-bit mono
#[cfg(windows)]
const RING_BUFFERS: usize = 4;
#[cfg(windows)]
const MIN_RECORD_BYTES: usize = 8_000; // 250ms minimum speech window
#[cfg(windows)]
const SOFT_SPLIT_SPEECH_BYTES: usize = 1_440_000; // 45s active speech -> split on 600ms pause
#[cfg(windows)]
const BREATH_SPLIT_SPEECH_BYTES: usize = 2_080_000; // 65s active speech -> split on 300ms breath
#[cfg(windows)]
const HARD_SPLIT_SPEECH_BYTES: usize = 2_400_000; // 75s active speech -> forced segment split
#[cfg(windows)]
const MAX_SILENCE_CHUNKS: usize = 6; // trim >600ms dead air while keeping 200ms pads
#[cfg(windows)]
const BREATH_SILENCE_CHUNKS: usize = 3;
#[cfg(windows)]
const DEAD_SILENCE_STOP_CHUNKS: usize = 450; // 45s dead silence -> forgotten-mic auto-stop
#[cfg(windows)]
const MAX_SESSION_SECS: u64 = 600; // 10 min hard session cap
#[cfg(windows)]
const MAX_SEGMENTS: usize = 15;
#[cfg(windows)]
const MAX_PENDING_BYTES: usize = 2 * 1024 * 1024;
#[cfg(windows)]
const MEDIA_PAUSE_TIMEOUT_MS: u64 = 450;
#[cfg(windows)]
const AUDIO_PEAK_THRESHOLD: f32 = 0.0005;
#[cfg(windows)]
const WM_APPCOMMAND: u32 = 0x0319;
#[cfg(windows)]
const APPCOMMAND_MEDIA_PLAY_PAUSE: usize = 14;
#[cfg(windows)]
const APPCOMMAND_MEDIA_PLAY: usize = 46;
#[cfg(windows)]
const APPCOMMAND_MEDIA_PAUSE: usize = 47;
#[cfg(windows)]
const APP_CMD_TIMEOUT_MS: u32 = 120;
#[cfg(windows)]
const CONNECT_TIMEOUT_MS: i32 = 4_000;
#[cfg(windows)]
const RECEIVE_TIMEOUT_MS: i32 = 12_000;
#[cfg(windows)]
const MAX_WS_MESSAGE_BYTES: usize = 512 * 1024;
#[cfg(windows)]
const RATE_LIMIT_COOLDOWN: Duration = Duration::from_secs(3);
#[cfg(windows)]
const PILL_INFO_MS: u32 = 1_600;
#[cfg(windows)]
const PILL_ERROR_MS: u32 = 2_600;

#[cfg(windows)]
#[derive(Clone)]
struct VoiceJob {
    id: u64,
    target_hwnd: isize,
    last_click: Option<(isize, i32, i32)>,
    start_input_gen: u64,
}

#[cfg(windows)]
#[derive(Clone)]
struct VoiceConfig {
    target_lang: String,
    output_format: String,
    mode: String,
    show_feedback: bool,
    restore_clipboard: bool,
    model: String,
    thinking_level: String,
    temperature: f32,
    custom_prompt: String,
    override_prompt: bool,
    silence_rms: u32,
    tail_pad_ms: u32,
    pause_media: bool,
}

#[cfg(windows)]
enum MediaCmd {
    Pause(mpsc::SyncSender<bool>),
    Resume,
}

static APP_STATE: OnceLock<Arc<Mutex<AppState>>> = OnceLock::new();
#[cfg(windows)]
static WORKER: OnceLock<Arc<(Mutex<Option<VoiceJob>>, Condvar)>> = OnceLock::new();
static COOLDOWN_UNTIL: OnceLock<Mutex<Option<Instant>>> = OnceLock::new();
#[cfg(windows)]
static ACTIVE_WS: OnceLock<Mutex<Vec<isize>>> = OnceLock::new();
#[cfg(windows)]
static MEDIA_TX: OnceLock<mpsc::Sender<MediaCmd>> = OnceLock::new();

static JOB_SEQ: AtomicU64 = AtomicU64::new(0);
static FINISH_INPUT_GEN: AtomicU64 = AtomicU64::new(0);
static RECORDING: AtomicBool = AtomicBool::new(false);
static STOP_REQUESTED: AtomicBool = AtomicBool::new(false);
static BUSY: AtomicBool = AtomicBool::new(false);

pub fn start_voice_engine(state: Arc<Mutex<AppState>>) {
    let _ = APP_STATE.set(state);
    let _ = COOLDOWN_UNTIL.get_or_init(|| Mutex::new(None));
    #[cfg(windows)]
    {
        let _ = ACTIVE_WS.get_or_init(|| Mutex::new(Vec::new()));
        let _ = WORKER.get_or_init(|| {
            let pair = Arc::new((Mutex::new(None), Condvar::new()));
            let worker_pair = Arc::clone(&pair);
            thread::spawn(move || unsafe {
                run_voice_worker(worker_pair);
            });
            pair
        });
    }
}

pub fn recover_muted_sessions() {
    #[cfg(windows)]
    {
        let ids = read_muted_journal();
        if ids.is_empty() {
            return;
        }
        unsafe {
            use windows_sys::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
            let _ = CoInitializeEx(std::ptr::null(), COINIT_MULTITHREADED as u32);
            unmute_wasapi_sessions(&ids);
        }
        clear_muted_journal();
    }
}

pub fn is_busy() -> bool {
    BUSY.load(Ordering::Acquire)
}

pub fn is_recording() -> bool {
    RECORDING.load(Ordering::Acquire)
}

pub fn is_valid_trigger_mode(mode: &str) -> bool {
    matches!(mode, "smart" | "hold" | "toggle")
}

pub fn is_valid_output_format(fmt: &str) -> bool {
    matches!(fmt, "english" | "roman_urdu" | "both")
}

pub fn is_valid_thinking_level(level: &str) -> bool {
    matches!(level, "minimal" | "low" | "medium" | "high")
}

pub fn normalize_model_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix("models/")
        .or_else(|| trimmed.strip_prefix("MODELS/"))
        .unwrap_or(trimmed);
    let lower = stripped.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    if bytes.len() < 3 || bytes.len() > 64 || lower.contains("..") {
        return None;
    }
    if bytes.first() == Some(&b'.') || bytes.last() == Some(&b'.') {
        return None;
    }
    if bytes
        .iter()
        .all(|&b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_' | b'.'))
    {
        Some(lower)
    } else {
        None
    }
}

fn is_bidi_override(ch: char) -> bool {
    matches!(ch, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

pub fn sanitize_custom_prompt(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(MAX_CUSTOM_PROMPT_CHARS));
    let mut count = 0usize;
    for ch in raw.chars() {
        if count >= MAX_CUSTOM_PROMPT_CHARS {
            break;
        }
        if is_bidi_override(ch) {
            continue;
        }
        let code = ch as u32;
        if (code < 0x20 && ch != '\n' && ch != '\t') || code == 0x7F {
            continue;
        }
        out.push(ch);
        count += 1;
    }
    out.trim().to_string()
}

pub fn parse_voice_shortcut(raw: &str) -> Option<ParsedShortcut> {
    match translate::parse_shortcut(raw)? {
        chord @ ParsedShortcut::Chord { .. } => Some(chord),
        ParsedShortcut::DoubleCtrlC => None,
    }
}

pub fn normalize_voice_shortcut(raw: &str) -> Option<String> {
    let _ = parse_voice_shortcut(raw)?;
    translate::normalize_shortcut(raw)
}

pub fn start_recording(target_hwnd: isize, last_click: Option<(isize, i32, i32)>, input_gen: u64) {
    #[cfg(windows)]
    {
        let id = JOB_SEQ.fetch_add(1, Ordering::AcqRel) + 1;
        STOP_REQUESTED.store(false, Ordering::Release);
        FINISH_INPUT_GEN.store(input_gen, Ordering::Release);
        abort_active_ws();
        let Some(pair) = WORKER.get() else {
            return;
        };
        let (lock, cvar) = &**pair;
        if let Ok(mut slot) = lock.lock() {
            *slot = Some(VoiceJob {
                id,
                target_hwnd,
                last_click,
                start_input_gen: input_gen,
            });
            cvar.notify_all();
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (target_hwnd, last_click, input_gen);
    }
}

pub fn stop_recording(input_gen: u64) {
    FINISH_INPUT_GEN.store(input_gen, Ordering::Release);
    STOP_REQUESTED.store(true, Ordering::Release);
}

pub fn cancel_active() {
    JOB_SEQ.fetch_add(1, Ordering::AcqRel);
    STOP_REQUESTED.store(true, Ordering::Release);
    RECORDING.store(false, Ordering::Release);
    #[cfg(windows)]
    {
        abort_active_ws();
        suggest::hide_translate_overlay();
    }
}

#[cfg(windows)]
pub fn test_connection_sync() -> Result<(String, u64), String> {
    let api_key = store::load_gemini_api_key()
        .ok_or_else(|| "No Gemini API key saved yet.".to_string())?;
    let cfg = read_voice_config();
    let started = Instant::now();
    let mut ws = WinHttpWs::connect(&api_key, false)?;
    ws.send_text(&build_setup_message(&cfg).to_string())?;
    wait_setup_complete(&mut ws)?;
    ws.close_clean();
    Ok((cfg.model, started.elapsed().as_millis() as u64))
}

#[cfg(not(windows))]
pub fn test_connection_sync() -> Result<(String, u64), String> {
    Err("Voice dictation requires Windows.".to_string())
}

#[cfg(windows)]
fn is_job_current(job_id: u64) -> bool {
    JOB_SEQ.load(Ordering::Acquire) == job_id
}

#[cfg(windows)]
fn read_voice_config() -> VoiceConfig {
    let Some(cell) = APP_STATE.get() else {
        return VoiceConfig {
            target_lang: "en".to_string(),
            output_format: "english".to_string(),
            mode: "smart".to_string(),
            show_feedback: true,
            restore_clipboard: true,
            model: DEFAULT_GEMINI_MODEL.to_string(),
            thinking_level: "minimal".to_string(),
            temperature: 0.1,
            custom_prompt: String::new(),
            override_prompt: false,
            silence_rms: 140,
            tail_pad_ms: 180,
            pause_media: true,
        };
    };
    let s = cell.lock().unwrap();
    let model = normalize_model_id(&s.settings.voice_model)
        .unwrap_or_else(|| DEFAULT_GEMINI_MODEL.to_string());
    let thinking_level = {
        let lower = s.settings.voice_thinking_level.trim().to_ascii_lowercase();
        if is_valid_thinking_level(&lower) {
            lower
        } else {
            "minimal".to_string()
        }
    };
    let temperature = if s.settings.voice_temperature.is_finite() {
        s.settings.voice_temperature.clamp(0.0, 1.0)
    } else {
        0.1
    };
    VoiceConfig {
        target_lang: s.settings.voice_target_lang.clone(),
        output_format: s.settings.voice_output_format.clone(),
        mode: s.settings.voice_mode.clone(),
        show_feedback: s.settings.voice_show_feedback,
        restore_clipboard: s.settings.restore_clipboard,
        model,
        thinking_level,
        temperature,
        custom_prompt: sanitize_custom_prompt(&s.settings.voice_custom_prompt),
        override_prompt: s.settings.voice_override_prompt,
        silence_rms: s
            .settings
            .voice_silence_rms
            .clamp(MIN_SILENCE_RMS, MAX_SILENCE_RMS),
        tail_pad_ms: s.settings.voice_tail_pad_ms.min(MAX_TAIL_PAD_MS),
        pause_media: s.settings.voice_pause_media,
    }
}

#[cfg(windows)]
fn in_cooldown() -> bool {
    COOLDOWN_UNTIL
        .get()
        .and_then(|m| m.lock().ok())
        .and_then(|g| *g)
        .is_some_and(|until| Instant::now() < until)
}

#[cfg(windows)]
fn set_cooldown() {
    if let Some(m) = COOLDOWN_UNTIL.get() {
        if let Ok(mut g) = m.lock() {
            *g = Some(Instant::now() + RATE_LIMIT_COOLDOWN);
        }
    }
}

#[cfg(windows)]
fn abort_active_ws() {
    use windows_sys::Win32::Networking::WinHttp::WinHttpCloseHandle;

    let Some(cell) = ACTIVE_WS.get() else {
        return;
    };
    let handles: Vec<isize> = cell
        .lock()
        .ok()
        .map(|mut g| g.drain(..).collect())
        .unwrap_or_default();
    for raw in handles {
        unsafe {
            WinHttpCloseHandle(raw as *mut core::ffi::c_void);
        }
    }
}

#[cfg(windows)]
fn media_channel() -> &'static mpsc::Sender<MediaCmd> {
    MEDIA_TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<MediaCmd>();
        thread::spawn(move || run_media_worker(rx));
        tx
    })
}

#[cfg(windows)]
struct AppCmdPaused {
    hwnd: isize,
    pid: u32,
    used_toggle: bool,
}

#[cfg(windows)]
fn muted_journal_path() -> std::path::PathBuf {
    crate::paste_file::app_local_dir().join("muted-sessions.txt")
}

#[cfg(windows)]
fn write_muted_journal(ids: &[String]) {
    let dir = crate::paste_file::app_local_dir();
    if crate::paste_file::ensure_safe_dir(&dir).is_err() {
        return;
    }
    let path = dir.join("muted-sessions.txt");
    if let Ok(meta) = std::fs::symlink_metadata(&path) {
        if crate::paste_file::is_reparse_or_symlink(&meta) || !meta.is_file() {
            return;
        }
    }
    let _ = std::fs::write(&path, ids.join("\n"));
}

#[cfg(windows)]
fn read_muted_journal() -> Vec<String> {
    let path = muted_journal_path();
    let Ok(meta) = std::fs::symlink_metadata(&path) else {
        return Vec::new();
    };
    if crate::paste_file::is_reparse_or_symlink(&meta) || !meta.is_file() {
        return Vec::new();
    }
    std::fs::read_to_string(&path)
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

#[cfg(windows)]
fn clear_muted_journal() {
    let path = muted_journal_path();
    if let Ok(meta) = std::fs::symlink_metadata(&path) {
        if !crate::paste_file::is_reparse_or_symlink(&meta) && meta.is_file() {
            let _ = std::fs::remove_file(&path);
        }
    }
}

#[cfg(windows)]
unsafe fn for_each_wasapi_session<F>(mut f: F)
where
    F: FnMut(
        u32,
        String,
        &windows::Win32::Media::Audio::ISimpleAudioVolume,
        &windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation,
    ),
{
    use windows::core::Interface;
    use windows::Win32::Foundation::S_OK;
    use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
    use windows::Win32::Media::Audio::{
        eRender, AudioSessionStateActive, IAudioSessionControl2, IAudioSessionManager2,
        IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
    };
    use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL};

    let Ok(enumerator): windows::core::Result<IMMDeviceEnumerator> =
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
    else {
        return;
    };
    let Ok(devices) = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) else {
        return;
    };
    let dev_count = devices.GetCount().unwrap_or(0);
    let self_pid = std::process::id();

    for d in 0..dev_count {
        let Ok(dev) = devices.Item(d) else {
            continue;
        };
        let Ok(mgr): windows::core::Result<IAudioSessionManager2> = dev.Activate(CLSCTX_ALL, None)
        else {
            continue;
        };
        let Ok(sessions) = mgr.GetSessionEnumerator() else {
            continue;
        };
        let count = sessions.GetCount().unwrap_or(0);
        for i in 0..count {
            let Ok(ctl) = sessions.GetSession(i) else {
                continue;
            };
            if ctl.GetState().ok() != Some(AudioSessionStateActive) {
                continue;
            }
            let Ok(ctl2) = ctl.cast::<IAudioSessionControl2>() else {
                continue;
            };
            if ctl2.IsSystemSoundsSession() == S_OK {
                continue;
            }
            let pid = ctl2.GetProcessId().unwrap_or(0);
            if pid == 0 || pid == self_pid {
                continue;
            }
            let Ok(vol) = ctl.cast::<ISimpleAudioVolume>() else {
                continue;
            };
            let Ok(meter) = ctl.cast::<IAudioMeterInformation>() else {
                continue;
            };
            let instance_id = match ctl2.GetSessionInstanceIdentifier() {
                Ok(pw) => {
                    let s = pw.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(pw.0 as *const core::ffi::c_void));
                    s
                }
                Err(_) => String::new(),
            };
            f(pid, instance_id, &vol, &meter);
        }
    }
}

#[cfg(windows)]
unsafe fn sample_audible_pids(samples: usize, gap_ms: u64) -> Vec<u32> {
    let mut peaks: std::collections::HashMap<u32, f32> = std::collections::HashMap::new();
    for s in 0..samples {
        if s > 0 {
            thread::sleep(Duration::from_millis(gap_ms));
        }
        for_each_wasapi_session(|pid, _, vol, meter| {
            let (muted, level, peak) = unsafe {
                let m = vol.GetMute().map(|b| b.as_bool()).unwrap_or(true);
                let l = vol.GetMasterVolume().unwrap_or(0.0);
                if m || l <= 0.0 {
                    return;
                }
                (m, l, meter.GetPeakValue().unwrap_or(0.0))
            };
            let _ = (muted, level);
            let entry = peaks.entry(pid).or_insert(0.0);
            if peak > *entry {
                *entry = peak;
            }
        });
    }
    peaks
        .into_iter()
        .filter(|&(_, p)| p > AUDIO_PEAK_THRESHOLD)
        .map(|(pid, _)| pid)
        .collect()
}

#[cfg(windows)]
unsafe fn mute_wasapi_pids(target_pids: &[u32]) -> Vec<String> {
    use windows::Win32::Foundation::BOOL;

    let mut muted_ids: Vec<String> = Vec::new();
    for_each_wasapi_session(|pid, instance_id, vol, _| {
        if !target_pids.contains(&pid) || instance_id.is_empty() {
            return;
        }
        let did_mute = unsafe {
            let already_muted = vol.GetMute().map(|b| b.as_bool()).unwrap_or(true);
            !already_muted && vol.SetMute(BOOL(1), std::ptr::null()).is_ok()
        };
        if did_mute && !muted_ids.contains(&instance_id) {
            muted_ids.push(instance_id);
        }
    });
    muted_ids
}

#[cfg(windows)]
unsafe fn unmute_wasapi_sessions(target_ids: &[String]) {
    use windows::core::Interface;
    use windows::Win32::Foundation::BOOL;
    use windows::Win32::Media::Audio::{
        eRender, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator,
        ISimpleAudioVolume, MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
    };
    use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL};

    let Ok(enumerator): windows::core::Result<IMMDeviceEnumerator> =
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
    else {
        return;
    };
    let Ok(devices) = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) else {
        return;
    };
    let dev_count = devices.GetCount().unwrap_or(0);
    for d in 0..dev_count {
        let Ok(dev) = devices.Item(d) else {
            continue;
        };
        let Ok(mgr): windows::core::Result<IAudioSessionManager2> = dev.Activate(CLSCTX_ALL, None)
        else {
            continue;
        };
        let Ok(sessions) = mgr.GetSessionEnumerator() else {
            continue;
        };
        let count = sessions.GetCount().unwrap_or(0);
        for i in 0..count {
            let Ok(ctl) = sessions.GetSession(i) else {
                continue;
            };
            let Ok(ctl2) = ctl.cast::<IAudioSessionControl2>() else {
                continue;
            };
            let instance_id = match ctl2.GetSessionInstanceIdentifier() {
                Ok(pw) => {
                    let s = pw.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(pw.0 as *const core::ffi::c_void));
                    s
                }
                Err(_) => continue,
            };
            if !target_ids.iter().any(|id| id == &instance_id) {
                continue;
            }
            if let Ok(vol) = ctl.cast::<ISimpleAudioVolume>() {
                if vol.GetMute().map(|b| b.as_bool()).unwrap_or(false) {
                    let _ = vol.SetMute(BOOL(0), std::ptr::null());
                }
            }
        }
    }
}

#[cfg(windows)]
unsafe fn find_primary_window_for_pid(target_pid: u32) -> Option<isize> {
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindow, GetWindowThreadProcessId, IsWindowVisible, GW_OWNER,
    };

    struct SearchCtx {
        pid: u32,
        visible: Option<isize>,
        hidden: Option<isize>,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam as *mut SearchCtx);
        if !GetWindow(hwnd, GW_OWNER).is_null() {
            return 1;
        }
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid != ctx.pid {
            return 1;
        }
        if IsWindowVisible(hwnd) != 0 {
            ctx.visible = Some(hwnd as isize);
            return 0;
        }
        if ctx.hidden.is_none() {
            ctx.hidden = Some(hwnd as isize);
        }
        1
    }

    let mut ctx = SearchCtx {
        pid: target_pid,
        visible: None,
        hidden: None,
    };
    EnumWindows(Some(enum_proc), &mut ctx as *mut SearchCtx as LPARAM);
    ctx.visible.or(ctx.hidden)
}

#[cfg(windows)]
unsafe fn send_app_command(hwnd: isize, app_cmd: usize) -> bool {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SendMessageTimeoutW, SMTO_ABORTIFHUNG, SMTO_BLOCK,
    };

    let mut result: usize = 0;
    SendMessageTimeoutW(
        hwnd as HWND,
        WM_APPCOMMAND,
        hwnd as usize,
        (app_cmd << 16) as isize,
        SMTO_ABORTIFHUNG | SMTO_BLOCK,
        APP_CMD_TIMEOUT_MS,
        &mut result,
    ) != 0
}

#[cfg(windows)]
unsafe fn window_belongs_to_pid(hwnd: isize, expected_pid: u32) -> bool {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, IsWindow};

    if hwnd == 0 || IsWindow(hwnd as HWND) == 0 {
        return false;
    }
    let mut pid: u32 = 0;
    GetWindowThreadProcessId(hwnd as HWND, &mut pid);
    pid == expected_pid
}

#[cfg(windows)]
fn run_media_worker(rx: mpsc::Receiver<MediaCmd>) {
    use windows::Media::Control::{
        GlobalSystemMediaTransportControlsSession,
        GlobalSystemMediaTransportControlsSessionManager,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus,
    };
    use windows_sys::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

    unsafe {
        let _ = CoInitializeEx(std::ptr::null(), COINIT_MULTITHREADED as u32);
    }

    let mut gsmtc_paused: Vec<(GlobalSystemMediaTransportControlsSession, bool)> = Vec::new();
    let mut app_cmd_paused: Vec<AppCmdPaused> = Vec::new();
    let mut muted_ids: Vec<String> = Vec::new();

    while let Ok(cmd) = rx.recv() {
        match cmd {
            MediaCmd::Pause(reply) => {
                if !gsmtc_paused.is_empty() || !app_cmd_paused.is_empty() || !muted_ids.is_empty() {
                    let _ = reply.send(false);
                    continue;
                }

                // Tier 1: Windows GSMTC (browsers, Spotify, Apple Music, Media Player).
                if let Ok(op) = GlobalSystemMediaTransportControlsSessionManager::RequestAsync() {
                    if let Ok(manager) = op.get() {
                        if let Ok(sessions) = manager.GetSessions() {
                            let count = sessions.Size().unwrap_or(0);
                            for i in 0..count {
                                let Ok(session) = sessions.GetAt(i) else {
                                    continue;
                                };
                                let Ok(info) = session.GetPlaybackInfo() else {
                                    continue;
                                };
                                if info.PlaybackStatus().ok()
                                    != Some(
                                        GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing,
                                    )
                                {
                                    continue;
                                }
                                let Ok(controls) = info.Controls() else {
                                    continue;
                                };
                                if controls.IsPauseEnabled().unwrap_or(false)
                                    && session
                                        .TryPauseAsync()
                                        .and_then(|p| p.get())
                                        .unwrap_or(false)
                                {
                                    gsmtc_paused.push((session, false));
                                } else if controls.IsPlayPauseToggleEnabled().unwrap_or(false)
                                    && session
                                        .TryTogglePlayPauseAsync()
                                        .and_then(|p| p.get())
                                        .unwrap_or(false)
                                {
                                    gsmtc_paused.push((session, true));
                                }
                            }
                        }
                    }
                }
                if !gsmtc_paused.is_empty() {
                    thread::sleep(Duration::from_millis(40));
                }

                // Tier 2 & 3: WASAPI peak-verified pause/mute for non-SMTC apps (VLC, MPC-HC, mpv, games).
                unsafe {
                    let mut remaining = sample_audible_pids(3, 15);
                    if !remaining.is_empty() {
                        let targets: Vec<(u32, isize)> = remaining
                            .iter()
                            .filter_map(|&pid| {
                                unsafe { find_primary_window_for_pid(pid) }.map(|h| (pid, h))
                            })
                            .collect();

                        // Pass 2A: idempotent APPCOMMAND_MEDIA_PAUSE.
                        let mut sent_pause: Vec<(u32, isize)> = Vec::new();
                        for &(pid, hwnd) in &targets {
                            if send_app_command(hwnd, APPCOMMAND_MEDIA_PAUSE) {
                                sent_pause.push((pid, hwnd));
                            }
                        }
                        if !sent_pause.is_empty() {
                            thread::sleep(Duration::from_millis(75));
                            let still_audible = sample_audible_pids(2, 15);
                            for &(pid, hwnd) in &sent_pause {
                                if !still_audible.contains(&pid) {
                                    app_cmd_paused.push(AppCmdPaused {
                                        hwnd,
                                        pid,
                                        used_toggle: false,
                                    });
                                }
                            }
                            remaining = still_audible;
                        }

                        // Pass 2B: targeted APPCOMMAND_MEDIA_PLAY_PAUSE only for PIDs still proven audible.
                        let mut sent_toggle: Vec<(u32, isize)> = Vec::new();
                        for &(pid, hwnd) in &targets {
                            if remaining.contains(&pid)
                                && send_app_command(hwnd, APPCOMMAND_MEDIA_PLAY_PAUSE)
                            {
                                sent_toggle.push((pid, hwnd));
                            }
                        }
                        if !sent_toggle.is_empty() {
                            thread::sleep(Duration::from_millis(75));
                            let still_audible = sample_audible_pids(2, 15);
                            for &(pid, hwnd) in &sent_toggle {
                                if !still_audible.contains(&pid) {
                                    app_cmd_paused.push(AppCmdPaused {
                                        hwnd,
                                        pid,
                                        used_toggle: true,
                                    });
                                }
                            }
                            remaining = still_audible;
                        }

                        // Tier 3: crash-safe per-session WASAPI mute for anything still making sound.
                        if !remaining.is_empty() {
                            muted_ids = mute_wasapi_pids(&remaining);
                            if !muted_ids.is_empty() {
                                write_muted_journal(&muted_ids);
                            }
                        }
                    }
                }

                let paused_any = !gsmtc_paused.is_empty()
                    || !app_cmd_paused.is_empty()
                    || !muted_ids.is_empty();
                let _ = reply.send(paused_any);
            }
            MediaCmd::Resume => {
                for (session, used_toggle) in gsmtc_paused.drain(..) {
                    let still_paused = session
                        .GetPlaybackInfo()
                        .and_then(|info| info.PlaybackStatus())
                        .ok()
                        == Some(GlobalSystemMediaTransportControlsSessionPlaybackStatus::Paused);
                    if !still_paused {
                        continue;
                    }
                    let resumed = session.TryPlayAsync().and_then(|p| p.get()).unwrap_or(false);
                    if !resumed && used_toggle {
                        let _ = session.TryTogglePlayPauseAsync().and_then(|p| p.get());
                    }
                }

                if !app_cmd_paused.is_empty() {
                    unsafe {
                        let currently_audible = sample_audible_pids(2, 15);
                        for item in app_cmd_paused.drain(..) {
                            if currently_audible.contains(&item.pid)
                                || !window_belongs_to_pid(item.hwnd, item.pid)
                            {
                                continue;
                            }
                            let cmd = if item.used_toggle {
                                APPCOMMAND_MEDIA_PLAY_PAUSE
                            } else {
                                APPCOMMAND_MEDIA_PLAY
                            };
                            let _ = send_app_command(item.hwnd, cmd);
                        }
                    }
                }

                if !muted_ids.is_empty() {
                    let to_unmute: Vec<String> = muted_ids.drain(..).collect();
                    unsafe {
                        unmute_wasapi_sessions(&to_unmute);
                    }
                    clear_muted_journal();
                }
            }
        }
    }
}

#[cfg(windows)]
fn has_queued_voice_job() -> bool {
    WORKER
        .get()
        .and_then(|pair| pair.0.lock().ok().map(|slot| slot.is_some()))
        .unwrap_or(false)
}

#[cfg(windows)]
pub(crate) struct MediaResumeGuard {
    active: bool,
}

#[cfg(windows)]
impl MediaResumeGuard {
    pub(crate) fn acquire(enabled: bool) -> Self {
        if !enabled {
            if let Some(tx) = MEDIA_TX.get() {
                let _ = tx.send(MediaCmd::Resume);
            }
            return Self { active: false };
        }
        let (tx, rx) = mpsc::sync_channel(1);
        let _ = media_channel().send(MediaCmd::Pause(tx));
        let _ = rx.recv_timeout(Duration::from_millis(MEDIA_PAUSE_TIMEOUT_MS));
        Self { active: true }
    }
}

#[cfg(windows)]
impl Drop for MediaResumeGuard {
    fn drop(&mut self) {
        // Hand off paused sessions cleanly when another audio session is active or queued.
        if self.active && !has_queued_voice_job() && !crate::live_chat::is_active() {
            if let Some(tx) = MEDIA_TX.get() {
                let _ = tx.send(MediaCmd::Resume);
            }
        }
    }
}

#[cfg(windows)]
struct BusyGuard;

#[cfg(windows)]
impl Drop for BusyGuard {
    fn drop(&mut self) {
        RECORDING.store(false, Ordering::Release);
        BUSY.store(false, Ordering::Release);
    }
}

#[cfg(windows)]
unsafe fn run_voice_worker(pair: Arc<(Mutex<Option<VoiceJob>>, Condvar)>) {
    let (lock, cvar) = &*pair;
    loop {
        let job = {
            let mut slot = lock.lock().unwrap();
            loop {
                if let Some(j) = slot.take() {
                    break j;
                }
                slot = cvar.wait(slot).unwrap();
            }
        };

        if !is_job_current(job.id) {
            continue;
        }

        BUSY.store(true, Ordering::Release);
        let _busy = BusyGuard;
        handle_voice_job(job);
    }
}

#[cfg(windows)]
unsafe fn handle_voice_job(job: VoiceJob) {
    let cfg = read_voice_config();
    let probe = suggest::probe_focused_selection(job.target_hwnd, job.last_click);
    let expected_focus_hwnd = injector::focused_window_for(job.target_hwnd);

    if probe.is_password {
        sound::play(Cue::Error);
        if cfg.show_feedback {
            suggest::show_translate_pill(
                "Voice disabled in password fields",
                job.target_hwnd,
                job.last_click,
                probe.anchor,
                PILL_INFO_MS,
            );
        }
        return;
    }

    let Some(api_key) = store::load_gemini_api_key() else {
        sound::play(Cue::Error);
        suggest::show_translate_pill(
            "Add Gemini API key in Settings",
            job.target_hwnd,
            job.last_click,
            probe.anchor,
            PILL_ERROR_MS,
        );
        return;
    };

    if in_cooldown() {
        suggest::show_translate_pill(
            "Rate limited — wait 3s",
            job.target_hwnd,
            job.last_click,
            probe.anchor,
            PILL_ERROR_MS,
        );
        return;
    }

    let first_ws_rx = spawn_ws_connect(api_key.clone(), cfg.clone(), job.id);
    // Pause playing media in parallel with WS handshake before opening the microphone.
    let _media_guard = MediaResumeGuard::acquire(cfg.pause_media);

    let result = capture_and_translate_segments(&job, &cfg, &api_key, probe.anchor, first_ws_rx);
    if !is_job_current(job.id) {
        abort_active_ws();
        return;
    }

    let (roman, translated, partial_err) = match result {
        Ok(Some(res)) => res,
        Ok(None) => {
            abort_active_ws();
            return;
        }
        Err(msg) => {
            abort_active_ws();
            sound::play(Cue::Error);
            if msg.contains("429") || msg.contains("quota") || msg.contains("Rate") {
                set_cooldown();
            }
            suggest::show_translate_pill(
                &msg,
                job.target_hwnd,
                job.last_click,
                probe.anchor,
                PILL_ERROR_MS,
            );
            return;
        }
    };

    let final_text = format_output(&cfg.output_format, &roman, &translated);

    if final_text.is_empty() {
        suggest::show_translate_pill(
            "No speech recognized",
            job.target_hwnd,
            job.last_click,
            probe.anchor,
            PILL_INFO_MS,
        );
        return;
    }

    let finish_gen = FINISH_INPUT_GEN
        .load(Ordering::Acquire)
        .max(job.start_input_gen);
    let use_shift_insert = injector::is_terminal_window(job.target_hwnd);
    let can_replace = cfg.mode != "popup" && (cfg.mode == "replace" || !probe.is_read_only);

    if can_replace {
        let inserted = injector::replace_selection_sync(
            0,
            final_text.clone(),
            job.target_hwnd,
            expected_focus_hwnd,
            finish_gen,
            use_shift_insert,
            cfg.restore_clipboard,
            None,
            None,
        );
        if inserted {
            if partial_err && cfg.show_feedback {
                suggest::show_translate_pill(
                    "Pasted partial dictation (1 segment failed)",
                    job.target_hwnd,
                    job.last_click,
                    probe.anchor,
                    PILL_INFO_MS,
                );
            } else {
                suggest::hide_translate_overlay();
            }
            return;
        }
    }

    let badge = if !roman.is_empty() && cfg.output_format != "roman_urdu" {
        format!("Voice · {}", compact_preview(&roman, 44))
    } else {
        format!("Voice → {}", cfg.target_lang.to_uppercase())
    };
    let replace_action = if !probe.is_read_only {
        Some(TranslatePopupAction {
            target_hwnd: job.target_hwnd,
            expected_focus_hwnd,
            use_shift_insert,
            restore_clipboard: cfg.restore_clipboard,
        })
    } else {
        None
    };
    suggest::show_translate_popup(
        &badge,
        &final_text,
        job.target_hwnd,
        job.last_click,
        probe.anchor,
        replace_action,
    );
}

#[cfg(windows)]
fn spawn_ws_connect(
    api_key: String,
    cfg: VoiceConfig,
    job_id: u64,
) -> mpsc::Receiver<Result<WinHttpWs, String>> {
    let (ws_tx, ws_rx) = mpsc::sync_channel::<Result<WinHttpWs, String>>(1);
    thread::spawn(move || {
        let res = (|| -> Result<WinHttpWs, String> {
            let mut ws = WinHttpWs::connect(&api_key, true)?;
            if !is_job_current(job_id) {
                ws.close_clean();
                return Err("Cancelled".to_string());
            }
            ws.send_text(&build_setup_message(&cfg).to_string())?;
            wait_setup_complete(&mut ws)?;
            ws.send_text(&json!({ "realtimeInput": { "activityStart": {} } }).to_string())?;
            Ok(ws)
        })();
        let _ = ws_tx.send(res);
    });
    ws_rx
}

#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
fn spawn_segment_finisher(
    seg_idx: usize,
    ws_opt: Option<WinHttpWs>,
    ws_rx: Option<mpsc::Receiver<Result<WinHttpWs, String>>>,
    ws_err: Option<String>,
    mut pending: Vec<Vec<u8>>,
    job_id: u64,
    wait_for_idle: bool,
    out_tx: mpsc::Sender<(usize, Result<(String, String), String>)>,
) {
    thread::spawn(move || {
        let res = (|| -> Result<(String, String), String> {
            if let Some(err) = ws_err {
                if let Some(ws) = ws_opt {
                    ws.close_clean();
                }
                return Err(err);
            }
            let mut ws = match ws_opt {
                Some(w) => w,
                None => match ws_rx {
                    Some(rx) => match rx
                        .recv_timeout(Duration::from_millis(CONNECT_TIMEOUT_MS as u64 + 1000))
                    {
                        Ok(Ok(w)) => w,
                        Ok(Err(e)) => return Err(e),
                        Err(_) => return Err("Timed out connecting to Gemini".to_string()),
                    },
                    None => return Err("Connection aborted".to_string()),
                },
            };
            if !is_job_current(job_id) {
                ws.close_clean();
                return Err("Cancelled".to_string());
            }
            if !pending.is_empty() {
                if let Err(e) = flush_audio_chunks(&mut ws, &mut pending) {
                    ws.close_clean();
                    return Err(e);
                }
            }
            if let Err(e) = ws.send_text(&json!({ "realtimeInput": { "activityEnd": {} } }).to_string())
            {
                ws.close_clean();
                return Err(e);
            }
            let out = read_live_translation(&mut ws, job_id, wait_for_idle);
            ws.close_clean();
            out
        })();
        let _ = out_tx.send((seg_idx, res));
    });
}

#[cfg(windows)]
unsafe fn capture_and_translate_segments(
    job: &VoiceJob,
    cfg: &VoiceConfig,
    api_key: &str,
    anchor: Option<(i32, i32, i32)>,
    first_ws_rx: mpsc::Receiver<Result<WinHttpWs, String>>,
) -> Result<Option<(String, String, bool)>, String> {
    use windows_sys::Win32::Media::Audio::{
        waveInAddBuffer, waveInClose, waveInOpen, waveInPrepareHeader, waveInReset, waveInStart,
        waveInUnprepareHeader, HWAVEIN, WAVEFORMATEX, WAVEHDR,
    };

    const WAVE_MAPPER: u32 = u32::MAX;
    const WAVE_FORMAT_PCM: u16 = 1;
    const WHDR_DONE: u32 = 0x0000_0001;
    const CALLBACK_NULL: u32 = 0;

    let fmt = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM,
        nChannels: CHANNELS,
        nSamplesPerSec: SAMPLE_RATE,
        nAvgBytesPerSec: SAMPLE_RATE * (CHANNELS as u32) * (BITS_PER_SAMPLE as u32 / 8),
        nBlockAlign: CHANNELS * (BITS_PER_SAMPLE / 8),
        wBitsPerSample: BITS_PER_SAMPLE,
        cbSize: 0,
    };

    let mut hwi: HWAVEIN = std::ptr::null_mut();
    if waveInOpen(&mut hwi, WAVE_MAPPER, &fmt, 0, 0, CALLBACK_NULL) != 0 || hwi.is_null() {
        return Err("No microphone available".to_string());
    }

    let mut buffers: Vec<Box<[u8]>> = (0..RING_BUFFERS)
        .map(|_| vec![0u8; CHUNK_BYTES].into_boxed_slice())
        .collect();
    let mut headers: Vec<Box<WAVEHDR>> = Vec::with_capacity(RING_BUFFERS);
    for buf in &mut buffers {
        let mut hdr: WAVEHDR = std::mem::zeroed();
        hdr.lpData = buf.as_mut_ptr();
        hdr.dwBufferLength = CHUNK_BYTES as u32;
        let mut boxed = Box::new(hdr);
        if waveInPrepareHeader(hwi, boxed.as_mut(), std::mem::size_of::<WAVEHDR>() as u32) != 0
            || waveInAddBuffer(hwi, boxed.as_mut(), std::mem::size_of::<WAVEHDR>() as u32) != 0
        {
            waveInReset(hwi);
            for h in &mut headers {
                waveInUnprepareHeader(hwi, h.as_mut(), std::mem::size_of::<WAVEHDR>() as u32);
            }
            waveInClose(hwi);
            return Err("Failed to start microphone".to_string());
        }
        headers.push(boxed);
    }

    if waveInStart(hwi) != 0 {
        waveInReset(hwi);
        for h in &mut headers {
            waveInUnprepareHeader(hwi, h.as_mut(), std::mem::size_of::<WAVEHDR>() as u32);
        }
        waveInClose(hwi);
        return Err("Failed to start microphone".to_string());
    }

    RECORDING.store(true, Ordering::Release);
    sound::play(Cue::VoiceStart);

    let wait_for_idle = cfg.thinking_level != "minimal";
    let (seg_tx, seg_rx) = mpsc::channel::<(usize, Result<(String, String), String>)>();
    let mut ws_rx: Option<mpsc::Receiver<Result<WinHttpWs, String>>> = Some(first_ws_rx);
    let mut ws_opt: Option<WinHttpWs> = None;
    let mut ws_err: Option<String> = None;
    let mut pending_chunks: Vec<Vec<u8>> = Vec::new();
    let mut pending_bytes: usize = 0;
    let mut pre_roll: Vec<Vec<u8>> = Vec::new();
    let mut total_recorded_bytes: usize = 0;
    let mut seg_idx: usize = 0;
    let mut in_flight: usize = 0;
    let mut seg_speech_bytes: usize = 0;
    let mut seg_any_speech = false;
    let mut seg_silent_run: usize = 0;
    let mut total_silent_run: usize = 0;
    let mut showed_listening = false;
    let mut stop_at: Option<Instant> = None;
    let mut next_buf_idx: usize = 0;
    let session_started = Instant::now();

    loop {
        if !is_job_current(job.id) {
            break;
        }

        if ws_opt.is_none() && ws_err.is_none() {
            if let Some(rx) = ws_rx.as_ref() {
                match rx.try_recv() {
                    Ok(Ok(w)) => {
                        ws_opt = Some(w);
                        ws_rx = None;
                    }
                    Ok(Err(e)) => {
                        ws_err = Some(e);
                        ws_rx = None;
                    }
                    Err(mpsc::TryRecvError::Empty) => {}
                    Err(mpsc::TryRecvError::Disconnected) => {
                        ws_err = Some("Connection aborted".to_string());
                        ws_rx = None;
                    }
                }
            }
        }

        if STOP_REQUESTED.load(Ordering::Acquire) && stop_at.is_none() {
            stop_at = Some(Instant::now());
        }

        let hdr = &mut headers[next_buf_idx];
        let hdr_ptr: *const WAVEHDR = &**hdr;
        let ready =
            (std::ptr::read_unaligned(std::ptr::addr_of!((*hdr_ptr).dwFlags)) & WHDR_DONE) != 0;
        std::sync::atomic::fence(Ordering::Acquire);
        if ready {
            let n = (hdr.dwBytesRecorded as usize).min(CHUNK_BYTES);
            if n > 0 {
                if !showed_listening && cfg.show_feedback {
                    showed_listening = true;
                    suggest::show_translate_pill(
                        "● Listening...",
                        job.target_hwnd,
                        job.last_click,
                        anchor,
                        0,
                    );
                }

                let chunk = buffers[next_buf_idx][..n].to_vec();
                total_recorded_bytes += n;

                // Ignore RMS spike during our own start-cue playback so speakers don't false-trigger.
                let is_speech = !(sound::is_cue_bleed_window() && !seg_any_speech)
                    && pcm16_rms(&chunk) >= cfg.silence_rms as f32;
                if is_speech {
                    total_silent_run = 0;
                    seg_silent_run = 0;
                    seg_speech_bytes += n;
                    if !seg_any_speech {
                        seg_any_speech = true;
                        for pre in pre_roll.drain(..) {
                            if pending_bytes + pre.len() <= MAX_PENDING_BYTES {
                                pending_bytes += pre.len();
                                pending_chunks.push(pre);
                            }
                        }
                    }
                    if pending_bytes + chunk.len() <= MAX_PENDING_BYTES {
                        pending_bytes += chunk.len();
                        pending_chunks.push(chunk);
                    }
                } else {
                    total_silent_run += 1;
                    if seg_any_speech {
                        seg_silent_run += 1;
                        // Keep short pauses + 200ms tail; drop prolonged dead air to save 65K TPM.
                        if seg_silent_run <= MAX_SILENCE_CHUNKS
                            && pending_bytes + chunk.len() <= MAX_PENDING_BYTES
                        {
                            pending_bytes += chunk.len();
                            pending_chunks.push(chunk);
                        }
                    } else {
                        if pre_roll.len() >= 2 {
                            pre_roll.remove(0);
                        }
                        pre_roll.push(chunk);
                    }
                }
            }

            hdr.dwFlags &= !WHDR_DONE;
            hdr.dwBytesRecorded = 0;
            let _ = waveInAddBuffer(hwi, hdr.as_mut(), std::mem::size_of::<WAVEHDR>() as u32);
            next_buf_idx = (next_buf_idx + 1) % RING_BUFFERS;

            if seg_any_speech {
                if let Some(ws) = ws_opt.as_mut() {
                    if let Err(e) = flush_audio_chunks(ws, &mut pending_chunks) {
                        ws_err = Some(e);
                        break;
                    }
                    pending_bytes = 0;
                }
            }

            // Two-stage silence-aware auto-split keeps mic open continuously without cutting mid-word.
            let should_split = stop_at.is_none()
                && seg_any_speech
                && seg_idx + 1 < MAX_SEGMENTS
                && (seg_speech_bytes >= HARD_SPLIT_SPEECH_BYTES
                    || (seg_speech_bytes >= BREATH_SPLIT_SPEECH_BYTES
                        && seg_silent_run >= BREATH_SILENCE_CHUNKS)
                    || (seg_speech_bytes >= SOFT_SPLIT_SPEECH_BYTES
                        && seg_silent_run >= MAX_SILENCE_CHUNKS));
            if should_split {
                spawn_segment_finisher(
                    seg_idx,
                    ws_opt.take(),
                    ws_rx.take(),
                    ws_err.take(),
                    std::mem::take(&mut pending_chunks),
                    job.id,
                    wait_for_idle,
                    seg_tx.clone(),
                );
                in_flight += 1;
                seg_idx += 1;
                seg_speech_bytes = 0;
                seg_any_speech = false;
                seg_silent_run = 0;
                pending_bytes = 0;
                pre_roll.clear();
                ws_rx = Some(spawn_ws_connect(api_key.to_string(), cfg.clone(), job.id));
                if cfg.show_feedback {
                    suggest::show_translate_pill(
                        &format!("● Listening · part {}", seg_idx + 1),
                        job.target_hwnd,
                        job.last_click,
                        anchor,
                        0,
                    );
                }
            }
        } else {
            thread::sleep(Duration::from_millis(10));
        }

        if session_started.elapsed().as_secs() >= MAX_SESSION_SECS
            || total_silent_run >= DEAD_SILENCE_STOP_CHUNKS
            || (seg_idx + 1 >= MAX_SEGMENTS && seg_speech_bytes >= HARD_SPLIT_SPEECH_BYTES)
        {
            break;
        }
        if let Some(ts) = stop_at {
            if ts.elapsed().as_millis() as u64 >= cfg.tail_pad_ms as u64 {
                break;
            }
        }
    }

    RECORDING.store(false, Ordering::Release);
    sound::play(Cue::VoiceStop);
    waveInReset(hwi);
    for h in &mut headers {
        waveInUnprepareHeader(hwi, h.as_mut(), std::mem::size_of::<WAVEHDR>() as u32);
    }
    waveInClose(hwi);

    if !is_job_current(job.id) {
        if let Some(ws) = ws_opt {
            ws.close_clean();
        }
        return Ok(None);
    }

    if in_flight == 0 && (total_recorded_bytes < MIN_RECORD_BYTES || !seg_any_speech) {
        if let Some(ws) = ws_opt {
            ws.close_clean();
        }
        if cfg.show_feedback {
            suggest::show_translate_pill(
                "No speech detected",
                job.target_hwnd,
                job.last_click,
                anchor,
                PILL_INFO_MS,
            );
        }
        return Ok(None);
    }

    if cfg.show_feedback {
        suggest::show_translate_pill(
            "Translating...",
            job.target_hwnd,
            job.last_click,
            anchor,
            0,
        );
    }

    if seg_any_speech {
        spawn_segment_finisher(
            seg_idx,
            ws_opt.take(),
            ws_rx.take(),
            ws_err.take(),
            std::mem::take(&mut pending_chunks),
            job.id,
            wait_for_idle,
            seg_tx.clone(),
        );
        in_flight += 1;
    } else if let Some(ws) = ws_opt {
        ws.close_clean();
    }
    drop(seg_tx);

    let deadline = Instant::now()
        + Duration::from_millis(RECEIVE_TIMEOUT_MS as u64 + CONNECT_TIMEOUT_MS as u64 + 2_000);
    let mut results: Vec<(usize, Result<(String, String), String>)> = Vec::with_capacity(in_flight);
    while results.len() < in_flight {
        if !is_job_current(job.id) {
            return Ok(None);
        }
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let step = (deadline - now).min(Duration::from_millis(100));
        match seg_rx.recv_timeout(step) {
            Ok(item) => results.push(item),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    results.sort_by_key(|(idx, _)| *idx);
    let mut roman_parts: Vec<String> = Vec::new();
    let mut translated_parts: Vec<String> = Vec::new();
    let mut first_err: Option<String> = None;

    for (_, res) in results {
        match res {
            Ok((r, t)) => {
                let r_clean = sanitize_voice_text(&r);
                let t_clean = sanitize_voice_text(&t);
                if !r_clean.is_empty() {
                    roman_parts.push(r_clean);
                }
                if !t_clean.is_empty() {
                    translated_parts.push(t_clean);
                }
            }
            Err(e) => {
                if first_err.is_none() {
                    first_err = Some(e);
                }
            }
        }
    }

    let joined_roman = roman_parts.join(" ");
    let joined_translated = translated_parts.join(" ");
    if joined_roman.is_empty() && joined_translated.is_empty() {
        if let Some(err) = first_err {
            return Err(err);
        }
        return Ok(Some((String::new(), String::new(), false)));
    }

    Ok(Some((joined_roman, joined_translated, first_err.is_some())))
}

#[cfg(windows)]
fn flush_audio_chunks(ws: &mut WinHttpWs, pending: &mut Vec<Vec<u8>>) -> Result<(), String> {
    if pending.is_empty() {
        return Ok(());
    }
    let mut merged = Vec::with_capacity(pending.iter().map(|c| c.len()).sum());
    for c in pending.drain(..) {
        merged.extend_from_slice(&c);
    }
    for slice in merged.chunks(CHUNK_BYTES * 2) {
        let msg = json!({
            "realtimeInput": {
                "audio": {
                    "mimeType": "audio/pcm;rate=16000",
                    "data": base64_encode(slice),
                }
            }
        });
        ws.send_text(&msg.to_string())?;
    }
    Ok(())
}

#[cfg(windows)]
pub(crate) fn pcm16_rms(bytes: &[u8]) -> f32 {
    if bytes.len() < 2 {
        return 0.0;
    }
    let mut sum_sq: f64 = 0.0;
    let mut count: usize = 0;
    for pair in bytes.chunks_exact(2) {
        let sample = i16::from_le_bytes([pair[0], pair[1]]) as f64;
        sum_sq += sample * sample;
        count += 1;
    }
    if count == 0 {
        0.0
    } else {
        (sum_sq / count as f64).sqrt() as f32
    }
}

#[cfg(windows)]
fn lang_display_name(code: &str) -> &str {
    match code {
        "en" => "English",
        "ur" => "Urdu",
        "ar" => "Arabic",
        "es" => "Spanish",
        "fr" => "French",
        "de" => "German",
        "hi" => "Hindi",
        "zh-CN" => "Simplified Chinese",
        "tr" => "Turkish",
        "pt" => "Portuguese",
        "ru" => "Russian",
        "ja" => "Japanese",
        other => other,
    }
}

#[cfg(windows)]
pub(crate) fn model_supports_thinking(model: &str) -> bool {
    model.starts_with("gemini-4")
}

#[cfg(windows)]
fn build_setup_message(cfg: &VoiceConfig) -> Value {
    let prompt = if cfg.override_prompt && !cfg.custom_prompt.is_empty() {
        cfg.custom_prompt.clone()
    } else {
        let lang_name = lang_display_name(&cfg.target_lang);
        let mut base = format!(
            "Strict dictation transcriber and translator. Never answer questions, chat, or explain. \
             The speaker mixes Roman Urdu and English. Preserve technical terms, code identifiers, and brand names verbatim. \
             Always call deliver(roman_urdu, translated) with roman_urdu in clean Latin script and translated in natural, punctuated {}.",
            lang_name
        );
        if !cfg.custom_prompt.is_empty() {
            base.push_str("\nAdditional instructions:\n");
            base.push_str(&cfg.custom_prompt);
        }
        base
    };

    let rounded_temp = ((cfg.temperature.clamp(0.0, 1.0) as f64) * 100.0).round() / 100.0;
    let mut gen_cfg = json!({
        "responseModalities": ["AUDIO"],
        "temperature": rounded_temp
    });
    if model_supports_thinking(&cfg.model) {
        gen_cfg["thinkingConfig"] = json!({
            "thinkingLevel": cfg.thinking_level.to_ascii_uppercase()
        });
    }

    json!({
        "setup": {
            "model": format!("models/{}", cfg.model),
            "generationConfig": gen_cfg,
            "systemInstruction": {
                "parts": [{ "text": prompt }]
            },
            "realtimeInputConfig": {
                "automaticActivityDetection": {
                    "disabled": true
                }
            },
            "outputAudioTranscription": {},
            "tools": [{
                "functionDeclarations": [{
                    "name": "deliver",
                    "behavior": "NON_BLOCKING",
                    "description": "Deliver the Roman Urdu transcript and clean target-language translation.",
                    "parameters": {
                        "type": "OBJECT",
                        "properties": {
                            "roman_urdu": {
                                "type": "STRING",
                                "description": "Exact spoken words in clean Roman Urdu / Latin script."
                            },
                            "translated": {
                                "type": "STRING",
                                "description": "Clean, natural, punctuated translation in the target language."
                            }
                        },
                        "required": ["roman_urdu", "translated"]
                    }
                }]
            }]
        }
    })
}

#[cfg(windows)]
fn wait_setup_complete(ws: &mut WinHttpWs) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_millis(CONNECT_TIMEOUT_MS as u64 + 2000);
    while Instant::now() < deadline {
        let raw = ws.recv_text()?;
        let val: Value = serde_json::from_str(&raw)
            .map_err(|_| "Unexpected setup response from Gemini".to_string())?;
        if val.get("setupComplete").is_some() {
            return Ok(());
        }
        if let Some(err) = extract_error_message(&val) {
            return Err(err);
        }
    }
    Err("Gemini setup timed out".to_string())
}

#[cfg(windows)]
fn read_live_translation(
    ws: &mut WinHttpWs,
    job_id: u64,
    wait_for_idle: bool,
) -> Result<(String, String), String> {
    let deadline = Instant::now() + Duration::from_millis(RECEIVE_TIMEOUT_MS as u64);
    let mut fallback_transcript = String::new();
    let mut fallback_text_parts = String::new();

    while Instant::now() < deadline {
        if !is_job_current(job_id) {
            return Err("Cancelled".to_string());
        }
        let raw = match ws.recv_text() {
            Ok(s) => s,
            Err(e) => {
                if !fallback_transcript.trim().is_empty() {
                    return Ok((String::new(), fallback_transcript));
                }
                if !fallback_text_parts.trim().is_empty() {
                    return Ok((String::new(), fallback_text_parts));
                }
                return Err(e);
            }
        };

        let Ok(val) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };

        if let Some(err) = extract_error_message(&val) {
            return Err(err);
        }

        if let Some(calls) = val
            .get("toolCall")
            .and_then(|tc| tc.get("functionCalls"))
            .and_then(|fc| fc.as_array())
        {
            for call in calls {
                if call.get("name").and_then(|n| n.as_str()) == Some("deliver") {
                    if let Some(args) = call.get("args") {
                        let roman = args
                            .get("roman_urdu")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        let translated = args
                            .get("translated")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        return Ok((roman, translated));
                    }
                }
            }
        }

        if let Some(sc) = val.get("serverContent") {
            if let Some(txt) = sc
                .get("outputTranscription")
                .and_then(|ot| ot.get("text"))
                .and_then(|t| t.as_str())
            {
                fallback_transcript.push_str(txt);
            }
            if let Some(parts) = sc
                .get("modelTurn")
                .and_then(|mt| mt.get("parts"))
                .and_then(|p| p.as_array())
            {
                for part in parts {
                    if let Some(txt) = part.get("text").and_then(|t| t.as_str()) {
                        fallback_text_parts.push_str(txt);
                    }
                }
            }
            let turn_done = sc.get("turnComplete").and_then(|v| v.as_bool()) == Some(true);
            let still_thinking = sc
                .get("interactionStatus")
                .and_then(|v| v.as_str())
                .is_some_and(|s| s.eq_ignore_ascii_case("IN_PROGRESS"));
            if turn_done && !(wait_for_idle && still_thinking) {
                let text = if !fallback_transcript.trim().is_empty() {
                    fallback_transcript
                } else {
                    fallback_text_parts
                };
                return Ok((String::new(), text));
            }
        }
    }

    if !fallback_transcript.trim().is_empty() {
        return Ok((String::new(), fallback_transcript));
    }
    Err("Gemini timed out waiting for translation".to_string())
}

#[cfg(windows)]
pub(crate) fn extract_error_message(val: &Value) -> Option<String> {
    let err = val.get("error")?;
    let msg = err
        .get("message")
        .and_then(|v| v.as_str())
        .unwrap_or("Gemini API error");
    Some(msg.to_string())
}

#[cfg(windows)]
fn sanitize_voice_text(raw: &str) -> String {
    let mut cleaned = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if is_bidi_override(ch) {
            continue;
        }
        let code = ch as u32;
        if (code < 0x20 && ch != '\n' && ch != '\t') || code == 0x7F {
            continue;
        }
        cleaned.push(ch);
    }
    let mut s = cleaned.trim();
    for prefix in ["Translation:", "English:", "Roman Urdu:"] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.trim();
        }
    }
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        s = s[1..s.len() - 1].trim();
    }
    s.to_string()
}

#[cfg(windows)]
fn format_output(fmt: &str, roman: &str, translated: &str) -> String {
    match fmt {
        "roman_urdu" => {
            if !roman.is_empty() {
                roman.to_string()
            } else {
                translated.to_string()
            }
        }
        "both" => match (!translated.is_empty(), !roman.is_empty()) {
            (true, true) if !translated.eq_ignore_ascii_case(roman) => {
                format!("{}\n{}", translated, roman)
            }
            (true, _) => translated.to_string(),
            (false, true) => roman.to_string(),
            (false, false) => String::new(),
        },
        _ => {
            if !translated.is_empty() {
                translated.to_string()
            } else {
                roman.to_string()
            }
        }
    }
}

#[cfg(windows)]
pub(crate) struct WinHttpWs {
    session: *mut core::ffi::c_void,
    connect: *mut core::ffi::c_void,
    ws: Arc<AtomicIsize>,
    registered: bool,
    max_msg_bytes: usize,
}

#[cfg(windows)]
unsafe impl Send for WinHttpWs {}
#[cfg(windows)]
unsafe impl Sync for WinHttpWs {}

#[cfg(windows)]
impl WinHttpWs {
    fn connect(api_key: &str, register_active: bool) -> Result<Self, String> {
        Self::connect_with_limits(
            api_key,
            register_active,
            RECEIVE_TIMEOUT_MS,
            MAX_WS_MESSAGE_BYTES,
        )
    }

    pub(crate) fn connect_with_limits(
        api_key: &str,
        register_active: bool,
        receive_timeout_ms: i32,
        max_msg_bytes: usize,
    ) -> Result<Self, String> {
        use windows_sys::Win32::Networking::WinHttp::{
            WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen,
            WinHttpOpenRequest, WinHttpQueryHeaders, WinHttpReceiveResponse, WinHttpSendRequest,
            WinHttpSetOption, WinHttpSetTimeouts, WinHttpWebSocketCompleteUpgrade,
            INTERNET_DEFAULT_HTTPS_PORT, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            WINHTTP_ADDREQ_FLAG_ADD, WINHTTP_ADDREQ_FLAG_REPLACE, WINHTTP_FLAG_SECURE,
            WINHTTP_OPTION_UPGRADE_TO_WEB_SOCKET, WINHTTP_QUERY_FLAG_NUMBER,
            WINHTTP_QUERY_STATUS_CODE,
        };

        let ua: Vec<u16> = "Mentions/1.0\0".encode_utf16().collect();
        let host: Vec<u16> = format!("{}\0", GEMINI_HOST).encode_utf16().collect();
        let path: Vec<u16> = format!("{}\0", GEMINI_WS_PATH).encode_utf16().collect();
        let verb: Vec<u16> = "GET\0".encode_utf16().collect();
        let header: Vec<u16> = format!("x-goog-api-key: {}\r\n\0", api_key)
            .encode_utf16()
            .collect();

        unsafe {
            let session = WinHttpOpen(
                ua.as_ptr(),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                std::ptr::null(),
                std::ptr::null(),
                0,
            );
            if session.is_null() {
                return Err("WinHTTP init failed".to_string());
            }
            let _ = WinHttpSetTimeouts(
                session,
                CONNECT_TIMEOUT_MS,
                CONNECT_TIMEOUT_MS,
                CONNECT_TIMEOUT_MS,
                receive_timeout_ms,
            );

            let connect = WinHttpConnect(session, host.as_ptr(), INTERNET_DEFAULT_HTTPS_PORT, 0);
            if connect.is_null() {
                WinHttpCloseHandle(session);
                return Err("Could not reach Gemini host".to_string());
            }

            let req = WinHttpOpenRequest(
                connect,
                verb.as_ptr(),
                path.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                WINHTTP_FLAG_SECURE,
            );
            if req.is_null() {
                WinHttpCloseHandle(connect);
                WinHttpCloseHandle(session);
                return Err("Failed to open WebSocket request".to_string());
            }

            let opt_ok = WinHttpSetOption(
                req,
                WINHTTP_OPTION_UPGRADE_TO_WEB_SOCKET,
                std::ptr::null(),
                0,
            );
            let hdr_ok = WinHttpAddRequestHeaders(
                req,
                header.as_ptr(),
                (header.len() - 1) as u32,
                WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE,
            );
            if opt_ok == 0 || hdr_ok == 0 {
                WinHttpCloseHandle(req);
                WinHttpCloseHandle(connect);
                WinHttpCloseHandle(session);
                return Err("Failed to configure WebSocket upgrade".to_string());
            }

            if WinHttpSendRequest(req, std::ptr::null(), 0, std::ptr::null(), 0, 0, 0) == 0
                || WinHttpReceiveResponse(req, std::ptr::null_mut()) == 0
            {
                WinHttpCloseHandle(req);
                WinHttpCloseHandle(connect);
                WinHttpCloseHandle(session);
                return Err("Network error connecting to Gemini".to_string());
            }

            let mut status: u32 = 0;
            let mut status_len = std::mem::size_of::<u32>() as u32;
            let _ = WinHttpQueryHeaders(
                req,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                std::ptr::null(),
                &mut status as *mut u32 as *mut core::ffi::c_void,
                &mut status_len,
                std::ptr::null_mut(),
            );
            if status != 101 {
                WinHttpCloseHandle(req);
                WinHttpCloseHandle(connect);
                WinHttpCloseHandle(session);
                return Err(match status {
                    401 | 403 => "Invalid Gemini API key".to_string(),
                    429 => "Rate limited (429) — wait a moment".to_string(),
                    _ => format!("Gemini handshake failed (HTTP {})", status),
                });
            }

            let ws = WinHttpWebSocketCompleteUpgrade(req, 0);
            WinHttpCloseHandle(req);
            if ws.is_null() {
                WinHttpCloseHandle(connect);
                WinHttpCloseHandle(session);
                return Err("WebSocket upgrade failed".to_string());
            }

            if register_active {
                if let Some(cell) = ACTIVE_WS.get() {
                    if let Ok(mut g) = cell.lock() {
                        g.push(ws as isize);
                    }
                }
            }

            Ok(Self {
                session,
                connect,
                ws: Arc::new(AtomicIsize::new(ws as isize)),
                registered: register_active,
                max_msg_bytes,
            })
        }
    }

    pub(crate) fn ws_handle(&self) -> Arc<AtomicIsize> {
        Arc::clone(&self.ws)
    }

    pub(crate) fn abort_handle(handle: &AtomicIsize) {
        use windows_sys::Win32::Networking::WinHttp::WinHttpCloseHandle;

        let target = handle.swap(0, Ordering::AcqRel);
        if target != 0 {
            unsafe {
                WinHttpCloseHandle(target as *mut core::ffi::c_void);
            }
        }
    }

    pub(crate) fn send_text(&self, text: &str) -> Result<(), String> {
        use windows_sys::Win32::Networking::WinHttp::{
            WinHttpWebSocketSend, WINHTTP_WEB_SOCKET_UTF8_MESSAGE_BUFFER_TYPE,
        };

        let raw = self.ws.load(Ordering::Acquire);
        if raw == 0 {
            return Err("WebSocket closed".to_string());
        }
        let rc = unsafe {
            WinHttpWebSocketSend(
                raw as *mut core::ffi::c_void,
                WINHTTP_WEB_SOCKET_UTF8_MESSAGE_BUFFER_TYPE,
                text.as_ptr() as *const core::ffi::c_void,
                text.len() as u32,
            )
        };
        if rc == 0 {
            Ok(())
        } else {
            Err(format!("WebSocket send failed ({})", rc))
        }
    }

    fn recv_text(&self) -> Result<String, String> {
        match self.recv_text_or_timeout()? {
            Some(msg) => Ok(msg),
            None => Err("Connection timed out".to_string()),
        }
    }

    pub(crate) fn recv_text_or_timeout(&self) -> Result<Option<String>, String> {
        use windows_sys::Win32::Networking::WinHttp::{
            WinHttpWebSocketReceive, WINHTTP_WEB_SOCKET_BINARY_FRAGMENT_BUFFER_TYPE,
            WINHTTP_WEB_SOCKET_BINARY_MESSAGE_BUFFER_TYPE,
            WINHTTP_WEB_SOCKET_CLOSE_BUFFER_TYPE, WINHTTP_WEB_SOCKET_UTF8_FRAGMENT_BUFFER_TYPE,
            WINHTTP_WEB_SOCKET_UTF8_MESSAGE_BUFFER_TYPE,
        };

        const ERROR_WINHTTP_TIMEOUT: u32 = 12002;

        let raw = self.ws.load(Ordering::Acquire);
        if raw == 0 {
            return Err("WebSocket closed".to_string());
        }

        let mut msg = Vec::with_capacity(4096);
        let mut chunk = [0u8; 8192];

        loop {
            let mut bytes_read: u32 = 0;
            let mut buf_type: i32 = 0;
            let rc = unsafe {
                WinHttpWebSocketReceive(
                    raw as *mut core::ffi::c_void,
                    chunk.as_mut_ptr() as *mut core::ffi::c_void,
                    chunk.len() as u32,
                    &mut bytes_read,
                    &mut buf_type,
                )
            };
            if rc == ERROR_WINHTTP_TIMEOUT && msg.is_empty() {
                return Ok(None);
            }
            if rc != 0 {
                return Err(format!("Connection closed ({})", rc));
            }
            if buf_type == WINHTTP_WEB_SOCKET_CLOSE_BUFFER_TYPE {
                return Err("Gemini closed the session".to_string());
            }
            let n = bytes_read as usize;
            if msg.len() + n > self.max_msg_bytes {
                return Err("Gemini response too large".to_string());
            }
            msg.extend_from_slice(&chunk[..n]);

            // Gemini Live returns JSON inside either UTF-8 or Binary frames.
            if buf_type == WINHTTP_WEB_SOCKET_UTF8_MESSAGE_BUFFER_TYPE
                || buf_type == WINHTTP_WEB_SOCKET_BINARY_MESSAGE_BUFFER_TYPE
            {
                return String::from_utf8(msg)
                    .map(Some)
                    .map_err(|_| "Invalid UTF-8 frame from Gemini".to_string());
            }
            if buf_type != WINHTTP_WEB_SOCKET_UTF8_FRAGMENT_BUFFER_TYPE
                && buf_type != WINHTTP_WEB_SOCKET_BINARY_FRAGMENT_BUFFER_TYPE
            {
                return Err("Unexpected WebSocket frame".to_string());
            }
        }
    }

    pub(crate) fn close_clean(&self) {
        use windows_sys::Win32::Networking::WinHttp::{
            WinHttpCloseHandle, WinHttpWebSocketClose, WINHTTP_WEB_SOCKET_SUCCESS_CLOSE_STATUS,
        };

        let target = self.ws.swap(0, Ordering::AcqRel);
        if target == 0 {
            return;
        }

        let owned = if self.registered {
            ACTIVE_WS
                .get()
                .and_then(|c| c.lock().ok())
                .map(|mut g| {
                    if let Some(pos) = g.iter().position(|&h| h == target) {
                        g.swap_remove(pos);
                        true
                    } else {
                        false
                    }
                })
                .unwrap_or(false)
        } else {
            true
        };

        if owned {
            unsafe {
                let _ = WinHttpWebSocketClose(
                    target as *mut core::ffi::c_void,
                    WINHTTP_WEB_SOCKET_SUCCESS_CLOSE_STATUS as u16,
                    std::ptr::null(),
                    0,
                );
                WinHttpCloseHandle(target as *mut core::ffi::c_void);
            }
        }
    }
}

#[cfg(windows)]
impl Drop for WinHttpWs {
    fn drop(&mut self) {
        use windows_sys::Win32::Networking::WinHttp::WinHttpCloseHandle;

        self.close_clean();
        unsafe {
            if !self.connect.is_null() {
                WinHttpCloseHandle(self.connect);
            }
            if !self.session.is_null() {
                WinHttpCloseHandle(self.session);
            }
        }
    }
}
