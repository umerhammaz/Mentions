use serde::ser::SerializeSeq;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CommandItem {
    pub id: String,
    pub trigger: String,
    pub text: String,
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(rename = "createdAt")]
    pub created_at: String,
    #[serde(rename = "updatedAt")]
    pub updated_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CommandVersion {
    pub rev: u64,
    pub trigger: String,
    pub text: String,
    #[serde(rename = "savedAt")]
    pub saved_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
struct CommandHistoryFile {
    versions: Vec<CommandVersion>,
}

const HISTORY_MAX_VERSIONS: usize = 30;

#[derive(Clone, Debug, Serialize)]
pub struct CommandSummary {
    pub id: String,
    pub trigger: String,
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    pub preview: String,
    pub lines: usize,
    pub words: usize,
    pub chars: usize,
    #[serde(rename = "createdAt")]
    pub created_at: String,
    #[serde(rename = "updatedAt")]
    pub updated_at: String,
}

pub fn compact_preview(s: &str, max_chars: usize) -> String {
    let mut out = String::with_capacity(max_chars + 4);
    let mut prev_space = false;
    let mut count = 0usize;
    for ch in s.chars() {
        if count >= max_chars {
            out.push_str("...");
            break;
        }
        if ch == '\r' || ch == '\n' || ch == '\t' || ch == ' ' {
            if !prev_space && !out.is_empty() {
                out.push(' ');
                count += 1;
            }
            prev_space = true;
        } else {
            out.push(ch);
            count += 1;
            prev_space = false;
        }
    }
    out
}

pub fn summarize_command(c: &CommandItem) -> CommandSummary {
    let lines = if c.text.is_empty() {
        0
    } else {
        c.text.split('\n').count()
    };
    let words = c.text.split_whitespace().count();
    CommandSummary {
        id: c.id.clone(),
        trigger: c.trigger.clone(),
        enabled: c.enabled,
        group: c.group.clone(),
        preview: compact_preview(&c.text, 72),
        lines,
        words,
        chars: c.text.chars().count(),
        created_at: c.created_at.clone(),
        updated_at: c.updated_at.clone(),
    }
}

pub struct ArcCommandSlice<'a>(pub &'a [Arc<CommandItem>]);

impl Serialize for ArcCommandSlice<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.0.len()))?;
        for item in self.0 {
            seq.serialize_element(item.as_ref())?;
        }
        seq.end()
    }
}

