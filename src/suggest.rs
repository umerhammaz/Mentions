use crate::injector;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

#[derive(Clone)]
pub struct SuggestItem {
    pub id: String,
    pub trigger: String,
    pub preview: String,
}

#[derive(Clone)]
pub struct SuggestRequest {
    pub word_id: u64,
    pub erase_count: usize,
    pub target_hwnd: isize,
    pub restore_clipboard: bool,
    pub fallback: String,
    pub last_click: Option<(isize, i32, i32)>,
    pub items: Vec<SuggestItem>,
}

#[derive(Clone, Default)]
pub struct FocusSelectionProbe {
    pub is_password: bool,
    pub is_read_only: bool,
    pub selected_text: Option<String>,
    pub anchor: Option<(i32, i32, i32)>,
}

#[derive(Clone)]
pub struct TranslatePopupAction {
    pub target_hwnd: isize,
    pub expected_focus_hwnd: isize,
    pub use_shift_insert: bool,
    pub restore_clipboard: bool,
}

#[cfg(windows)]
#[derive(Clone)]
enum TranslateOverlayReq {
    Hide,
    DelayedLoading {
        job_id: u64,
        target_hwnd: isize,
        last_click: Option<(isize, i32, i32)>,
        anchor: Option<(i32, i32, i32)>,
    },
    Pill {
        text: String,
        dot_bgr: Option<u32>,
        target_hwnd: isize,
        last_click: Option<(isize, i32, i32)>,
        anchor: Option<(i32, i32, i32)>,
        auto_hide_ms: u32,
    },
    Popup {
        badge: String,
        text: String,
        target_hwnd: isize,
        last_click: Option<(isize, i32, i32)>,
        anchor: Option<(i32, i32, i32)>,
        replace_action: Option<TranslatePopupAction>,
    },
}

#[cfg(windows)]
struct ActiveTranslateOverlay {
    is_popup: bool,
    badge: String,
    text: String,
    dot_bgr: Option<u32>,
    replace_action: Option<TranslatePopupAction>,
    copy_btn: windows_sys::Win32::Foundation::RECT,
    replace_btn: windows_sys::Win32::Foundation::RECT,
    has_replace_btn: bool,
}

static CURRENT_WORD_ID: AtomicU64 = AtomicU64::new(0);
static VISIBLE_WORD_ID: AtomicU64 = AtomicU64::new(0);
static POPUP_HWND: AtomicIsize = AtomicIsize::new(0);
static TRANSLATE_HWND: AtomicIsize = AtomicIsize::new(0);
static LIVE_HWND: AtomicIsize = AtomicIsize::new(0);
static LIVE_VISIBLE: AtomicBool = AtomicBool::new(false);
static TRANSLATE_POPUP_VISIBLE: AtomicBool = AtomicBool::new(false);
static TRANSLATE_OVERLAY_ACTIVE: AtomicBool = AtomicBool::new(false);

#[cfg(windows)]
static PENDING: OnceLock<Mutex<Option<SuggestRequest>>> = OnceLock::new();
#[cfg(windows)]
static ACTIVE: OnceLock<Mutex<Option<ActivePopupState>>> = OnceLock::new();
#[cfg(windows)]
static TRANSLATE_PENDING: OnceLock<Mutex<Option<TranslateOverlayReq>>> = OnceLock::new();
#[cfg(windows)]
static TRANSLATE_ACTIVE: OnceLock<Mutex<Option<ActiveTranslateOverlay>>> = OnceLock::new();
#[cfg(windows)]
static TRANSLATE_DELAYED: OnceLock<Mutex<Option<(u64, isize, Option<(isize, i32, i32)>, Option<(i32, i32, i32)>)>>> =
    OnceLock::new();
#[cfg(windows)]
static LIVE_PENDING: OnceLock<Mutex<Option<Option<(String, bool, Option<u32>, isize, u32)>>>> =
    OnceLock::new();
#[cfg(windows)]
static LIVE_ACTIVE: OnceLock<Mutex<Option<(String, bool, Option<u32>)>>> = OnceLock::new();

#[cfg(windows)]
struct ActivePopupState {
    req: SuggestRequest,
    selected: usize,
    anchor: Option<(i32, i32, i32)>,
    last_mouse_xy: (i32, i32),
    row_height: i32,
    pad_y: i32,
}

#[cfg(windows)]
const WM_APP_SYNC: u32 = windows_sys::Win32::UI::WindowsAndMessaging::WM_APP + 10;
#[cfg(windows)]
const WM_APP_MOVE: u32 = windows_sys::Win32::UI::WindowsAndMessaging::WM_APP + 11;
#[cfg(windows)]
const WM_APP_TRANSLATE_SYNC: u32 = windows_sys::Win32::UI::WindowsAndMessaging::WM_APP + 12;
#[cfg(windows)]
const WM_APP_LIVE_SYNC: u32 = windows_sys::Win32::UI::WindowsAndMessaging::WM_APP + 13;
#[cfg(windows)]
const TIMER_TRANSLATE_AUTOHIDE: usize = 1;
#[cfg(windows)]
const TIMER_LIVE_AUTOHIDE: usize = 3;
#[cfg(windows)]
const TIMER_TRANSLATE_DELAY_LOAD: usize = 2;
#[cfg(windows)]
const LOADING_DELAY_MS: u32 = 150;

pub fn next_word_id() -> u64 {
    CURRENT_WORD_ID.fetch_add(1, Ordering::AcqRel) + 1
}

pub fn current_word_id() -> u64 {
    CURRENT_WORD_ID.load(Ordering::Acquire)
}

pub fn is_visible_for(word_id: u64) -> bool {
    word_id != 0 && VISIBLE_WORD_ID.load(Ordering::Acquire) == word_id
}

pub fn is_popup_visible() -> bool {
    VISIBLE_WORD_ID.load(Ordering::Acquire) != 0
}

pub fn is_translate_overlay_active() -> bool {
    TRANSLATE_OVERLAY_ACTIVE.load(Ordering::Acquire)
}

#[cfg(windows)]
pub fn start_suggest_engine() {
    let _ = PENDING.get_or_init(|| Mutex::new(None));
    let _ = ACTIVE.get_or_init(|| Mutex::new(None));
    let _ = TRANSLATE_PENDING.get_or_init(|| Mutex::new(None));
    let _ = TRANSLATE_ACTIVE.get_or_init(|| Mutex::new(None));
    let _ = TRANSLATE_DELAYED.get_or_init(|| Mutex::new(None));
    let _ = LIVE_PENDING.get_or_init(|| Mutex::new(None));
    let _ = LIVE_ACTIVE.get_or_init(|| Mutex::new(None));
    std::thread::spawn(|| unsafe {
        run_popup_loop();
    });
}

#[cfg(not(windows))]
pub fn start_suggest_engine() {}

#[cfg(windows)]
pub fn show_or_update(req: SuggestRequest) {
    let cell = PENDING.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = cell.lock() {
        *guard = Some(req);
    }
    let hwnd = POPUP_HWND.load(Ordering::Acquire);
    if hwnd != 0 {
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(
                hwnd as windows_sys::Win32::Foundation::HWND,
                WM_APP_SYNC,
                0,
                0,
            );
        }
    }
}

#[cfg(not(windows))]
pub fn show_or_update(_req: SuggestRequest) {}

#[cfg(windows)]
pub fn hide_popup() {
    VISIBLE_WORD_ID.store(0, Ordering::Release);
    if let Some(cell) = PENDING.get() {
        if let Ok(mut guard) = cell.lock() {
            *guard = None;
        }
    }
    let hwnd = POPUP_HWND.load(Ordering::Acquire);
    if hwnd != 0 {
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(
                hwnd as windows_sys::Win32::Foundation::HWND,
                WM_APP_SYNC,
                0,
                0,
            );
        }
    }
}

#[cfg(not(windows))]
pub fn hide_popup() {}

#[cfg(windows)]
pub fn move_selection(delta: isize, word_id: u64) {
    let hwnd = POPUP_HWND.load(Ordering::Acquire);
    if hwnd != 0 {
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(
                hwnd as windows_sys::Win32::Foundation::HWND,
                WM_APP_MOVE,
                delta as usize,
                word_id as isize,
            );
        }
    }
}

#[cfg(not(windows))]
pub fn move_selection(_delta: isize, _word_id: u64) {}

#[cfg(windows)]
pub fn take_selected_for_word(word_id: u64) -> Option<(usize, String, bool, String, isize)> {
    VISIBLE_WORD_ID.store(0, Ordering::Release);
    let active_cell = ACTIVE.get()?;
    let mut guard = active_cell.lock().ok()?;
    let active = guard.as_ref()?;
    if active.req.word_id != word_id {
        return None;
    }
    let item = active.req.items.get(active.selected)?;
    let result = (
        active.req.erase_count,
        item.id.clone(),
        active.req.restore_clipboard,
        active.req.fallback.clone(),
        active.req.target_hwnd,
    );
    *guard = None;
    drop(guard);
    hide_popup();
    Some(result)
}

#[cfg(not(windows))]
pub fn take_selected_for_word(_word_id: u64) -> Option<(usize, String, bool, String, isize)> {
    None
}

#[cfg(windows)]
fn post_translate_overlay(req: TranslateOverlayReq) {
    let cell = TRANSLATE_PENDING.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = cell.lock() {
        *guard = Some(req);
    }
    let hwnd = TRANSLATE_HWND.load(Ordering::Acquire);
    if hwnd != 0 {
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(
                hwnd as windows_sys::Win32::Foundation::HWND,
                WM_APP_TRANSLATE_SYNC,
                0,
                0,
            );
        }
    }
}

