#[cfg(windows)]
use crate::sound::{self, Cue};
use crate::store::AppState;
#[cfg(windows)]
use std::cell::RefCell;
use std::collections::VecDeque;
#[cfg(windows)]
use std::sync::atomic::AtomicIsize;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
#[cfg(windows)]
use std::sync::mpsc;
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

pub const SELF_STAMP: usize = 0x4D45_4E54;

#[cfg(windows)]
pub(crate) struct CapturedSelection {
    pub text: String,
    pub snapshot: Option<ClipboardSnapshot>,
    pub seq_after_copy: Option<u32>,
}

enum ExpandPayload {
    Text(String),
    CommandId(String),
}

struct ExpandJob {
    id: u64,
    erase_count: usize,
    payload: ExpandPayload,
    restore_clipboard: bool,
    fallback: String,
    target_hwnd: isize,
}

#[cfg(windows)]
enum WorkerJob {
    Expand(ExpandJob),
    CaptureSelection {
        target_hwnd: isize,
        use_ctrl_insert: bool,
        restore_clipboard: bool,
        already_copied: bool,
        reply: mpsc::SyncSender<Result<Option<CapturedSelection>, String>>,
    },
    ReplaceSelection {
        job_id: u64,
        seq_id: u64,
        text: String,
        target_hwnd: isize,
        expected_focus_hwnd: isize,
        expected_input_gen: Option<u64>,
        use_shift_insert: bool,
        restore_clipboard: bool,
        original_snapshot: Option<ClipboardSnapshot>,
        seq_after_copy: Option<u32>,
        reply: Option<mpsc::SyncSender<bool>>,
    },
    RestoreClipboard {
        snapshot: ClipboardSnapshot,
        expected_seq: u32,
    },
    CopyText {
        text: String,
    },
    PasteAsFile {
        seq_id: u64,
        target_hwnd: isize,
        last_click: Option<(isize, i32, i32)>,
        expected_input_gen: u64,
        restore_clipboard: bool,
        fallback: String,
        retention_hours: u32,
    },
}

static JOB_SEQ: AtomicU64 = AtomicU64::new(0);
static INJECTOR_BUSY: AtomicBool = AtomicBool::new(false);
#[cfg(windows)]
static PASTE_FILE_ACTIVE: AtomicBool = AtomicBool::new(false);
static APP_STATE: OnceLock<Arc<Mutex<AppState>>> = OnceLock::new();
#[cfg(windows)]
struct WorkerSignal {
    queue: Mutex<VecDeque<WorkerJob>>,
    wake_event: AtomicIsize,
}
#[cfg(windows)]
static WORKER: OnceLock<Arc<WorkerSignal>> = OnceLock::new();

pub fn init_injector_state(state: Arc<Mutex<AppState>>) {
    let _ = APP_STATE.set(state);
}

pub fn is_busy() -> bool {
    INJECTOR_BUSY.load(Ordering::Acquire)
}

#[cfg(windows)]
fn lookup_enabled_text(command_id: &str) -> Option<String> {
    let cell = APP_STATE.get()?;
    let guard = cell.lock().ok()?;
    guard.get_enabled_text_by_id(command_id)
}

#[cfg(windows)]
fn enqueue_worker(job: WorkerJob) {
    let sig = get_worker_queue();
    if let Ok(mut q) = sig.queue.lock() {
        q.push_back(job);
    }
    let ev = sig.wake_event.load(Ordering::Acquire);
    if ev != 0 {
        unsafe {
            windows_sys::Win32::System::Threading::SetEvent(ev as *mut core::ffi::c_void);
        }
    }
}

#[cfg(windows)]
fn enqueue_job(
    erase_count: usize,
    payload: ExpandPayload,
    restore_clipboard: bool,
    fallback: &str,
    target_hwnd: isize,
) {
    let id = JOB_SEQ.fetch_add(1, Ordering::AcqRel) + 1;
    enqueue_worker(WorkerJob::Expand(ExpandJob {
        id,
        erase_count,
        payload,
        restore_clipboard,
        fallback: fallback.to_string(),
        target_hwnd,
    }));
}

#[cfg(windows)]
pub(crate) fn capture_selection_sync(
    target_hwnd: isize,
    use_ctrl_insert: bool,
    restore_clipboard: bool,
) -> Result<Option<CapturedSelection>, String> {
    let (tx, rx) = mpsc::sync_channel(1);
    enqueue_worker(WorkerJob::CaptureSelection {
        target_hwnd,
        use_ctrl_insert,
        restore_clipboard,
        already_copied: false,
        reply: tx,
    });
    rx.recv_timeout(Duration::from_millis(1200))
        .map_err(|_| "Timed out capturing selection".to_string())?
}

#[cfg(windows)]
pub(crate) fn read_current_clipboard_selection(
    target_hwnd: isize,
    restore_clipboard: bool,
) -> Result<Option<CapturedSelection>, String> {
    let (tx, rx) = mpsc::sync_channel(1);
    enqueue_worker(WorkerJob::CaptureSelection {
        target_hwnd,
        use_ctrl_insert: false,
        restore_clipboard,
        already_copied: true,
        reply: tx,
    });
    rx.recv_timeout(Duration::from_millis(800))
        .map_err(|_| "Timed out reading clipboard".to_string())?
}

#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn replace_selection_sync(
    job_id: u64,
    text: String,
    target_hwnd: isize,
    expected_focus_hwnd: isize,
    expected_input_gen: u64,
    use_shift_insert: bool,
    restore_clipboard: bool,
    original_snapshot: Option<ClipboardSnapshot>,
    seq_after_copy: Option<u32>,
) -> bool {
    let seq_id = JOB_SEQ.fetch_add(1, Ordering::AcqRel) + 1;
    let (tx, rx) = mpsc::sync_channel(1);
    enqueue_worker(WorkerJob::ReplaceSelection {
        job_id,
        seq_id,
        text,
        target_hwnd,
        expected_focus_hwnd,
        expected_input_gen: Some(expected_input_gen),
        use_shift_insert,
        restore_clipboard,
        original_snapshot,
        seq_after_copy,
        reply: Some(tx),
    });
    rx.recv_timeout(Duration::from_millis(1000)).unwrap_or(false)
}

#[cfg(windows)]
pub(crate) fn replace_selection_from_popup(
    text: String,
    target_hwnd: isize,
    expected_focus_hwnd: isize,
    use_shift_insert: bool,
    restore_clipboard: bool,
) {
    let seq_id = JOB_SEQ.fetch_add(1, Ordering::AcqRel) + 1;
    enqueue_worker(WorkerJob::ReplaceSelection {
        job_id: 0,
        seq_id,
        text,
        target_hwnd,
        expected_focus_hwnd,
        expected_input_gen: None,
        use_shift_insert,
        restore_clipboard,
        original_snapshot: None,
        seq_after_copy: None,
        reply: None,
    });
}

#[cfg(windows)]
pub(crate) fn restore_clipboard_if_unchanged(snapshot: ClipboardSnapshot, expected_seq: u32) {
    enqueue_worker(WorkerJob::RestoreClipboard {
        snapshot,
        expected_seq,
    });
}

#[cfg(windows)]
pub(crate) fn copy_text_to_clipboard(text: String) {
    enqueue_worker(WorkerJob::CopyText { text });
}

#[cfg(windows)]
pub(crate) fn paste_as_file(
    target_hwnd: isize,
    last_click: Option<(isize, i32, i32)>,
    expected_input_gen: u64,
    restore_clipboard: bool,
    fallback: &str,
    retention_hours: u32,
) {
    if PASTE_FILE_ACTIVE.swap(true, Ordering::AcqRel) {
        return;
    }
    let seq_id = JOB_SEQ.fetch_add(1, Ordering::AcqRel) + 1;
    enqueue_worker(WorkerJob::PasteAsFile {
        seq_id,
        target_hwnd,
        last_click,
        expected_input_gen,
        restore_clipboard,
        fallback: fallback.to_string(),
        retention_hours,
    });
}

#[cfg(not(windows))]
#[allow(dead_code)]
pub(crate) fn paste_as_file(
    _target_hwnd: isize,
    _last_click: Option<(isize, i32, i32)>,
    _expected_input_gen: u64,
    _restore_clipboard: bool,
    _fallback: &str,
    _retention_hours: u32,
) {
}

#[allow(dead_code)]
#[cfg(windows)]
pub fn expand_text(
    erase_count: usize,
    text: &str,
    restore_clipboard: bool,
    fallback: &str,
    target_hwnd: isize,
) {
    enqueue_job(
        erase_count,
        ExpandPayload::Text(text.to_string()),
        restore_clipboard,
        fallback,
        target_hwnd,
    );
}

