use crate::store::AppState;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
#[cfg(windows)]
use std::sync::{mpsc, OnceLock};
#[cfg(windows)]
use std::thread;
#[cfg(windows)]
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub enum Cue {
    LiveStart = 0,
    LiveStop = 1,
    ScreenOn = 2,
    ScreenOff = 3,
    VoiceStart = 4,
    VoiceStop = 5,
    ActionTick = 6,
    Error = 7,
}

#[cfg(windows)]
const CUE_COUNT: usize = 8;
#[cfg(windows)]
const SAMPLE_RATE: u32 = 24_000;
#[cfg(windows)]
const CHANNELS: u16 = 1;
#[cfg(windows)]
const BITS_PER_SAMPLE: u16 = 16;
#[cfg(windows)]
const MAX_PEAK_GAIN: f32 = 0.78; // -2.2 dBFS ceiling applied once after peak normalization
#[cfg(windows)]
const WARM_IDLE_MS: u64 = 4_000;
#[cfg(windows)]
const DEBOUNCE_MS: u64 = 25;
#[cfg(windows)]
const BLEED_PAD_MS: u64 = 80;

const STYLE_METALLIC: u8 = 0;
const STYLE_GLASS: u8 = 1;
const STYLE_MINIMAL: u8 = 2;

const SCOPE_VOICE_LIVE: u8 = 0;
const SCOPE_ALL: u8 = 1;
const SCOPE_OFF: u8 = 2;

static STYLE: AtomicU8 = AtomicU8::new(STYLE_METALLIC);
static SCOPE: AtomicU8 = AtomicU8::new(SCOPE_VOICE_LIVE);
static VOLUME: AtomicU32 = AtomicU32::new(65);
static CONFIG_REV: AtomicU64 = AtomicU64::new(1);
static LAST_PLAY_EPOCH_MS: AtomicU64 = AtomicU64::new(0);
static LAST_PLAY_CUE: AtomicU8 = AtomicU8::new(255);
static CUE_BLEED_UNTIL_MS: AtomicU64 = AtomicU64::new(0);

#[cfg(windows)]
enum SoundCmd {
    Play(Cue, bool),
    Release,
}

#[cfg(windows)]
static CUE_TX: OnceLock<mpsc::SyncSender<SoundCmd>> = OnceLock::new();

pub fn is_valid_style(style: &str) -> bool {
    matches!(style, "metallic" | "glass" | "minimal")
}

pub fn is_valid_scope(scope: &str) -> bool {
    matches!(scope, "voice_live" | "all" | "off")
}

pub fn parse_cue(name: &str) -> Option<Cue> {
    match name {
        "live_start" => Some(Cue::LiveStart),
        "live_stop" => Some(Cue::LiveStop),
        "screen_on" => Some(Cue::ScreenOn),
        "screen_off" => Some(Cue::ScreenOff),
        "voice_start" => Some(Cue::VoiceStart),
        "voice_stop" => Some(Cue::VoiceStop),
        "action" => Some(Cue::ActionTick),
        "error" => Some(Cue::Error),
        _ => None,
    }
}

fn encode_style(s: &str) -> u8 {
    match s {
        "glass" => STYLE_GLASS,
        "minimal" => STYLE_MINIMAL,
        _ => STYLE_METALLIC,
    }
}

fn encode_scope(s: &str) -> u8 {
    match s {
        "all" => SCOPE_ALL,
        "off" => SCOPE_OFF,
        _ => SCOPE_VOICE_LIVE,
    }
}

pub fn refresh_sound_config(style: &str, volume: u32, scope: &str) {
    STYLE.store(encode_style(style), Ordering::Release);
    VOLUME.store(volume.min(100), Ordering::Release);
    SCOPE.store(encode_scope(scope), Ordering::Release);
    CONFIG_REV.fetch_add(1, Ordering::AcqRel);
}