#[cfg(windows)]
pub fn show_translate_loading_delayed(
    job_id: u64,
    target_hwnd: isize,
    last_click: Option<(isize, i32, i32)>,
    anchor: Option<(i32, i32, i32)>,
) {
    TRANSLATE_OVERLAY_ACTIVE.store(true, Ordering::Release);
    post_translate_overlay(TranslateOverlayReq::DelayedLoading {
        job_id,
        target_hwnd,
        last_click,
        anchor,
    });
}

#[cfg(not(windows))]
#[allow(dead_code)]
pub fn show_translate_loading_delayed(
    _job_id: u64,
    _target_hwnd: isize,
    _last_click: Option<(isize, i32, i32)>,
    _anchor: Option<(i32, i32, i32)>,
) {
}

#[cfg(windows)]
pub fn show_translate_pill(
    text: &str,
    target_hwnd: isize,
    last_click: Option<(isize, i32, i32)>,
    anchor: Option<(i32, i32, i32)>,
    auto_hide_ms: u32,
) {
    TRANSLATE_OVERLAY_ACTIVE.store(true, Ordering::Release);
    post_translate_overlay(TranslateOverlayReq::Pill {
        text: text.to_string(),
        dot_bgr: None,
        target_hwnd,
        last_click,
        anchor,
        auto_hide_ms,
    });
}

#[cfg(windows)]
pub fn show_voice_pill(
    text: &str,
    dot_bgr: u32,
    target_hwnd: isize,
    last_click: Option<(isize, i32, i32)>,
    anchor: Option<(i32, i32, i32)>,
    auto_hide_ms: u32,
) {
    TRANSLATE_OVERLAY_ACTIVE.store(true, Ordering::Release);
    post_translate_overlay(TranslateOverlayReq::Pill {
        text: text.to_string(),
        dot_bgr: Some(dot_bgr),
        target_hwnd,
        last_click,
        anchor,
        auto_hide_ms,
    });
}

#[cfg(not(windows))]
#[allow(dead_code)]
pub fn show_translate_pill(
    _text: &str,
    _target_hwnd: isize,
    _last_click: Option<(isize, i32, i32)>,
    _anchor: Option<(i32, i32, i32)>,
    _auto_hide_ms: u32,
) {
}

#[cfg(windows)]
pub fn show_translate_popup(
    badge: &str,
    text: &str,
    target_hwnd: isize,
    last_click: Option<(isize, i32, i32)>,
    anchor: Option<(i32, i32, i32)>,
    replace_action: Option<TranslatePopupAction>,
) {
    TRANSLATE_OVERLAY_ACTIVE.store(true, Ordering::Release);
    post_translate_overlay(TranslateOverlayReq::Popup {
        badge: badge.to_string(),
        text: text.to_string(),
        target_hwnd,
        last_click,
        anchor,
        replace_action,
    });
}

#[cfg(not(windows))]
#[allow(dead_code)]
pub fn show_translate_popup(
    _badge: &str,
    _text: &str,
    _target_hwnd: isize,
    _last_click: Option<(isize, i32, i32)>,
    _anchor: Option<(i32, i32, i32)>,
    _replace_action: Option<TranslatePopupAction>,
) {
}

#[cfg(windows)]
pub fn hide_translate_overlay() {
    TRANSLATE_POPUP_VISIBLE.store(false, Ordering::Release);
    TRANSLATE_OVERLAY_ACTIVE.store(false, Ordering::Release);
    post_translate_overlay(TranslateOverlayReq::Hide);
}

#[cfg(not(windows))]
pub fn hide_translate_overlay() {
    TRANSLATE_POPUP_VISIBLE.store(false, Ordering::Release);
    TRANSLATE_OVERLAY_ACTIVE.store(false, Ordering::Release);
}

pub fn is_translate_popup_visible() -> bool {
    TRANSLATE_POPUP_VISIBLE.load(Ordering::Acquire)
}

#[cfg(windows)]
pub fn show_live_pill(text: &str, screen_on: bool, target_hwnd: isize, auto_hide_ms: u32) {
    show_live_pill_with_dot(text, screen_on, None, target_hwnd, auto_hide_ms);
}

#[cfg(windows)]
pub fn show_live_pill_with_dot(
    text: &str,
    screen_on: bool,
    dot_bgr: Option<u32>,
    target_hwnd: isize,
    auto_hide_ms: u32,
) {
    let cell = LIVE_PENDING.get_or_init(|| Mutex::new(None));
    if let Ok(mut g) = cell.lock() {
        *g = Some(Some((
            text.to_string(),
            screen_on,
            dot_bgr,
            target_hwnd,
            auto_hide_ms,
        )));
    }
    let hwnd = LIVE_HWND.load(Ordering::Acquire);
    if hwnd != 0 {
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(
                hwnd as windows_sys::Win32::Foundation::HWND,
                WM_APP_LIVE_SYNC,
                0,
                0,
            );
        }
    }
}

#[cfg(not(windows))]
#[allow(dead_code)]
pub fn show_live_pill(_text: &str, _screen_on: bool, _target_hwnd: isize, _auto_hide_ms: u32) {}

#[cfg(windows)]
pub fn hide_live_pill() {
    LIVE_VISIBLE.store(false, Ordering::Release);
    let cell = LIVE_PENDING.get_or_init(|| Mutex::new(None));
    if let Ok(mut g) = cell.lock() {
        *g = Some(None);
    }
    let hwnd = LIVE_HWND.load(Ordering::Acquire);
    if hwnd != 0 {
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(
                hwnd as windows_sys::Win32::Foundation::HWND,
                WM_APP_LIVE_SYNC,
                0,
                0,
            );
        }
    }
}

#[cfg(not(windows))]
#[allow(dead_code)]
pub fn hide_live_pill() {
    LIVE_VISIBLE.store(false, Ordering::Release);
}

#[cfg(windows)]
pub fn handle_translate_popup_key(vk: u32) -> bool {
    if !is_translate_popup_visible() {
        return false;
    }
    if vk == 0x1B {
        hide_translate_overlay();
        return true;
    }
    if vk == 0x0D {
        let taken = TRANSLATE_ACTIVE.get().and_then(|c| {
            let mut g = c.lock().ok()?;
            let active = g.take()?;
            Some((active.text, active.replace_action))
        });
        hide_translate_overlay();
        if let Some((text, replace_action)) = taken {
            if let Some(act) = replace_action {
                injector::replace_selection_from_popup(
                    text,
                    act.target_hwnd,
                    act.expected_focus_hwnd,
                    act.use_shift_insert,
                    act.restore_clipboard,
                );
            } else {
                injector::copy_text_to_clipboard(text);
            }
        }
        return true;
    }
    if vk == 0x43 {
        let text = TRANSLATE_ACTIVE
            .get()
            .and_then(|c| c.lock().ok().and_then(|mut g| g.take().map(|a| a.text)));
        hide_translate_overlay();
        if let Some(t) = text {
            injector::copy_text_to_clipboard(t);
        }
        return true;
    }
    false
}

#[cfg(not(windows))]
#[allow(dead_code)]
pub fn handle_translate_popup_key(_vk: u32) -> bool {
    false
}

#[cfg(windows)]
pub fn is_cursor_inside_popup() -> bool {
    use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetWindowRect};

    let popup = POPUP_HWND.load(Ordering::Acquire);
    let tr_popup = TRANSLATE_HWND.load(Ordering::Acquire);
    let live_pill = LIVE_HWND.load(Ordering::Acquire);
    let suggest_open = popup != 0 && VISIBLE_WORD_ID.load(Ordering::Acquire) != 0;
    let translate_open = tr_popup != 0 && TRANSLATE_POPUP_VISIBLE.load(Ordering::Acquire);
    let live_open = live_pill != 0 && LIVE_VISIBLE.load(Ordering::Acquire);
    if !suggest_open && !translate_open && !live_open {
        return false;
    }
    // Check our own popup rects directly so WH_MOUSE_LL never sends cross-process WM_NCHITTEST.
    unsafe {
        let mut pt = POINT { x: 0, y: 0 };
        if GetCursorPos(&mut pt) == 0 {
            return false;
        }
        let hit = |h: isize| -> bool {
            let mut rc: RECT = std::mem::zeroed();
            GetWindowRect(h as HWND, &mut rc) != 0
                && pt.x >= rc.left
                && pt.x < rc.right
                && pt.y >= rc.top
                && pt.y < rc.bottom
        };
        (suggest_open && hit(popup))
            || (translate_open && hit(tr_popup))
            || (live_open && hit(live_pill))
    }
}

#[cfg(not(windows))]
pub fn is_cursor_inside_popup() -> bool {
    false
}

#[cfg(windows)]
struct ComPtr(*mut core::ffi::c_void);

#[cfg(windows)]
impl Drop for ComPtr {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let vt = *(self.0 as *const *const usize);
                let release: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32 =
                    *vt.add(2).cast();
                let _ = release(self.0);
            }
        }
    }
}

#[cfg(windows)]
unsafe fn com_fn<T: Copy>(obj: *mut core::ffi::c_void, slot: usize) -> T {
    let vt = *(obj as *const *const usize);
    *(vt.add(slot) as *const T)
}

#[cfg(windows)]
struct UiaState {
    ptr: *mut core::ffi::c_void,
}

#[cfg(windows)]
impl Drop for UiaState {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe {
                let release: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32 =
                    com_fn(self.ptr, 2);
                let _ = release(self.ptr);
            }
        }
    }
}

#[cfg(windows)]
thread_local! {
    static UIA_INST: std::cell::RefCell<Option<UiaState>> = const { std::cell::RefCell::new(None) };
}