#[allow(dead_code)]
#[cfg(not(windows))]
pub fn expand_text(
    _erase_count: usize,
    _text: &str,
    _restore_clipboard: bool,
    _fallback: &str,
    _target_hwnd: isize,
) {
}

#[allow(dead_code)]
#[cfg(windows)]
pub fn expand_command_by_id(
    erase_count: usize,
    command_id: &str,
    restore_clipboard: bool,
    fallback: &str,
    target_hwnd: isize,
) {
    enqueue_job(
        erase_count,
        ExpandPayload::CommandId(command_id.to_string()),
        restore_clipboard,
        fallback,
        target_hwnd,
    );
}

#[allow(dead_code)]
#[cfg(not(windows))]
pub fn expand_command_by_id(
    _erase_count: usize,
    _command_id: &str,
    _restore_clipboard: bool,
    _fallback: &str,
    _target_hwnd: isize,
) {
}

#[cfg(windows)]
fn get_worker_queue() -> &'static Arc<WorkerSignal> {
    WORKER.get_or_init(|| {
        let ev = unsafe {
            windows_sys::Win32::System::Threading::CreateEventW(
                std::ptr::null(),
                0,
                0,
                std::ptr::null(),
            )
        };
        let sig = Arc::new(WorkerSignal {
            queue: Mutex::new(VecDeque::new()),
            wake_event: AtomicIsize::new(ev as isize),
        });
        let worker_sig = Arc::clone(&sig);
        thread::spawn(move || unsafe {
            run_worker(worker_sig);
        });
        sig
    })
}

#[cfg(windows)]
pub(crate) struct ClipboardSnapshot {
    was_empty: bool,
    formats: Vec<(u32, Vec<u8>)>,
}

#[cfg(not(windows))]
#[allow(dead_code)]
pub(crate) struct ClipboardSnapshot;

#[cfg(windows)]
const MAX_TEXT_FORMAT_BYTES: usize = 2 * 1024 * 1024;
#[cfg(windows)]
const MAX_IMAGE_FORMAT_BYTES: usize = 4 * 1024 * 1024;
#[cfg(windows)]
const MAX_SNAPSHOT_TOTAL_BYTES: usize = 8 * 1024 * 1024;
#[cfg(windows)]
const MAX_CAPTURE_CLIPBOARD_BYTES: usize = 128 * 1024;
#[cfg(windows)]
const BACKSPACE_SETTLE_MS: u64 = 30;
#[cfg(windows)]
const MODIFIER_SETTLE_MS: u64 = 20;
#[cfg(windows)]
const COPY_POLL_STEP_MS: u64 = 10;
#[cfg(windows)]
const COPY_POLL_MAX_STEPS: usize = 22;
#[cfg(windows)]
const PASTE_SETTLE_MS: u64 = 15;
#[cfg(windows)]
const RESTORE_BASE_MS: u64 = 400;
#[cfg(windows)]
const OPEN_CLIPBOARD_POLL_MS: u64 = 25;
#[cfg(windows)]
const OPEN_CLIPBOARD_MAX_POLLS: usize = 32;
#[cfg(windows)]
const UNICODE_CHUNK_CHARS: usize = 32;
#[cfg(windows)]
const CF_BITMAP: u32 = 2;
#[cfg(windows)]
const CF_DIB: u32 = 8;
#[cfg(windows)]
const CF_UNICODETEXT_FMT: u32 = 13;
#[cfg(windows)]
const CF_HDROP: u32 = 15;
#[cfg(windows)]
const CF_DIBV5: u32 = 17;
#[cfg(windows)]
const DROPEFFECT_COPY: u32 = 1;
#[cfg(windows)]
const WM_RENDERFORMAT: u32 = 0x0305;
#[cfg(windows)]
const WM_RENDERALLFORMATS: u32 = 0x0306;
#[cfg(windows)]
const WM_DESTROYCLIPBOARD: u32 = 0x0307;
#[cfg(windows)]
const DROP_ACCEPT_TIMEOUT_MS: u64 = 500;
#[cfg(windows)]
const DROP_POLL_STEP_MS: u64 = 10;

#[cfg(windows)]
struct DelayedDropState {
    dropfiles_bytes: Vec<u8>,
    target_hwnd: isize,
    target_pid: u32,
    expected_seq: u32,
    ctrl_v_sent: bool,
    rendered_before_paste: bool,
    rendered_by_target: bool,
    rendered_ambiguous: bool,
    lost_ownership: bool,
}

#[cfg(windows)]
thread_local! {
    static DELAYED_DROP: RefCell<Option<DelayedDropState>> = RefCell::new(None);
}

#[cfg(windows)]
struct PasteFileGuard;

#[cfg(windows)]
impl Drop for PasteFileGuard {
    fn drop(&mut self) {
        PASTE_FILE_ACTIVE.store(false, Ordering::Release);
    }
}

#[cfg(windows)]
struct DelayedDropGuard {
    owner_hwnd: isize,
}

#[cfg(windows)]
impl Drop for DelayedDropGuard {
    fn drop(&mut self) {
        use windows_sys::Win32::Foundation::{GlobalFree, HWND};
        use windows_sys::Win32::System::DataExchange::{
            CloseClipboard, GetClipboardSequenceNumber, SetClipboardData,
        };

        let orphan = DELAYED_DROP.with(|cell| {
            let st = cell.borrow_mut().take()?;
            let rendered =
                st.rendered_by_target || st.rendered_ambiguous || st.rendered_before_paste;
            if !rendered && !st.lost_ownership {
                Some((st.dropfiles_bytes, st.expected_seq))
            } else {
                None
            }
        });

        // Never leave an unmaterialized NULL delayed-render CF_HDROP behind on early exit.
        if let Some((dropfiles_bytes, expected_seq)) = orphan {
            let hwnd = self.owner_hwnd as HWND;
            unsafe {
                if open_clipboard_with_retry(hwnd, 5) {
                    if GetClipboardSequenceNumber() == expected_seq {
                        if let Some(hmem) = alloc_hglobal_bytes(&dropfiles_bytes) {
                            if SetClipboardData(CF_HDROP, hmem).is_null() {
                                GlobalFree(hmem);
                            }
                        }
                    }
                    CloseClipboard();
                }
            }
        }
    }
}

#[cfg(windows)]
enum ClipboardInspect {
    Empty,
    PassThrough,
    TooLarge,
    Text {
        text: String,
        snapshot: Option<ClipboardSnapshot>,
    },
}

#[cfg(windows)]
struct BusyGuard;

#[cfg(windows)]
impl Drop for BusyGuard {
    fn drop(&mut self) {
        INJECTOR_BUSY.store(false, Ordering::Release);
    }
}

#[cfg(windows)]
unsafe fn finish_clipboard_restore(
    sig: &Arc<WorkerSignal>,
    owner_hwnd: windows_sys::Win32::Foundation::HWND,
    seq_id: u64,
    seq_after_set: u32,
    text_len: usize,
    snap: &ClipboardSnapshot,
) {
    use windows_sys::Win32::System::DataExchange::{
        GetClipboardSequenceNumber, GetOpenClipboardWindow,
    };

    let extra_ms = ((text_len / 2000).min(10) as u64) * 50;
    let floor = Duration::from_millis(RESTORE_BASE_MS + extra_ms);
    if wait_cancelable(sig, owner_hwnd, seq_id, seq_after_set, floor) {
        return;
    }
    for _ in 0..OPEN_CLIPBOARD_MAX_POLLS {
        if GetOpenClipboardWindow().is_null() {
            break;
        }
        if wait_cancelable(
            sig,
            owner_hwnd,
            seq_id,
            seq_after_set,
            Duration::from_millis(OPEN_CLIPBOARD_POLL_MS),
        ) {
            break;
        }
    }
    if JOB_SEQ.load(Ordering::Acquire) == seq_id && GetClipboardSequenceNumber() == seq_after_set {
        restore_clipboard_snapshot(owner_hwnd, snap, seq_after_set);
    }
}

