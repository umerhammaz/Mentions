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
const MAX_PEAK_GAIN: f32 = 0.70; // -3 dBFS hard ceiling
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
static CUE_TX: OnceLock<mpsc::SyncSender<(Cue, bool)>> = OnceLock::new();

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
            let (tx, rx) = mpsc::sync_channel::<(Cue, bool)>(4);
            thread::spawn(move || unsafe {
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

fn cue_duration_ms(cue: Cue) -> u64 {
    match cue {
        Cue::LiveStart | Cue::LiveStop => 78,
        Cue::ScreenOn => 62,
        Cue::ScreenOff => 52,
        Cue::VoiceStart | Cue::VoiceStop => 42,
        Cue::ActionTick => 30,
        Cue::Error => 92,
    }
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
        CUE_BLEED_UNTIL_MS.store(now + cue_duration_ms(cue) + BLEED_PAD_MS, Ordering::Release);
        if let Some(tx) = CUE_TX.get() {
            let _ = tx.try_send((cue, false));
        }
    }
    #[cfg(not(windows))]
    {
        let _ = cue;
    }
}

pub fn preview(cue: Cue) {
    #[cfg(windows)]
    {
        let now = now_epoch_ms();
        CUE_BLEED_UNTIL_MS.store(now + cue_duration_ms(cue) + BLEED_PAD_MS, Ordering::Release);
        if let Some(tx) = CUE_TX.get() {
            let _ = tx.try_send((cue, true));
        }
    }
    #[cfg(not(windows))]
    {
        let _ = cue;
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
    f0: f32,
    f1: f32,
    second_delay_ms: u32,
    second_f0: f32,
    second_f1: f32,
    partials: [(f32, f32, f32); 3], // (ratio, amp, decay_rate)
    fm_ratio: f32,
    fm_index: f32,
    noise_amp: f32,
    gain: f32,
}

#[cfg(windows)]
fn spec_for(style: u8, cue: Cue) -> ToneSpec {
    let (partials, fm_ratio, fm_index, base_noise) = match style {
        STYLE_GLASS => (
            [(1.0, 0.72, 18.0), (2.0, 0.24, 30.0), (3.01, 0.10, 44.0)],
            2.0,
            0.35,
            0.03,
        ),
        STYLE_MINIMAL => (
            [(1.0, 0.80, 34.0), (1.5, 0.14, 52.0), (2.5, 0.05, 70.0)],
            1.5,
            0.15,
            0.06,
        ),
        _ => (
            // Struck metallic modal ratios produce crisp hardware chime without harshness.
            [(1.0, 0.62, 22.0), (2.756, 0.28, 36.0), (5.404, 0.14, 58.0)],
            2.76,
            0.85,
            0.08,
        ),
    };

    match cue {
        Cue::LiveStart => ToneSpec {
            duration_ms: 78,
            f0: 540.0,
            f1: 590.0,
            second_delay_ms: 34,
            second_f0: 810.0,
            second_f1: 860.0,
            partials,
            fm_ratio,
            fm_index,
            noise_amp: base_noise,
            gain: 0.90,
        },
        Cue::LiveStop => ToneSpec {
            duration_ms: 78,
            f0: 760.0,
            f1: 700.0,
            second_delay_ms: 34,
            second_f0: 510.0,
            second_f1: 460.0,
            partials,
            fm_ratio,
            fm_index: fm_index * 0.7,
            noise_amp: base_noise * 0.6,
            gain: 0.85,
        },
        Cue::ScreenOn => ToneSpec {
            duration_ms: 62,
            f0: 980.0,
            f1: 1180.0,
            second_delay_ms: 0,
            second_f0: 0.0,
            second_f1: 0.0,
            partials,
            fm_ratio,
            fm_index: fm_index * 1.1,
            noise_amp: base_noise * 0.8,
            gain: 0.85,
        },
        Cue::ScreenOff => ToneSpec {
            duration_ms: 52,
            f0: 920.0,
            f1: 680.0,
            second_delay_ms: 0,
            second_f0: 0.0,
            second_f1: 0.0,
            partials,
            fm_ratio,
            fm_index: fm_index * 0.6,
            noise_amp: base_noise * 0.7,
            gain: 0.78,
        },
        Cue::VoiceStart => ToneSpec {
            duration_ms: 42,
            f0: 660.0,
            f1: 780.0,
            second_delay_ms: 0,
            second_f0: 0.0,
            second_f1: 0.0,
            partials,
            fm_ratio,
            fm_index: fm_index * 0.8,
            noise_amp: base_noise * 1.1,
            gain: 0.78,
        },
        Cue::VoiceStop => ToneSpec {
            duration_ms: 42,
            f0: 680.0,
            f1: 520.0,
            second_delay_ms: 0,
            second_f0: 0.0,
            second_f1: 0.0,
            partials,
            fm_ratio,
            fm_index: fm_index * 0.5,
            noise_amp: base_noise * 0.8,
            gain: 0.72,
        },
        Cue::ActionTick => ToneSpec {
            duration_ms: 30,
            f0: 1120.0,
            f1: 1040.0,
            second_delay_ms: 0,
            second_f0: 0.0,
            second_f1: 0.0,
            partials,
            fm_ratio,
            fm_index: fm_index * 0.7,
            noise_amp: base_noise * 1.3,
            gain: 0.52,
        },
        Cue::Error => ToneSpec {
            duration_ms: 92,
            f0: 290.0,
            f1: 245.0,
            second_delay_ms: 42,
            second_f0: 230.0,
            second_f1: 195.0,
            partials: [(1.0, 0.76, 20.0), (1.41, 0.22, 28.0), (2.12, 0.08, 42.0)],
            fm_ratio: 1.41,
            fm_index: 0.55,
            noise_amp: 0.04,
            gain: 0.88,
        },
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
    let attack_s = 0.0028_f32;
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
        let fm = (mod_phase.sin()) * spec.fm_index * (-t * 48.0).exp();

        let mut sample = 0.0_f32;
        for (p_idx, &(ratio, amp, decay)) in spec.partials.iter().enumerate() {
            phases[p_idx] += TAU * (freq * ratio) / sr;
            let mod_term = if p_idx == 0 { fm } else { 0.0 };
            sample += (phases[p_idx] + mod_term).sin() * amp * (-t * decay).exp();
        }

        if spec.noise_amp > 0.0 && t < 0.005 {
            // Deterministic xorshift32 micro-transient for tactile strike attack.
            let mut x = *seed;
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            *seed = x;
            let white = ((x as i32) as f32) / (i32::MAX as f32);
            sample += white * spec.noise_amp * (-t * 420.0).exp();
        }

        *dst += sample * attack * tail_fade;
    }
}

#[cfg(windows)]
fn synthesize_cue(style: u8, volume: u32, cue: Cue) -> Box<[u8]> {
    let spec = spec_for(style, cue);
    let total_samples = ((SAMPLE_RATE as u64 * spec.duration_ms as u64) / 1_000).max(120) as usize;
    let mut mix = vec![0.0_f32; total_samples];
    let mut seed = 0x5A17_9C31_u32 ^ ((cue as u32 + 1) * 0x9E37_79B9);

    let first_len = if spec.second_delay_ms > 0 {
        ((SAMPLE_RATE as u64 * (spec.second_delay_ms as u64 + 14)) / 1_000)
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

    let vol_scale = (volume.min(100) as f32 / 100.0) * spec.gain * MAX_PEAK_GAIN;
    let mut pcm = Vec::with_capacity(total_samples * 2);
    for s in mix {
        let limited = (s * vol_scale).tanh() * MAX_PEAK_GAIN;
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
unsafe fn run_sound_worker(rx: mpsc::Receiver<(Cue, bool)>) {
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

    loop {
        let wait_result = if hwo.is_some() {
            rx.recv_timeout(Duration::from_millis(WARM_IDLE_MS))
        } else {
            rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected)
        };

        let (mut cue, mut is_preview) = match wait_result {
            Ok(item) => item,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                // Close idle device so headphone/Bluetooth swaps stay self-healing.
                close_device(&mut hwo, &mut active_buf);
                continue;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };

        // Drain burst backlog and keep only the latest cue so rapid presses never pile up.
        while let Ok(newer) = rx.try_recv() {
            cue = newer.0;
            is_preview = newer.1;
        }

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

            let mut buf = pcm_buf.clone();
            let mut hdr: WAVEHDR = std::mem::zeroed();
            hdr.lpData = buf.as_mut_ptr();
            hdr.dwBufferLength = buf.len() as u32;
            let mut boxed_hdr = Box::new(hdr);

            let ok = waveOutPrepareHeader(
                dev,
                boxed_hdr.as_mut(),
                std::mem::size_of::<WAVEHDR>() as u32,
            ) == 0
                && waveOutWrite(
                    dev,
                    boxed_hdr.as_mut(),
                    std::mem::size_of::<WAVEHDR>() as u32,
                ) == 0;

            if ok {
                active_buf = Some((boxed_hdr, buf));
                break;
            }

            waveOutUnprepareHeader(
                dev,
                boxed_hdr.as_mut(),
                std::mem::size_of::<WAVEHDR>() as u32,
            );
            close_device(&mut hwo, &mut active_buf);
            if attempt == 1 {
                break;
            }
        }
    }

    close_device(&mut hwo, &mut active_buf);
}