#[derive(Serialize)]
struct CommandsFileRef<'a> {
    commands: ArcCommandSlice<'a>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Settings {
    pub port: u16,
    pub terminator: String,
    #[serde(rename = "restoreClipboard")]
    pub restore_clipboard: bool,
    #[serde(rename = "injectionFallback")]
    pub injection_fallback: String,
    pub autostart: bool,
    #[serde(rename = "statsEnabled")]
    pub stats_enabled: bool,
    pub paused: bool,
    #[serde(rename = "suggestPopup", default = "default_suggest_popup")]
    pub suggest_popup: bool,
    #[serde(rename = "suggestAcceptKey", default = "default_suggest_accept_key")]
    pub suggest_accept_key: String,
    #[serde(rename = "autoUpdate", default = "default_auto_update")]
    pub auto_update: bool,
    #[serde(rename = "translateEnabled", default = "default_translate_enabled")]
    pub translate_enabled: bool,
    #[serde(rename = "translateShortcut", default = "default_translate_shortcut")]
    pub translate_shortcut: String,
    #[serde(rename = "translateTargetLang", default = "default_translate_target_lang")]
    pub translate_target_lang: String,
    #[serde(rename = "translateMode", default = "default_translate_mode")]
    pub translate_mode: String,
    #[serde(rename = "translateShowFeedback", default = "default_translate_show_feedback")]
    pub translate_show_feedback: bool,
    #[serde(rename = "voiceEnabled", default = "default_voice_enabled")]
    pub voice_enabled: bool,
    #[serde(rename = "voiceShortcut", default = "default_voice_shortcut")]
    pub voice_shortcut: String,
    #[serde(rename = "voiceTriggerMode", default = "default_voice_trigger_mode")]
    pub voice_trigger_mode: String,
    #[serde(rename = "voiceOutputFormat", default = "default_voice_output_format")]
    pub voice_output_format: String,
    #[serde(rename = "voiceTargetLang", default = "default_voice_target_lang")]
    pub voice_target_lang: String,
    #[serde(rename = "voiceMode", default = "default_voice_mode")]
    pub voice_mode: String,
    #[serde(rename = "voiceShowFeedback", default = "default_voice_show_feedback")]
    pub voice_show_feedback: bool,
    #[serde(rename = "voiceModel", default = "default_voice_model")]
    pub voice_model: String,
    #[serde(rename = "voiceThinkingLevel", default = "default_voice_thinking_level")]
    pub voice_thinking_level: String,
    #[serde(rename = "voiceTemperature", default = "default_voice_temperature")]
    pub voice_temperature: f32,
    #[serde(rename = "voiceCustomPrompt", default = "default_voice_custom_prompt")]
    pub voice_custom_prompt: String,
    #[serde(rename = "voiceOverridePrompt", default = "default_voice_override_prompt")]
    pub voice_override_prompt: bool,
    #[serde(rename = "voiceSilenceRms", default = "default_voice_silence_rms")]
    pub voice_silence_rms: u32,
    #[serde(rename = "voiceTailPadMs", default = "default_voice_tail_pad_ms")]
    pub voice_tail_pad_ms: u32,
    #[serde(rename = "voicePauseMedia", default = "default_voice_pause_media")]
    pub voice_pause_media: bool,
    #[serde(rename = "voiceDeviceId", default)]
    pub voice_device_id: String,
    #[serde(rename = "liveChatEnabled", default = "default_live_chat_enabled")]
    pub live_chat_enabled: bool,
    #[serde(rename = "liveChatShortcut", default = "default_live_chat_shortcut")]
    pub live_chat_shortcut: String,
    #[serde(rename = "liveChatScreenShortcut", default = "default_live_chat_screen_shortcut")]
    pub live_chat_screen_shortcut: String,
    #[serde(rename = "liveChatEchoSafe", default = "default_live_chat_echo_safe")]
    pub live_chat_echo_safe: bool,
    #[serde(rename = "liveChatPauseMedia", default = "default_live_chat_pause_media")]
    pub live_chat_pause_media: bool,
    #[serde(rename = "liveChatScreenMaxSec", default = "default_live_chat_screen_max_sec")]
    pub live_chat_screen_max_sec: u32,
    #[serde(rename = "liveChatVoice", default = "default_live_chat_voice")]
    pub live_chat_voice: String,
    #[serde(rename = "soundStyle", default = "default_sound_style")]
    pub sound_style: String,
    #[serde(rename = "soundVolume", default = "default_sound_volume")]
    pub sound_volume: u32,
    #[serde(rename = "soundScope", default = "default_sound_scope")]
    pub sound_scope: String,
    #[serde(rename = "pasteFileEnabled", default = "default_paste_file_enabled")]
    pub paste_file_enabled: bool,
    #[serde(rename = "pasteFileShortcut", default = "default_paste_file_shortcut")]
    pub paste_file_shortcut: String,
    #[serde(rename = "pasteFileFallback", default = "default_paste_file_fallback")]
    pub paste_file_fallback: String,
    #[serde(rename = "pasteFileRetentionHours", default = "default_paste_file_retention_hours")]
    pub paste_file_retention_hours: u32,
    #[serde(rename = "lastUpdatedVersion", default, skip_serializing_if = "Option::is_none")]
    pub last_updated_version: Option<String>,
    #[serde(rename = "lastUpdatedFrom", default, skip_serializing_if = "Option::is_none")]
    pub last_updated_from: Option<String>,
    #[serde(rename = "lastUpdatedAt", default, skip_serializing_if = "Option::is_none")]
    pub last_updated_at: Option<String>,
}

fn default_suggest_popup() -> bool {
    true
}

fn default_suggest_accept_key() -> String {
    "both".to_string()
}

fn default_auto_update() -> bool {
    true
}

fn default_translate_enabled() -> bool {
    true
}

fn default_translate_shortcut() -> String {
    "Ctrl+Alt+T".to_string()
}

fn default_translate_target_lang() -> String {
    "en".to_string()
}

fn default_translate_mode() -> String {
    "smart".to_string()
}

fn default_translate_show_feedback() -> bool {
    true
}

fn default_voice_enabled() -> bool {
    true
}