#[cfg(windows)]
unsafe fn run_worker(sig: Arc<WorkerSignal>) {
    use windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber;

    let owner_hwnd = create_clipboard_owner_window();

    loop {
        let item = pop_next_job(&sig, owner_hwnd);
        INJECTOR_BUSY.store(true, Ordering::Release);
        let _busy_guard = BusyGuard;
        pump_owner_messages(owner_hwnd);

        match item {
            WorkerJob::Expand(job) => {
                let text = match job.payload {
                    ExpandPayload::Text(t) => t,
                    ExpandPayload::CommandId(ref cmd_id) => match lookup_enabled_text(cmd_id) {
                        Some(t) => t,
                        None => continue,
                    },
                };

                if !is_same_target_window(job.target_hwnd) {
                    continue;
                }

                release_held_modifiers();

                if job.erase_count > 0 && !send_backspaces(job.erase_count) {
                    continue;
                }

                if job.erase_count > 0 {
                    thread::sleep(Duration::from_millis(BACKSPACE_SETTLE_MS));
                }

                if !is_same_target_window(job.target_hwnd) {
                    continue;
                }

                if job.fallback == "unicode" && text.len() <= 512 {
                    send_unicode_string_safe(&text, job.target_hwnd);
                    continue;
                }

                let snapshot = if job.restore_clipboard {
                    read_clipboard_snapshot(owner_hwnd)
                } else {
                    None
                };

                if !write_stealth_clipboard(owner_hwnd, &text) {
                    send_unicode_string_safe(&text, job.target_hwnd);
                    continue;
                }

                let seq_after_set = GetClipboardSequenceNumber();
                thread::sleep(Duration::from_millis(PASTE_SETTLE_MS));

                if !is_same_target_window(job.target_hwnd)
                    || JOB_SEQ.load(Ordering::Acquire) != job.id
                    || GetClipboardSequenceNumber() != seq_after_set
                {
                    continue;
                }

                if !send_ctrl_v() {
                    continue;
                }
                sound::play(Cue::ActionTick);

                if let Some(snap) = snapshot {
                    finish_clipboard_restore(
                        &sig,
                        owner_hwnd,
                        job.id,
                        seq_after_set,
                        text.len(),
                        &snap,
                    );
                }
            }
            WorkerJob::CaptureSelection {
                target_hwnd,
                use_ctrl_insert,
                restore_clipboard,
                already_copied,
                reply,
            } => {
                let result = handle_capture_selection(
                    owner_hwnd,
                    target_hwnd,
                    use_ctrl_insert,
                    restore_clipboard,
                    already_copied,
                );
                let _ = reply.send(result);
            }
            WorkerJob::ReplaceSelection {
                job_id,
                seq_id,
                text,
                target_hwnd,
                expected_focus_hwnd,
                expected_input_gen,
                use_shift_insert,
                restore_clipboard,
                original_snapshot,
                seq_after_copy,
                reply,
            } => {
                let stale = !is_same_target_window(target_hwnd)
                    || (expected_focus_hwnd != 0
                        && focused_window_for(target_hwnd) != expected_focus_hwnd)
                    || expected_input_gen
                        .map(|g| crate::hook::input_generation() != g)
                        .unwrap_or(false)
                    || (job_id != 0 && !crate::translate::is_job_current(job_id));

                if stale {
                    if let (Some(snap), Some(seq)) = (original_snapshot, seq_after_copy) {
                        restore_clipboard_snapshot(owner_hwnd, &snap, seq);
                    }
                    if let Some(tx) = reply {
                        let _ = tx.send(false);
                    }
                    continue;
                }

                let snapshot = match original_snapshot {
                    Some(snap) => Some(snap),
                    None if restore_clipboard => read_clipboard_snapshot(owner_hwnd),
                    None => None,
                };

                release_held_modifiers();
                if !write_stealth_clipboard(owner_hwnd, &text) {
                    if let (Some(snap), Some(seq)) = (snapshot, seq_after_copy) {
                        restore_clipboard_snapshot(owner_hwnd, &snap, seq);
                    }
                    if let Some(tx) = reply {
                        let _ = tx.send(false);
                    }
                    continue;
                }

                let seq_after_set = GetClipboardSequenceNumber();
                thread::sleep(Duration::from_millis(PASTE_SETTLE_MS));

                let still_ok = is_same_target_window(target_hwnd)
                    && (expected_focus_hwnd == 0
                        || focused_window_for(target_hwnd) == expected_focus_hwnd)
                    && expected_input_gen
                        .map(|g| crate::hook::input_generation() == g)
                        .unwrap_or(true)
                    && (job_id == 0 || crate::translate::is_job_current(job_id))
                    && JOB_SEQ.load(Ordering::Acquire) == seq_id
                    && GetClipboardSequenceNumber() == seq_after_set;

                if !still_ok {
                    if let Some(snap) = snapshot {
                        restore_clipboard_snapshot(owner_hwnd, &snap, seq_after_set);
                    }
                    if let Some(tx) = reply {
                        let _ = tx.send(false);
                    }
                    continue;
                }

                let pasted = if use_shift_insert {
                    send_shift_insert()
                } else {
                    send_ctrl_v()
                };
                if let Some(tx) = reply {
                    let _ = tx.send(pasted);
                }

                if let Some(snap) = snapshot {
                    finish_clipboard_restore(
                        &sig,
                        owner_hwnd,
                        seq_id,
                        seq_after_set,
                        text.len(),
                        &snap,
                    );
                }
            }
            WorkerJob::RestoreClipboard {
                snapshot,
                expected_seq,
            } => {
                restore_clipboard_snapshot(owner_hwnd, &snapshot, expected_seq);
            }
            WorkerJob::CopyText { text } => {
                let _ = write_plain_clipboard(owner_hwnd, &text);
            }
            WorkerJob::PasteAsFile {
                seq_id,
                target_hwnd,
                last_click,
                expected_input_gen,
                restore_clipboard,
                fallback,
                retention_hours,
            } => {
                let _paste_guard = PasteFileGuard;
                handle_paste_as_file(
                    &sig,
                    owner_hwnd,
                    seq_id,
                    target_hwnd,
                    last_click,
                    expected_input_gen,
                    restore_clipboard,
                    &fallback,
                    retention_hours,
                );
            }
        }
    }
}

#[cfg(windows)]
unsafe fn handle_capture_selection(
    owner_hwnd: windows_sys::Win32::Foundation::HWND,
    target_hwnd: isize,
    use_ctrl_insert: bool,
    restore_clipboard: bool,
    already_copied: bool,
) -> Result<Option<CapturedSelection>, String> {
    use windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber;

    if !is_same_target_window(target_hwnd) {
        return Ok(None);
    }

    if already_copied {
        let text = match read_clipboard_unicode_text(owner_hwnd)? {
            Some(t) => t,
            None => return Ok(None),
        };
        let snapshot = if restore_clipboard {
            read_clipboard_snapshot(owner_hwnd)
        } else {
            None
        };
        let seq = GetClipboardSequenceNumber();
        return Ok(Some(CapturedSelection {
            text,
            snapshot,
            seq_after_copy: Some(seq),
        }));
    }

    let snapshot = if restore_clipboard {
        read_clipboard_snapshot(owner_hwnd)
    } else {
        None
    };

    release_held_modifiers();
    thread::sleep(Duration::from_millis(MODIFIER_SETTLE_MS));

    if !is_same_target_window(target_hwnd) {
        return Ok(None);
    }

    let seq_before = GetClipboardSequenceNumber();
    let copied = if use_ctrl_insert {
        send_ctrl_insert()
    } else {
        send_ctrl_c()
    };
    if !copied {
        return Ok(None);
    }

    let mut seq_after = seq_before;
    for _ in 0..COPY_POLL_MAX_STEPS {
        thread::sleep(Duration::from_millis(COPY_POLL_STEP_MS));
        seq_after = GetClipboardSequenceNumber();
        if seq_after != seq_before {
            break;
        }
    }

    if seq_after == seq_before {
        return Ok(None);
    }

    match read_clipboard_unicode_text(owner_hwnd) {
        Ok(Some(text)) => Ok(Some(CapturedSelection {
            text,
            snapshot,
            seq_after_copy: Some(seq_after),
        })),
        Ok(None) => {
            if let Some(snap) = snapshot {
                restore_clipboard_snapshot(owner_hwnd, &snap, seq_after);
            }
            Ok(None)
        }
        Err(err) => {
            if let Some(snap) = snapshot {
                restore_clipboard_snapshot(owner_hwnd, &snap, seq_after);
            }
            Err(err)
        }
    }
}