pub fn start_sound_engine(state: Arc<Mutex<AppState>>) {
    {
        let s = state.lock().unwrap();
        refresh_sound_config(
            &s.settings.sound_style,
            s.settings.sound_volume,
            &s.settings.sound_scope,
        );
    }
    #[cfg(windows)]
    {
        let _ = CUE_TX.get_or_init(|| {
            let (tx, rx) = mpsc::sync_channel::<SoundCmd>(4);
            thread::spawn(move || {
                run_sound_worker(rx);
            });
            tx
        });
    }
}

pub fn is_cue_bleed_window() -> bool {
    #[cfg(windows)]
    {
        now_epoch_ms() < CUE_BLEED_UNTIL_MS.load(Ordering::Acquire)
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(windows)]
fn cue_duration_ms(style: u8, cue: Cue) -> u64 {
    spec_for(style, cue).duration_ms as u64
}

pub fn play(cue: Cue) {
    #[cfg(windows)]
    {
        let scope = SCOPE.load(Ordering::Acquire);
        if scope == SCOPE_OFF || VOLUME.load(Ordering::Acquire) == 0 {
            return;
        }
        if scope == SCOPE_VOICE_LIVE && cue == Cue::ActionTick {
            return;
        }
        let now = now_epoch_ms();
        let prev_ms = LAST_PLAY_EPOCH_MS.load(Ordering::Acquire);
        let prev_cue = LAST_PLAY_CUE.load(Ordering::Acquire);
        if prev_cue == cue as u8 && now.saturating_sub(prev_ms) < DEBOUNCE_MS {
            return;
        }
        LAST_PLAY_EPOCH_MS.store(now, Ordering::Release);
        LAST_PLAY_CUE.store(cue as u8, Ordering::Release);
        let style = STYLE.load(Ordering::Acquire);
        CUE_BLEED_UNTIL_MS.store(
            now + cue_duration_ms(style, cue) + BLEED_PAD_MS,
            Ordering::Release,
        );
        if crate::live_chat::is_active() {
            let vol = VOLUME.load(Ordering::Acquire);
            crate::live_chat::enqueue_cue_pcm(synthesize_cue(style, vol, cue).into_vec());
            return;
        }
        if let Some(tx) = CUE_TX.get() {
            let _ = tx.try_send(SoundCmd::Play(cue, false));
        }
    }
    #[cfg(not(windows))]
    {
        let _ = cue;
    }
}

pub fn cue_pcm(cue: Cue) -> Option<Vec<u8>> {
    #[cfg(windows)]
    {
        let scope = SCOPE.load(Ordering::Acquire);
        let vol = VOLUME.load(Ordering::Acquire);
        if scope == SCOPE_OFF || vol == 0 {
            return None;
        }
        if scope == SCOPE_VOICE_LIVE && cue == Cue::ActionTick {
            return None;
        }
        let style = STYLE.load(Ordering::Acquire);
        let now = now_epoch_ms();
        CUE_BLEED_UNTIL_MS.store(
            now + cue_duration_ms(style, cue) + BLEED_PAD_MS,
            Ordering::Release,
        );
        Some(synthesize_cue(style, vol, cue).into_vec())
    }
    #[cfg(not(windows))]
    {
        let _ = cue;
        None
    }
}

pub fn preview(cue: Cue) {
    #[cfg(windows)]
    {
        let now = now_epoch_ms();
        let style = STYLE.load(Ordering::Acquire);
        CUE_BLEED_UNTIL_MS.store(
            now + cue_duration_ms(style, cue) + BLEED_PAD_MS,
            Ordering::Release,
        );
        if let Some(tx) = CUE_TX.get() {
            let _ = tx.try_send(SoundCmd::Play(cue, true));
        }
    }
    #[cfg(not(windows))]
    {
        let _ = cue;
    }
}

pub fn release_device() {
    #[cfg(windows)]
    if let Some(tx) = CUE_TX.get() {
        let _ = tx.try_send(SoundCmd::Release);
    }
}

#[cfg(windows)]
fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(windows)]
struct ToneSpec {
    duration_ms: u32,
    attack_ms: f32,
    f0: f32,
    f1: f32,
    second_delay_ms: u32,
    second_f0: f32,
    second_f1: f32,
    partials: [(f32, f32, f32); 3], // (ratio, amp, decay_rate)
    fm_ratio: f32,
    fm_index: f32,
    fm_decay: f32,
    noise_amp: f32,
    gain: f32,
}