fn default_voice_shortcut() -> String {
    "Ctrl+Alt+V".to_string()
}

fn default_voice_trigger_mode() -> String {
    "smart".to_string()
}

fn default_voice_output_format() -> String {
    "english".to_string()
}

fn default_voice_target_lang() -> String {
    "en".to_string()
}

fn default_voice_mode() -> String {
    "smart".to_string()
}

fn default_voice_show_feedback() -> bool {
    true
}

fn default_voice_model() -> String {
    "gemini-4-live".to_string()
}

fn default_voice_thinking_level() -> String {
    "minimal".to_string()
}

fn default_voice_temperature() -> f32 {
    0.1
}

fn default_voice_custom_prompt() -> String {
    String::new()
}

fn default_voice_override_prompt() -> bool {
    false
}

fn default_voice_silence_rms() -> u32 {
    140
}

fn default_voice_tail_pad_ms() -> u32 {
    180
}

fn default_voice_pause_media() -> bool {
    true
}

fn default_live_chat_enabled() -> bool {
    true
}

fn default_live_chat_shortcut() -> String {
    "Alt+B".to_string()
}

fn default_live_chat_screen_shortcut() -> String {
    "Alt+Shift+S".to_string()
}

fn default_live_chat_echo_safe() -> bool {
    true
}

fn default_live_chat_pause_media() -> bool {
    true
}

fn default_live_chat_screen_max_sec() -> u32 {
    90
}

fn default_live_chat_voice() -> String {
    "Puck".to_string()
}

fn default_sound_style() -> String {
    "metallic".to_string()
}

fn default_sound_volume() -> u32 {
    65
}

fn default_sound_scope() -> String {
    "voice_live".to_string()
}

fn default_paste_file_enabled() -> bool {
    true
}

fn default_paste_file_shortcut() -> String {
    "Alt+Shift+V".to_string()
}

fn default_paste_file_fallback() -> String {
    "atpath".to_string()
}

