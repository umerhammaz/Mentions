#[cfg(windows)]
use crate::sound;
use serde_json::{json, Value};
#[cfg(windows)]
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
#[cfg(windows)]
use std::sync::mpsc;
use std::sync::{Arc, Mutex, OnceLock};
#[cfg(windows)]
use std::thread;
#[cfg(windows)]
use std::time::{Duration, Instant};

pub const MIC_SAMPLE_RATE: u32 = 16_000;
pub const MIC_CHUNK_BYTES: usize = 3_200; // 100ms @ 16kHz 16-bit mono

const CLIP_SAMPLE_THRESHOLD: i32 = 32_440; // ~99% full scale
const CLIP_POOR_PCT: f32 = 2.0;
const CLIP_OKAY_PCT: f32 = 0.5;
const SNR_GOOD_DB: f32 = 15.0;
const SNR_OKAY_DB: f32 = 8.0;
const QUIET_POOR_DBFS: f32 = -52.0;
const QUIET_OKAY_DBFS: f32 = -36.0;
const HUM_BAND_RATIO_MIN: f32 = 0.30;
const DOWNGRADE_STREAK: u8 = 4; // ~400ms sustained
const UPGRADE_STREAK: u8 = 8; // ~800ms clean
const MIN_TRACK_WINDOW: usize = 12; // 1.2s sliding minimum detects constant unbroken noise

pub const DOT_BGR_GOOD: u32 = 0x0066_D98A;
pub const DOT_BGR_OKAY: u32 = 0x003B_B5F5;
pub const DOT_BGR_POOR: u32 = 0x0052_5CF0;

#[cfg(windows)]
const WASAPI_BUFFER_HNS: i64 = 2_000_000; // 200ms kernel ring buffer
#[cfg(windows)]
const WINMM_RING_BUFFERS: usize = 8; // 800ms fallback headroom
#[cfg(windows)]
const MAX_CAPTURE_RECOVERIES: u32 = 3;
#[cfg(windows)]
const FLAG_DATA_DISCONTINUITY: u32 = 0x1;
#[cfg(windows)]
const FLAG_SILENT: u32 = 0x2;
#[cfg(windows)]
const MIC_CHECK_DURATION_MS: u64 = 2_500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MicGrade {
    Good,
    Okay,
    Poor,
}

impl MicGrade {
    pub fn as_str(self) -> &'static str {
        match self {
            MicGrade::Good => "good",
            MicGrade::Okay => "okay",
            MicGrade::Poor => "poor",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            MicGrade::Good => "Good",
            MicGrade::Okay => "Okay",
            MicGrade::Poor => "Poor",
        }
    }

    pub fn dot_bgr(self) -> u32 {
        match self {
            MicGrade::Good => DOT_BGR_GOOD,
            MicGrade::Okay => DOT_BGR_OKAY,
            MicGrade::Poor => DOT_BGR_POOR,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct MicDeviceMeta {
    pub id: String,
    pub name: String,
    pub is_bt_hfp: bool,
    pub native_sample_rate: u32,
    pub endpoint_muted: Option<bool>,
    pub endpoint_volume: Option<f32>,
    pub backend: String,
}

impl MicDeviceMeta {
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "isBtHfp": self.is_bt_hfp,
            "nativeSampleRate": self.native_sample_rate,
            "muted": self.endpoint_muted,
            "volume": self.endpoint_volume,
        })
    }
}

#[derive(Clone, Debug)]
pub struct MicQualitySnapshot {
    pub grade: MicGrade,
    pub reason: String,
    pub speech_dbfs: f32,
    pub noise_dbfs: f32,
    pub snr_db: f32,
    pub clipping_pct: f32,
    pub speech_band_ratio: f32,
    pub level_pct: u8,
    pub dropouts: u64,
    pub is_speech: bool,
    pub speech_detected: bool,
    pub device_name: String,
    pub is_bt_hfp: bool,
    pub native_sample_rate: u32,
    pub endpoint_muted: Option<bool>,
    pub endpoint_volume: Option<f32>,
    pub backend: String,
}

impl Default for MicQualitySnapshot {
    fn default() -> Self {
        Self {
            grade: MicGrade::Good,
            reason: String::new(),
            speech_dbfs: -90.0,
            noise_dbfs: -90.0,
            snr_db: 0.0,
            clipping_pct: 0.0,
            speech_band_ratio: 1.0,
            level_pct: 0,
            dropouts: 0,
            is_speech: false,
            speech_detected: false,
            device_name: String::new(),
            is_bt_hfp: false,
            native_sample_rate: 0,
            endpoint_muted: None,
            endpoint_volume: None,
            backend: String::new(),
        }
    }
}

impl MicQualitySnapshot {
    pub fn pill_badge(&self) -> String {
        if self.reason.is_empty() {
            format!("Mic: {}", self.grade.label())
        } else {
            format!("Mic: {} ({})", self.grade.label(), self.reason)
        }
    }

    pub fn fix_hint(&self) -> String {
        match self.reason.as_str() {
            "Muted" => "Microphone is muted in Windows or on its hardware switch.".to_string(),
            "Clipping" => "Audio is distorting. Lower Windows mic level or turn off Mic Boost.".to_string(),
            "Drops" => "Audio frames dropped. Check USB/Bluetooth stability or close heavy audio apps.".to_string(),
            "High noise" => "Heavy background noise or static. Move closer to the mic or pick another input.".to_string(),
            "Noisy" => "Moderate background noise. Reducing fan/room noise will improve accuracy.".to_string(),
            "Hum" => "Strong low-frequency hum or rumble detected on this microphone.".to_string(),
            "Too quiet" => "Signal is very quiet. Raise Windows mic volume or speak closer to the mic.".to_string(),
            "Quiet" => "Mic level is slightly low. Raising input gain will sharpen transcription.".to_string(),
            "BT HFP" => "Bluetooth Hands-Free profile (narrowband) active; wired/USB mics transcribe cleaner.".to_string(),
            _ => if self.speech_detected {
                "Microphone signal is clean and well-balanced.".to_string()
            } else {
                "Noise floor looks clean. Speak during the test to verify vocal level.".to_string()
            },
        }
    }