#[cfg(windows)]
unsafe fn get_uia_ptr() -> *mut core::ffi::c_void {
    use windows_sys::core::GUID;
    use windows_sys::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
    use windows_sys::Win32::UI::Accessibility::CUIAutomation;

    UIA_INST.with(|cell| {
        let mut slot = cell.borrow_mut();
        if let Some(existing) = slot.as_ref() {
            return existing.ptr;
        }
        let iid_uia = GUID::from_u128(0x30cbe57d_d9d0_452a_ab13_7ac5ac4825ee);
        let mut out: *mut core::ffi::c_void = std::ptr::null_mut();
        let hr = unsafe {
            CoCreateInstance(
                &CUIAutomation,
                std::ptr::null_mut(),
                CLSCTX_INPROC_SERVER,
                &iid_uia,
                &mut out,
            )
        };
        if hr >= 0 && !out.is_null() {
            *slot = Some(UiaState { ptr: out });
            out
        } else {
            std::ptr::null_mut()
        }
    })
}

#[cfg(windows)]
unsafe fn run_popup_loop() {
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW,
        CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect, FrameRect,
        GetMonitorInfoW, InvalidateRect, MonitorFromPoint, MonitorFromWindow, SelectObject,
        SetBkMode, SetTextColor,
        CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, DT_CALCRECT,
        DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK,
        FF_DONTCARE, FW_NORMAL, FW_SEMIBOLD, MONITORINFO, MONITOR_DEFAULTTONEAREST,
        OUT_DEFAULT_PRECIS, PAINTSTRUCT, SRCCOPY, TRANSPARENT,
    };
    use windows_sys::Win32::System::Com::{
        CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, KillTimer,
        RegisterClassW, SetTimer, SetWindowPos, ShowWindow, TranslateMessage, HWND_TOPMOST,
        MA_NOACTIVATE, MSG, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE, WM_ERASEBKGND,
        WM_LBUTTONDOWN, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONDOWN, WM_TIMER,
        WNDCLASSW,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
    };

    let _ = CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);

    unsafe extern "system" fn popup_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_MOUSEACTIVATE => MA_NOACTIVATE as isize,
            WM_ERASEBKGND => 1,
            WM_APP_SYNC => {
                handle_sync(hwnd);
                0
            }
            WM_APP_MOVE => {
                let delta = wparam as isize;
                let expected_id = lparam as u64;
                handle_move(hwnd, delta, expected_id);
                0
            }
            WM_MOUSEMOVE => {
                let x = (lparam & 0xFFFF) as i16 as i32;
                let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
                handle_mouse_move(hwnd, x, y);
                0
            }
            WM_LBUTTONDOWN => {
                let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
                handle_mouse_click(hwnd, y);
                0
            }
            WM_PAINT => {
                paint_popup(hwnd);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    unsafe fn handle_sync(hwnd: HWND) {
        let pending_req = PENDING
            .get()
            .and_then(|c| c.lock().ok().and_then(|mut g| g.take()));

        let Some(req) = pending_req else {
            if let Some(cell) = ACTIVE.get() {
                if let Ok(mut guard) = cell.lock() {
                    *guard = None;
                }
            }
            VISIBLE_WORD_ID.store(0, Ordering::Release);
            ShowWindow(hwnd, SW_HIDE);
            return;
        };

        if req.items.is_empty() || CURRENT_WORD_ID.load(Ordering::Acquire) != req.word_id {
            VISIBLE_WORD_ID.store(0, Ordering::Release);
            ShowWindow(hwnd, SW_HIDE);
            return;
        }

        let prev_anchor = ACTIVE
            .get()
            .and_then(|c| c.lock().ok())
            .and_then(|g| {
                g.as_ref()
                    .filter(|a| a.req.word_id == req.word_id)
                    .and_then(|a| a.anchor)
            });

        let anchor = if let Some(a) = prev_anchor {
            Some(a)
        } else {
            locate_caret_anchor(req.target_hwnd, req.last_click)
        };

        if CURRENT_WORD_ID.load(Ordering::Acquire) != req.word_id {
            VISIBLE_WORD_ID.store(0, Ordering::Release);
            ShowWindow(hwnd, SW_HIDE);
            return;
        }

        let dpi = GetDpiForWindow(hwnd).max(96) as i32;
        let row_h = (32 * dpi) / 96;
        let pad_y = (6 * dpi) / 96;
        let width = (360 * dpi) / 96;
        let count = req.items.len().min(6) as i32;
        let height = count * row_h + pad_y * 2;

        let (ax, ay_top, ay_bottom) = anchor.unwrap_or((120, 120, 140));
        let (x, y) = fit_on_monitor(ax, ay_top, ay_bottom, width, height, dpi);

        if let Some(cell) = ACTIVE.get() {
            if let Ok(mut guard) = cell.lock() {
                *guard = Some(ActivePopupState {
                    req: req.clone(),
                    selected: 0,
                    anchor,
                    last_mouse_xy: (-1, -1),
                    row_height: row_h,
                    pad_y,
                });
            }
        }

        VISIBLE_WORD_ID.store(req.word_id, Ordering::Release);
        InvalidateRect(hwnd, std::ptr::null(), 0);
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            x,
            y,
            width,
            height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }

    unsafe fn handle_move(hwnd: HWND, delta: isize, expected_id: u64) {
        let mut changed = false;
        if let Some(cell) = ACTIVE.get() {
            if let Ok(mut guard) = cell.lock() {
                if let Some(active) = guard.as_mut() {
                    if active.req.word_id == expected_id && !active.req.items.is_empty() {
                        let len = active.req.items.len() as isize;
                        let cur = active.selected as isize;
                        active.selected = (((cur + delta) % len + len) % len) as usize;
                        changed = true;
                    }
                }
            }
        }
        if changed {
            InvalidateRect(hwnd, std::ptr::null(), 0);
        }
    }

    unsafe fn handle_mouse_move(hwnd: HWND, x: i32, y: i32) {
        let mut changed = false;
        if let Some(cell) = ACTIVE.get() {
            if let Ok(mut guard) = cell.lock() {
                if let Some(active) = guard.as_mut() {
                    if active.last_mouse_xy == (x, y) {
                        return;
                    }
                    active.last_mouse_xy = (x, y);
                    let rel = y - active.pad_y;
                    if rel >= 0 && active.row_height > 0 {
                        let idx = (rel / active.row_height) as usize;
                        if idx < active.req.items.len() && idx != active.selected {
                            active.selected = idx;
                            changed = true;
                        }
                    }
                }
            }
        }
        if changed {
            InvalidateRect(hwnd, std::ptr::null(), 0);
        }
    }

    unsafe fn handle_mouse_click(hwnd: HWND, y: i32) {
        let picked = ACTIVE.get().and_then(|cell| {
            let mut guard = cell.lock().ok()?;
            let active = guard.as_ref()?;
            if CURRENT_WORD_ID.load(Ordering::Acquire) != active.req.word_id {
                return None;
            }
            let rel = y - active.pad_y;
            let idx = if rel >= 0 && active.row_height > 0 {
                (rel / active.row_height) as usize
            } else {
                active.selected
            };
            let item = active.req.items.get(idx)?;
            let out = (
                active.req.erase_count,
                item.id.clone(),
                active.req.restore_clipboard,
                active.req.fallback.clone(),
                active.req.target_hwnd,
            );
            *guard = None;
            Some(out)
        });

        let _ = next_word_id();
        VISIBLE_WORD_ID.store(0, Ordering::Release);
        ShowWindow(hwnd, SW_HIDE);

        if let Some((erase_count, command_id, restore_clip, fallback, target_hwnd)) = picked {
            injector::expand_command_by_id(
                erase_count,
                &command_id,
                restore_clip,
                &fallback,
                target_hwnd,
            );
        }
    }

    unsafe fn fit_on_monitor(
        ax: i32,
        ay_top: i32,
        ay_bottom: i32,
        width: i32,
        height: i32,
        dpi: i32,
    ) -> (i32, i32) {
        let gap = (6 * dpi) / 96;
        let pt = POINT { x: ax, y: ay_bottom };
        let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(mon, &mut mi) == 0 {
            return (ax, ay_bottom + gap);
        }
        let work = mi.rcWork;
        let mut x = ax;
        if x + width > work.right {
            x = (work.right - width).max(work.left);
        }
        if x < work.left {
            x = work.left;
        }
        let mut y = ay_bottom + gap;
        if y + height > work.bottom {
            let above = ay_top - height - gap;
            if above >= work.top {
                y = above;
            } else {
                y = (work.bottom - height).max(work.top);
            }
        }
        if y < work.top {
            y = work.top;
        }
        (x, y)
    }

    unsafe fn paint_popup(hwnd: HWND) {
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        let hdc = BeginPaint(hwnd, &mut ps);
        if hdc.is_null() {
            return;
        }

        let snapshot = ACTIVE
            .get()
            .and_then(|c| c.lock().ok())
            .and_then(|g| g.as_ref().map(|a| (a.req.items.clone(), a.selected, a.row_height, a.pad_y)));

        let Some((items, selected, row_h, pad_y)) = snapshot else {
            EndPaint(hwnd, &ps);
            return;
        };

        let mut rc: RECT = std::mem::zeroed();
        windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut rc);
        let w = (rc.right - rc.left).max(1);
        let h = (rc.bottom - rc.top).max(1);

        let mem_dc = CreateCompatibleDC(hdc);
        let mem_bmp = CreateCompatibleBitmap(hdc, w, h);
        let old_bmp = SelectObject(mem_dc, mem_bmp);

        let bg_brush = CreateSolidBrush(0x0021_2224);
        let sel_brush = CreateSolidBrush(0x0033_3538);
        let border_brush = CreateSolidBrush(0x0041_4448);
        FillRect(mem_dc, &rc, bg_brush);

        let dpi = GetDpiForWindow(hwnd).max(96) as i32;
        let font_h = -((13 * dpi) / 96);
        let small_h = -((12 * dpi) / 96);
        let mono_name: Vec<u16> = "Consolas\0".encode_utf16().collect();
        let sans_name: Vec<u16> = "Segoe UI\0".encode_utf16().collect();

        let mono_font = CreateFontW(
            font_h,
            0,
            0,
            0,
            FW_SEMIBOLD as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            CLEARTYPE_QUALITY as u32,
            DEFAULT_PITCH as u32 | FF_DONTCARE as u32,
            mono_name.as_ptr(),
        );
        let sans_font = CreateFontW(
            small_h,
            0,
            0,
            0,
            FW_NORMAL as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            CLEARTYPE_QUALITY as u32,
            DEFAULT_PITCH as u32 | FF_DONTCARE as u32,
            sans_name.as_ptr(),
        );

        SetBkMode(mem_dc, TRANSPARENT as i32);
        let pad_x = (12 * dpi) / 96;
        let trig_w = (128 * dpi) / 96;
        let old_font = SelectObject(mem_dc, mono_font);

        for (i, item) in items.iter().take(6).enumerate() {
            let top = pad_y + (i as i32) * row_h;
            let row_rc = RECT {
                left: 1,
                top,
                right: w - 1,
                bottom: top + row_h,
            };
            if i == selected {
                FillRect(mem_dc, &row_rc, sel_brush);
            }

            let mut trig_rc = RECT {
                left: pad_x,
                top,
                right: (pad_x + trig_w).min(w - pad_x),
                bottom: top + row_h,
            };
            let trig_wide: Vec<u16> = item.trigger.encode_utf16().collect();
            SelectObject(mem_dc, mono_font);
            SetTextColor(mem_dc, 0x00EC_F0F2);
            DrawTextW(
                mem_dc,
                trig_wide.as_ptr(),
                trig_wide.len() as i32,
                &mut trig_rc,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
            );

            let mut prev_rc = RECT {
                left: trig_rc.right + (8 * dpi) / 96,
                top,
                right: w - pad_x,
                bottom: top + row_h,
            };
            if prev_rc.right > prev_rc.left {
                let prev_wide: Vec<u16> = item.preview.encode_utf16().collect();
                SelectObject(mem_dc, sans_font);
                SetTextColor(mem_dc, if i == selected { 0x00CC_CFCE } else { 0x009C_A1A6 });
                DrawTextW(
                    mem_dc,
                    prev_wide.as_ptr(),
                    prev_wide.len() as i32,
                    &mut prev_rc,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                );
            }
        }

        FrameRect(mem_dc, &rc, border_brush);
        BitBlt(hdc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);

        SelectObject(mem_dc, old_font);
        DeleteObject(mono_font);
        DeleteObject(sans_font);
        DeleteObject(bg_brush);
        DeleteObject(sel_brush);
        DeleteObject(border_brush);
        SelectObject(mem_dc, old_bmp);
        DeleteObject(mem_bmp);
        DeleteDC(mem_dc);
        EndPaint(hwnd, &ps);
    }

    let hinstance = GetModuleHandleW(std::ptr::null());
    let class_name: Vec<u16> = "MentionsSuggestPopupClass\0".encode_utf16().collect();
    let wc = WNDCLASSW {
        style: 0,
        lpfnWndProc: Some(popup_wnd_proc),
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

    let hwnd = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
        class_name.as_ptr(),
        class_name.as_ptr(),
        WS_POPUP,
        0,
        0,
        1,
        1,
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        hinstance,
        std::ptr::null(),
    );

    unsafe extern "system" fn translate_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_MOUSEACTIVATE => MA_NOACTIVATE as isize,
            WM_ERASEBKGND => 1,
            WM_APP_TRANSLATE_SYNC => {
                handle_translate_sync(hwnd);
                0
            }
            WM_TIMER => {
                if wparam == TIMER_TRANSLATE_AUTOHIDE {
                    KillTimer(hwnd, TIMER_TRANSLATE_AUTOHIDE);
                    TRANSLATE_POPUP_VISIBLE.store(false, Ordering::Release);
                    TRANSLATE_OVERLAY_ACTIVE.store(false, Ordering::Release);
                    if let Some(cell) = TRANSLATE_ACTIVE.get() {
                        if let Ok(mut g) = cell.lock() {
                            *g = None;
                        }
                    }
                    ShowWindow(hwnd, SW_HIDE);
                } else if wparam == TIMER_TRANSLATE_DELAY_LOAD {
                    KillTimer(hwnd, TIMER_TRANSLATE_DELAY_LOAD);
                    let delayed = TRANSLATE_DELAYED
                        .get()
                        .and_then(|c| c.lock().ok().and_then(|mut g| g.take()));
                    if let Some((job_id, target_hwnd, last_click, anchor)) = delayed {
                        if crate::translate::is_job_current(job_id) && crate::translate::is_busy() {
                            show_pill_now(
                                hwnd,
                                "Translating...",
                                None,
                                target_hwnd,
                                last_click,
                                anchor,
                                0,
                            );
                        }
                    }
                }
                0
            }
            WM_LBUTTONDOWN => {
                let x = (lparam & 0xFFFF) as i16 as i32;
                let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
                handle_translate_click(hwnd, x, y);
                0
            }
            WM_PAINT => {
                paint_translate_overlay(hwnd);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    unsafe fn rect_contains(rc: &RECT, x: i32, y: i32) -> bool {
        x >= rc.left && x <= rc.right && y >= rc.top && y <= rc.bottom
    }

    unsafe fn show_pill_now(
        hwnd: HWND,
        text: &str,
        dot_bgr: Option<u32>,
        target_hwnd: isize,
        last_click: Option<(isize, i32, i32)>,
        anchor: Option<(i32, i32, i32)>,
        auto_hide_ms: u32,
    ) {
        KillTimer(hwnd, TIMER_TRANSLATE_AUTOHIDE);
        let dpi = GetDpiForWindow(hwnd).max(96) as i32;
        let extra_dot = if dot_bgr.is_some() { 18 } else { 0 };
        let height = (28 * dpi) / 96;
        let est_w = (((text.chars().count() as i32) * 7 + 28 + extra_dot) * dpi) / 96;
        let width = est_w.clamp((110 * dpi) / 96, (360 * dpi) / 96);

        let resolved = anchor.or_else(|| unsafe { locate_caret_anchor(target_hwnd, last_click) });
        let (ax, ay_top, ay_bottom) = resolved.unwrap_or((140, 140, 160));
        let (x, y) = fit_on_monitor(ax, ay_top, ay_bottom, width, height, dpi);

        if let Some(cell) = TRANSLATE_ACTIVE.get() {
            if let Ok(mut g) = cell.lock() {
                *g = Some(ActiveTranslateOverlay {
                    is_popup: false,
                    badge: String::new(),
                    text: text.to_string(),
                    dot_bgr,
                    replace_action: None,
                    copy_btn: RECT { left: 0, top: 0, right: 0, bottom: 0 },
                    replace_btn: RECT { left: 0, top: 0, right: 0, bottom: 0 },
                    has_replace_btn: false,
                });
            }
        }
        TRANSLATE_POPUP_VISIBLE.store(false, Ordering::Release);
        TRANSLATE_OVERLAY_ACTIVE.store(true, Ordering::Release);
        InvalidateRect(hwnd, std::ptr::null(), 0);
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            x,
            y,
            width,
            height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        if auto_hide_ms > 0 {
            SetTimer(hwnd, TIMER_TRANSLATE_AUTOHIDE, auto_hide_ms, None);
        }
    }

    unsafe fn handle_translate_sync(hwnd: HWND) {
        let req = TRANSLATE_PENDING
            .get()
            .and_then(|c| c.lock().ok().and_then(|mut g| g.take()));
        let Some(req) = req else {
            return;
        };

        KillTimer(hwnd, TIMER_TRANSLATE_AUTOHIDE);
        KillTimer(hwnd, TIMER_TRANSLATE_DELAY_LOAD);
        if let Some(cell) = TRANSLATE_DELAYED.get() {
            if let Ok(mut g) = cell.lock() {
                *g = None;
            }
        }

        match req {
            TranslateOverlayReq::Hide => {
                TRANSLATE_POPUP_VISIBLE.store(false, Ordering::Release);
                TRANSLATE_OVERLAY_ACTIVE.store(false, Ordering::Release);
                if let Some(cell) = TRANSLATE_ACTIVE.get() {
                    if let Ok(mut g) = cell.lock() {
                        *g = None;
                    }
                }
                ShowWindow(hwnd, SW_HIDE);
            }
            TranslateOverlayReq::DelayedLoading {
                job_id,
                target_hwnd,
                last_click,
                anchor,
            } => {
                if let Some(cell) = TRANSLATE_DELAYED.get() {
                    if let Ok(mut g) = cell.lock() {
                        *g = Some((job_id, target_hwnd, last_click, anchor));
                    }
                }
                SetTimer(hwnd, TIMER_TRANSLATE_DELAY_LOAD, LOADING_DELAY_MS, None);
            }
            TranslateOverlayReq::Pill {
                text,
                dot_bgr,
                target_hwnd,
                last_click,
                anchor,
                auto_hide_ms,
            } => {
                show_pill_now(
                    hwnd,
                    &text,
                    dot_bgr,
                    target_hwnd,
                    last_click,
                    anchor,
                    auto_hide_ms,
                );
            }
            TranslateOverlayReq::Popup {
                badge,
                text,
                target_hwnd,
                last_click,
                anchor,
                replace_action,
            } => {
                let dpi = GetDpiForWindow(hwnd).max(96) as i32;
                let width = (380 * dpi) / 96;
                let pad = (12 * dpi) / 96;
                let header_h = (22 * dpi) / 96;
                let footer_h = (32 * dpi) / 96;

                let preview_text: String = if text.chars().count() > 420 {
                    let mut s: String = text.chars().take(420).collect();
                    s.push_str("...");
                    s
                } else {
                    text.clone()
                };
                let body_h = measure_wrapped_height(hwnd, &preview_text, width - pad * 2, dpi)
                    .clamp((24 * dpi) / 96, (180 * dpi) / 96);
                let height = pad + header_h + (6 * dpi) / 96 + body_h + (10 * dpi) / 96 + footer_h + pad;

                let btn_h = (26 * dpi) / 96;
                let btn_w = (76 * dpi) / 96;
                let btn_y = height - pad - btn_h;
                let has_replace = replace_action.is_some();
                let copy_btn = RECT {
                    left: width - pad - btn_w,
                    top: btn_y,
                    right: width - pad,
                    bottom: btn_y + btn_h,
                };
                let replace_btn = RECT {
                    left: copy_btn.left - (8 * dpi) / 96 - btn_w,
                    top: btn_y,
                    right: copy_btn.left - (8 * dpi) / 96,
                    bottom: btn_y + btn_h,
                };

                let resolved =
                    anchor.or_else(|| unsafe { locate_caret_anchor(target_hwnd, last_click) });
                let (ax, ay_top, ay_bottom) = resolved.unwrap_or((140, 140, 160));
                let (x, y) = fit_on_monitor(ax, ay_top, ay_bottom, width, height, dpi);

                if let Some(cell) = TRANSLATE_ACTIVE.get() {
                    if let Ok(mut g) = cell.lock() {
                        *g = Some(ActiveTranslateOverlay {
                            is_popup: true,
                            badge,
                            text,
                            dot_bgr: None,
                            replace_action,
                            copy_btn,
                            replace_btn,
                            has_replace_btn: has_replace,
                        });
                    }
                }
                TRANSLATE_POPUP_VISIBLE.store(true, Ordering::Release);
                InvalidateRect(hwnd, std::ptr::null(), 0);
                SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    x,
                    y,
                    width,
                    height,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
        }
    }

    unsafe fn measure_wrapped_height(hwnd: HWND, text: &str, max_w: i32, dpi: i32) -> i32 {
        let hdc = windows_sys::Win32::Graphics::Gdi::GetDC(hwnd);
        if hdc.is_null() {
            return (40 * dpi) / 96;
        }
        let sans_name: Vec<u16> = "Segoe UI\0".encode_utf16().collect();
        let font = CreateFontW(
            -((13 * dpi) / 96),
            0,
            0,
            0,
            FW_NORMAL as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            CLEARTYPE_QUALITY as u32,
            DEFAULT_PITCH as u32 | FF_DONTCARE as u32,
            sans_name.as_ptr(),
        );
        let old = SelectObject(hdc, font);
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: max_w.max(40),
            bottom: 0,
        };
        let wide: Vec<u16> = text.encode_utf16().collect();
        DrawTextW(
            hdc,
            wide.as_ptr(),
            wide.len() as i32,
            &mut rc,
            DT_LEFT | DT_WORDBREAK | DT_NOPREFIX | DT_CALCRECT,
        );
        SelectObject(hdc, old);
        DeleteObject(font);
        windows_sys::Win32::Graphics::Gdi::ReleaseDC(hwnd, hdc);
        rc.bottom - rc.top
    }

    unsafe fn handle_translate_click(hwnd: HWND, x: i32, y: i32) {
        let clicked = TRANSLATE_ACTIVE.get().and_then(|cell| {
            let mut g = cell.lock().ok()?;
            let active = g.as_ref()?;
            if !active.is_popup {
                *g = None;
                return Some((0u8, String::new(), None));
            }
            if active.has_replace_btn && rect_contains(&active.replace_btn, x, y) {
                let act = active.replace_action.clone();
                let txt = active.text.clone();
                *g = None;
                return Some((2u8, txt, act));
            }
            if rect_contains(&active.copy_btn, x, y) {
                let txt = active.text.clone();
                *g = None;
                return Some((1u8, txt, None));
            }
            None
        });

        let Some((kind, text, replace_action)) = clicked else {
            return;
        };

        TRANSLATE_POPUP_VISIBLE.store(false, Ordering::Release);
        TRANSLATE_OVERLAY_ACTIVE.store(false, Ordering::Release);
        ShowWindow(hwnd, SW_HIDE);

        if kind == 1 {
            injector::copy_text_to_clipboard(text);
        } else if kind == 2 {
            if let Some(act) = replace_action {
                injector::replace_selection_from_popup(
                    text,
                    act.target_hwnd,
                    act.expected_focus_hwnd,
                    act.use_shift_insert,
                    act.restore_clipboard,
                );
            }
        }
    }

    unsafe fn paint_translate_overlay(hwnd: HWND) {
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        let hdc = BeginPaint(hwnd, &mut ps);
        if hdc.is_null() {
            return;
        }

        let snap = TRANSLATE_ACTIVE.get().and_then(|c| {
            c.lock().ok().and_then(|g| {
                g.as_ref().map(|a| {
                    (
                        a.is_popup,
                        a.badge.clone(),
                        a.text.clone(),
                        a.dot_bgr,
                        a.copy_btn,
                        a.replace_btn,
                        a.has_replace_btn,
                    )
                })
            })
        });

        let Some((is_popup, badge, text, dot_bgr, copy_btn, replace_btn, has_replace)) = snap else {
            EndPaint(hwnd, &ps);
            return;
        };

        let mut rc: RECT = std::mem::zeroed();
        windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut rc);
        let w = (rc.right - rc.left).max(1);
        let h = (rc.bottom - rc.top).max(1);

        let mem_dc = CreateCompatibleDC(hdc);
        let mem_bmp = CreateCompatibleBitmap(hdc, w, h);
        let old_bmp = SelectObject(mem_dc, mem_bmp);

        let bg_brush = CreateSolidBrush(0x0021_2224);
        let btn_brush = CreateSolidBrush(0x0033_3538);
        let border_brush = CreateSolidBrush(0x0041_4448);
        FillRect(mem_dc, &rc, bg_brush);

        let dpi = GetDpiForWindow(hwnd).max(96) as i32;
        let sans_name: Vec<u16> = "Segoe UI\0".encode_utf16().collect();
        let body_font = CreateFontW(
            -((13 * dpi) / 96),
            0,
            0,
            0,
            FW_NORMAL as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            CLEARTYPE_QUALITY as u32,
            DEFAULT_PITCH as u32 | FF_DONTCARE as u32,
            sans_name.as_ptr(),
        );
        let bold_font = CreateFontW(
            -((12 * dpi) / 96),
            0,
            0,
            0,
            FW_SEMIBOLD as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            CLEARTYPE_QUALITY as u32,
            DEFAULT_PITCH as u32 | FF_DONTCARE as u32,
            sans_name.as_ptr(),
        );

        SetBkMode(mem_dc, TRANSPARENT as i32);
        let old_font = SelectObject(mem_dc, body_font);

        if !is_popup {
            let pad_x = (10 * dpi) / 96;
            let text_left = if let Some(bgr) = dot_bgr {
                let dot_size = (8 * dpi) / 96;
                let dot_rc = RECT {
                    left: pad_x,
                    top: (h - dot_size) / 2,
                    right: pad_x + dot_size,
                    bottom: (h + dot_size) / 2,
                };
                let dot_brush = CreateSolidBrush(bgr);
                FillRect(mem_dc, &dot_rc, dot_brush);
                DeleteObject(dot_brush);
                dot_rc.right + (8 * dpi) / 96
            } else {
                pad_x
            };
            let mut txt_rc = RECT {
                left: text_left,
                top: 0,
                right: w - pad_x,
                bottom: h,
            };
            let align = if dot_bgr.is_some() { DT_LEFT } else { DT_CENTER };
            let wide: Vec<u16> = text.encode_utf16().collect();
            SetTextColor(mem_dc, 0x00EC_F0F2);
            DrawTextW(
                mem_dc,
                wide.as_ptr(),
                wide.len() as i32,
                &mut txt_rc,
                align | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
        } else {
            let pad = (12 * dpi) / 96;
            let header_h = (22 * dpi) / 96;
            let mut head_rc = RECT {
                left: pad,
                top: pad,
                right: w - pad,
                bottom: pad + header_h,
            };
            SelectObject(mem_dc, bold_font);
            SetTextColor(mem_dc, 0x009C_A1A6);
            let badge_w: Vec<u16> = badge.encode_utf16().collect();
            DrawTextW(
                mem_dc,
                badge_w.as_ptr(),
                badge_w.len() as i32,
                &mut head_rc,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );

            let mut body_rc = RECT {
                left: pad,
                top: pad + header_h + (6 * dpi) / 96,
                right: w - pad,
                bottom: copy_btn.top - (8 * dpi) / 96,
            };
            SelectObject(mem_dc, body_font);
            SetTextColor(mem_dc, 0x00EC_F0F2);
            let body_w: Vec<u16> = text.encode_utf16().collect();
            DrawTextW(
                mem_dc,
                body_w.as_ptr(),
                body_w.len() as i32,
                &mut body_rc,
                DT_LEFT | DT_WORDBREAK | DT_END_ELLIPSIS | DT_NOPREFIX,
            );

            SelectObject(mem_dc, bold_font);
            SetTextColor(mem_dc, 0x00EC_F0F2);
            FillRect(mem_dc, &copy_btn, btn_brush);
            FrameRect(mem_dc, &copy_btn, border_brush);
            let mut c_rc = copy_btn;
            let copy_lbl: Vec<u16> = "Copy\0".encode_utf16().collect();
            DrawTextW(
                mem_dc,
                copy_lbl.as_ptr(),
                (copy_lbl.len() - 1) as i32,
                &mut c_rc,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );

            if has_replace {
                FillRect(mem_dc, &replace_btn, btn_brush);
                FrameRect(mem_dc, &replace_btn, border_brush);
                let mut r_rc = replace_btn;
                let rep_lbl: Vec<u16> = "Replace\0".encode_utf16().collect();
                DrawTextW(
                    mem_dc,
                    rep_lbl.as_ptr(),
                    (rep_lbl.len() - 1) as i32,
                    &mut r_rc,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                );
            }
        }

        FrameRect(mem_dc, &rc, border_brush);
        BitBlt(hdc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);

        SelectObject(mem_dc, old_font);
        DeleteObject(body_font);
        DeleteObject(bold_font);
        DeleteObject(bg_brush);
        DeleteObject(btn_brush);
        DeleteObject(border_brush);
        SelectObject(mem_dc, old_bmp);
        DeleteObject(mem_bmp);
        DeleteDC(mem_dc);
        EndPaint(hwnd, &ps);
    }

    let tr_class: Vec<u16> = "MentionsTranslateOverlayClass\0".encode_utf16().collect();
    let tr_wc = WNDCLASSW {
        style: 0,
        lpfnWndProc: Some(translate_wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: std::ptr::null_mut(),
        hCursor: std::ptr::null_mut(),
        hbrBackground: std::ptr::null_mut(),
        lpszMenuName: std::ptr::null(),
        lpszClassName: tr_class.as_ptr(),
    };
    RegisterClassW(&tr_wc);

    let tr_hwnd = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
        tr_class.as_ptr(),
        tr_class.as_ptr(),
        WS_POPUP,
        0,
        0,
        1,
        1,
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        hinstance,
        std::ptr::null(),
    );

    unsafe extern "system" fn live_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_MOUSEACTIVATE => MA_NOACTIVATE as isize,
            WM_ERASEBKGND => 1,
            WM_APP_LIVE_SYNC => {
                handle_live_sync(hwnd);
                0
            }
            WM_TIMER => {
                if wparam == TIMER_LIVE_AUTOHIDE {
                    KillTimer(hwnd, TIMER_LIVE_AUTOHIDE);
                    LIVE_VISIBLE.store(false, Ordering::Release);
                    if let Some(cell) = LIVE_ACTIVE.get() {
                        if let Ok(mut g) = cell.lock() {
                            *g = None;
                        }
                    }
                    ShowWindow(hwnd, SW_HIDE);
                }
                0
            }
            WM_LBUTTONDOWN => {
                crate::live_chat::copy_last_reply();
                0
            }
            WM_RBUTTONDOWN => {
                crate::live_chat::stop_session();
                0
            }
            WM_PAINT => {
                paint_live_pill(hwnd);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    unsafe fn handle_live_sync(hwnd: HWND) {
        let req = LIVE_PENDING
            .get()
            .and_then(|c| c.lock().ok().and_then(|mut g| g.take()));
        let Some(req) = req else {
            return;
        };
        KillTimer(hwnd, TIMER_LIVE_AUTOHIDE);
        let Some((text, screen_on, dot_bgr, target_hwnd, auto_hide_ms)) = req else {
            LIVE_VISIBLE.store(false, Ordering::Release);
            if let Some(cell) = LIVE_ACTIVE.get() {
                if let Ok(mut g) = cell.lock() {
                    *g = None;
                }
            }
            ShowWindow(hwnd, SW_HIDE);
            return;
        };

        let dpi = GetDpiForWindow(hwnd).max(96) as i32;
        let height = (30 * dpi) / 96;
        let est_w = (((text.chars().count() as i32) * 7 + 40) * dpi) / 96;
        let width = est_w.clamp((130 * dpi) / 96, (390 * dpi) / 96);
        let margin = (14 * dpi) / 96;

        let mon = if target_hwnd != 0 {
            MonitorFromWindow(target_hwnd as HWND, MONITOR_DEFAULTTONEAREST)
        } else {
            MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTONEAREST)
        };
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        let (x, y) = if GetMonitorInfoW(mon, &mut mi) != 0 {
            (
                (mi.rcWork.right - width - margin).max(mi.rcWork.left),
                mi.rcWork.top + margin,
            )
        } else {
            (margin, margin)
        };

        if let Some(cell) = LIVE_ACTIVE.get() {
            if let Ok(mut g) = cell.lock() {
                *g = Some((text, screen_on, dot_bgr));
            }
        }
        LIVE_VISIBLE.store(true, Ordering::Release);
        InvalidateRect(hwnd, std::ptr::null(), 0);
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            x,
            y,
            width,
            height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        if auto_hide_ms > 0 {
            SetTimer(hwnd, TIMER_LIVE_AUTOHIDE, auto_hide_ms, None);
        }
    }

    unsafe fn paint_live_pill(hwnd: HWND) {
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        let hdc = BeginPaint(hwnd, &mut ps);
        if hdc.is_null() {
            return;
        }
        let snap = LIVE_ACTIVE
            .get()
            .and_then(|c| c.lock().ok().and_then(|g| g.clone()));
        let Some((text, screen_on, dot_bgr)) = snap else {
            EndPaint(hwnd, &ps);
            return;
        };

        let mut rc: RECT = std::mem::zeroed();
        windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut rc);
        let w = (rc.right - rc.left).max(1);
        let h = (rc.bottom - rc.top).max(1);

        let mem_dc = CreateCompatibleDC(hdc);
        let mem_bmp = CreateCompatibleBitmap(hdc, w, h);
        let old_bmp = SelectObject(mem_dc, mem_bmp);

        let bg_brush = CreateSolidBrush(0x001E_1F22);
        let border_brush = CreateSolidBrush(if screen_on { 0x003B_8CF5 } else { 0x0041_4448 });
        let dot_color = dot_bgr.unwrap_or(if screen_on { 0x003B_8CF5 } else { 0x0066_D98A });
        let dot_brush = CreateSolidBrush(dot_color);
        FillRect(mem_dc, &rc, bg_brush);

        let dpi = GetDpiForWindow(hwnd).max(96) as i32;
        let dot_size = (8 * dpi) / 96;
        let pad_x = (10 * dpi) / 96;
        let dot_rc = RECT {
            left: pad_x,
            top: (h - dot_size) / 2,
            right: pad_x + dot_size,
            bottom: (h + dot_size) / 2,
        };
        FillRect(mem_dc, &dot_rc, dot_brush);

        let sans_name: Vec<u16> = "Segoe UI\0".encode_utf16().collect();
        let font = CreateFontW(
            -((12 * dpi) / 96),
            0,
            0,
            0,
            FW_SEMIBOLD as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            CLEARTYPE_QUALITY as u32,
            DEFAULT_PITCH as u32 | FF_DONTCARE as u32,
            sans_name.as_ptr(),
        );
        SetBkMode(mem_dc, TRANSPARENT as i32);
        let old_font = SelectObject(mem_dc, font);
        SetTextColor(mem_dc, 0x00EC_F0F2);

        let mut txt_rc = RECT {
            left: dot_rc.right + (8 * dpi) / 96,
            top: 0,
            right: w - pad_x,
            bottom: h,
        };
        let wide: Vec<u16> = text.encode_utf16().collect();
        DrawTextW(
            mem_dc,
            wide.as_ptr(),
            wide.len() as i32,
            &mut txt_rc,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
        );

        FrameRect(mem_dc, &rc, border_brush);
        BitBlt(hdc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);

        SelectObject(mem_dc, old_font);
        DeleteObject(font);
        DeleteObject(bg_brush);
        DeleteObject(border_brush);
        DeleteObject(dot_brush);
        SelectObject(mem_dc, old_bmp);
        DeleteObject(mem_bmp);
        DeleteDC(mem_dc);
        EndPaint(hwnd, &ps);
    }

    let live_class: Vec<u16> = "MentionsLivePillClass\0".encode_utf16().collect();
    let live_wc = WNDCLASSW {
        style: 0,
        lpfnWndProc: Some(live_wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: std::ptr::null_mut(),
        hCursor: std::ptr::null_mut(),
        hbrBackground: std::ptr::null_mut(),
        lpszMenuName: std::ptr::null(),
        lpszClassName: live_class.as_ptr(),
    };
    RegisterClassW(&live_wc);

    let live_hwnd = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
        live_class.as_ptr(),
        live_class.as_ptr(),
        WS_POPUP,
        0,
        0,
        1,
        1,
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        hinstance,
        std::ptr::null(),
    );

    POPUP_HWND.store(hwnd as isize, Ordering::Release);
    TRANSLATE_HWND.store(tr_hwnd as isize, Ordering::Release);
    LIVE_HWND.store(live_hwnd as isize, Ordering::Release);

    let mut msg: MSG = std::mem::zeroed();
    while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }

    POPUP_HWND.store(0, Ordering::Release);
    TRANSLATE_HWND.store(0, Ordering::Release);
    LIVE_HWND.store(0, Ordering::Release);
    CoUninitialize();
}