fn default_paste_file_retention_hours() -> u32 {
    24
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            port: 31415,
            terminator: "space".to_string(),
            restore_clipboard: true,
            injection_fallback: "clipboard".to_string(),
            autostart: false,
            stats_enabled: false,
            paused: false,
            suggest_popup: true,
            suggest_accept_key: "both".to_string(),
            auto_update: true,
            translate_enabled: true,
            translate_shortcut: default_translate_shortcut(),
            translate_target_lang: default_translate_target_lang(),
            translate_mode: default_translate_mode(),
            translate_show_feedback: true,
            voice_enabled: default_voice_enabled(),
            voice_shortcut: default_voice_shortcut(),
            voice_trigger_mode: default_voice_trigger_mode(),
            voice_output_format: default_voice_output_format(),
            voice_target_lang: default_voice_target_lang(),
            voice_mode: default_voice_mode(),
            voice_show_feedback: default_voice_show_feedback(),
            voice_model: default_voice_model(),
            voice_thinking_level: default_voice_thinking_level(),
            voice_temperature: default_voice_temperature(),
            voice_custom_prompt: default_voice_custom_prompt(),
            voice_override_prompt: default_voice_override_prompt(),
            voice_silence_rms: default_voice_silence_rms(),
            voice_tail_pad_ms: default_voice_tail_pad_ms(),
            voice_pause_media: default_voice_pause_media(),
            voice_device_id: String::new(),
            live_chat_enabled: default_live_chat_enabled(),
            live_chat_shortcut: default_live_chat_shortcut(),
            live_chat_screen_shortcut: default_live_chat_screen_shortcut(),
            live_chat_echo_safe: default_live_chat_echo_safe(),
            live_chat_pause_media: default_live_chat_pause_media(),
            live_chat_screen_max_sec: default_live_chat_screen_max_sec(),
            live_chat_voice: default_live_chat_voice(),
            sound_style: default_sound_style(),
            sound_volume: default_sound_volume(),
            sound_scope: default_sound_scope(),
            paste_file_enabled: default_paste_file_enabled(),
            paste_file_shortcut: default_paste_file_shortcut(),
            paste_file_fallback: default_paste_file_fallback(),
            paste_file_retention_hours: default_paste_file_retention_hours(),
            last_updated_version: None,
            last_updated_from: None,
            last_updated_at: None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
struct TokenFile {
    tokens: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct CommandsFile {
    commands: Vec<CommandItem>,
}

struct SaveQueue {
    queued_rev: u64,
    saved_rev: u64,
    flush_now: bool,
    path: PathBuf,
    items: Vec<Arc<CommandItem>>,
}

static SAVE_WORKER: OnceLock<Arc<(Mutex<SaveQueue>, Condvar)>> = OnceLock::new();

fn ensure_save_worker(path: &PathBuf) -> &'static Arc<(Mutex<SaveQueue>, Condvar)> {
    SAVE_WORKER.get_or_init(|| {
        let pair = Arc::new((
            Mutex::new(SaveQueue {
                queued_rev: 0,
                saved_rev: 0,
                flush_now: false,
                path: path.clone(),
                items: Vec::new(),
            }),
            Condvar::new(),
        ));
        let worker_pair = Arc::clone(&pair);
        thread::spawn(move || {
            let (lock, cvar) = &*worker_pair;
            loop {
                let (rev, target_path, snapshot) = {
                    let mut q = lock.lock().unwrap();
                    while q.queued_rev <= q.saved_rev {
                        q.flush_now = false;
                        cvar.notify_all();
                        q = cvar.wait(q).unwrap();
                    }
                    if !q.flush_now {
                        let (guard, _) = cvar.wait_timeout(q, Duration::from_millis(150)).unwrap();
                        q = guard;
                    }
                    q.flush_now = false;
                    (q.queued_rev, q.path.clone(), q.items.clone())
                };

                let wrapper = CommandsFileRef {
                    commands: ArcCommandSlice(&snapshot),
                };
                atomic_write_compact_json(&target_path, &wrapper);

                let mut q = lock.lock().unwrap();
                if rev > q.saved_rev {
                    q.saved_rev = rev;
                }
                cvar.notify_all();
            }
        });
        pair
    })
}

pub fn flush_pending_saves() {
    let Some(pair) = SAVE_WORKER.get() else {
        return;
    };
    let (lock, cvar) = &**pair;
    let mut q = lock.lock().unwrap();
    if q.queued_rev <= q.saved_rev {
        return;
    }
    q.flush_now = true;
    cvar.notify_all();
    while q.queued_rev > q.saved_rev {
        let (guard, timeout) = cvar.wait_timeout(q, Duration::from_secs(3)).unwrap();
        q = guard;
        if timeout.timed_out() {
            break;
        }
    }
}

pub struct AppState {
    pub commands: Vec<Arc<CommandItem>>,
    pub trigger_index: HashMap<String, usize>,
    pub id_index: HashMap<String, usize>,
    pub commands_rev: u64,
    pub settings: Settings,
    pub tokens: Vec<String>,
    pub pair_code: String,
    pub pair_expires_at: u64,
    pub failed_pair_attempts: u32,
    pub pair_lock_until: u64,
    data_dir: PathBuf,
}

impl AppState {
    pub fn load() -> Self {
        let data_dir = resolve_data_dir();
        let _ = fs::create_dir_all(&data_dir);

        let commands_path = data_dir.join("commands.json");
        let settings_path = data_dir.join("settings.json");
        let tokens_path = data_dir.join("tokens.json");

        let raw_commands = load_with_backup::<CommandsFile>(&commands_path)
            .map(|f| f.commands)
            .or_else(|| load_with_backup::<Vec<CommandItem>>(&commands_path))
            .unwrap_or_else(default_commands);

        let commands: Vec<Arc<CommandItem>> = raw_commands.into_iter().map(Arc::new).collect();
        let settings = load_with_backup::<Settings>(&settings_path).unwrap_or_default();
        let tokens = load_with_backup::<TokenFile>(&tokens_path)
            .map(|t| t.tokens)
            .unwrap_or_default();

        let _ = ensure_save_worker(&commands_path);

        let (code, exp) = generate_pair_code();
        let mut state = Self {
            commands,
            trigger_index: HashMap::new(),
            id_index: HashMap::new(),
            commands_rev: 0,
            settings,
            tokens,
            pair_code: code,
            pair_expires_at: exp,
            failed_pair_attempts: 0,
            pair_lock_until: 0,
            data_dir,
        };
        state.rebuild_indexes();
        if !commands_path.exists() {
            let wrapper = CommandsFileRef {
                commands: ArcCommandSlice(&state.commands),
            };
            atomic_write_compact_json(&commands_path, &wrapper);
        }
        state.save_settings();
        state.save_tokens();
        state
    }

    pub fn rebuild_indexes(&mut self) {
        self.trigger_index.clear();
        self.id_index.clear();
        self.trigger_index.reserve(self.commands.len());
        self.id_index.reserve(self.commands.len());
        for (i, c) in self.commands.iter().enumerate() {
            self.trigger_index.insert(c.trigger.to_ascii_lowercase(), i);
            self.id_index.insert(c.id.clone(), i);
        }
    }

    pub fn has_trigger(&self, trigger: &str) -> bool {
        self.trigger_index
            .contains_key(&trigger.to_ascii_lowercase())
    }

    pub fn get_index_by_id(&self, id: &str) -> Option<usize> {
        self.id_index.get(id).copied()
    }

    pub fn get_command_by_id(&self, id: &str) -> Option<&Arc<CommandItem>> {
        self.id_index.get(id).and_then(|&i| self.commands.get(i))
    }

    #[allow(dead_code)]
    pub fn get_enabled_text_by_id(&self, id: &str) -> Option<String> {
        self.get_command_by_id(id)
            .filter(|c| c.enabled)
            .map(|c| c.text.clone())
    }

    pub fn insert_command(&mut self, item: CommandItem) -> Arc<CommandItem> {
        let arc = Arc::new(item);
        let idx = self.commands.len();
        self.trigger_index
            .insert(arc.trigger.to_ascii_lowercase(), idx);
        self.id_index.insert(arc.id.clone(), idx);
        self.commands.push(Arc::clone(&arc));
        arc
    }

    pub fn replace_command_at(&mut self, idx: usize, next: CommandItem) -> Arc<CommandItem> {
        let old_trig = self.commands[idx].trigger.to_ascii_lowercase();
        let new_trig = next.trigger.to_ascii_lowercase();
        if old_trig != new_trig {
            self.trigger_index.remove(&old_trig);
            self.trigger_index.insert(new_trig, idx);
        }
        let arc = Arc::new(next);
        self.commands[idx] = Arc::clone(&arc);
        arc
    }

    pub fn remove_command_at(&mut self, idx: usize) {
        self.commands.remove(idx);
        self.rebuild_indexes();
    }

    pub fn replace_all_commands(&mut self, items: Vec<CommandItem>) {
        self.commands = items.into_iter().map(Arc::new).collect();
        self.rebuild_indexes();
    }

    pub fn get_or_create_pair_code(&mut self) -> String {
        let now = now_secs();
        if now < self.pair_expires_at && !self.pair_code.is_empty() {
            return self.pair_code.clone();
        }
        self.refresh_pair_code()
    }

    pub fn refresh_pair_code(&mut self) -> String {
        let (code, exp) = generate_pair_code();
        self.pair_code = code.clone();
        self.pair_expires_at = exp;
        code
    }

    pub fn verify_pair_code(&mut self, candidate: &str) -> Result<String, Option<u64>> {
        let now = now_secs();
        if now < self.pair_lock_until {
            return Err(Some(self.pair_lock_until - now));
        }
        if now > self.pair_expires_at {
            self.refresh_pair_code();
        }
        if candidate.trim().eq_ignore_ascii_case(&self.pair_code) {
            self.failed_pair_attempts = 0;
            self.pair_lock_until = 0;
            let token = format!("mnt_{}_{}", random_hex(16), random_hex(16));
            self.tokens.push(token.clone());
            self.save_tokens();
            Ok(token)
        } else {
            self.failed_pair_attempts += 1;
            if self.failed_pair_attempts >= 5 {
                self.pair_lock_until = now + 30;
                self.failed_pair_attempts = 0;
                Err(Some(30))
            } else {
                Err(None)
            }
        }
    }

    pub fn is_valid_token(&self, auth_header: Option<&str>) -> bool {
        let raw = match auth_header {
            Some(h) => h.trim(),
            None => return false,
        };
        let tok = match raw.strip_prefix("Bearer ") {
            Some(t) => t.trim(),
            None => return false,
        };
        !tok.is_empty() && self.tokens.iter().any(|x| x == tok)
    }

    pub fn is_valid_raw_token(&self, tok: &str) -> bool {
        !tok.is_empty() && self.tokens.iter().any(|x| x == tok)
    }

    pub fn save_commands(&mut self) {
        self.commands_rev += 1;
        let path = self.data_dir.join("commands.json");
        let pair = ensure_save_worker(&path);
        let (lock, cvar) = &**pair;
        let mut q = lock.lock().unwrap();
        q.queued_rev = self.commands_rev;
        q.path = path;
        q.items = self.commands.clone();
        cvar.notify_all();
    }

    pub fn record_installed_version(&mut self, updated_from: Option<&str>) {
        let current = env!("CARGO_PKG_VERSION");
        let explicit_from = updated_from
            .map(|s| s.trim().trim_start_matches(['v', 'V']))
            .filter(|s| !s.is_empty() && *s != current);
        let version_changed = self.settings.last_updated_version.as_deref() != Some(current);
        if explicit_from.is_none() && !version_changed && self.settings.last_updated_at.is_some() {
            return;
        }
        if let Some(from) = explicit_from {
            self.settings.last_updated_from = Some(from.to_string());
            self.settings.last_updated_at = Some(iso_now());
        } else {
            if let Some(prev) = self
                .settings
                .last_updated_version
                .clone()
                .filter(|p| !p.is_empty() && p != current)
            {
                self.settings.last_updated_from = Some(prev);
            }
            if version_changed || self.settings.last_updated_at.is_none() {
                self.settings.last_updated_at = Some(exe_modified_iso().unwrap_or_else(iso_now));
            }
        }
        self.settings.last_updated_version = Some(current.to_string());
        self.save_settings();
    }

    pub fn save_settings(&self) {
        atomic_write_json(&self.data_dir.join("settings.json"), &self.settings);
    }

    pub fn save_tokens(&self) {
        let wrapper = TokenFile {
            tokens: self.tokens.clone(),
        };
        atomic_write_json(&self.data_dir.join("tokens.json"), &wrapper);
    }

    fn history_path(&self, id: &str) -> Option<PathBuf> {
        if id.is_empty()
            || id.len() > 64
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return None;
        }
        Some(self.data_dir.join("history").join(format!("{}.json", id)))
    }

    pub fn load_command_history(&self, id: &str) -> Vec<CommandVersion> {
        let Some(path) = self.history_path(id) else {
            return Vec::new();
        };
        load_with_backup::<CommandHistoryFile>(&path)
            .map(|f| f.versions)
            .unwrap_or_default()
    }

    pub fn record_command_version(&self, prev: &CommandItem) {
        let Some(path) = self.history_path(&prev.id) else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let mut versions = load_with_backup::<CommandHistoryFile>(&path)
            .map(|f| f.versions)
            .unwrap_or_default();
        let next_rev = versions.first().map(|v| v.rev + 1).unwrap_or(1);
        versions.insert(
            0,
            CommandVersion {
                rev: next_rev,
                trigger: prev.trigger.clone(),
                text: prev.text.clone(),
                saved_at: iso_now(),
            },
        );
        versions.truncate(HISTORY_MAX_VERSIONS);
        atomic_write_compact_json(&path, &CommandHistoryFile { versions });
    }

    pub fn delete_command_history(&self, id: &str) {
        let Some(path) = self.history_path(id) else {
            return;
        };
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(path.with_extension("json.bak"));
        let _ = fs::remove_file(path.with_extension("json.tmp"));
    }
}