#[cfg(windows)]
fn spec_for(style: u8, cue: Cue) -> ToneSpec {
    match style {
        // Warm liquid glass / marimba: mid register, pure integer harmonics, soft 10ms bloom, zero harshness.
        STYLE_GLASS => {
            let partials = [(1.0, 0.72, 13.0), (2.0, 0.22, 20.0), (3.0, 0.06, 28.0)];
            match cue {
                Cue::LiveStart => ToneSpec {
                    duration_ms: 155,
                    attack_ms: 10.0,
                    f0: 440.0,
                    f1: 446.0,
                    second_delay_ms: 56,
                    second_f0: 660.0,
                    second_f1: 668.0,
                    partials,
                    fm_ratio: 2.0,
                    fm_index: 0.0,
                    fm_decay: 20.0,
                    noise_amp: 0.0,
                    gain: 0.92,
                },
                Cue::LiveStop => ToneSpec {
                    duration_ms: 150,
                    attack_ms: 10.0,
                    f0: 622.0,
                    f1: 610.0,
                    second_delay_ms: 56,
                    second_f0: 415.0,
                    second_f1: 405.0,
                    partials,
                    fm_ratio: 2.0,
                    fm_index: 0.0,
                    fm_decay: 20.0,
                    noise_amp: 0.0,
                    gain: 0.88,
                },
                Cue::ScreenOn => ToneSpec {
                    duration_ms: 135,
                    attack_ms: 9.0,
                    f0: 587.0,
                    f1: 880.0,
                    second_delay_ms: 0,
                    second_f0: 0.0,
                    second_f1: 0.0,
                    partials,
                    fm_ratio: 2.0,
                    fm_index: 0.0,
                    fm_decay: 20.0,
                    noise_amp: 0.0,
                    gain: 0.90,
                },
                Cue::ScreenOff => ToneSpec {
                    duration_ms: 120,
                    attack_ms: 9.0,
                    f0: 784.0,
                    f1: 523.0,
                    second_delay_ms: 0,
                    second_f0: 0.0,
                    second_f1: 0.0,
                    partials,
                    fm_ratio: 2.0,
                    fm_index: 0.0,
                    fm_decay: 20.0,
                    noise_amp: 0.0,
                    gain: 0.84,
                },
                Cue::VoiceStart => ToneSpec {
                    duration_ms: 88,
                    attack_ms: 8.0,
                    f0: 523.0,
                    f1: 659.0,
                    second_delay_ms: 0,
                    second_f0: 0.0,
                    second_f1: 0.0,
                    partials,
                    fm_ratio: 2.0,
                    fm_index: 0.0,
                    fm_decay: 20.0,
                    noise_amp: 0.0,
                    gain: 0.85,
                },
                Cue::VoiceStop => ToneSpec {
                    duration_ms: 84,
                    attack_ms: 8.0,
                    f0: 587.0,
                    f1: 440.0,
                    second_delay_ms: 0,
                    second_f0: 0.0,
                    second_f1: 0.0,
                    partials,
                    fm_ratio: 2.0,
                    fm_index: 0.0,
                    fm_decay: 20.0,
                    noise_amp: 0.0,
                    gain: 0.80,
                },
                Cue::ActionTick => ToneSpec {
                    duration_ms: 72,
                    attack_ms: 7.0,
                    f0: 698.0,
                    f1: 740.0,
                    second_delay_ms: 0,
                    second_f0: 0.0,
                    second_f1: 0.0,
                    partials,
                    fm_ratio: 2.0,
                    fm_index: 0.0,
                    fm_decay: 20.0,
                    noise_amp: 0.0,
                    gain: 0.65,
                },
                Cue::Error => ToneSpec {
                    duration_ms: 160,
                    attack_ms: 8.0,
                    f0: 330.0,
                    f1: 277.0,
                    second_delay_ms: 68,
                    second_f0: 262.0,
                    second_f1: 220.0,
                    partials: [(1.0, 0.78, 16.0), (2.0, 0.18, 24.0), (3.0, 0.04, 34.0)],
                    fm_ratio: 2.0,
                    fm_index: 0.0,
                    fm_decay: 20.0,
                    noise_amp: 0.0,
                    gain: 0.90,
                },
            }
        }
        // Ultra-dry mechanical tactile switch: rapid pitch-drop woody pop, zero ringing tail.
        STYLE_MINIMAL => {
            let partials = [(1.0, 0.88, 92.0), (1.5, 0.12, 130.0), (2.0, 0.0, 150.0)];
            match cue {
                Cue::LiveStart => ToneSpec {
                    duration_ms: 56,
                    attack_ms: 0.9,
                    f0: 320.0,
                    f1: 580.0,
                    second_delay_ms: 26,
                    second_f0: 460.0,
                    second_f1: 740.0,
                    partials,
                    fm_ratio: 1.5,
                    fm_index: 0.0,
                    fm_decay: 90.0,
                    noise_amp: 0.24,
                    gain: 0.86,
                },
                Cue::LiveStop => ToneSpec {
                    duration_ms: 54,
                    attack_ms: 0.9,
                    f0: 540.0,
                    f1: 240.0,
                    second_delay_ms: 25,
                    second_f0: 380.0,
                    second_f1: 165.0,
                    partials,
                    fm_ratio: 1.5,
                    fm_index: 0.0,
                    fm_decay: 90.0,
                    noise_amp: 0.22,
                    gain: 0.82,
                },
                Cue::ScreenOn => ToneSpec {
                    duration_ms: 30,
                    attack_ms: 0.8,
                    f0: 620.0,
                    f1: 240.0,
                    second_delay_ms: 0,
                    second_f0: 0.0,
                    second_f1: 0.0,
                    partials,
                    fm_ratio: 1.5,
                    fm_index: 0.0,
                    fm_decay: 90.0,
                    noise_amp: 0.28,
                    gain: 0.84,
                },
                Cue::ScreenOff => ToneSpec {
                    duration_ms: 28,
                    attack_ms: 0.8,
                    f0: 420.0,
                    f1: 150.0,
                    second_delay_ms: 0,
                    second_f0: 0.0,
                    second_f1: 0.0,
                    partials,
                    fm_ratio: 1.5,
                    fm_index: 0.0,
                    fm_decay: 90.0,
                    noise_amp: 0.22,
                    gain: 0.78,
                },
                Cue::VoiceStart => ToneSpec {
                    duration_ms: 26,
                    attack_ms: 0.8,
                    f0: 520.0,
                    f1: 210.0,
                    second_delay_ms: 0,
                    second_f0: 0.0,
                    second_f1: 0.0,
                    partials,
                    fm_ratio: 1.5,
                    fm_index: 0.0,
                    fm_decay: 90.0,
                    noise_amp: 0.26,
                    gain: 0.80,
                },
                Cue::VoiceStop => ToneSpec {
                    duration_ms: 24,
                    attack_ms: 0.8,
                    f0: 360.0,
                    f1: 145.0,
                    second_delay_ms: 0,
                    second_f0: 0.0,
                    second_f1: 0.0,
                    partials,
                    fm_ratio: 1.5,
                    fm_index: 0.0,
                    fm_decay: 90.0,
                    noise_amp: 0.20,
                    gain: 0.75,
                },
                Cue::ActionTick => ToneSpec {
                    duration_ms: 22,
                    attack_ms: 0.6,
                    f0: 480.0,
                    f1: 170.0,
                    second_delay_ms: 0,
                    second_f0: 0.0,
                    second_f1: 0.0,
                    partials,
                    fm_ratio: 1.5,
                    fm_index: 0.0,
                    fm_decay: 90.0,
                    noise_amp: 0.30,
                    gain: 0.68,
                },
                Cue::Error => ToneSpec {
                    duration_ms: 66,
                    attack_ms: 0.9,
                    f0: 210.0,
                    f1: 115.0,
                    second_delay_ms: 34,
                    second_f0: 175.0,
                    second_f1: 95.0,
                    partials: [(1.0, 0.90, 82.0), (1.35, 0.10, 110.0), (2.0, 0.0, 140.0)],
                    fm_ratio: 1.35,
                    fm_index: 0.0,
                    fm_decay: 90.0,
                    noise_amp: 0.18,
                    gain: 0.88,
                },
            }
        }
        // Struck metallic bell/bar: high register, strong inharmonic modal partials + FM shimmer.
        _ => {
            let partials = [(1.0, 0.42, 16.0), (2.756, 0.36, 22.0), (5.404, 0.22, 30.0)];
            match cue {
                Cue::LiveStart => ToneSpec {
                    duration_ms: 135,
                    attack_ms: 1.4,
                    f0: 1_080.0,
                    f1: 1_110.0,
                    second_delay_ms: 38,
                    second_f0: 1_620.0,
                    second_f1: 1_650.0,
                    partials,
                    fm_ratio: 2.756,
                    fm_index: 1.55,
                    fm_decay: 26.0,
                    noise_amp: 0.14,
                    gain: 0.92,
                },
                Cue::LiveStop => ToneSpec {
                    duration_ms: 130,
                    attack_ms: 1.4,
                    f0: 1_480.0,
                    f1: 1_420.0,
                    second_delay_ms: 38,
                    second_f0: 980.0,
                    second_f1: 930.0,
                    partials,
                    fm_ratio: 2.756,
                    fm_index: 1.25,
                    fm_decay: 28.0,
                    noise_amp: 0.12,
                    gain: 0.88,
                },
                Cue::ScreenOn => ToneSpec {
                    duration_ms: 120,
                    attack_ms: 1.2,
                    f0: 1_560.0,
                    f1: 1_880.0,
                    second_delay_ms: 0,
                    second_f0: 0.0,
                    second_f1: 0.0,
                    partials,
                    fm_ratio: 2.756,
                    fm_index: 1.75,
                    fm_decay: 24.0,
                    noise_amp: 0.16,
                    gain: 0.90,
                },
                Cue::ScreenOff => ToneSpec {
                    duration_ms: 100,
                    attack_ms: 1.4,
                    f0: 1_420.0,
                    f1: 1_040.0,
                    second_delay_ms: 0,
                    second_f0: 0.0,
                    second_f1: 0.0,
                    partials,
                    fm_ratio: 2.756,
                    fm_index: 1.10,
                    fm_decay: 30.0,
                    noise_amp: 0.12,
                    gain: 0.84,
                },
                Cue::VoiceStart => ToneSpec {
                    duration_ms: 78,
                    attack_ms: 1.3,
                    f0: 1_240.0,
                    f1: 1_360.0,
                    second_delay_ms: 0,
                    second_f0: 0.0,
                    second_f1: 0.0,
                    partials,
                    fm_ratio: 2.756,
                    fm_index: 1.40,
                    fm_decay: 32.0,
                    noise_amp: 0.14,
                    gain: 0.85,
                },
                Cue::VoiceStop => ToneSpec {
                    duration_ms: 72,
                    attack_ms: 1.3,
                    f0: 1_180.0,
                    f1: 940.0,
                    second_delay_ms: 0,
                    second_f0: 0.0,
                    second_f1: 0.0,
                    partials,
                    fm_ratio: 2.756,
                    fm_index: 1.00,
                    fm_decay: 34.0,
                    noise_amp: 0.12,
                    gain: 0.80,
                },
                Cue::ActionTick => ToneSpec {
                    duration_ms: 56,
                    attack_ms: 1.0,
                    f0: 1_760.0,
                    f1: 1_690.0,
                    second_delay_ms: 0,
                    second_f0: 0.0,
                    second_f1: 0.0,
                    partials,
                    fm_ratio: 2.756,
                    fm_index: 1.35,
                    fm_decay: 40.0,
                    noise_amp: 0.16,
                    gain: 0.72,
                },
                Cue::Error => ToneSpec {
                    duration_ms: 130,
                    attack_ms: 1.5,
                    f0: 420.0,
                    f1: 370.0,
                    second_delay_ms: 48,
                    second_f0: 330.0,
                    second_f1: 285.0,
                    partials: [(1.0, 0.48, 17.0), (1.414, 0.32, 22.0), (2.756, 0.20, 28.0)],
                    fm_ratio: 1.414,
                    fm_index: 1.65,
                    fm_decay: 22.0,
                    noise_amp: 0.12,
                    gain: 0.90,
                },
            }
        }
    }
}