#[cfg(windows)]
unsafe fn locate_caret_anchor(
    target_hwnd: isize,
    last_click: Option<(isize, i32, i32)>,
) -> Option<(i32, i32, i32)> {
    use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetGUIThreadInfo, GetWindowRect, GetWindowThreadProcessId, GUITHREADINFO,
    };

    if target_hwnd == 0 {
        return None;
    }
    let fg = target_hwnd as HWND;
    let tid = GetWindowThreadProcessId(fg, std::ptr::null_mut());
    let mut gui: GUITHREADINFO = std::mem::zeroed();
    gui.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;
    let has_gui = GetGUIThreadInfo(tid, &mut gui) != 0;

    if has_gui && !gui.hwndCaret.is_null() {
        let rc = gui.rcCaret;
        if rc.bottom > rc.top {
            let mut top_left = POINT { x: rc.left, y: rc.top };
            let mut bottom_left = POINT { x: rc.left, y: rc.bottom };
            if ClientToScreen(gui.hwndCaret, &mut top_left) != 0
                && ClientToScreen(gui.hwndCaret, &mut bottom_left) != 0
            {
                return Some((top_left.x, top_left.y, bottom_left.y));
            }
        }
    }

    let focus_hwnd = if has_gui && !gui.hwndFocus.is_null() {
        gui.hwndFocus
    } else {
        fg
    };

    // Never send MSAA/UIA queries to browsers/Electron while typing, or Chromium flips into slow Accessibility mode.
    if !injector::is_browser_or_chat_window(target_hwnd) {
        if let Some(a) = locate_msaa_caret(focus_hwnd) {
            return Some(a);
        }

        if let Some(a) = locate_uia_caret() {
            return Some(a);
        }
    }

    let mut focus_rect: RECT = std::mem::zeroed();
    let has_rect = GetWindowRect(focus_hwnd, &mut focus_rect) != 0;

    if let Some((click_hwnd, cx, cy)) = last_click {
        if click_hwnd == target_hwnd {
            let inside = !has_rect
                || (cx >= focus_rect.left
                    && cx <= focus_rect.right
                    && cy >= focus_rect.top
                    && cy <= focus_rect.bottom);
            if inside {
                return Some((cx, cy - 18, cy + 6));
            }
        }
    }

    if has_rect && focus_rect.right > focus_rect.left {
        return Some((focus_rect.left + 16, focus_rect.top + 16, focus_rect.top + 38));
    }
    None
}