    pub fn to_json(&self) -> Value {
        json!({
            "grade": self.grade.as_str(),
            "label": self.grade.label(),
            "reason": self.reason,
            "hint": self.fix_hint(),
            "speechDbfs": (self.speech_dbfs * 10.0).round() / 10.0,
            "noiseDbfs": (self.noise_dbfs * 10.0).round() / 10.0,
            "snrDb": (self.snr_db * 10.0).round() / 10.0,
            "clippingPct": (self.clipping_pct * 100.0).round() / 100.0,
            "speechBandRatio": (self.speech_band_ratio * 100.0).round() / 100.0,
            "levelPct": self.level_pct,
            "dropouts": self.dropouts,
            "speechDetected": self.speech_detected,
            "deviceName": self.device_name,
            "isBtHfp": self.is_bt_hfp,
            "nativeSampleRate": self.native_sample_rate,
            "endpointMuted": self.endpoint_muted,
            "endpointVolume": self.endpoint_volume,
            "backend": self.backend,
        })
    }
}

#[cfg(windows)]
pub struct MicFrame {
    pub pcm: Vec<u8>,
    pub is_speech: bool,
    pub quality: MicQualitySnapshot,
}

static LATEST_QUALITY: OnceLock<Mutex<MicQualitySnapshot>> = OnceLock::new();
#[cfg(windows)]
static MIC_CHECK_ACTIVE: AtomicBool = AtomicBool::new(false);

fn quality_cell() -> &'static Mutex<MicQualitySnapshot> {
    LATEST_QUALITY.get_or_init(|| Mutex::new(MicQualitySnapshot::default()))
}

#[cfg(windows)]
pub fn publish_quality(snap: &MicQualitySnapshot) {
    if let Ok(mut g) = quality_cell().lock() {
        *g = snap.clone();
    }
}

pub fn latest_quality_json() -> Value {
    quality_cell()
        .lock()
        .map(|g| g.to_json())
        .unwrap_or_else(|_| MicQualitySnapshot::default().to_json())
}