pub fn dedupe_commands(items: Vec<CommandItem>) -> Vec<CommandItem> {
    let mut seen = HashSet::with_capacity(items.len());
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let key = item.trigger.to_ascii_lowercase();
        if seen.insert(key) {
            out.push(item);
        }
    }
    out
}

fn resolve_data_dir() -> PathBuf {
    if let Ok(appdata) = std::env::var("APPDATA") {
        PathBuf::from(appdata).join("Mentions")
    } else if let Ok(home) = std::env::var("USERPROFILE") {
        PathBuf::from(home).join("AppData").join("Roaming").join("Mentions")
    } else {
        PathBuf::from(".").join("mentions-data")
    }
}

fn load_with_backup<T: for<'de> Deserialize<'de>>(path: &PathBuf) -> Option<T> {
    if let Ok(raw) = fs::read_to_string(path) {
        if let Ok(parsed) = serde_json::from_str::<T>(&raw) {
            return Some(parsed);
        }
        let corrupt = path.with_extension("json.corrupt");
        let _ = fs::copy(path, corrupt);
    }
    let bak = path.with_extension("json.bak");
    if let Ok(raw) = fs::read_to_string(&bak) {
        if let Ok(parsed) = serde_json::from_str::<T>(&raw) {
            let _ = fs::copy(&bak, path);
            return Some(parsed);
        }
    }
    None
}