#[cfg(windows)]
unsafe fn wait_for_signal_or_messages(
    sig: &WorkerSignal,
    owner_hwnd: windows_sys::Win32::Foundation::HWND,
    timeout_ms: u32,
) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        MsgWaitForMultipleObjectsEx, MWMO_INPUTAVAILABLE, QS_ALLINPUT,
    };

    unsafe {
        pump_owner_messages(owner_hwnd);
        let ev = sig.wake_event.load(Ordering::Acquire) as *mut core::ffi::c_void;
        if !ev.is_null() {
            let handles = [ev];
            let _ = MsgWaitForMultipleObjectsEx(
                1,
                handles.as_ptr(),
                timeout_ms,
                QS_ALLINPUT,
                MWMO_INPUTAVAILABLE,
            );
        } else {
            let sleep_ms = timeout_ms.min(20) as u64;
            thread::sleep(Duration::from_millis(sleep_ms));
        }
        pump_owner_messages(owner_hwnd);
    }
}

#[cfg(windows)]
unsafe fn pop_next_job(
    sig: &Arc<WorkerSignal>,
    owner_hwnd: windows_sys::Win32::Foundation::HWND,
) -> WorkerJob {
    const WAIT_INFINITE: u32 = 0xFFFF_FFFF;

    loop {
        if let Ok(mut q) = sig.queue.lock() {
            if let Some(job) = q.pop_front() {
                return job;
            }
        }
        // Pump Win32 messages while idle so WM_DESTROYCLIPBOARD never stalls foreground apps.
        unsafe {
            wait_for_signal_or_messages(sig, owner_hwnd, WAIT_INFINITE);
        }
    }
}

#[cfg(windows)]
unsafe fn wait_cancelable(
    sig: &Arc<WorkerSignal>,
    owner_hwnd: windows_sys::Win32::Foundation::HWND,
    my_id: u64,
    seq_after_set: u32,
    duration: Duration,
) -> bool {
    use windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber;

    let deadline = Instant::now() + duration;
    loop {
        let has_queued = sig.queue.lock().map(|q| !q.is_empty()).unwrap_or(false);
        if has_queued || JOB_SEQ.load(Ordering::Acquire) != my_id {
            return true;
        }
        if unsafe { GetClipboardSequenceNumber() } != seq_after_set {
            return true;
        }
        let now = Instant::now();
        if now >= deadline {
            return false;
        }
        let step_ms = (deadline - now).as_millis().clamp(1, 50) as u32;
        unsafe {
            wait_for_signal_or_messages(sig, owner_hwnd, step_ms);
        }
    }
}

#[cfg(windows)]
unsafe fn is_same_target_window(target_hwnd: isize) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

    target_hwnd == 0 || (GetForegroundWindow() as isize) == target_hwnd
}

#[cfg(windows)]
pub(crate) unsafe fn is_same_target_window_pub(target_hwnd: isize) -> bool {
    is_same_target_window(target_hwnd)
}

#[cfg(windows)]
pub(crate) unsafe fn focused_window_for(target_hwnd: isize) -> isize {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetGUIThreadInfo, GetWindowThreadProcessId, GUITHREADINFO,
    };

    if target_hwnd == 0 {
        return 0;
    }
    let tid = GetWindowThreadProcessId(target_hwnd as HWND, std::ptr::null_mut());
    if tid == 0 {
        return target_hwnd;
    }
    let mut gui: GUITHREADINFO = std::mem::zeroed();
    gui.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;
    if GetGUIThreadInfo(tid, &mut gui) != 0 && !gui.hwndFocus.is_null() {
        gui.hwndFocus as isize
    } else {
        target_hwnd
    }
}

#[cfg(windows)]
unsafe extern "system" fn clipboard_owner_wnd_proc(
    hwnd: windows_sys::Win32::Foundation::HWND,
    msg: u32,
    wparam: usize,
    lparam: isize,
) -> isize {
    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, GetClipboardSequenceNumber, GetOpenClipboardWindow, OpenClipboard,
        SetClipboardData,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{DefWindowProcW, GetWindowThreadProcessId};

    match msg {
        WM_RENDERFORMAT => {
            if wparam as u32 == CF_HDROP {
                DELAYED_DROP.with(|cell| {
                    let mut slot = cell.borrow_mut();
                    let Some(st) = slot.as_mut() else {
                        return;
                    };
                    unsafe {
                        let Some(hmem) = alloc_hglobal_bytes(&st.dropfiles_bytes) else {
                            return;
                        };
                        if SetClipboardData(CF_HDROP, hmem).is_null() {
                            GlobalFree(hmem);
                            return;
                        }
                        st.expected_seq = GetClipboardSequenceNumber();
                        if !st.ctrl_v_sent {
                            st.rendered_before_paste = true;
                            return;
                        }
                        let req_hwnd = GetOpenClipboardWindow();
                        if req_hwnd.is_null() {
                            if is_same_target_window(st.target_hwnd) {
                                st.rendered_by_target = true;
                            } else {
                                st.rendered_ambiguous = true;
                            }
                            return;
                        }
                        let mut req_pid: u32 = 0;
                        GetWindowThreadProcessId(req_hwnd, &mut req_pid);
                        if req_pid != 0 && req_pid == st.target_pid {
                            st.rendered_by_target = true;
                        } else {
                            st.rendered_ambiguous = true;
                        }
                    }
                });
            }
            0
        }
        WM_RENDERALLFORMATS => {
            DELAYED_DROP.with(|cell| {
                let slot = cell.borrow();
                let Some(st) = slot.as_ref() else {
                    return;
                };
                unsafe {
                    if OpenClipboard(hwnd) != 0 {
                        if let Some(hmem) = alloc_hglobal_bytes(&st.dropfiles_bytes) {
                            if SetClipboardData(CF_HDROP, hmem).is_null() {
                                GlobalFree(hmem);
                            }
                        }
                        CloseClipboard();
                    }
                }
            });
            0
        }
        WM_DESTROYCLIPBOARD => {
            DELAYED_DROP.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    st.lost_ownership = true;
                }
            });
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[cfg(windows)]
unsafe fn create_clipboard_owner_window() -> windows_sys::Win32::Foundation::HWND {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, RegisterClassW, WNDCLASSW,
    };

    let hinstance = GetModuleHandleW(std::ptr::null());
    let class_name: Vec<u16> = "MentionsClipboardOwnerClass\0".encode_utf16().collect();
    let wc = WNDCLASSW {
        style: 0,
        lpfnWndProc: Some(clipboard_owner_wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: std::ptr::null_mut(),
        hCursor: std::ptr::null_mut(),
        hbrBackground: std::ptr::null_mut(),
        lpszMenuName: std::ptr::null(),
        lpszClassName: class_name.as_ptr(),
    };
    RegisterClassW(&wc);
    CreateWindowExW(
        0,
        class_name.as_ptr(),
        class_name.as_ptr(),
        0,
        0,
        0,
        0,
        0,
        (-3isize) as HWND,
        std::ptr::null_mut(),
        hinstance,
        std::ptr::null(),
    )
}

#[cfg(windows)]
unsafe fn pump_owner_messages(owner_hwnd: windows_sys::Win32::Foundation::HWND) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, PeekMessageW, TranslateMessage, MSG, PM_REMOVE,
    };

    if owner_hwnd.is_null() {
        return;
    }
    let mut msg: MSG = std::mem::zeroed();
    while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
}

#[cfg(windows)]
unsafe fn release_held_modifiers() {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT,
        KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC, VK_LCONTROL, VK_LMENU,
        VK_LSHIFT, VK_LWIN, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN,
    };

    let mods = [
        (VK_LSHIFT, false),
        (VK_RSHIFT, false),
        (VK_LCONTROL, false),
        (VK_RCONTROL, true),
        (VK_LMENU, false),
        (VK_RMENU, true),
        (VK_LWIN, false),
        (VK_RWIN, false),
    ];
    let mut inputs: Vec<INPUT> = Vec::new();
    for (vk, extended) in mods {
        if (GetAsyncKeyState(vk as i32) as u16 & 0x8000) != 0 {
            let scan = MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) as u16;
            let flags = KEYEVENTF_KEYUP | if extended { KEYEVENTF_EXTENDEDKEY } else { 0 };
            inputs.push(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: vk,
                        wScan: scan,
                        dwFlags: flags,
                        time: 0,
                        dwExtraInfo: SELF_STAMP,
                    },
                },
            });
        }
    }
    if !inputs.is_empty() {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            std::mem::size_of::<INPUT>() as i32,
        );
    }
}