#[cfg(windows)]
fn render_note(
    out: &mut [f32],
    start_sample: usize,
    len_samples: usize,
    f0: f32,
    f1: f32,
    spec: &ToneSpec,
    seed: &mut u32,
) {
    use std::f32::consts::TAU;

    if len_samples == 0 || start_sample >= out.len() {
        return;
    }
    let end = (start_sample + len_samples).min(out.len());
    let sr = SAMPLE_RATE as f32;
    let attack_s = (spec.attack_ms / 1_000.0).max(0.0005);
    let dur_s = (len_samples as f32 / sr).max(0.005);
    let mut phases = [0.0_f32; 3];
    let mut mod_phase = 0.0_f32;

    for (idx, dst) in out[start_sample..end].iter_mut().enumerate() {
        let t = idx as f32 / sr;
        let progress = (t / dur_s).clamp(0.0, 1.0);
        let freq = f0 + (f1 - f0) * progress;

        let attack = if t < attack_s {
            0.5 - 0.5 * (std::f32::consts::PI * (t / attack_s)).cos()
        } else {
            1.0
        };
        let tail_fade = if progress > 0.85 {
            (1.0 - progress) / 0.15
        } else {
            1.0
        };

        mod_phase += TAU * (freq * spec.fm_ratio) / sr;
        let fm = if spec.fm_index > 0.0 {
            mod_phase.sin() * spec.fm_index * (-t * spec.fm_decay).exp()
        } else {
            0.0
        };

        let mut sample = 0.0_f32;
        for (p_idx, &(ratio, amp, decay)) in spec.partials.iter().enumerate() {
            if amp <= 0.0 {
                continue;
            }
            phases[p_idx] += TAU * (freq * ratio) / sr;
            let mod_term = if p_idx == 0 { fm } else { 0.0 };
            sample += (phases[p_idx] + mod_term).sin() * amp * (-t * decay).exp();
        }

        if spec.noise_amp > 0.0 && t < 0.006 {
            // Deterministic xorshift32 micro-transient for tactile strike attack.
            let mut x = *seed;
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            *seed = x;
            let white = ((x as i32) as f32) / (i32::MAX as f32);
            sample += white * spec.noise_amp * (-t * 480.0).exp();
        }

        *dst += sample * attack * tail_fade;
    }
}