fn atomic_write_json<T: Serialize>(path: &PathBuf, data: &T) {
    let Ok(serialized) = serde_json::to_vec_pretty(data) else {
        return;
    };
    write_atomic_bytes(path, &serialized);
}

fn atomic_write_compact_json<T: Serialize>(path: &PathBuf, data: &T) {
    let Ok(serialized) = serde_json::to_vec(data) else {
        return;
    };
    write_atomic_bytes(path, &serialized);
}

fn write_atomic_bytes(path: &PathBuf, serialized: &[u8]) {
    let tmp = path.with_extension("json.tmp");
    let bak = path.with_extension("json.bak");
    if let Ok(mut file) = fs::File::create(&tmp) {
        if file.write_all(serialized).is_ok() && file.sync_all().is_ok() {
            drop(file);
            if path.exists() {
                let _ = fs::copy(path, &bak);
            }
            let _ = fs::rename(&tmp, path);
        }
    }
}

fn default_commands() -> Vec<CommandItem> {
    let now = iso_now();
    vec![
        CommandItem {
            id: new_id(),
            trigger: "@sig".to_string(),
            text: "Best regards,\nAyesha Khan · Product".to_string(),
            enabled: true,
            group: None,
            created_at: now.clone(),
            updated_at: now.clone(),
        },
        CommandItem {
            id: new_id(),
            trigger: "@thanks".to_string(),
            text: "Thanks for the quick reply — I'll take a look this afternoon.".to_string(),
            enabled: true,
            group: None,
            created_at: now.clone(),
            updated_at: now,
        },
    ]
}

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn iso_now() -> String {
    let secs = now_secs();
    format!("{}Z", secs)
}