#[cfg(windows)]
unsafe fn send_backspaces(count: usize) -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
        MAPVK_VK_TO_VSC, VK_BACK,
    };

    let scan = MapVirtualKeyW(VK_BACK as u32, MAPVK_VK_TO_VSC) as u16;
    let mut inputs: Vec<INPUT> = Vec::with_capacity(count * 2);
    for _ in 0..count {
        inputs.push(INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VK_BACK,
                    wScan: scan,
                    dwFlags: 0,
                    time: 0,
                    dwExtraInfo: SELF_STAMP,
                },
            },
        });
        inputs.push(INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VK_BACK,
                    wScan: scan,
                    dwFlags: KEYEVENTF_KEYUP,
                    time: 0,
                    dwExtraInfo: SELF_STAMP,
                },
            },
        });
    }
    if inputs.is_empty() {
        return true;
    }
    let sent = SendInput(
        inputs.len() as u32,
        inputs.as_ptr(),
        std::mem::size_of::<INPUT>() as i32,
    );
    sent == inputs.len() as u32
}

#[cfg(windows)]
unsafe fn send_key_chord(mod_vk: u16, mod_ext: bool, key_vk: u16, key_ext: bool) -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT,
        KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC,
    };

    let mod_scan = MapVirtualKeyW(mod_vk as u32, MAPVK_VK_TO_VSC) as u16;
    let key_scan = MapVirtualKeyW(key_vk as u32, MAPVK_VK_TO_VSC) as u16;
    let mod_base = if mod_ext { KEYEVENTF_EXTENDEDKEY } else { 0 };
    let key_base = if key_ext { KEYEVENTF_EXTENDEDKEY } else { 0 };

    let inputs = [
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: mod_vk,
                    wScan: mod_scan,
                    dwFlags: mod_base,
                    time: 0,
                    dwExtraInfo: SELF_STAMP,
                },
            },
        },
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: key_vk,
                    wScan: key_scan,
                    dwFlags: key_base,
                    time: 0,
                    dwExtraInfo: SELF_STAMP,
                },
            },
        },
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: key_vk,
                    wScan: key_scan,
                    dwFlags: key_base | KEYEVENTF_KEYUP,
                    time: 0,
                    dwExtraInfo: SELF_STAMP,
                },
            },
        },
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: mod_vk,
                    wScan: mod_scan,
                    dwFlags: mod_base | KEYEVENTF_KEYUP,
                    time: 0,
                    dwExtraInfo: SELF_STAMP,
                },
            },
        },
    ];

    let sent = SendInput(
        inputs.len() as u32,
        inputs.as_ptr(),
        std::mem::size_of::<INPUT>() as i32,
    );
    sent == inputs.len() as u32
}

#[cfg(windows)]
unsafe fn send_ctrl_v() -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_LCONTROL, VK_V};
    send_key_chord(VK_LCONTROL, false, VK_V, false)
}

#[cfg(windows)]
unsafe fn send_ctrl_c() -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_C, VK_LCONTROL};
    send_key_chord(VK_LCONTROL, false, VK_C, false)
}

#[cfg(windows)]
unsafe fn send_ctrl_insert() -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_INSERT, VK_LCONTROL};
    send_key_chord(VK_LCONTROL, false, VK_INSERT, true)
}

#[cfg(windows)]
unsafe fn send_shift_insert() -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_INSERT, VK_LSHIFT};
    send_key_chord(VK_LSHIFT, false, VK_INSERT, true)
}

#[cfg(windows)]
pub(crate) unsafe fn is_terminal_window(target_hwnd: isize) -> bool {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::WindowsAndMessaging::GetClassNameW;

    if target_hwnd == 0 {
        return false;
    }
    let mut buf = [0u16; 128];
    let len = GetClassNameW(target_hwnd as HWND, buf.as_mut_ptr(), buf.len() as i32);
    if len <= 0 {
        return false;
    }
    let name = String::from_utf16_lossy(&buf[..len as usize]);
    matches!(
        name.as_str(),
        "ConsoleWindowClass"
            | "CASCADIA_HOSTING_WINDOW_CLASS"
            | "mintty"
            | "PuTTY"
            | "VirtualConsoleClass"
    )
}

#[cfg(windows)]
pub(crate) unsafe fn is_browser_or_chat_window(target_hwnd: isize) -> bool {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::WindowsAndMessaging::GetClassNameW;

    if target_hwnd == 0 {
        return false;
    }
    let mut buf = [0u16; 128];
    let len = GetClassNameW(target_hwnd as HWND, buf.as_mut_ptr(), buf.len() as i32);
    if len <= 0 {
        return false;
    }
    let name = String::from_utf16_lossy(&buf[..len as usize]);
    name.starts_with("Chrome_WidgetWin")
        || name == "MozillaWindowClass"
        || name == "ApplicationFrameWindow"
        || name == "CefBrowserWindow"
}

#[cfg(windows)]
unsafe fn send_unicode_string_safe(text: &str, target_hwnd: isize) {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
        KEYEVENTF_UNICODE, MAPVK_VK_TO_VSC, VK_LSHIFT, VK_RETURN,
    };

    let shift_newlines = is_browser_or_chat_window(target_hwnd);
    let shift_scan = MapVirtualKeyW(VK_LSHIFT as u32, MAPVK_VK_TO_VSC) as u16;
    let ret_scan = MapVirtualKeyW(VK_RETURN as u32, MAPVK_VK_TO_VSC) as u16;
    let mut batch: Vec<INPUT> = Vec::with_capacity(UNICODE_CHUNK_CHARS * 4);
    let mut char_count = 0usize;

    for ch in text.chars() {
        if ch == '\r' {
            continue;
        }
        if ch == '\n' {
            if shift_newlines {
                batch.push(INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: VK_LSHIFT,
                            wScan: shift_scan,
                            dwFlags: 0,
                            time: 0,
                            dwExtraInfo: SELF_STAMP,
                        },
                    },
                });
            }
            batch.push(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VK_RETURN,
                        wScan: ret_scan,
                        dwFlags: 0,
                        time: 0,
                        dwExtraInfo: SELF_STAMP,
                    },
                },
            });
            batch.push(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VK_RETURN,
                        wScan: ret_scan,
                        dwFlags: KEYEVENTF_KEYUP,
                        time: 0,
                        dwExtraInfo: SELF_STAMP,
                    },
                },
            });
            if shift_newlines {
                batch.push(INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: VK_LSHIFT,
                            wScan: shift_scan,
                            dwFlags: KEYEVENTF_KEYUP,
                            time: 0,
                            dwExtraInfo: SELF_STAMP,
                        },
                    },
                });
            }
        } else {
            let mut utf16 = [0u16; 2];
            for unit in ch.encode_utf16(&mut utf16) {
                batch.push(INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: 0,
                            wScan: *unit,
                            dwFlags: KEYEVENTF_UNICODE,
                            time: 0,
                            dwExtraInfo: SELF_STAMP,
                        },
                    },
                });
                batch.push(INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: 0,
                            wScan: *unit,
                            dwFlags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                            time: 0,
                            dwExtraInfo: SELF_STAMP,
                        },
                    },
                });
            }
        }
        char_count += 1;
        if char_count >= UNICODE_CHUNK_CHARS {
            if !is_same_target_window(target_hwnd) {
                return;
            }
            SendInput(
                batch.len() as u32,
                batch.as_ptr(),
                std::mem::size_of::<INPUT>() as i32,
            );
            batch.clear();
            char_count = 0;
            thread::sleep(Duration::from_millis(2));
        }
    }

    if !batch.is_empty() && is_same_target_window(target_hwnd) {
        SendInput(
            batch.len() as u32,
            batch.as_ptr(),
            std::mem::size_of::<INPUT>() as i32,
        );
    }
}

#[cfg(windows)]
unsafe fn open_clipboard_with_retry(
    owner_hwnd: windows_sys::Win32::Foundation::HWND,
    tries: usize,
) -> bool {
    use windows_sys::Win32::System::DataExchange::OpenClipboard;

    for i in 0..tries {
        if OpenClipboard(owner_hwnd) != 0 {
            return true;
        }
        if i + 1 < tries {
            thread::sleep(Duration::from_millis(5));
        }
    }
    false
}