pub fn pcm16_rms(bytes: &[u8]) -> f32 {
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

fn rms_to_dbfs(rms: f32) -> f32 {
    if !rms.is_finite() || rms <= 0.5 {
        return -90.0;
    }
    (20.0 * (rms / 32_768.0).log10()).clamp(-90.0, 0.0)
}

fn dbfs_to_level_pct(dbfs: f32) -> u8 {
    (((dbfs + 60.0) / 54.0).clamp(0.0, 1.0) * 100.0).round() as u8
}

// 2nd-order constant-skirt bandpass biquad centered at ~1150 Hz (300..3400 Hz @ 16 kHz)
// for zero-allocation speech-band vs hum/hiss discrimination.
struct VoiceBandBiquad {
    b0: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    x1: f32,
    x2: f32,
    y1: f32,
    y2: f32,
}

impl VoiceBandBiquad {
    fn new_16k() -> Self {
        let sr = MIC_SAMPLE_RATE as f32;
        let f0 = 1_150.0_f32;
        let q = 0.72_f32;
        let w0 = std::f32::consts::TAU * f0 / sr;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() / (2.0 * q);
        let a0 = 1.0 + alpha;
        Self {
            b0: alpha / a0,
            b2: -alpha / a0,
            a1: (-2.0 * cos_w0) / a0,
            a2: (1.0 - alpha) / a0,
            x1: 0.0,
            x2: 0.0,
            y1: 0.0,
            y2: 0.0,
        }
    }

    fn process(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.b2 * self.x2 - self.a1 * self.y1 - self.a2 * self.y2;
        if !y.is_finite() {
            self.reset();
            return 0.0;
        }
        self.x2 = self.x1;
        self.x1 = x;
        self.y2 = self.y1;
        self.y1 = y;
        y
    }

    fn reset(&mut self) {
        self.x1 = 0.0;
        self.x2 = 0.0;
        self.y1 = 0.0;
        self.y2 = 0.0;
    }
}

pub struct MicAnalyzer {
    meta: MicDeviceMeta,
    min_speech_rms: f32,
    hpf_alpha: f32,
    hpf_prev_in: f32,
    hpf_prev_out: f32,
    band: VoiceBandBiquad,
    noise_rms: f32,
    noise_calibrated: bool,
    min_window: [f32; MIN_TRACK_WINDOW],
    min_pos: usize,
    min_filled: bool,
    speech_rms: f32,
    speech_band_ema: f32,
    clip_pct_ema: f32,
    speech_frames: u32,
    silent_frames: u32,
    total_frames: u32,
    dropouts: u64,
    grade: MicGrade,
    reason: String,
    worse_streak: u8,
    better_streak: u8,
}

impl MicAnalyzer {
    pub fn new(meta: MicDeviceMeta, min_speech_rms: u32) -> Self {
        let dt = 1.0 / MIC_SAMPLE_RATE as f32;
        let rc = 1.0 / (std::f32::consts::TAU * 80.0);
        let hpf_alpha = rc / (rc + dt);
        let init_grade = if meta.endpoint_muted == Some(true)
            || meta.endpoint_volume.is_some_and(|v| v < 0.02)
        {
            MicGrade::Poor
        } else if meta.is_bt_hfp || (meta.native_sample_rate > 0 && meta.native_sample_rate <= 8_000)
        {
            MicGrade::Okay
        } else {
            MicGrade::Good
        };
        let init_reason = if init_grade == MicGrade::Poor {
            "Muted".to_string()
        } else if init_grade == MicGrade::Okay {
            "BT HFP".to_string()
        } else {
            String::new()
        };
        let min_rms = min_speech_rms.max(20) as f32;
        Self {
            meta,
            min_speech_rms: min_rms,
            hpf_alpha,
            hpf_prev_in: 0.0,
            hpf_prev_out: 0.0,
            band: VoiceBandBiquad::new_16k(),
            noise_rms: (min_rms * 0.45).max(20.0),
            noise_calibrated: false,
            min_window: [f32::MAX; MIN_TRACK_WINDOW],
            min_pos: 0,
            min_filled: false,
            speech_rms: 0.0,
            speech_band_ema: 1.0,
            clip_pct_ema: 0.0,
            speech_frames: 0,
            silent_frames: 0,
            total_frames: 0,
            dropouts: 0,
            grade: init_grade,
            reason: init_reason,
            worse_streak: 0,
            better_streak: 0,
        }
    }

    pub fn update_meta(&mut self, meta: MicDeviceMeta) {
        self.meta = meta;
    }

    pub fn record_dropouts(&mut self, count: u64) {
        self.dropouts = self.dropouts.saturating_add(count);
    }

    pub fn process_chunk(
        &mut self,
        pcm_le: &mut [u8],
        hw_silent: bool,
        hw_discontinuity: bool,
    ) -> MicQualitySnapshot {
        self.total_frames = self.total_frames.saturating_add(1);
        if hw_discontinuity {
            self.dropouts = self.dropouts.saturating_add(1);
        }

        let sample_count = pcm_le.len() / 2;
        if sample_count == 0 {
            return self.snapshot(0.0, false);
        }

        let mut sum_sq_raw: f64 = 0.0;
        let mut sum_sq_hpf: f64 = 0.0;
        let mut sum_sq_band: f64 = 0.0;
        let mut clipped: usize = 0;

        for chunk in pcm_le.chunks_exact_mut(2) {
            let raw_i16 = i16::from_le_bytes([chunk[0], chunk[1]]);
            if (raw_i16 as i32).abs() >= CLIP_SAMPLE_THRESHOLD {
                clipped += 1;
            }
            let x = raw_i16 as f32;
            sum_sq_raw += (x as f64) * (x as f64);

            // 80 Hz 1st-order HPF strips DC bias and 50/60 Hz hum before VAD and Gemini upload.
            let y = self.hpf_alpha * (self.hpf_prev_out + x - self.hpf_prev_in);
            let y = if y.is_finite() {
                self.hpf_prev_in = x;
                self.hpf_prev_out = y;
                y
            } else {
                self.hpf_prev_in = 0.0;
                self.hpf_prev_out = 0.0;
                0.0
            };

            let out_i16 = y.round().clamp(i16::MIN as f32, i16::MAX as f32) as i16;
            let bytes = out_i16.to_le_bytes();
            chunk[0] = bytes[0];
            chunk[1] = bytes[1];

            let b = self.band.process(y);
            sum_sq_hpf += (y as f64) * (y as f64);
            sum_sq_band += (b as f64) * (b as f64);
        }

        let raw_rms = (sum_sq_raw / sample_count as f64).sqrt() as f32;
        let hpf_rms = (sum_sq_hpf / sample_count as f64).sqrt() as f32;
        let band_rms = (sum_sq_band / sample_count as f64).sqrt() as f32;
        let clip_pct = (clipped as f32 / sample_count as f32) * 100.0;
        let frame_band_ratio = if raw_rms > 40.0 {
            (band_rms / raw_rms).clamp(0.0, 1.0)
        } else {
            1.0
        };

        if hw_silent || raw_rms < 1.5 {
            self.silent_frames = self.silent_frames.saturating_add(1);
        } else {
            self.silent_frames = 0;
        }

        self.min_window[self.min_pos] = hpf_rms;
        self.min_pos += 1;
        if self.min_pos >= MIN_TRACK_WINDOW {
            self.min_pos = 0;
            self.min_filled = true;
        }
        if self.min_filled && !hw_silent {
            let rolling_min = self
                .min_window
                .iter()
                .copied()
                .fold(f32::MAX, f32::min);
            if rolling_min.is_finite() && rolling_min > self.noise_rms {
                self.noise_rms = (self.noise_rms * 0.5 + rolling_min * 0.5).max(1.0);
                self.noise_calibrated = true;
            }
        }

        // Speech gate uses both user floor and adaptive margin above rolling noise floor.
        let adaptive_gate = (self.noise_rms * 2.1).max(self.min_speech_rms);
        let is_speech = !hw_silent
            && hpf_rms >= adaptive_gate
            && (frame_band_ratio >= 0.22 || clip_pct >= CLIP_OKAY_PCT);

        if is_speech {
            self.speech_frames = self.speech_frames.saturating_add(1);
            self.speech_rms = if self.speech_rms <= 0.0 {
                hpf_rms
            } else {
                self.speech_rms * 0.72 + hpf_rms * 0.28
            };
            self.speech_band_ema = self.speech_band_ema * 0.75 + frame_band_ratio * 0.25;
            if hpf_rms < self.noise_rms {
                self.noise_rms = self.noise_rms * 0.8 + hpf_rms * 0.2;
            }
        } else if !hw_silent {
            if !self.noise_calibrated {
                self.noise_rms = hpf_rms.max(1.0);
                self.noise_calibrated = true;
            } else {
                // Asymmetric minimum-statistics tracker: fast down, gradual up on steady room noise.
                let rate = if hpf_rms < self.noise_rms { 0.35 } else { 0.06 };
                self.noise_rms = (self.noise_rms * (1.0 - rate) + hpf_rms * rate).max(1.0);
            }
        }

        self.clip_pct_ema = if clip_pct > self.clip_pct_ema {
            clip_pct
        } else {
            self.clip_pct_ema * 0.82 + clip_pct * 0.18
        };

        let (raw_grade, raw_reason, immediate) = self.evaluate_instant(hw_silent, raw_rms, hpf_rms, frame_band_ratio);
        self.apply_hysteresis(raw_grade, raw_reason, immediate);
        self.snapshot(hpf_rms, is_speech)
    }

    fn evaluate_instant(
        &self,
        hw_silent: bool,
        raw_rms: f32,
        hpf_rms: f32,
        frame_band_ratio: f32,
    ) -> (MicGrade, &'static str, bool) {
        if self.meta.endpoint_muted == Some(true)
            || self.meta.endpoint_volume.is_some_and(|v| v < 0.02)
            || hw_silent
            || (self.total_frames >= 6 && self.silent_frames >= 6)
        {
            return (MicGrade::Poor, "Muted", true);
        }

        if self.clip_pct_ema >= CLIP_POOR_PCT {
            return (MicGrade::Poor, "Clipping", true);
        }

        if self.dropouts >= 2 {
            return (MicGrade::Poor, "Drops", true);
        }

        let noise_dbfs = rms_to_dbfs(self.noise_rms);
        let speech_dbfs = rms_to_dbfs(self.speech_rms);
        let has_speech = self.speech_frames >= 2;
        let snr_db = if has_speech {
            (speech_dbfs - noise_dbfs).max(0.0)
        } else {
            0.0
        };

        // Heavy 50/60 Hz hum, DC bias, or non-vocal rumble dominating the input.
        if raw_rms > 600.0 && frame_band_ratio < HUM_BAND_RATIO_MIN {
            return (MicGrade::Poor, "Hum", false);
        }

        if noise_dbfs > -24.0 && (!has_speech || snr_db < SNR_OKAY_DB) {
            return (MicGrade::Poor, "High noise", false);
        }

        if has_speech {
            if snr_db < SNR_OKAY_DB {
                return (MicGrade::Poor, "High noise", false);
            }
            if speech_dbfs < QUIET_POOR_DBFS {
                return (MicGrade::Poor, "Too quiet", false);
            }
            if self.speech_band_ema < HUM_BAND_RATIO_MIN {
                return (MicGrade::Poor, "Hum", false);
            }
        }

        if self.clip_pct_ema >= CLIP_OKAY_PCT {
            return (MicGrade::Okay, "Clipping", false);
        }
        if self.dropouts == 1 {
            return (MicGrade::Okay, "Drops", false);
        }
        if has_speech && snr_db < SNR_GOOD_DB {
            return (MicGrade::Okay, "Noisy", false);
        }
        if !has_speech && noise_dbfs > -32.0 {
            return (MicGrade::Okay, "Noisy", false);
        }
        if has_speech && speech_dbfs < QUIET_OKAY_DBFS {
            return (MicGrade::Okay, "Quiet", false);
        }
        if self.meta.endpoint_volume.is_some_and(|v| v < 0.25) {
            return (MicGrade::Okay, "Quiet", false);
        }
        if self.meta.is_bt_hfp
            || (self.meta.native_sample_rate > 0 && self.meta.native_sample_rate <= 8_000)
        {
            return (MicGrade::Okay, "BT HFP", false);
        }

        (MicGrade::Good, "", false)
    }

    fn apply_hysteresis(&mut self, next: MicGrade, reason: &'static str, immediate: bool) {
        let rank = |g: MicGrade| match g {
            MicGrade::Good => 2u8,
            MicGrade::Okay => 1u8,
            MicGrade::Poor => 0u8,
        };
        let cur_rank = rank(self.grade);
        let next_rank = rank(next);

        if next_rank < cur_rank {
            self.better_streak = 0;
            self.worse_streak = self.worse_streak.saturating_add(1);
            if immediate || self.worse_streak >= DOWNGRADE_STREAK {
                self.grade = next;
                self.reason = reason.to_string();
                self.worse_streak = 0;
            }
        } else if next_rank > cur_rank {
            self.worse_streak = 0;
            self.better_streak = self.better_streak.saturating_add(1);
            if self.better_streak >= UPGRADE_STREAK {
                self.grade = next;
                self.reason = reason.to_string();
                self.better_streak = 0;
            }
        } else {
            self.worse_streak = 0;
            self.better_streak = 0;
            if self.reason != reason {
                self.reason = reason.to_string();
            }
        }
    }

    fn snapshot(&self, frame_rms: f32, is_speech: bool) -> MicQualitySnapshot {
        let noise_dbfs = rms_to_dbfs(self.noise_rms);
        let speech_dbfs = if self.speech_frames > 0 {
            rms_to_dbfs(self.speech_rms)
        } else {
            rms_to_dbfs(frame_rms)
        };
        let snr_db = if self.speech_frames > 0 {
            (speech_dbfs - noise_dbfs).max(0.0)
        } else {
            0.0
        };
        MicQualitySnapshot {
            grade: self.grade,
            reason: self.reason.clone(),
            speech_dbfs,
            noise_dbfs,
            snr_db,
            clipping_pct: self.clip_pct_ema,
            speech_band_ratio: self.speech_band_ema,
            level_pct: dbfs_to_level_pct(rms_to_dbfs(frame_rms)),
            dropouts: self.dropouts,
            is_speech,
            speech_detected: self.speech_frames >= 2,
            device_name: self.meta.name.clone(),
            is_bt_hfp: self.meta.is_bt_hfp,
            native_sample_rate: self.meta.native_sample_rate,
            endpoint_muted: self.meta.endpoint_muted,
            endpoint_volume: self.meta.endpoint_volume,
            backend: self.meta.backend.clone(),
        }
    }
}

#[cfg(windows)]
pub struct CaptureHandle {
    stop_flag: Arc<AtomicBool>,
    join: Option<thread::JoinHandle<()>>,
}

#[cfg(windows)]
impl CaptureHandle {
    pub fn stop_and_join(mut self) {
        self.stop_flag.store(true, Ordering::Release);
        if let Some(h) = self.join.take() {
            let _ = h.join();
        }
    }
}

#[cfg(windows)]
impl Drop for CaptureHandle {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        if let Some(h) = self.join.take() {
            let _ = h.join();
        }
    }
}