#[cfg(windows)]
fn synthesize_cue(style: u8, volume: u32, cue: Cue) -> Box<[u8]> {
    let spec = spec_for(style, cue);
    let total_samples = ((SAMPLE_RATE as u64 * spec.duration_ms as u64) / 1_000).max(120) as usize;
    let mut mix = vec![0.0_f32; total_samples];
    let mut seed = 0x5A17_9C31_u32 ^ ((cue as u32 + 1) * 0x9E37_79B9) ^ (style as u32 * 0x85EB_CA6B);

    let first_len = if spec.second_delay_ms > 0 {
        ((SAMPLE_RATE as u64 * (spec.second_delay_ms as u64 + 30)) / 1_000)
            .min(total_samples as u64) as usize
    } else {
        total_samples
    };
    render_note(&mut mix, 0, first_len, spec.f0, spec.f1, &spec, &mut seed);

    if spec.second_delay_ms > 0 && spec.second_f0 > 0.0 {
        let start = ((SAMPLE_RATE as u64 * spec.second_delay_ms as u64) / 1_000) as usize;
        let rem = total_samples.saturating_sub(start);
        render_note(
            &mut mix,
            start,
            rem,
            spec.second_f0,
            spec.second_f1,
            &spec,
            &mut seed,
        );
    }

    let peak = mix
        .iter()
        .fold(0.0_f32, |acc, &v| acc.max(v.abs()))
        .max(0.001);
    let target_gain = (volume.min(100) as f32 / 100.0) * spec.gain * MAX_PEAK_GAIN;
    let mut pcm = Vec::with_capacity(total_samples * 2);
    for s in mix {
        let normalized = s / peak;
        let limited = (normalized * target_gain).tanh();
        let i16_val = (limited.clamp(-1.0, 1.0) * i16::MAX as f32).round() as i16;
        pcm.extend_from_slice(&i16_val.to_le_bytes());
    }
    pcm.into_boxed_slice()
}

