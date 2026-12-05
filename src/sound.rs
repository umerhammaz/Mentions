#[cfg(windows)]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(windows)]
use std::sync::OnceLock;
#[cfg(windows)]
use std::thread;
#[cfg(windows)]
use std::time::{Duration, Instant};

#[cfg(windows)]
const MIN_PLAY_INTERVAL: Duration = Duration::from_millis(50);

#[cfg(windows)]
#[repr(C, align(4))]
struct AlignedBytes<T: ?Sized>(T);

#[cfg(windows)]
static TRANSLATE_SOUND_WAV: &AlignedBytes<[u8]> =
    &AlignedBytes(*include_bytes!(concat!(env!("OUT_DIR"), "/metal_pcm16.wav")));

#[cfg(windows)]
static SOUND_PENDING: AtomicBool = AtomicBool::new(false);
#[cfg(windows)]
static SOUND_THREAD: OnceLock<thread::Thread> = OnceLock::new();

pub fn start_sound_engine() {
    #[cfg(windows)]
    {
        let _ = SOUND_THREAD.get_or_init(|| thread::spawn(run_sound_worker).thread().clone());
    }
}

pub fn play_translate_sound() {
    #[cfg(windows)]
    {
        SOUND_PENDING.store(true, Ordering::Release);
        if let Some(handle) = SOUND_THREAD.get() {
            handle.unpark();
        }
    }
}

#[cfg(windows)]
fn parse_pcm16_wav(bytes: &[u8]) -> Option<(u16, u32, &[u8])> {
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return None;
    }
    let mut fmt_chunk: Option<&[u8]> = None;
    let mut data_chunk: Option<&[u8]> = None;
    let mut pos = 12usize;
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let len = u32::from_le_bytes([
            bytes[pos + 4],
            bytes[pos + 5],
            bytes[pos + 6],
            bytes[pos + 7],
        ]) as usize;
        let start = pos + 8;
        let end = start.saturating_add(len).min(bytes.len());
        if id == b"fmt " {
            fmt_chunk = Some(&bytes[start..end]);
        } else if id == b"data" {
            data_chunk = Some(&bytes[start..end]);
        }
        let padded = len.saturating_add(len & 1);
        pos = match start.checked_add(padded) {
            Some(next) if next > pos => next,
            _ => break,
        };
    }
    let fmt = fmt_chunk?;
    let data = data_chunk?;
    if fmt.len() < 16 || data.is_empty() {
        return None;
    }
    let tag = u16::from_le_bytes([fmt[0], fmt[1]]);
    let channels = u16::from_le_bytes([fmt[2], fmt[3]]);
    let sample_rate = u32::from_le_bytes([fmt[4], fmt[5], fmt[6], fmt[7]]);
    let bits = u16::from_le_bytes([fmt[14], fmt[15]]);
    if tag != 1 || bits != 16 || channels == 0 || sample_rate == 0 {
        return None;
    }
    Some((channels, sample_rate, data))
}

#[cfg(windows)]
fn run_sound_worker() {
    let mut pcm = parse_pcm16_wav(&TRANSLATE_SOUND_WAV.0)
        .map(|(ch, rate, slice)| (ch, rate, slice.to_vec()));
    let mut last_played: Option<Instant> = None;

    loop {
        while !SOUND_PENDING.swap(false, Ordering::AcqRel) {
            thread::park();
        }
        let now = Instant::now();
        if last_played.is_some_and(|prev| now.duration_since(prev) < MIN_PLAY_INTERVAL) {
            continue;
        }
        last_played = Some(now);

        let played = match pcm.as_mut() {
            Some((ch, rate, buf)) => play_with_waveout(*ch, *rate, buf, now),
            None => false,
        };
        if !played {
            play_with_playsound();
        }
    }
}

#[cfg(windows)]
fn play_with_waveout(channels: u16, sample_rate: u32, pcm_buf: &mut [u8], started: Instant) -> bool {
    use windows_sys::Win32::Media::Audio::{
        waveOutClose, waveOutOpen, waveOutPrepareHeader, waveOutReset, waveOutUnprepareHeader,
        waveOutWrite, HWAVEOUT, WAVEFORMATEX, WAVEHDR,
    };

    const WAVE_MAPPER: u32 = u32::MAX;
    const WAVE_FORMAT_PCM: u16 = 1;
    const WHDR_DONE: u32 = 0x0000_0001;
    const CALLBACK_NULL: u32 = 0;

    let block_align = channels.saturating_mul(2);
    if pcm_buf.is_empty() || block_align == 0 || sample_rate == 0 {
        return false;
    }

    let fmt = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM,
        nChannels: channels,
        nSamplesPerSec: sample_rate,
        nAvgBytesPerSec: sample_rate.saturating_mul(block_align as u32),
        nBlockAlign: block_align,
        wBitsPerSample: 16,
        cbSize: 0,
    };

    unsafe {
        let mut hwo: HWAVEOUT = std::ptr::null_mut();
        if waveOutOpen(&mut hwo, WAVE_MAPPER, &fmt, 0, 0, CALLBACK_NULL) != 0 || hwo.is_null() {
            return false;
        }

        let mut hdr: WAVEHDR = std::mem::zeroed();
        hdr.lpData = pcm_buf.as_mut_ptr();
        hdr.dwBufferLength = pcm_buf.len() as u32;
        let mut boxed = Box::new(hdr);

        if waveOutPrepareHeader(hwo, boxed.as_mut(), std::mem::size_of::<WAVEHDR>() as u32) != 0 {
            waveOutClose(hwo);
            return false;
        }
        if waveOutWrite(hwo, boxed.as_mut(), std::mem::size_of::<WAVEHDR>() as u32) != 0 {
            waveOutUnprepareHeader(hwo, boxed.as_mut(), std::mem::size_of::<WAVEHDR>() as u32);
            waveOutClose(hwo);
            return false;
        }

        let expected_ms = ((pcm_buf.len() as u64) * 1000)
            / ((sample_rate as u64) * (block_align as u64)).max(1);
        let deadline = started + Duration::from_millis(expected_ms.saturating_add(1500));

        loop {
            let flags = std::ptr::addr_of!(boxed.dwFlags).read_unaligned();
            if (flags & WHDR_DONE) != 0 {
                break;
            }
            let now = Instant::now();
            if (now.duration_since(started) >= MIN_PLAY_INTERVAL
                && SOUND_PENDING.load(Ordering::Acquire))
                || now >= deadline
            {
                waveOutReset(hwo);
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }

        waveOutUnprepareHeader(hwo, boxed.as_mut(), std::mem::size_of::<WAVEHDR>() as u32);
        waveOutClose(hwo);
        true
    }
}

#[cfg(windows)]
fn play_with_playsound() {
    use windows_sys::Win32::Media::Audio::{
        PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT,
    };

    unsafe {
        let _ = PlaySoundW(
            TRANSLATE_SOUND_WAV.0.as_ptr().cast::<u16>(),
            std::ptr::null_mut(),
            SND_MEMORY | SND_ASYNC | SND_NODEFAULT,
        );
    }
}