#[cfg(windows)]
struct ComMtaGuard;

#[cfg(windows)]
impl ComMtaGuard {
    fn init() -> Self {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(
                None,
                windows::Win32::System::Com::COINIT_MULTITHREADED,
            );
        }
        Self
    }
}

#[cfg(windows)]
impl Drop for ComMtaGuard {
    fn drop(&mut self) {
        unsafe {
            windows::Win32::System::Com::CoUninitialize();
        }
    }
}

#[cfg(windows)]
unsafe fn read_prop_string(
    store: &windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore,
    key: &windows::Win32::UI::Shell::PropertiesSystem::PROPERTYKEY,
) -> Option<String> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;

    unsafe {
        let pv = store.GetValue(key).ok()?;
        let pw = PropVariantToStringAlloc(&pv).ok()?;
        let text = pw.to_string().unwrap_or_default();
        CoTaskMemFree(Some(pw.0.cast()));
        let trimmed = text.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    }
}

#[cfg(windows)]
unsafe fn inspect_capture_device(
    dev: &windows::Win32::Media::Audio::IMMDevice,
    backend: &str,
) -> MicDeviceMeta {
    use windows::core::GUID;
    use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
    use windows::Win32::Media::Audio::IAudioClient;
    use windows::Win32::System::Com::{CoTaskMemFree, CLSCTX_ALL, STGM_READ};
    use windows::Win32::UI::Shell::PropertiesSystem::PROPERTYKEY;

    const PKEY_FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
        fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
        pid: 14,
    };
    const PKEY_ENUMERATOR: PROPERTYKEY = PROPERTYKEY {
        fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
        pid: 24,
    };

    unsafe {
        let id = dev
            .GetId()
            .ok()
            .map(|pw| {
                let s = pw.to_string().unwrap_or_default();
                CoTaskMemFree(Some(pw.0.cast()));
                s
            })
            .unwrap_or_default();
        let store = dev.OpenPropertyStore(STGM_READ).ok();
        let name = store
            .as_ref()
            .and_then(|st| read_prop_string(st, &PKEY_FRIENDLY_NAME))
            .unwrap_or_else(|| "Default microphone".to_string());
        let enumerator = store
            .as_ref()
            .and_then(|st| read_prop_string(st, &PKEY_ENUMERATOR))
            .unwrap_or_default();
        let is_bt_hfp = enumerator.eq_ignore_ascii_case("BTHHFENUM")
            || name.to_ascii_lowercase().contains("hands-free");

        let native_sample_rate = dev
            .Activate::<IAudioClient>(CLSCTX_ALL, None)
            .ok()
            .and_then(|client| {
                let mix = client.GetMixFormat().ok()?;
                let sr = (*mix).nSamplesPerSec;
                CoTaskMemFree(Some(mix.cast()));
                Some(sr)
            })
            .unwrap_or(0);

        let vol: Result<IAudioEndpointVolume, _> = dev.Activate(CLSCTX_ALL, None);
        let endpoint_muted = vol
            .as_ref()
            .ok()
            .and_then(|v| v.GetMute().ok().map(|b| b.as_bool()));
        let endpoint_volume = vol
            .as_ref()
            .ok()
            .and_then(|v| v.GetMasterVolumeLevelScalar().ok());

        MicDeviceMeta {
            id,
            name,
            is_bt_hfp,
            native_sample_rate,
            endpoint_muted,
            endpoint_volume,
            backend: backend.to_string(),
        }
    }
}