fn exe_modified_iso() -> Option<String> {
    let secs = std::env::current_exe()
        .ok()?
        .metadata()
        .ok()?
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_secs();
    Some(format!("{}Z", secs))
}

pub fn new_id() -> String {
    format!(
        "{}-{}-{}",
        random_hex(8),
        random_hex(4),
        random_hex(12)
    )
}

fn random_seed() -> u64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9E3779B97F4A7C15);
    let addr = &nanos as *const u64 as usize as u64;
    let mut x = nanos ^ addr.rotate_left(17) ^ 0xBF58476D1CE4E5B9;
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D049BB133111EB);
    x ^ (x >> 31)
}

fn random_hex(len: usize) -> String {
    const HEX: &[u8] = b"0123456789abcdef";
    let mut out = String::with_capacity(len);
    let mut state = random_seed();
    for i in 0..len {
        if i % 8 == 0 {
            state ^= random_seed().wrapping_add(i as u64);
        }
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
        let idx = ((state >> 32) as usize) % 16;
        out.push(HEX[idx] as char);
    }
    out
}

fn generate_pair_code() -> (String, u64) {
    const CHARS: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut code = String::with_capacity(6);
    let mut state = random_seed();
    for i in 0..6 {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407 + i);
        let idx = ((state >> 32) as usize) % CHARS.len();
        code.push(CHARS[idx] as char);
    }
    (code, now_secs() + 300)
}

#[cfg(windows)]
pub fn sync_autostart(enabled: bool) {
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
        KEY_SET_VALUE, REG_SZ,
    };

    let subkey: Vec<u16> = "Software\\Microsoft\\Windows\\CurrentVersion\\Run\0"
        .encode_utf16()
        .collect();
    let val_name: Vec<u16> = "Mentions\0".encode_utf16().collect();

    unsafe {
        let mut hkey: HKEY = std::ptr::null_mut();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            KEY_SET_VALUE,
            &mut hkey,
        ) == 0
        {
            if enabled {
                if let Ok(exe) = std::env::current_exe() {
                    let quoted = format!("\"{}\"\0", exe.display());
                    let wide: Vec<u16> = quoted.encode_utf16().collect();
                    let _ = RegSetValueExW(
                        hkey,
                        val_name.as_ptr(),
                        0,
                        REG_SZ,
                        wide.as_ptr() as *const u8,
                        (wide.len() * 2) as u32,
                    );
                }
            } else {
                let _ = RegDeleteValueW(hkey, val_name.as_ptr());
            }
            let _ = RegCloseKey(hkey);
        }
    }
}