#[cfg(windows)]
fn build_cue_bank(style: u8, volume: u32) -> [Box<[u8]>; CUE_COUNT] {
    [
        synthesize_cue(style, volume, Cue::LiveStart),
        synthesize_cue(style, volume, Cue::LiveStop),
        synthesize_cue(style, volume, Cue::ScreenOn),
        synthesize_cue(style, volume, Cue::ScreenOff),
        synthesize_cue(style, volume, Cue::VoiceStart),
        synthesize_cue(style, volume, Cue::VoiceStop),
        synthesize_cue(style, volume, Cue::ActionTick),
        synthesize_cue(style, volume, Cue::Error),
    ]
}

#[cfg(windows)]
fn run_sound_worker(rx: mpsc::Receiver<SoundCmd>) {
    use windows_sys::Win32::Media::Audio::{
        waveOutClose, waveOutOpen, waveOutPrepareHeader, waveOutReset, waveOutUnprepareHeader,
        waveOutWrite, HWAVEOUT, WAVEFORMATEX, WAVEHDR,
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

    let open_device = || -> Option<HWAVEOUT> {
        unsafe {
            let mut hwo: HWAVEOUT = std::ptr::null_mut();
            if waveOutOpen(&mut hwo, WAVE_MAPPER, &fmt, 0, 0, CALLBACK_NULL) == 0 && !hwo.is_null()
            {
                Some(hwo)
            } else {
                None
            }
        }
    };

    let mut cached_rev = CONFIG_REV.load(Ordering::Acquire);
    let mut bank = build_cue_bank(STYLE.load(Ordering::Acquire), VOLUME.load(Ordering::Acquire));
    let mut hwo: Option<HWAVEOUT> = None;
    let mut active_buf: Option<(Box<WAVEHDR>, Box<[u8]>)> = None;
    let mut release_after_idle = false;

    let close_device = |hwo: &mut Option<HWAVEOUT>, active: &mut Option<(Box<WAVEHDR>, Box<[u8]>)>| {
        if let Some(dev) = hwo.take() {
            unsafe {
                waveOutReset(dev);
                if let Some((mut hdr, _)) = active.take() {
                    waveOutUnprepareHeader(
                        dev,
                        hdr.as_mut(),
                        std::mem::size_of::<WAVEHDR>() as u32,
                    );
                }
                waveOutClose(dev);
            }
        }
    };

    let wait_done_then_close =
        |hwo: &mut Option<HWAVEOUT>, active: &mut Option<(Box<WAVEHDR>, Box<[u8]>)>| {
            if let Some((hdr, _)) = active.as_ref() {
                for _ in 0..20 {
                    let hdr_ptr: *const WAVEHDR = &**hdr;
                    let done = unsafe {
                        (std::ptr::read_unaligned(std::ptr::addr_of!((*hdr_ptr).dwFlags))
                            & WHDR_DONE)
                            != 0
                    };
                    if done {
                        break;
                    }
                    thread::sleep(Duration::from_millis(10));
                }
            }
            close_device(hwo, active);
        };

    loop {
        let wait_ms = if release_after_idle || crate::live_chat::is_active() {
            220
        } else {
            WARM_IDLE_MS
        };
        let wait_result = if hwo.is_some() {
            rx.recv_timeout(Duration::from_millis(wait_ms))
        } else {
            rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected)
        };

        let cmd = match wait_result {
            Ok(item) => item,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                release_after_idle = false;
                // Close idle device so headphone/Bluetooth swaps and Live Talk stay conflict-free.
                wait_done_then_close(&mut hwo, &mut active_buf);
                continue;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };

        let mut next_play: Option<(Cue, bool)> = match cmd {
            SoundCmd::Play(c, p) => Some((c, p)),
            SoundCmd::Release => {
                release_after_idle = true;
                None
            }
        };

        // Drain burst backlog and keep only the latest cue so rapid presses never pile up.
        while let Ok(newer) = rx.try_recv() {
            match newer {
                SoundCmd::Play(c, p) => next_play = Some((c, p)),
                SoundCmd::Release => release_after_idle = true,
            }
        }

        let Some((cue, is_preview)) = next_play else {
            release_after_idle = false;
            close_device(&mut hwo, &mut active_buf);
            continue;
        };

        let rev = CONFIG_REV.load(Ordering::Acquire);
        if rev != cached_rev {
            cached_rev = rev;
            bank = build_cue_bank(STYLE.load(Ordering::Acquire), VOLUME.load(Ordering::Acquire));
        }

        let pcm_buf: Box<[u8]> = if is_preview && VOLUME.load(Ordering::Acquire) == 0 {
            synthesize_cue(STYLE.load(Ordering::Acquire), 60, cue)
        } else {
            bank[cue as usize].clone()
        };

        for attempt in 0..2 {
            if hwo.is_none() {
                hwo = open_device();
            }
            let Some(dev) = hwo else {
                break;
            };

            if let Some((mut prev_hdr, _)) = active_buf.take() {
                unsafe {
                    let hdr_ptr: *const WAVEHDR = &*prev_hdr;
                    let done = (std::ptr::read_unaligned(std::ptr::addr_of!((*hdr_ptr).dwFlags))
                        & WHDR_DONE)
                        != 0;
                    if !done {
                        waveOutReset(dev);
                    }
                    waveOutUnprepareHeader(
                        dev,
                        prev_hdr.as_mut(),
                        std::mem::size_of::<WAVEHDR>() as u32,
                    );
                }
            }

            let mut buf = pcm_buf.clone();
            let mut hdr: WAVEHDR = unsafe { std::mem::zeroed() };
            hdr.lpData = buf.as_mut_ptr();
            hdr.dwBufferLength = buf.len() as u32;
            let mut boxed_hdr = Box::new(hdr);

            let ok = unsafe {
                waveOutPrepareHeader(
                    dev,
                    boxed_hdr.as_mut(),
                    std::mem::size_of::<WAVEHDR>() as u32,
                ) == 0
                    && waveOutWrite(
                        dev,
                        boxed_hdr.as_mut(),
                        std::mem::size_of::<WAVEHDR>() as u32,
                    ) == 0
            };

            if ok {
                active_buf = Some((boxed_hdr, buf));
                break;
            }

            unsafe {
                waveOutUnprepareHeader(
                    dev,
                    boxed_hdr.as_mut(),
                    std::mem::size_of::<WAVEHDR>() as u32,
                );
            }
            close_device(&mut hwo, &mut active_buf);
            if attempt == 1 {
                break;
            }
        }
    }

    close_device(&mut hwo, &mut active_buf);
}