#[cfg(windows)]
pub fn list_input_devices() -> Vec<MicDeviceMeta> {
    use windows::Win32::Media::Audio::{
        eCapture, IMMDeviceEnumerator, MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
    };
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};

    let _com = ComMtaGuard::init();
    unsafe {
        let Ok(enumerator): windows::core::Result<IMMDeviceEnumerator> =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return Vec::new();
        };
        let Ok(col) = enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE) else {
            return Vec::new();
        };
        let count = col.GetCount().unwrap_or(0);
        let mut out = Vec::with_capacity(count as usize);
        for i in 0..count {
            if let Ok(dev) = col.Item(i) {
                let meta = inspect_capture_device(&dev, "wasapi");
                if !meta.id.is_empty() {
                    out.push(meta);
                }
            }
        }
        out
    }
}

#[cfg(not(windows))]
pub fn list_input_devices() -> Vec<MicDeviceMeta> {
    Vec::new()
}

#[cfg(windows)]
struct WasapiCapture {
    client: windows::Win32::Media::Audio::IAudioClient,
    capture: windows::Win32::Media::Audio::IAudioCaptureClient,
    event: *mut core::ffi::c_void,
    meta: MicDeviceMeta,
    started: bool,
    first_packet: bool,
}

#[cfg(windows)]
impl WasapiCapture {
    unsafe fn open(device_id: Option<&str>) -> Result<Self, String> {
        use windows::core::{Interface, PCWSTR};
        use windows::Win32::Foundation::{BOOL, HANDLE};
        use windows::Win32::Media::Audio::{
            eCapture, eConsole, AudioCategory_Speech, AudioClientProperties, IAudioCaptureClient,
            IAudioClient, IAudioClient2, IMMDeviceEnumerator, MMDeviceEnumerator,
            AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
            AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
            AUDCLNT_STREAMOPTIONS_NONE, WAVEFORMATEX,
        };
        use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::CreateEventW;

        const WAVE_FORMAT_PCM: u16 = 1;

        unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                    .map_err(|_| "Audio enumerator unavailable".to_string())?;

            let dev = device_id
                .filter(|s| !s.trim().is_empty())
                .and_then(|id| {
                    let wide: Vec<u16> = format!("{}\0", id.trim()).encode_utf16().collect();
                    enumerator.GetDevice(PCWSTR(wide.as_ptr())).ok()
                })
                .or_else(|| enumerator.GetDefaultAudioEndpoint(eCapture, eConsole).ok())
                .ok_or_else(|| "No microphone available".to_string())?;

            let meta = inspect_capture_device(&dev, "wasapi");
            let wfx = WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_PCM,
                nChannels: 1,
                nSamplesPerSec: MIC_SAMPLE_RATE,
                nAvgBytesPerSec: MIC_SAMPLE_RATE * 2,
                nBlockAlign: 2,
                wBitsPerSample: 16,
                cbSize: 0,
            };

            let base_flags =
                AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;

            // Try event-driven shared capture first; fall back to polled WASAPI if a driver rejects EVENTCALLBACK + AUTOCONVERTPCM.
            let mut client: IAudioClient = dev
                .Activate(CLSCTX_ALL, None)
                .map_err(|_| "Could not activate microphone".to_string())?;
            apply_speech_category(&client);

            let mut event: *mut core::ffi::c_void = std::ptr::null_mut();
            let ev_init = client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                base_flags | AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                WASAPI_BUFFER_HNS,
                0,
                &wfx,
                None,
            );
            if ev_init.is_ok() {
                let raw_ev = CreateEventW(std::ptr::null(), 0, 0, std::ptr::null());
                if !raw_ev.is_null() && client.SetEventHandle(HANDLE(raw_ev)).is_ok() {
                    event = raw_ev;
                } else if !raw_ev.is_null() {
                    CloseHandle(raw_ev);
                }
            }
            if event.is_null() {
                client = dev
                    .Activate(CLSCTX_ALL, None)
                    .map_err(|_| "Could not activate microphone".to_string())?;
                apply_speech_category(&client);
                client
                    .Initialize(
                        AUDCLNT_SHAREMODE_SHARED,
                        base_flags,
                        WASAPI_BUFFER_HNS,
                        0,
                        &wfx,
                        None,
                    )
                    .map_err(|_| "Failed to initialize microphone".to_string())?;
            }

            let capture: IAudioCaptureClient = client
                .GetService()
                .map_err(|_| "Capture service unavailable".to_string())?;
            client
                .Start()
                .map_err(|_| "Failed to start microphone".to_string())?;

            Ok(Self {
                client,
                capture,
                event,
                meta,
                started: true,
                first_packet: true,
            })
        }
    }

    unsafe fn drain_packets(
        &mut self,
        accum: &mut Vec<u8>,
        saw_silent: &mut bool,
        saw_discontinuity: &mut bool,
    ) -> Result<(), windows::core::Error> {
        unsafe {
            loop {
                let packet_frames = self.capture.GetNextPacketSize()?;
                if packet_frames == 0 {
                    break;
                }
                let mut ptr: *mut u8 = std::ptr::null_mut();
                let mut frames: u32 = 0;
                let mut flags: u32 = 0;
                self.capture
                    .GetBuffer(&mut ptr, &mut frames, &mut flags, None, None)?;
                let byte_len = (frames as usize) * 2;
                if byte_len > 0 {
                    if (flags & FLAG_SILENT) != 0 || ptr.is_null() {
                        *saw_silent = true;
                        accum.resize(accum.len() + byte_len, 0);
                    } else {
                        let slice = std::slice::from_raw_parts(ptr, byte_len);
                        accum.extend_from_slice(slice);
                    }
                }
                // Windows marks the very first packet after Start() with DATA_DISCONTINUITY by spec.
                if !self.first_packet && (flags & FLAG_DATA_DISCONTINUITY) != 0 {
                    *saw_discontinuity = true;
                }
                self.first_packet = false;
                self.capture.ReleaseBuffer(frames)?;
            }
            Ok(())
        }
    }
}

