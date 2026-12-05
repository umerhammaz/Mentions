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
    &AlignedBytes(*include_bytes!("../assets/sounds/metal.wav"));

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
fn run_sound_worker() {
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
        play_embedded_wav();
    }
}

#[cfg(windows)]
fn play_embedded_wav() {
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