#[cfg(windows)]
unsafe fn allowed_format_limit(fmt: u32) -> Option<usize> {
    use windows_sys::Win32::System::DataExchange::GetClipboardFormatNameW;

    match fmt {
        1 | 7 | 13 => Some(MAX_TEXT_FORMAT_BYTES),
        16 => Some(64),
        15 => Some(512 * 1024),
        8 | 17 => Some(MAX_IMAGE_FORMAT_BYTES),
        _ if fmt >= 0xC000 => {
            let mut buf = [0u16; 128];
            let len = GetClipboardFormatNameW(fmt, buf.as_mut_ptr(), buf.len() as i32);
            if len <= 0 {
                return None;
            }
            let name = String::from_utf16_lossy(&buf[..len as usize]);
            match name.as_str() {
                "HTML Format"
                | "Rich Text Format"
                | "Rich Text Format Without Objects"
                | "text/html"
                | "text/plain"
                | "UniformResourceLocator"
                | "UniformResourceLocatorW"
                | "Csv" => Some(MAX_TEXT_FORMAT_BYTES),
                _ => None,
            }
        }
        _ => None,
    }
}

#[cfg(windows)]
unsafe fn read_clipboard_snapshot(
    owner_hwnd: windows_sys::Win32::Foundation::HWND,
) -> Option<ClipboardSnapshot> {
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EnumClipboardFormats, GetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};

    if !open_clipboard_with_retry(owner_hwnd, 15) {
        return None;
    }

    let first = EnumClipboardFormats(0);
    if first == 0 {
        CloseClipboard();
        return Some(ClipboardSnapshot {
            was_empty: true,
            formats: Vec::new(),
        });
    }

    const MAX_SNAPSHOT_READ_MS: u128 = 60;
    let started = Instant::now();
    let mut formats = Vec::new();
    let mut total_bytes = 0usize;
    let mut fmt = first;
    while fmt != 0 {
        if started.elapsed().as_millis() >= MAX_SNAPSHOT_READ_MS {
            break;
        }
        if let Some(limit) = allowed_format_limit(fmt) {
            let handle = GetClipboardData(fmt);
            if !handle.is_null() {
                let size = GlobalSize(handle);
                if size > 0 && size <= limit && total_bytes + size <= MAX_SNAPSHOT_TOTAL_BYTES {
                    let ptr = GlobalLock(handle) as *const u8;
                    if !ptr.is_null() {
                        let bytes = std::slice::from_raw_parts(ptr, size).to_vec();
                        GlobalUnlock(handle);
                        total_bytes += size;
                        formats.push((fmt, bytes));
                    }
                }
            }
        }
        fmt = EnumClipboardFormats(fmt);
    }

    CloseClipboard();
    Some(ClipboardSnapshot {
        was_empty: false,
        formats,
    })
}

#[cfg(windows)]
unsafe fn restore_clipboard_snapshot(
    owner_hwnd: windows_sys::Win32::Foundation::HWND,
    snap: &ClipboardSnapshot,
    expected_seq: u32,
) {
    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardSequenceNumber, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{
        GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE,
    };

    if !snap.was_empty && snap.formats.is_empty() {
        return;
    }
    if !open_clipboard_with_retry(owner_hwnd, 10) {
        return;
    }
    if GetClipboardSequenceNumber() != expected_seq {
        CloseClipboard();
        return;
    }
    if EmptyClipboard() == 0 {
        CloseClipboard();
        return;
    }
    for (fmt, bytes) in &snap.formats {
        let hmem = GlobalAlloc(GMEM_MOVEABLE, bytes.len());
        if hmem.is_null() {
            continue;
        }
        let dst = GlobalLock(hmem) as *mut u8;
        if dst.is_null() {
            GlobalFree(hmem);
            continue;
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), dst, bytes.len());
        GlobalUnlock(hmem);
        if SetClipboardData(*fmt, hmem).is_null() {
            GlobalFree(hmem);
        }
    }
    CloseClipboard();
}

#[cfg(windows)]
unsafe fn read_clipboard_unicode_text(
    owner_hwnd: windows_sys::Win32::Foundation::HWND,
) -> Result<Option<String>, String> {
    use windows_sys::Win32::System::DataExchange::{CloseClipboard, GetClipboardData};
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};

    const CF_UNICODETEXT: u32 = 13;

    if !open_clipboard_with_retry(owner_hwnd, 15) {
        return Ok(None);
    }

    let handle = GetClipboardData(CF_UNICODETEXT);
    if handle.is_null() {
        CloseClipboard();
        return Ok(None);
    }

    let size = GlobalSize(handle);
    if size == 0 {
        CloseClipboard();
        return Ok(None);
    }
    if size > MAX_CAPTURE_CLIPBOARD_BYTES {
        CloseClipboard();
        return Err("Selection exceeds 30,000 characters".to_string());
    }

    let ptr = GlobalLock(handle) as *const u16;
    if ptr.is_null() {
        CloseClipboard();
        return Ok(None);
    }

    let max_units = size / 2;
    let slice = std::slice::from_raw_parts(ptr, max_units);
    let end = slice.iter().position(|&u| u == 0).unwrap_or(max_units);
    let text = String::from_utf16_lossy(&slice[..end]);
    GlobalUnlock(handle);
    CloseClipboard();
    Ok(Some(text))
}

#[cfg(windows)]
unsafe fn write_clipboard_text(
    owner_hwnd: windows_sys::Win32::Foundation::HWND,
    text: &str,
    stealth: bool,
) -> bool {
    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{
        GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE,
    };

    const CF_UNICODETEXT: u32 = 13;

    if !open_clipboard_with_retry(owner_hwnd, 15) {
        return false;
    }

    if EmptyClipboard() == 0 {
        CloseClipboard();
        return false;
    }

    let mut wide: Vec<u16> = Vec::with_capacity(text.len() + 16);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\r' {
            if chars.peek() == Some(&'\n') {
                let _ = chars.next();
            }
            wide.extend_from_slice(&[b'\r' as u16, b'\n' as u16]);
        } else if c == '\n' {
            wide.extend_from_slice(&[b'\r' as u16, b'\n' as u16]);
        } else {
            let mut buf = [0u16; 2];
            for u in c.encode_utf16(&mut buf) {
                wide.push(*u);
            }
        }
    }
    wide.push(0);

    let byte_len = wide.len() * 2;
    let hmem = GlobalAlloc(GMEM_MOVEABLE, byte_len);
    if hmem.is_null() {
        CloseClipboard();
        return false;
    }
    let dst = GlobalLock(hmem) as *mut u16;
    if dst.is_null() {
        GlobalFree(hmem);
        CloseClipboard();
        return false;
    }
    std::ptr::copy_nonoverlapping(wide.as_ptr(), dst, wide.len());
    GlobalUnlock(hmem);
    if SetClipboardData(CF_UNICODETEXT, hmem).is_null() {
        GlobalFree(hmem);
        CloseClipboard();
        return false;
    }

    if stealth {
        set_stealth_clipboard_flags();
    }

    CloseClipboard();
    true
}

#[cfg(windows)]
unsafe fn set_stealth_clipboard_flags() {
    set_clipboard_dword_flag("ExcludeClipboardContentFromMonitorProcessing\0", 1);
    set_clipboard_dword_flag("CanIncludeInClipboardHistory\0", 0);
    set_clipboard_dword_flag("CanUploadToCloudClipboard\0", 0);
}

#[cfg(windows)]
unsafe fn alloc_hglobal_bytes(bytes: &[u8]) -> Option<*mut std::ffi::c_void> {
    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::System::Memory::{
        GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE,
    };

    let hmem = GlobalAlloc(GMEM_MOVEABLE, bytes.len());
    if hmem.is_null() {
        return None;
    }
    let dst = GlobalLock(hmem) as *mut u8;
    if dst.is_null() {
        GlobalFree(hmem);
        return None;
    }
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), dst, bytes.len());
    GlobalUnlock(hmem);
    Some(hmem)
}

#[cfg(windows)]
unsafe fn clipboard_dword_flag_matches(name: &str, pred: impl FnOnce(u32) -> bool) -> bool {
    use windows_sys::Win32::System::DataExchange::{
        GetClipboardData, IsClipboardFormatAvailable, RegisterClipboardFormatW,
    };
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};

    let wide: Vec<u16> = name.encode_utf16().collect();
    let fmt = RegisterClipboardFormatW(wide.as_ptr());
    if fmt == 0 || IsClipboardFormatAvailable(fmt) == 0 {
        return false;
    }
    let handle = GetClipboardData(fmt);
    if handle.is_null() || GlobalSize(handle) < 4 {
        return false;
    }
    let ptr = GlobalLock(handle) as *const u32;
    if ptr.is_null() {
        return false;
    }
    let val = *ptr;
    GlobalUnlock(handle);
    pred(val)
}