#[cfg(windows)]
unsafe fn apply_speech_category(client: &windows::Win32::Media::Audio::IAudioClient) {
    use windows::core::Interface;
    use windows::Win32::Foundation::BOOL;
    use windows::Win32::Media::Audio::{
        AudioCategory_Speech, AudioClientProperties, IAudioClient2, AUDCLNT_STREAMOPTIONS_NONE,
    };

    unsafe {
        if let Ok(client2) = client.cast::<IAudioClient2>() {
            let props = AudioClientProperties {
                cbSize: std::mem::size_of::<AudioClientProperties>() as u32,
                bIsOffload: BOOL(0),
                eCategory: AudioCategory_Speech,
                Options: AUDCLNT_STREAMOPTIONS_NONE,
            };
            let _ = client2.SetClientProperties(&props);
        }
    }
}

#[cfg(windows)]
impl Drop for WasapiCapture {
    fn drop(&mut self) {
        unsafe {
            if self.started {
                let _ = self.client.Stop();
            }
            if !self.event.is_null() {
                windows_sys::Win32::Foundation::CloseHandle(self.event);
            }
        }
    }
}

#[cfg(windows)]
fn is_recoverable_capture_err(err: &windows::core::Error) -> bool {
    use windows::Win32::Media::Audio::{
        AUDCLNT_E_DEVICE_INVALIDATED, AUDCLNT_E_DEVICE_IN_USE, AUDCLNT_E_SERVICE_NOT_RUNNING,
    };
    let c = err.code();
    c == AUDCLNT_E_DEVICE_INVALIDATED
        || c == AUDCLNT_E_SERVICE_NOT_RUNNING
        || c == AUDCLNT_E_DEVICE_IN_USE
}

#[cfg(windows)]
fn emit_chunk(
    chunk: &mut Vec<u8>,
    analyzer: &mut MicAnalyzer,
    tx: &mpsc::SyncSender<MicFrame>,
    hw_silent: bool,
    hw_discontinuity: bool,
) -> bool {
    let quality = analyzer.process_chunk(chunk, hw_silent, hw_discontinuity);
    publish_quality(&quality);
    let frame = MicFrame {
        pcm: std::mem::take(chunk),
        is_speech: quality.is_speech,
        quality,
    };
    match tx.try_send(frame) {
        Ok(()) => true,
        Err(mpsc::TrySendError::Full(_)) => {
            analyzer.record_dropouts(1);
            true
        }
        Err(mpsc::TrySendError::Disconnected(_)) => false,
    }
}

#[cfg(windows)]
fn run_winmm_fallback(
    tx: &mpsc::SyncSender<MicFrame>,
    stop_flag: &AtomicBool,
    analyzer: &mut MicAnalyzer,
) -> Result<(), String> {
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
        nChannels: 1,
        nSamplesPerSec: MIC_SAMPLE_RATE,
        nAvgBytesPerSec: MIC_SAMPLE_RATE * 2,
        nBlockAlign: 2,
        wBitsPerSample: 16,
        cbSize: 0,
    };

    let mut hwi: HWAVEIN = std::ptr::null_mut();
    if unsafe { waveInOpen(&mut hwi, WAVE_MAPPER, &fmt, 0, 0, CALLBACK_NULL) != 0 } || hwi.is_null()
    {
        return Err("No microphone available".to_string());
    }

    let mut buffers: Vec<Box<[u8]>> = (0..WINMM_RING_BUFFERS)
        .map(|_| vec![0u8; MIC_CHUNK_BYTES].into_boxed_slice())
        .collect();
    let mut headers: Vec<Box<WAVEHDR>> = Vec::with_capacity(WINMM_RING_BUFFERS);
    for buf in &mut buffers {
        let mut hdr: WAVEHDR = unsafe { std::mem::zeroed() };
        hdr.lpData = buf.as_mut_ptr();
        hdr.dwBufferLength = MIC_CHUNK_BYTES as u32;
        let mut boxed = Box::new(hdr);
        let ok = unsafe {
            waveInPrepareHeader(hwi, boxed.as_mut(), std::mem::size_of::<WAVEHDR>() as u32) == 0
                && waveInAddBuffer(hwi, boxed.as_mut(), std::mem::size_of::<WAVEHDR>() as u32) == 0
        };
        if !ok {
            unsafe {
                waveInReset(hwi);
                for h in &mut headers {
                    waveInUnprepareHeader(hwi, h.as_mut(), std::mem::size_of::<WAVEHDR>() as u32);
                }
                waveInClose(hwi);
            }
            return Err("Failed to start microphone".to_string());
        }
        headers.push(boxed);
    }

    if unsafe { waveInStart(hwi) != 0 } {
        unsafe {
            waveInReset(hwi);
            for h in &mut headers {
                waveInUnprepareHeader(hwi, h.as_mut(), std::mem::size_of::<WAVEHDR>() as u32);
            }
            waveInClose(hwi);
        }
        return Err("Failed to start microphone".to_string());
    }

    let mut idx: usize = 0;
    while !stop_flag.load(Ordering::Acquire) {
        let hdr = &mut headers[idx];
        let hdr_ptr: *const WAVEHDR = &**hdr;
        let ready = unsafe {
            (std::ptr::read_volatile(std::ptr::addr_of!((*hdr_ptr).dwFlags)) & WHDR_DONE) != 0
        };
        std::sync::atomic::fence(Ordering::Acquire);
        if ready {
            let n = (hdr.dwBytesRecorded as usize).min(MIC_CHUNK_BYTES) & !1;
            if n > 0 {
                let mut chunk = buffers[idx][..n].to_vec();
                if !emit_chunk(&mut chunk, analyzer, tx, false, false) {
                    break;
                }
            }
            hdr.dwFlags &= !WHDR_DONE;
            hdr.dwBytesRecorded = 0;
            unsafe {
                let _ = waveInAddBuffer(hwi, hdr.as_mut(), std::mem::size_of::<WAVEHDR>() as u32);
            }
            idx = (idx + 1) % WINMM_RING_BUFFERS;
        } else {
            thread::sleep(Duration::from_millis(8));
        }
    }

    unsafe {
        waveInReset(hwi);
    }
    // Drain any completed or partially-recorded tail buffers so the final syllable is never clipped.
    for offset in 0..WINMM_RING_BUFFERS {
        let i = (idx + offset) % WINMM_RING_BUFFERS;
        let n = (headers[i].dwBytesRecorded as usize).min(MIC_CHUNK_BYTES) & !1;
        if n > 0 {
            let mut chunk = buffers[i][..n].to_vec();
            let _ = emit_chunk(&mut chunk, analyzer, tx, false, false);
        }
    }
    unsafe {
        for h in &mut headers {
            waveInUnprepareHeader(hwi, h.as_mut(), std::mem::size_of::<WAVEHDR>() as u32);
        }
        waveInClose(hwi);
    }
    Ok(())
}