#[cfg(windows)]
pub unsafe fn probe_focused_selection(
    target_hwnd: isize,
    last_click: Option<(isize, i32, i32)>,
    allow_browser_uia: bool,
) -> FocusSelectionProbe {
    use windows_sys::Win32::Foundation::{HWND, SysFreeString, SysStringLen};
    use windows_sys::Win32::System::Com::SAFEARRAY;
    use windows_sys::Win32::System::Ole::{
        SafeArrayAccessData, SafeArrayDestroy, SafeArrayGetLBound, SafeArrayGetUBound,
        SafeArrayUnaccessData,
    };
    use windows_sys::Win32::System::Variant::{VariantClear, VARIANT};
    use windows_sys::Win32::UI::Accessibility::UIA_TextPatternId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetGUIThreadInfo, GetWindowLongW, GetWindowThreadProcessId, SendMessageTimeoutW,
        GUITHREADINFO, GWL_STYLE, SMTO_ABORTIFHUNG,
    };

    const ES_PASSWORD: i32 = 0x0020;
    const EM_GETPASSWORDCHAR: u32 = 0x00D2;
    const UIA_CONTROL_TYPE_PROP: i32 = 30003;
    const UIA_IS_PASSWORD_PROP: i32 = 30019;
    const UIA_IS_VALUE_PATTERN_AVAIL_PROP: i32 = 30043;
    const UIA_VALUE_IS_READONLY_PROP: i32 = 30046;
    const UIA_IS_TEXT_EDIT_PATTERN_AVAIL_PROP: i32 = 30157;
    const UIA_COMBOBOX_CONTROL_TYPE: i32 = 50003;
    const UIA_EDIT_CONTROL_TYPE: i32 = 50004;
    const UIA_DOCUMENT_CONTROL_TYPE: i32 = 50030;
    const MAX_UIA_SELECTION_CHARS: i32 = 30002;

    let mut out = FocusSelectionProbe::default();
    if target_hwnd == 0 {
        return out;
    }

    let fg = target_hwnd as HWND;
    let tid = GetWindowThreadProcessId(fg, std::ptr::null_mut());
    let mut gui: GUITHREADINFO = std::mem::zeroed();
    gui.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;
    let focus_hwnd = if tid != 0 && GetGUIThreadInfo(tid, &mut gui) != 0 && !gui.hwndFocus.is_null() {
        gui.hwndFocus
    } else {
        fg
    };

    if (GetWindowLongW(focus_hwnd, GWL_STYLE) & ES_PASSWORD) != 0 {
        out.is_password = true;
        return out;
    }
    let mut pwd_char: usize = 0;
    if SendMessageTimeoutW(
        focus_hwnd,
        EM_GETPASSWORDCHAR,
        0,
        0,
        SMTO_ABORTIFHUNG,
        40,
        &mut pwd_char,
    ) != 0
        && pwd_char != 0
    {
        out.is_password = true;
        return out;
    }

    let is_browser = injector::is_browser_or_chat_window(target_hwnd);
    let uia = if !is_browser || allow_browser_uia {
        get_uia_ptr()
    } else {
        std::ptr::null_mut()
    };
    if !uia.is_null() {
        let get_focused: unsafe extern "system" fn(
            *mut core::ffi::c_void,
            *mut *mut core::ffi::c_void,
        ) -> i32 = com_fn(uia, 8);
        let mut el_ptr: *mut core::ffi::c_void = std::ptr::null_mut();
        if get_focused(uia, &mut el_ptr) >= 0 && !el_ptr.is_null() {
            let _el = ComPtr(el_ptr);
            let get_prop: unsafe extern "system" fn(
                *mut core::ffi::c_void,
                i32,
                *mut VARIANT,
            ) -> i32 = com_fn(el_ptr, 10);

            let read_bool_prop = |prop_id: i32| -> Option<bool> {
                unsafe {
                    let mut var: VARIANT = std::mem::zeroed();
                    if get_prop(el_ptr, prop_id, &mut var) < 0 {
                        return None;
                    }
                    let base = &var as *const VARIANT as *const u8;
                    let vt = *(base as *const u16);
                    let val = if vt == 11 {
                        Some(*(base.add(8) as *const i16) != 0)
                    } else {
                        None
                    };
                    let _ = VariantClear(&mut var);
                    val
                }
            };

            let read_i32_prop = |prop_id: i32| -> Option<i32> {
                unsafe {
                    let mut var: VARIANT = std::mem::zeroed();
                    if get_prop(el_ptr, prop_id, &mut var) < 0 {
                        return None;
                    }
                    let base = &var as *const VARIANT as *const u8;
                    let vt = *(base as *const u16);
                    let val = if vt == 3 {
                        Some(*(base.add(8) as *const i32))
                    } else {
                        None
                    };
                    let _ = VariantClear(&mut var);
                    val
                }
            };

            if read_bool_prop(UIA_IS_PASSWORD_PROP) == Some(true) {
                out.is_password = true;
                return out;
            }

            let has_text_edit = read_bool_prop(UIA_IS_TEXT_EDIT_PATTERN_AVAIL_PROP) == Some(true);
            let has_value = read_bool_prop(UIA_IS_VALUE_PATTERN_AVAIL_PROP) == Some(true);
            let value_ro = read_bool_prop(UIA_VALUE_IS_READONLY_PROP);
            let ctrl_type = read_i32_prop(UIA_CONTROL_TYPE_PROP);

            if !has_text_edit {
                if has_value && value_ro == Some(true) {
                    out.is_read_only = true;
                } else if let Some(ct) = ctrl_type {
                    if ct != UIA_EDIT_CONTROL_TYPE
                        && ct != UIA_DOCUMENT_CONTROL_TYPE
                        && ct != UIA_COMBOBOX_CONTROL_TYPE
                        && !has_value
                    {
                        out.is_read_only = true;
                    }
                }
            }

            let get_pattern: unsafe extern "system" fn(
                *mut core::ffi::c_void,
                i32,
                *mut *mut core::ffi::c_void,
            ) -> i32 = com_fn(el_ptr, 16);
            let mut pat_ptr: *mut core::ffi::c_void = std::ptr::null_mut();
            if get_pattern(el_ptr, UIA_TextPatternId as i32, &mut pat_ptr) >= 0 && !pat_ptr.is_null() {
                let _pat = ComPtr(pat_ptr);
                let get_sel: unsafe extern "system" fn(
                    *mut core::ffi::c_void,
                    *mut *mut core::ffi::c_void,
                ) -> i32 = com_fn(pat_ptr, 5);
                let mut arr_ptr: *mut core::ffi::c_void = std::ptr::null_mut();
                if get_sel(pat_ptr, &mut arr_ptr) >= 0 && !arr_ptr.is_null() {
                    let _arr = ComPtr(arr_ptr);
                    let get_len: unsafe extern "system" fn(*mut core::ffi::c_void, *mut i32) -> i32 =
                        com_fn(arr_ptr, 3);
                    let mut len = 0i32;
                    if get_len(arr_ptr, &mut len) >= 0 && len > 0 {
                        let get_el: unsafe extern "system" fn(
                            *mut core::ffi::c_void,
                            i32,
                            *mut *mut core::ffi::c_void,
                        ) -> i32 = com_fn(arr_ptr, 4);
                        let mut range_ptr: *mut core::ffi::c_void = std::ptr::null_mut();
                        if get_el(arr_ptr, 0, &mut range_ptr) >= 0 && !range_ptr.is_null() {
                            let _range = ComPtr(range_ptr);
                            let get_rects: unsafe extern "system" fn(
                                *mut core::ffi::c_void,
                                *mut *mut SAFEARRAY,
                            ) -> i32 = com_fn(range_ptr, 10);
                            let mut psa: *mut SAFEARRAY = std::ptr::null_mut();
                            if get_rects(range_ptr, &mut psa) >= 0 && !psa.is_null() {
                                let (mut lb, mut ub) = (0i32, 0i32);
                                if SafeArrayGetLBound(psa, 1, &mut lb) >= 0
                                    && SafeArrayGetUBound(psa, 1, &mut ub) >= 0
                                    && ub - lb + 1 >= 4
                                {
                                    let mut data: *mut core::ffi::c_void = std::ptr::null_mut();
                                    if SafeArrayAccessData(psa, &mut data) >= 0 && !data.is_null() {
                                        let vals = std::slice::from_raw_parts(data as *const f64, 4);
                                        if vals[3] > 0.0 {
                                            out.anchor = Some((
                                                vals[0].round() as i32,
                                                vals[1].round() as i32,
                                                (vals[1] + vals[3]).round() as i32,
                                            ));
                                        }
                                        let _ = SafeArrayUnaccessData(psa);
                                    }
                                }
                                SafeArrayDestroy(psa);
                            }

                            if !is_browser {
                                let get_text: unsafe extern "system" fn(
                                    *mut core::ffi::c_void,
                                    i32,
                                    *mut *const u16,
                                ) -> i32 = com_fn(range_ptr, 12);
                                let mut bstr: *const u16 = std::ptr::null();
                                if get_text(range_ptr, MAX_UIA_SELECTION_CHARS, &mut bstr) >= 0
                                    && !bstr.is_null()
                                {
                                    let blen = SysStringLen(bstr) as usize;
                                    if blen > 0 {
                                        let slice = std::slice::from_raw_parts(bstr, blen);
                                        out.selected_text = Some(String::from_utf16_lossy(slice));
                                    }
                                    SysFreeString(bstr);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    if out.anchor.is_none() {
        out.anchor = locate_caret_anchor(target_hwnd, last_click);
    }
    out
}

#[cfg(not(windows))]
#[allow(dead_code)]
pub fn probe_focused_selection(
    _target_hwnd: isize,
    _last_click: Option<(isize, i32, i32)>,
    _allow_browser_uia: bool,
) -> FocusSelectionProbe {
    FocusSelectionProbe::default()
}

#[cfg(windows)]
unsafe fn locate_msaa_caret(focus_hwnd: windows_sys::Win32::Foundation::HWND) -> Option<(i32, i32, i32)> {
    use windows_sys::core::GUID;
    use windows_sys::Win32::UI::Accessibility::AccessibleObjectFromWindow;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct ChildIdVariant {
        vt: u16,
        r1: u16,
        r2: u16,
        r3: u16,
        lval: i32,
        pad1: i32,
        pad2: usize,
    }

    let iid_acc = GUID::from_u128(0x618736e0_3c3d_11cf_810c_00aa00389b71);
    let mut obj: *mut core::ffi::c_void = std::ptr::null_mut();
    let objid_caret = (-8i32) as u32;
    if AccessibleObjectFromWindow(focus_hwnd, objid_caret, &iid_acc, &mut obj) < 0 || obj.is_null() {
        return None;
    }
    let _guard = ComPtr(obj);
    let acc_location: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *mut i32,
        *mut i32,
        *mut i32,
        *mut i32,
        ChildIdVariant,
    ) -> i32 = com_fn(obj, 22);

    let (mut left, mut top, mut width, mut height) = (0, 0, 0, 0);
    let var_self = ChildIdVariant {
        vt: 3,
        r1: 0,
        r2: 0,
        r3: 0,
        lval: 0,
        pad1: 0,
        pad2: 0,
    };
    if acc_location(obj, &mut left, &mut top, &mut width, &mut height, var_self) == 0 && height > 0 {
        return Some((left, top, top + height));
    }
    None
}

#[cfg(windows)]
unsafe fn locate_uia_caret() -> Option<(i32, i32, i32)> {
    use windows_sys::Win32::Foundation::BOOL;
    use windows_sys::Win32::System::Com::SAFEARRAY;
    use windows_sys::Win32::System::Ole::{
        SafeArrayAccessData, SafeArrayDestroy, SafeArrayGetLBound, SafeArrayGetUBound,
        SafeArrayUnaccessData,
    };
    use windows_sys::Win32::System::Variant::{VariantClear, VARIANT};
    use windows_sys::Win32::UI::Accessibility::{
        UIA_BoundingRectanglePropertyId, UIA_TextPattern2Id, UIA_TextPatternId,
    };

    let uia = get_uia_ptr();
    if uia.is_null() {
        return None;
    }

    let get_focused: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *mut *mut core::ffi::c_void,
    ) -> i32 = com_fn(uia, 8);
    let mut el_ptr: *mut core::ffi::c_void = std::ptr::null_mut();
    if get_focused(uia, &mut el_ptr) < 0 || el_ptr.is_null() {
        return None;
    }
    let _el = ComPtr(el_ptr);

    let get_pattern: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        i32,
        *mut *mut core::ffi::c_void,
    ) -> i32 = com_fn(el_ptr, 16);

    unsafe fn read_rect_from_range(range_ptr: *mut core::ffi::c_void) -> Option<(i32, i32, i32)> {
        let get_rects: unsafe extern "system" fn(
            *mut core::ffi::c_void,
            *mut *mut SAFEARRAY,
        ) -> i32 = com_fn(range_ptr, 10);
        let mut psa: *mut SAFEARRAY = std::ptr::null_mut();
        if get_rects(range_ptr, &mut psa) < 0 || psa.is_null() {
            return None;
        }
        let result = read_safearray_rect(psa);
        SafeArrayDestroy(psa);
        result
    }

    unsafe fn read_safearray_rect(psa: *const SAFEARRAY) -> Option<(i32, i32, i32)> {
        let (mut lb, mut ub) = (0i32, 0i32);
        if SafeArrayGetLBound(psa, 1, &mut lb) < 0 || SafeArrayGetUBound(psa, 1, &mut ub) < 0 {
            return None;
        }
        if ub - lb + 1 < 4 {
            return None;
        }
        let mut data: *mut core::ffi::c_void = std::ptr::null_mut();
        if SafeArrayAccessData(psa, &mut data) < 0 || data.is_null() {
            return None;
        }
        let vals = std::slice::from_raw_parts(data as *const f64, 4);
        let (left, top, height) = (vals[0], vals[1], vals[3]);
        let _ = SafeArrayUnaccessData(psa);
        if height > 0.0 {
            Some((
                left.round() as i32,
                top.round() as i32,
                (top + height).round() as i32,
            ))
        } else {
            None
        }
    }

    let mut pat2_ptr: *mut core::ffi::c_void = std::ptr::null_mut();
    if get_pattern(el_ptr, UIA_TextPattern2Id as i32, &mut pat2_ptr) >= 0 && !pat2_ptr.is_null() {
        let _pat2 = ComPtr(pat2_ptr);
        let get_caret: unsafe extern "system" fn(
            *mut core::ffi::c_void,
            *mut BOOL,
            *mut *mut core::ffi::c_void,
        ) -> i32 = com_fn(pat2_ptr, 10);
        let mut active: BOOL = 0;
        let mut range_ptr: *mut core::ffi::c_void = std::ptr::null_mut();
        if get_caret(pat2_ptr, &mut active, &mut range_ptr) >= 0 && !range_ptr.is_null() {
            let _range = ComPtr(range_ptr);
            if let Some(r) = read_rect_from_range(range_ptr) {
                return Some(r);
            }
        }
    }

    let mut pat_ptr: *mut core::ffi::c_void = std::ptr::null_mut();
    if get_pattern(el_ptr, UIA_TextPatternId as i32, &mut pat_ptr) >= 0 && !pat_ptr.is_null() {
        let _pat = ComPtr(pat_ptr);
        let get_sel: unsafe extern "system" fn(
            *mut core::ffi::c_void,
            *mut *mut core::ffi::c_void,
        ) -> i32 = com_fn(pat_ptr, 5);
        let mut arr_ptr: *mut core::ffi::c_void = std::ptr::null_mut();
        if get_sel(pat_ptr, &mut arr_ptr) >= 0 && !arr_ptr.is_null() {
            let _arr = ComPtr(arr_ptr);
            let get_len: unsafe extern "system" fn(*mut core::ffi::c_void, *mut i32) -> i32 =
                com_fn(arr_ptr, 3);
            let mut len = 0i32;
            if get_len(arr_ptr, &mut len) >= 0 && len > 0 {
                let get_el: unsafe extern "system" fn(
                    *mut core::ffi::c_void,
                    i32,
                    *mut *mut core::ffi::c_void,
                ) -> i32 = com_fn(arr_ptr, 4);
                let mut range_ptr: *mut core::ffi::c_void = std::ptr::null_mut();
                if get_el(arr_ptr, 0, &mut range_ptr) >= 0 && !range_ptr.is_null() {
                    let _range = ComPtr(range_ptr);
                    if let Some(r) = read_rect_from_range(range_ptr) {
                        return Some(r);
                    }
                    let expand: unsafe extern "system" fn(*mut core::ffi::c_void, i32) -> i32 =
                        com_fn(range_ptr, 6);
                    if expand(range_ptr, 0) >= 0 {
                        if let Some(r) = read_rect_from_range(range_ptr) {
                            return Some(r);
                        }
                    }
                }
            }
        }
    }

    let get_prop: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        i32,
        *mut VARIANT,
    ) -> i32 = com_fn(el_ptr, 10);
    let mut var: VARIANT = std::mem::zeroed();
    if get_prop(el_ptr, UIA_BoundingRectanglePropertyId as i32, &mut var) >= 0 {
        let base = &var as *const VARIANT as *const u8;
        let vt = *(base as *const u16);
        let mut out = None;
        if vt == 0x2005 {
            let psa = *(base.add(8) as *const *const SAFEARRAY);
            if !psa.is_null() {
                if let Some((left, top, bottom)) = read_safearray_rect(psa) {
                    out = Some((left + 12, top, (top + 24).min(bottom)));
                }
            }
        }
        let _ = VariantClear(&mut var);
        return out;
    }

    None
}