#[cfg(not(windows))]
pub fn sync_autostart(_enabled: bool) {}

const SECRET_ENTROPY: &[u8] = b"Mentions.GeminiApiKey.v1";

fn secrets_path() -> PathBuf {
    resolve_data_dir().join("secrets.bin")
}

pub fn has_gemini_api_key() -> bool {
    load_gemini_api_key().is_some()
}

#[cfg(windows)]
pub fn save_gemini_api_key(raw: &str) -> Result<(), String> {
    let path = secrets_path();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        if path.exists() {
            let _ = fs::remove_file(&path);
        }
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let encrypted = dpapi_protect(trimmed.as_bytes())?;
    let tmp = path.with_extension("bin.tmp");
    let mut file = fs::File::create(&tmp).map_err(|_| "Failed to write encrypted key".to_string())?;
    file.write_all(&encrypted)
        .and_then(|_| file.sync_all())
        .map_err(|_| "Failed to flush encrypted key".to_string())?;
    drop(file);
    fs::rename(&tmp, &path).map_err(|_| "Failed to save encrypted key".to_string())
}

#[cfg(not(windows))]
pub fn save_gemini_api_key(raw: &str) -> Result<(), String> {
    let path = secrets_path();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        if path.exists() {
            let _ = fs::remove_file(&path);
        }
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    fs::write(&path, trimmed.as_bytes()).map_err(|_| "Failed to save key".to_string())
}

#[cfg(windows)]
pub fn load_gemini_api_key() -> Option<String> {
    let raw = fs::read(secrets_path()).ok()?;
    if raw.is_empty() {
        return None;
    }
    let plain = dpapi_unprotect(&raw)?;
    let key = String::from_utf8(plain).ok()?.trim().to_string();
    if key.is_empty() {
        None
    } else {
        Some(key)
    }
}

#[cfg(not(windows))]
pub fn load_gemini_api_key() -> Option<String> {
    let key = fs::read_to_string(secrets_path()).ok()?.trim().to_string();
    if key.is_empty() {
        None
    } else {
        Some(key)
    }
}

#[cfg(windows)]
fn dpapi_protect(plain: &[u8]) -> Result<Vec<u8>, String> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: plain.len() as u32,
        pbData: plain.as_ptr() as *mut u8,
    };
    let ent_blob = CRYPT_INTEGER_BLOB {
        cbData: SECRET_ENTROPY.len() as u32,
        pbData: SECRET_ENTROPY.as_ptr() as *mut u8,
    };
    let mut out_blob = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };

    let ok = unsafe {
        CryptProtectData(
            &in_blob,
            std::ptr::null(),
            &ent_blob,
            std::ptr::null(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    };
    if ok == 0 || out_blob.pbData.is_null() {
        return Err("Failed to encrypt API key with Windows DPAPI".to_string());
    }
    let bytes = unsafe {
        let slice = std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize);
        let out = slice.to_vec();
        LocalFree(out_blob.pbData as _);
        out
    };
    Ok(bytes)
}

#[cfg(windows)]
fn dpapi_unprotect(cipher: &[u8]) -> Option<Vec<u8>> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: cipher.len() as u32,
        pbData: cipher.as_ptr() as *mut u8,
    };
    let ent_blob = CRYPT_INTEGER_BLOB {
        cbData: SECRET_ENTROPY.len() as u32,
        pbData: SECRET_ENTROPY.as_ptr() as *mut u8,
    };
    let mut out_blob = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };

    let ok = unsafe {
        CryptUnprotectData(
            &in_blob,
            std::ptr::null_mut(),
            &ent_blob,
            std::ptr::null(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    };
    if ok == 0 || out_blob.pbData.is_null() {
        return None;
    }
    let bytes = unsafe {
        let slice = std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize);
        let out = slice.to_vec();
        LocalFree(out_blob.pbData as _);
        out
    };
    Some(bytes)
}