#[cfg(windows)]
pub fn start_capture(
    device_id: Option<String>,
    min_rms: u32,
    queue_cap: usize,
    stop_flag: Arc<AtomicBool>,
) -> Result<(mpsc::Receiver<MicFrame>, CaptureHandle), String> {
    // Release any warm WinMM cue handle before opening mic so BT HFP does not collide.
    sound::release_device();

    let (tx, rx) = mpsc::sync_channel::<MicFrame>(queue_cap.max(8));
    let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<(), String>>(1);
    let stop_c = Arc::clone(&stop_flag);

    let join = thread::spawn(move || {
        let _com = ComMtaGuard::init();
        let initial_wasapi = unsafe { WasapiCapture::open(device_id.as_deref()) };
        match initial_wasapi {
            Ok(mut cap) => {
                let mut analyzer = MicAnalyzer::new(cap.meta.clone(), min_rms);
                publish_quality(&analyzer.snapshot(0.0, false));
                let _ = ready_tx.send(Ok(()));

                let mut accum: Vec<u8> = Vec::with_capacity(MIC_CHUNK_BYTES * 2);
                let mut recoveries: u32 = 0;
                let mut active_cap: Option<WasapiCapture> = Some(cap);

                while !stop_c.load(Ordering::Acquire) {
                    let Some(ref mut c) = active_cap else {
                        break;
                    };
                    if !c.event.is_null() {
                        unsafe {
                            windows_sys::Win32::System::Threading::WaitForSingleObject(c.event, 20);
                        }
                    } else {
                        thread::sleep(Duration::from_millis(10));
                    }

                    let mut saw_silent = false;
                    let mut saw_disc = false;
                    match unsafe { c.drain_packets(&mut accum, &mut saw_silent, &mut saw_disc) } {
                        Ok(()) => {
                            while accum.len() >= MIC_CHUNK_BYTES {
                                let mut chunk: Vec<u8> = accum.drain(..MIC_CHUNK_BYTES).collect();
                                if !emit_chunk(&mut chunk, &mut analyzer, &tx, saw_silent, saw_disc)
                                {
                                    stop_c.store(true, Ordering::Release);
                                    break;
                                }
                                saw_silent = false;
                                saw_disc = false;
                            }
                        }
                        Err(e) if is_recoverable_capture_err(&e) && recoveries < MAX_CAPTURE_RECOVERIES => {
                            recoveries += 1;
                            analyzer.record_dropouts(1);
                            active_cap = None;
                            thread::sleep(Duration::from_millis(40));
                            match unsafe { WasapiCapture::open(device_id.as_deref()) } {
                                Ok(new_cap) => {
                                    analyzer.update_meta(new_cap.meta.clone());
                                    active_cap = Some(new_cap);
                                }
                                Err(_) => {
                                    let _ = run_winmm_fallback(&tx, &stop_c, &mut analyzer);
                                    break;
                                }
                            }
                        }
                        Err(_) => {
                            analyzer.record_dropouts(1);
                            active_cap = None;
                            let _ = run_winmm_fallback(&tx, &stop_c, &mut analyzer);
                            break;
                        }
                    }
                }

                // Flush remaining tail audio cleanly on stop so last words are never clipped.
                if let Some(ref mut c) = active_cap {
                    let mut saw_silent = false;
                    let mut saw_disc = false;
                    let _ = unsafe { c.drain_packets(&mut accum, &mut saw_silent, &mut saw_disc) };
                    let usable = accum.len() & !1;
                    if usable >= 320 {
                        let mut tail = accum[..usable].to_vec();
                        let _ = emit_chunk(&mut tail, &mut analyzer, &tx, saw_silent, saw_disc);
                    }
                }
            }
            Err(_) => {
                let fallback_meta = MicDeviceMeta {
                    name: "Default microphone".to_string(),
                    backend: "winmm-fallback".to_string(),
                    ..MicDeviceMeta::default()
                };
                let mut analyzer = MicAnalyzer::new(fallback_meta, min_rms);
                let _ = ready_tx.send(Ok(()));
                let _ = run_winmm_fallback(&tx, &stop_c, &mut analyzer);
            }
        }
    });

    match ready_rx.recv_timeout(Duration::from_secs(3)) {
        Ok(Ok(())) => Ok((
            rx,
            CaptureHandle {
                stop_flag,
                join: Some(join),
            },
        )),
        Ok(Err(e)) => {
            stop_flag.store(true, Ordering::Release);
            let _ = join.join();
            Err(e)
        }
        Err(_) => {
            stop_flag.store(true, Ordering::Release);
            let _ = join.join();
            Err("Timed out opening microphone".to_string())
        }
    }
}