#[cfg(windows)]
unsafe fn inspect_clipboard_for_paste_file(
    owner_hwnd: windows_sys::Win32::Foundation::HWND,
    restore_clipboard: bool,
) -> ClipboardInspect {
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EnumClipboardFormats, GetClipboardData, IsClipboardFormatAvailable,
    };
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};

    if !open_clipboard_with_retry(owner_hwnd, 15) {
        return ClipboardInspect::Empty;
    }

    // Never persist password-manager or privacy-flagged clipboard entries to disk.
    if clipboard_dword_flag_matches("ExcludeClipboardContentFromMonitorProcessing\0", |v| v != 0)
        || clipboard_dword_flag_matches("CanIncludeInClipboardHistory\0", |v| v == 0)
    {
        CloseClipboard();
        return ClipboardInspect::PassThrough;
    }

    if IsClipboardFormatAvailable(CF_HDROP) != 0 {
        CloseClipboard();
        return ClipboardInspect::PassThrough;
    }

    if IsClipboardFormatAvailable(CF_UNICODETEXT_FMT) == 0 {
        let has_image = IsClipboardFormatAvailable(CF_DIB) != 0
            || IsClipboardFormatAvailable(CF_DIBV5) != 0
            || IsClipboardFormatAvailable(CF_BITMAP) != 0;
        CloseClipboard();
        return if has_image {
            ClipboardInspect::PassThrough
        } else {
            ClipboardInspect::Empty
        };
    }

    let handle = GetClipboardData(CF_UNICODETEXT_FMT);
    if handle.is_null() {
        CloseClipboard();
        return ClipboardInspect::Empty;
    }
    let size = GlobalSize(handle);
    if size == 0 {
        CloseClipboard();
        return ClipboardInspect::Empty;
    }
    if size > crate::paste_file::MAX_CLIPBOARD_BYTES {
        CloseClipboard();
        return ClipboardInspect::TooLarge;
    }
    let ptr = GlobalLock(handle) as *const u16;
    if ptr.is_null() {
        CloseClipboard();
        return ClipboardInspect::Empty;
    }
    let units = std::slice::from_raw_parts(ptr, size / 2);
    let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
    let utf16_copy = units[..end].to_vec();
    GlobalUnlock(handle);

    if utf16_copy.is_empty() {
        CloseClipboard();
        return ClipboardInspect::Empty;
    }

    let mut extra_formats: Vec<(u32, Vec<u8>)> = Vec::new();
    if restore_clipboard {
        const MAX_EXTRA_READ_MS: u128 = 50;
        let started = Instant::now();
        let mut extra_bytes = 0usize;
        unsafe {
            let mut fmt = EnumClipboardFormats(0);
            while fmt != 0 && started.elapsed().as_millis() < MAX_EXTRA_READ_MS {
                if !matches!(fmt, 1 | 7 | 13) {
                    if let Some(limit) = allowed_format_limit(fmt) {
                        let h = GetClipboardData(fmt);
                        if !h.is_null() {
                            let sz = GlobalSize(h);
                            if sz > 0 && sz <= limit && extra_bytes + sz <= MAX_SNAPSHOT_TOTAL_BYTES
                            {
                                let p = GlobalLock(h) as *const u8;
                                if !p.is_null() {
                                    let b = std::slice::from_raw_parts(p, sz).to_vec();
                                    GlobalUnlock(h);
                                    extra_bytes += sz;
                                    extra_formats.push((fmt, b));
                                }
                            }
                        }
                    }
                }
                fmt = EnumClipboardFormats(fmt);
            }
        }
    }

    // Release the global clipboard lock before heavy UTF-16 decoding and buffer packing.
    CloseClipboard();

    let text = String::from_utf16_lossy(&utf16_copy);
    let snapshot = if restore_clipboard {
        let mut utf16_bytes = Vec::with_capacity((utf16_copy.len() + 1) * 2);
        for &u in &utf16_copy {
            utf16_bytes.extend_from_slice(&u.to_le_bytes());
        }
        utf16_bytes.extend_from_slice(&0u16.to_le_bytes());
        let mut formats = Vec::with_capacity(extra_formats.len() + 1);
        formats.push((CF_UNICODETEXT_FMT, utf16_bytes));
        formats.extend(extra_formats);
        Some(ClipboardSnapshot {
            was_empty: false,
            formats,
        })
    } else {
        None
    };

    ClipboardInspect::Text { text, snapshot }
}

#[cfg(windows)]
unsafe fn write_delayed_drop_clipboard(
    owner_hwnd: windows_sys::Win32::Foundation::HWND,
    dropfiles_bytes: Vec<u8>,
    target_hwnd: isize,
    target_pid: u32,
) -> bool {
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardSequenceNumber, IsClipboardFormatAvailable,
        SetClipboardData,
    };

    if !open_clipboard_with_retry(owner_hwnd, 15) {
        return false;
    }
    if EmptyClipboard() == 0 {
        CloseClipboard();
        return false;
    }

    // Populate after EmptyClipboard so any prior WM_DESTROYCLIPBOARD does not flag this job.
    DELAYED_DROP.with(|cell| {
        *cell.borrow_mut() = Some(DelayedDropState {
            dropfiles_bytes,
            target_hwnd,
            target_pid,
            expected_seq: 0,
            ctrl_v_sent: false,
            rendered_before_paste: false,
            rendered_by_target: false,
            rendered_ambiguous: false,
            lost_ownership: false,
        });
    });

    let _ = SetClipboardData(CF_HDROP, std::ptr::null_mut());
    if IsClipboardFormatAvailable(CF_HDROP) == 0 {
        DELAYED_DROP.with(|cell| {
            *cell.borrow_mut() = None;
        });
        CloseClipboard();
        return false;
    }

    set_clipboard_dword_flag("Preferred DropEffect\0", DROPEFFECT_COPY);
    set_stealth_clipboard_flags();
    CloseClipboard();

    let seq = GetClipboardSequenceNumber();
    DELAYED_DROP.with(|cell| {
        if let Some(st) = cell.borrow_mut().as_mut() {
            st.expected_seq = seq;
        }
    });
    true
}

#[cfg(windows)]
fn format_line_count(lines: usize) -> String {
    if lines == 1 {
        "1 line".to_string()
    } else {
        format!("{} lines", lines)
    }
}

#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
unsafe fn handle_paste_as_file(
    sig: &Arc<WorkerSignal>,
    owner_hwnd: windows_sys::Win32::Foundation::HWND,
    seq_id: u64,
    target_hwnd: isize,
    last_click: Option<(isize, i32, i32)>,
    expected_input_gen: u64,
    restore_clipboard: bool,
    fallback: &str,
    retention_hours: u32,
) {
    use windows_sys::Win32::Foundation::{GlobalFree, HWND};
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, GetClipboardSequenceNumber, SetClipboardData,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;

    let _drop_guard = DelayedDropGuard {
        owner_hwnd: owner_hwnd as isize,
    };

    if !is_same_target_window(target_hwnd) || crate::hook::input_generation() != expected_input_gen
    {
        return;
    }

    let is_terminal = is_terminal_window(target_hwnd);

    let (text, snapshot) = match inspect_clipboard_for_paste_file(owner_hwnd, restore_clipboard) {
        ClipboardInspect::Empty => {
            crate::suggest::show_translate_pill(
                "Clipboard has no text",
                target_hwnd,
                last_click,
                None,
                1600,
            );
            return;
        }
        ClipboardInspect::TooLarge => {
            crate::suggest::show_translate_pill(
                "Clipboard exceeds 64 MB limit",
                target_hwnd,
                last_click,
                None,
                2000,
            );
            return;
        }
        ClipboardInspect::PassThrough => {
            release_held_modifiers();
            thread::sleep(Duration::from_millis(MODIFIER_SETTLE_MS));
            if is_same_target_window(target_hwnd)
                && crate::hook::input_generation() == expected_input_gen
            {
                let _ = if is_terminal {
                    send_shift_insert()
                } else {
                    send_ctrl_v()
                };
            }
            return;
        }
        ClipboardInspect::Text { text, snapshot } => (text, snapshot),
    };

    if is_terminal && fallback == "none" {
        crate::suggest::show_translate_pill(
            "Paste as File fallback is Off",
            target_hwnd,
            last_click,
            None,
            1600,
        );
        return;
    }

    let (path, lines) = match crate::paste_file::write_paste_file(&text) {
        Ok(res) => res,
        Err(_) => {
            crate::suggest::show_translate_pill(
                "Couldn't save paste file",
                target_hwnd,
                last_click,
                None,
                2000,
            );
            return;
        }
    };

    if !is_same_target_window(target_hwnd) || crate::hook::input_generation() != expected_input_gen
    {
        return;
    }

    if is_terminal {
        let Some(path_text) = crate::paste_file::format_fallback_text(&path, fallback) else {
            return;
        };
        release_held_modifiers();
        if !write_stealth_clipboard(owner_hwnd, &path_text) {
            return;
        }
        let seq_after = GetClipboardSequenceNumber();
        thread::sleep(Duration::from_millis(PASTE_SETTLE_MS));
        let still_ok = is_same_target_window(target_hwnd)
            && crate::hook::input_generation() == expected_input_gen
            && JOB_SEQ.load(Ordering::Acquire) == seq_id
            && GetClipboardSequenceNumber() == seq_after;
        if still_ok && send_shift_insert() {
            sound::play(Cue::ActionTick);
            crate::suggest::show_translate_pill(
                &format!("Pasted file path ({})", format_line_count(lines)),
                target_hwnd,
                last_click,
                None,
                1600,
            );
        }
        if let Some(snap) = snapshot {
            if still_ok {
                finish_clipboard_restore(sig, owner_hwnd, seq_id, seq_after, 0, &snap);
            } else {
                restore_clipboard_snapshot(owner_hwnd, &snap, seq_after);
            }
        }
        crate::paste_file::cleanup_pastes(retention_hours);
        return;
    }

    let dropfiles_bytes = crate::paste_file::build_dropfiles_bytes(&path);
    let mut target_pid: u32 = 0;
    if target_hwnd != 0 {
        GetWindowThreadProcessId(target_hwnd as HWND, &mut target_pid);
    }

    release_held_modifiers();
    if !write_delayed_drop_clipboard(owner_hwnd, dropfiles_bytes.clone(), target_hwnd, target_pid) {
        return;
    }

    for _ in 0..3 {
        pump_owner_messages(owner_hwnd);
        thread::sleep(Duration::from_millis(PASTE_SETTLE_MS / 3));
    }
    pump_owner_messages(owner_hwnd);

    let (lost_pre, seq_pre) = DELAYED_DROP.with(|cell| {
        cell.borrow()
            .as_ref()
            .map_or((true, 0), |st| (st.lost_ownership, st.expected_seq))
    });
    let ready = !lost_pre
        && is_same_target_window(target_hwnd)
        && crate::hook::input_generation() == expected_input_gen
        && JOB_SEQ.load(Ordering::Acquire) == seq_id
        && GetClipboardSequenceNumber() == seq_pre;
    if !ready {
        if !lost_pre {
            if let Some(snap) = snapshot {
                DELAYED_DROP.with(|cell| {
                    *cell.borrow_mut() = None;
                });
                restore_clipboard_snapshot(owner_hwnd, &snap, seq_pre);
            }
        }
        crate::paste_file::cleanup_pastes(retention_hours);
        return;
    }

    DELAYED_DROP.with(|cell| {
        if let Some(st) = cell.borrow_mut().as_mut() {
            st.ctrl_v_sent = true;
        }
    });

    if !send_ctrl_v() {
        if let Some(snap) = snapshot {
            DELAYED_DROP.with(|cell| {
                *cell.borrow_mut() = None;
            });
            restore_clipboard_snapshot(owner_hwnd, &snap, seq_pre);
        }
        crate::paste_file::cleanup_pastes(retention_hours);
        return;
    }

    let deadline = Instant::now() + Duration::from_millis(DROP_ACCEPT_TIMEOUT_MS);
    loop {
        pump_owner_messages(owner_hwnd);
        let done = DELAYED_DROP.with(|cell| {
            cell.borrow().as_ref().map_or(true, |st| {
                st.rendered_by_target
                    || st.rendered_ambiguous
                    || st.rendered_before_paste
                    || st.lost_ownership
            })
        });
        if done
            || Instant::now() >= deadline
            || JOB_SEQ.load(Ordering::Acquire) != seq_id
            || !is_same_target_window(target_hwnd)
        {
            break;
        }
        thread::sleep(Duration::from_millis(DROP_POLL_STEP_MS));
    }
    pump_owner_messages(owner_hwnd);

    let (accepted_or_unknown, lost, expected_seq) = DELAYED_DROP.with(|cell| {
        cell.borrow().as_ref().map_or((false, true, 0), |st| {
            (
                st.rendered_by_target || st.rendered_ambiguous || st.rendered_before_paste,
                st.lost_ownership,
                st.expected_seq,
            )
        })
    });
    DELAYED_DROP.with(|cell| {
        *cell.borrow_mut() = None;
    });

    if accepted_or_unknown {
        sound::play(Cue::ActionTick);
        crate::suggest::show_translate_pill(
            &format!("Pasted as file ({})", format_line_count(lines)),
            target_hwnd,
            last_click,
            None,
            1600,
        );
        if !lost {
            if let Some(snap) = snapshot {
                finish_clipboard_restore(sig, owner_hwnd, seq_id, expected_seq, 0, &snap);
            }
        }
    } else if !lost {
        let can_fallback = is_same_target_window(target_hwnd)
            && crate::hook::input_generation() == expected_input_gen
            && JOB_SEQ.load(Ordering::Acquire) == seq_id
            && GetClipboardSequenceNumber() == expected_seq;
        if can_fallback {
            if let Some(path_text) = crate::paste_file::format_fallback_text(&path, fallback) {
                if write_stealth_clipboard(owner_hwnd, &path_text) {
                    let seq_fb = GetClipboardSequenceNumber();
                    thread::sleep(Duration::from_millis(PASTE_SETTLE_MS));
                    let fb_ok = is_same_target_window(target_hwnd)
                        && crate::hook::input_generation() == expected_input_gen
                        && JOB_SEQ.load(Ordering::Acquire) == seq_id
                        && GetClipboardSequenceNumber() == seq_fb;
                    if fb_ok && send_ctrl_v() {
                        crate::suggest::show_translate_pill(
                            &format!("Pasted file path ({})", format_line_count(lines)),
                            target_hwnd,
                            last_click,
                            None,
                            1600,
                        );
                    }
                    if let Some(snap) = snapshot {
                        if fb_ok {
                            finish_clipboard_restore(sig, owner_hwnd, seq_id, seq_fb, 0, &snap);
                        } else {
                            restore_clipboard_snapshot(owner_hwnd, &snap, seq_fb);
                        }
                    }
                    crate::paste_file::cleanup_pastes(retention_hours);
                    return;
                }
            } else {
                crate::suggest::show_translate_pill(
                    "App didn't accept file paste",
                    target_hwnd,
                    last_click,
                    None,
                    1600,
                );
            }
        }
        if let Some(snap) = snapshot {
            restore_clipboard_snapshot(owner_hwnd, &snap, expected_seq);
        } else if open_clipboard_with_retry(owner_hwnd, 5) {
            // Materialize unrendered CF_HDROP if we leave it on the clipboard.
            if GetClipboardSequenceNumber() == expected_seq {
                if let Some(hmem) = alloc_hglobal_bytes(&dropfiles_bytes) {
                    if SetClipboardData(CF_HDROP, hmem).is_null() {
                        GlobalFree(hmem);
                    }
                }
            }
            CloseClipboard();
        }
    }

    crate::paste_file::cleanup_pastes(retention_hours);
}

#[cfg(windows)]
unsafe fn write_stealth_clipboard(
    owner_hwnd: windows_sys::Win32::Foundation::HWND,
    text: &str,
) -> bool {
    write_clipboard_text(owner_hwnd, text, true)
}

#[cfg(windows)]
unsafe fn write_plain_clipboard(
    owner_hwnd: windows_sys::Win32::Foundation::HWND,
    text: &str,
) -> bool {
    write_clipboard_text(owner_hwnd, text, false)
}

#[cfg(windows)]
unsafe fn set_clipboard_dword_flag(name: &str, value: u32) {
    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::System::DataExchange::{RegisterClipboardFormatW, SetClipboardData};
    use windows_sys::Win32::System::Memory::{
        GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE,
    };

    let wide: Vec<u16> = name.encode_utf16().collect();
    let fmt = RegisterClipboardFormatW(wide.as_ptr());
    if fmt == 0 {
        return;
    }
    let hmem = GlobalAlloc(GMEM_MOVEABLE, 4);
    if hmem.is_null() {
        return;
    }
    let ptr = GlobalLock(hmem) as *mut u32;
    if ptr.is_null() {
        GlobalFree(hmem);
        return;
    }
    *ptr = value;
    GlobalUnlock(hmem);
    if SetClipboardData(fmt, hmem).is_null() {
        GlobalFree(hmem);
    }
}