#[cfg(windows)]
pub fn test_mic_quality_sync(device_id: Option<&str>, min_rms: u32) -> Result<Value, String> {
    if crate::voice::is_busy() || crate::live_chat::is_active() {
        return Err("Stop active Voice Dictation or Live Talk before testing mic.".to_string());
    }
    if MIC_CHECK_ACTIVE.swap(true, Ordering::AcqRel) {
        return Err("Mic quality test is already running.".to_string());
    }
    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            MIC_CHECK_ACTIVE.store(false, Ordering::Release);
        }
    }
    let _guard = Guard;

    let stop_flag = Arc::new(AtomicBool::new(false));
    let (rx, handle) = start_capture(
        device_id.map(|s| s.to_string()),
        min_rms,
        32,
        Arc::clone(&stop_flag),
    )?;

    let deadline = Instant::now() + Duration::from_millis(MIC_CHECK_DURATION_MS);
    let mut last_snap = MicQualitySnapshot::default();
    let mut frames_seen: u32 = 0;

    while Instant::now() < deadline {
        let rem = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(rem.min(Duration::from_millis(120))) {
            Ok(frame) => {
                frames_seen += 1;
                last_snap = frame.quality;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    handle.stop_and_join();

    if frames_seen == 0 {
        return Err("No audio received from microphone.".to_string());
    }
    publish_quality(&last_snap);
    Ok(last_snap.to_json())
}

#[cfg(not(windows))]
pub fn test_mic_quality_sync(_device_id: Option<&str>, _min_rms: u32) -> Result<Value, String> {
    Err("Mic quality test requires Windows.".to_string())
}

#[cfg(windows)]
static LAST_QUALITY_POLL_MS: AtomicU64 = AtomicU64::new(0);

#[cfg(windows)]
pub fn should_refresh_pill(prev: Option<(MicGrade, &str)>, next: &MicQualitySnapshot) -> bool {
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let changed = match prev {
        Some((g, r)) => g != next.grade || r != next.reason.as_str(),
        None => true,
    };
    if !changed {
        return false;
    }
    let prev_ts = LAST_QUALITY_POLL_MS.load(Ordering::Acquire);
    if now_ms.saturating_sub(prev_ts) < 250 {
        return false;
    }
    LAST_QUALITY_POLL_MS.store(now_ms, Ordering::Release);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synth_sine_pcm(freq_hz: f32, amp: f32, dc_offset: f32, samples: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(samples * 2);
        for i in 0..samples {
            let t = i as f32 / MIC_SAMPLE_RATE as f32;
            let val = (dc_offset + amp * (std::f32::consts::TAU * freq_hz * t).sin())
                .round()
                .clamp(i16::MIN as f32, i16::MAX as f32) as i16;
            out.extend_from_slice(&val.to_le_bytes());
        }
        out
    }

    #[test]
    fn clean_speech_with_low_noise_scores_good() {
        let mut az = MicAnalyzer::new(MicDeviceMeta::default(), 140);
        for _ in 0..6 {
            let mut quiet = synth_sine_pcm(400.0, 40.0, 0.0, 1600);
            az.process_chunk(&mut quiet, false, false);
        }
        let mut snap = MicQualitySnapshot::default();
        for _ in 0..10 {
            let mut speech = synth_sine_pcm(900.0, 6_000.0, 0.0, 1600);
            snap = az.process_chunk(&mut speech, false, false);
        }
        assert_eq!(snap.grade, MicGrade::Good);
        assert!(snap.snr_db >= 15.0);
        assert!(snap.speech_detected);
    }

    #[test]
    fn clipped_signal_immediately_scores_poor() {
        let mut az = MicAnalyzer::new(MicDeviceMeta::default(), 140);
        let mut clipped = synth_sine_pcm(1_000.0, 48_000.0, 0.0, 1600);
        let snap = az.process_chunk(&mut clipped, false, false);
        assert_eq!(snap.grade, MicGrade::Poor);
        assert_eq!(snap.reason, "Clipping");
    }

    #[test]
    fn high_noise_floor_with_buried_speech_scores_poor() {
        let mut az = MicAnalyzer::new(MicDeviceMeta::default(), 140);
        let mut snap = MicQualitySnapshot::default();
        for _ in 0..18 {
            let mut noise = synth_sine_pcm(1_200.0, 4_000.0, 0.0, 1600);
            snap = az.process_chunk(&mut noise, false, false);
        }
        assert_eq!(snap.grade, MicGrade::Poor);
        assert_eq!(snap.reason, "High noise");
    }

    #[test]
    fn dc_and_60hz_hum_are_stripped_and_flagged() {
        let mut az = MicAnalyzer::new(MicDeviceMeta::default(), 140);
        let mut snap = MicQualitySnapshot::default();
        for _ in 0..8 {
            let mut hum = synth_sine_pcm(50.0, 5_000.0, 2_000.0, 1600);
            snap = az.process_chunk(&mut hum, false, false);
        }
        assert_eq!(snap.grade, MicGrade::Poor);
        assert_eq!(snap.reason, "Hum");
    }

    #[test]
    fn hw_mute_and_bt_hfp_are_classified_accurately() {
        let mut muted_az = MicAnalyzer::new(
            MicDeviceMeta {
                endpoint_muted: Some(true),
                ..MicDeviceMeta::default()
            },
            140,
        );
        let mut silence = vec![0u8; MIC_CHUNK_BYTES];
        let snap_muted = muted_az.process_chunk(&mut silence, true, false);
        assert_eq!(snap_muted.grade, MicGrade::Poor);
        assert_eq!(snap_muted.reason, "Muted");

        let mut bt_az = MicAnalyzer::new(
            MicDeviceMeta {
                is_bt_hfp: true,
                native_sample_rate: 8_000,
                ..MicDeviceMeta::default()
            },
            140,
        );
        let mut snap_bt = MicQualitySnapshot::default();
        for _ in 0..10 {
            let mut speech = synth_sine_pcm(900.0, 6_000.0, 0.0, 1600);
            snap_bt = bt_az.process_chunk(&mut speech, false, false);
        }
        assert_eq!(snap_bt.grade, MicGrade::Okay);
        assert_eq!(snap_bt.reason, "BT HFP");
    }
}