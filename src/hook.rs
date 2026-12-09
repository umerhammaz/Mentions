use crate::injector::{self, SELF_STAMP};
use crate::live_chat;
use crate::paste_file;
use crate::store::{compact_preview, AppState};
use crate::suggest::{self, SuggestItem, SuggestRequest};
use crate::translate::{self, ParsedShortcut};
use crate::voice;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

#[derive(Clone)]
struct HookCommand {
    id: String,
    trigger_lower: String,
    group_lower: String,
    preview: String,
}

#[derive(Clone, Default)]
struct HookSnapshot {
    paused: bool,
    terminator: String,
    restore_clipboard: bool,
    injection_fallback: String,
    suggest_popup: bool,
    suggest_accept_key: String,
    translate_enabled: bool,
    translate_shortcut: Option<ParsedShortcut>,
    voice_enabled: bool,
    voice_shortcut: Option<ParsedShortcut>,
    voice_trigger_mode: String,
    live_chat_enabled: bool,
    live_chat_shortcut: Option<ParsedShortcut>,
    live_chat_screen_shortcut: Option<ParsedShortcut>,
    paste_file_enabled: bool,
    paste_file_shortcut: Option<ParsedShortcut>,
    paste_file_fallback: String,
    paste_file_retention_hours: u32,
    commands: Vec<HookCommand>,
}

static HOOK_SNAPSHOT: OnceLock<Mutex<Arc<HookSnapshot>>> = OnceLock::new();
static INPUT_GENERATION: AtomicU64 = AtomicU64::new(0);
static RECORDING_SHORTCUT: AtomicBool = AtomicBool::new(false);

pub fn input_generation() -> u64 {
    INPUT_GENERATION.load(Ordering::Acquire)
}

pub fn set_recording_shortcut(active: bool) {
    RECORDING_SHORTCUT.store(active, Ordering::Release);
}

pub fn start_hook_engine(state: Arc<Mutex<AppState>>) {
    {
        let s = state.lock().unwrap();
        refresh_hook_snapshot(&s);
    }

    #[cfg(windows)]
    std::thread::spawn(|| {
        run_windows_ear_loop();
    });
}

pub fn refresh_hook_snapshot(state: &AppState) {
    let mut commands: Vec<HookCommand> = state
        .commands
        .iter()
        .filter(|c| c.enabled)
        .map(|c| HookCommand {
            id: c.id.clone(),
            trigger_lower: c.trigger.to_ascii_lowercase(),
            group_lower: c.group.as_deref().unwrap_or("").to_ascii_lowercase(),
            preview: compact_preview(&c.text, 56),
        })
        .collect();
    commands.sort_by(|a, b| a.trigger_lower.cmp(&b.trigger_lower));

    let next = Arc::new(HookSnapshot {
        paused: state.settings.paused,
        terminator: state.settings.terminator.clone(),
        restore_clipboard: state.settings.restore_clipboard,
        injection_fallback: state.settings.injection_fallback.clone(),
        suggest_popup: state.settings.suggest_popup,
        suggest_accept_key: state.settings.suggest_accept_key.clone(),
        translate_enabled: state.settings.translate_enabled,
        translate_shortcut: translate::parse_shortcut(&state.settings.translate_shortcut),
        voice_enabled: state.settings.voice_enabled,
        voice_shortcut: voice::parse_voice_shortcut(&state.settings.voice_shortcut),
        voice_trigger_mode: state.settings.voice_trigger_mode.clone(),
        live_chat_enabled: state.settings.live_chat_enabled,
        live_chat_shortcut: voice::parse_voice_shortcut(&state.settings.live_chat_shortcut),
        live_chat_screen_shortcut: voice::parse_voice_shortcut(
            &state.settings.live_chat_screen_shortcut,
        ),
        paste_file_enabled: state.settings.paste_file_enabled,
        paste_file_shortcut: paste_file::parse_shortcut(&state.settings.paste_file_shortcut),
        paste_file_fallback: state.settings.paste_file_fallback.clone(),
        paste_file_retention_hours: state.settings.paste_file_retention_hours,
        commands,
    });

    let cell = HOOK_SNAPSHOT.get_or_init(|| Mutex::new(Arc::clone(&next)));
    if let Ok(mut guard) = cell.lock() {
        *guard = next;
    }
}

#[cfg(windows)]
fn is_terminator_key(vk: u32, terminator: &str) -> bool {
    match terminator {
        "enter" => vk == 0x0D,
        "tab" => vk == 0x09,
        _ => vk == 0x20,
    }
}

#[cfg(windows)]
fn is_suggest_accept_key(vk: u32, accept_key: &str) -> bool {
    match accept_key {
        "enter" => vk == 0x0D,
        "both" => vk == 0x09 || vk == 0x0D,
        _ => vk == 0x09,
    }
}

#[cfg(windows)]
fn is_navigation_key(vk: u32) -> bool {
    matches!(
        vk,
        0x1B | 0x21 | 0x22 | 0x23 | 0x24 | 0x25 | 0x26 | 0x27 | 0x28 | 0x2E
    )
}

#[cfg(windows)]
fn find_suggest_matches(query: &str, commands: &[HookCommand]) -> Vec<SuggestItem> {
    if query.is_empty() || !query.starts_with('@') {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(6);
    if query == "@" {
        for cmd in commands.iter().take(6) {
            out.push(SuggestItem {
                id: cmd.id.clone(),
                trigger: cmd.trigger_lower.clone(),
                preview: cmd.preview.clone(),
            });
        }
        return out;
    }

    let start = commands.partition_point(|c| c.trigger_lower.as_str() < query);
    for cmd in &commands[start..] {
        if !cmd.trigger_lower.starts_with(query) {
            break;
        }
        out.push(SuggestItem {
            id: cmd.id.clone(),
            trigger: cmd.trigger_lower.clone(),
            preview: cmd.preview.clone(),
        });
        if out.len() >= 6 {
            return out;
        }
    }

    let needle = &query[1..];
    for cmd in commands {
        if !cmd.trigger_lower.starts_with(query) && cmd.trigger_lower.contains(needle) {
            out.push(SuggestItem {
                id: cmd.id.clone(),
                trigger: cmd.trigger_lower.clone(),
                preview: cmd.preview.clone(),
            });
            if out.len() >= 6 {
                return out;
            }
        }
    }
    for cmd in commands {
        if !cmd.trigger_lower.contains(needle) && cmd.group_lower.contains(needle) {
            out.push(SuggestItem {
                id: cmd.id.clone(),
                trigger: cmd.trigger_lower.clone(),
                preview: cmd.preview.clone(),
            });
            if out.len() >= 6 {
                return out;
            }
        }
    }
    out
}

#[cfg(windows)]
fn run_windows_ear_loop() {
    use std::cell::RefCell;
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, DispatchMessageW, GetCursorPos, GetForegroundWindow, GetMessageW,
        SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, KBDLLHOOKSTRUCT,
        LLKHF_INJECTED, MSG, MSLLHOOKSTRUCT, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_KEYDOWN, WM_KEYUP,
        WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_RBUTTONDOWN, WM_SYSKEYDOWN, WM_SYSKEYUP,
        WM_XBUTTONDOWN, WM_XBUTTONUP,
    };

    const LLKHF_LOWER_IL_INJECTED: u32 = 0x0000_0002;
    const DOUBLE_COPY_WINDOW_MS: u128 = 380;
    const SMART_HOLD_THRESHOLD_MS: u128 = 350;

    struct HookTrack {
        buffer: String,
        last_hwnd: isize,
        swallowed_vk: Option<u32>,
        swallowed_mouse_vk: Option<u32>,
        prev_was_word_char: bool,
        word_id: u64,
        last_click: Option<(isize, i32, i32)>,
        last_ctrl_c: Option<(isize, std::time::Instant)>,
        voice_held_shortcut: Option<ParsedShortcut>,
        voice_press_started: Option<std::time::Instant>,
        voice_press_mode: String,
    }

    thread_local! {
        static TRACK: RefCell<HookTrack> = RefCell::new(HookTrack {
            buffer: String::with_capacity(64),
            last_hwnd: 0,
            swallowed_vk: None,
            swallowed_mouse_vk: None,
            prev_was_word_char: false,
            word_id: 0,
            last_click: None,
            last_ctrl_c: None,
            voice_held_shortcut: None,
            voice_press_started: None,
            voice_press_mode: String::new(),
        });
    }

    fn reset_word(t: &mut HookTrack) {
        if !t.buffer.is_empty() || t.word_id != 0 {
            t.buffer.clear();
            t.word_id = suggest::next_word_id();
            suggest::hide_popup();
        }
    }

    fn sync_popup_for_buffer(t: &mut HookTrack, snap: &HookSnapshot, cur_hwnd: isize) {
        if !snap.suggest_popup || t.buffer.is_empty() {
            if t.word_id != 0 {
                t.word_id = suggest::next_word_id();
                suggest::hide_popup();
            }
            return;
        }
        let matches = find_suggest_matches(&t.buffer, &snap.commands);
        if matches.is_empty() {
            t.word_id = suggest::next_word_id();
            suggest::hide_popup();
            return;
        }
        if t.word_id == 0 || t.word_id != suggest::current_word_id() {
            t.word_id = suggest::next_word_id();
        }
        suggest::show_or_update(SuggestRequest {
            word_id: t.word_id,
            erase_count: t.buffer.chars().count(),
            target_hwnd: cur_hwnd,
            restore_clipboard: snap.restore_clipboard,
            fallback: snap.injection_fallback.clone(),
            last_click: t.last_click,
            items: matches,
        });
    }

    fn check_voice_release(t: &mut HookTrack, vk: u32) -> bool {
        let Some(held) = t.voice_held_shortcut else {
            return false;
        };
        if !is_shortcut_release_vk(vk, held) {
            return false;
        }
        t.voice_held_shortcut = None;
        let started = t.voice_press_started.take();
        let mode = t.voice_press_mode.as_str();
        voice::is_recording()
            && (mode == "hold"
                || (mode == "smart"
                    && started.is_some_and(|ts| ts.elapsed().as_millis() >= SMART_HOLD_THRESHOLD_MS)))
    }

    unsafe fn try_chord_shortcut(
        t: &mut HookTrack,
        snap: &HookSnapshot,
        cur_hwnd: isize,
        vk: u32,
        gen_if_known: Option<u64>,
        is_mouse: bool,
    ) -> bool {
        if snap.paused || RECORDING_SHORTCUT.load(Ordering::Acquire) {
            return false;
        }
        let (ctrl, alt, shift, win) = read_modifier_state();
        if snap.voice_enabled {
            if let Some(
                shortcut @ ParsedShortcut::Chord {
                    ctrl: c,
                    alt: a,
                    shift: s,
                    win: w,
                    vk: target_vk,
                },
            ) = snap.voice_shortcut
            {
                if vk == target_vk && ctrl == c && alt == a && shift == s && win == w {
                    let input_gen = gen_if_known
                        .unwrap_or_else(|| INPUT_GENERATION.fetch_add(1, Ordering::AcqRel) + 1);
                    reset_word(t);
                    t.prev_was_word_char = false;
                    if is_mouse {
                        t.swallowed_mouse_vk = Some(vk);
                    } else {
                        t.swallowed_vk = Some(vk);
                    }
                    if alt {
                        send_alt_menu_mask();
                    }
                    if voice::is_recording() {
                        t.voice_held_shortcut = None;
                        t.voice_press_started = None;
                        voice::stop_recording(input_gen);
                    } else {
                        live_chat::cancel_active();
                        t.voice_held_shortcut = Some(shortcut);
                        t.voice_press_started = Some(std::time::Instant::now());
                        t.voice_press_mode = snap.voice_trigger_mode.clone();
                        voice::start_recording(cur_hwnd, t.last_click, input_gen);
                    }
                    return true;
                }
            }
        }
        if snap.live_chat_enabled {
            if let Some(ParsedShortcut::Chord {
                ctrl: c,
                alt: a,
                shift: s,
                win: w,
                vk: target_vk,
            }) = snap.live_chat_shortcut
            {
                if vk == target_vk && ctrl == c && alt == a && shift == s && win == w {
                    if gen_if_known.is_none() {
                        INPUT_GENERATION.fetch_add(1, Ordering::AcqRel);
                    }
                    reset_word(t);
                    t.prev_was_word_char = false;
                    if is_mouse {
                        t.swallowed_mouse_vk = Some(vk);
                    } else {
                        t.swallowed_vk = Some(vk);
                    }
                    if alt {
                        send_alt_menu_mask();
                    }
                    if live_chat::is_active() {
                        live_chat::stop_session();
                    } else {
                        t.voice_held_shortcut = None;
                        t.voice_press_started = None;
                        voice::cancel_active();
                        live_chat::start_session(cur_hwnd, false);
                    }
                    return true;
                }
            }
            if let Some(ParsedShortcut::Chord {
                ctrl: c,
                alt: a,
                shift: s,
                win: w,
                vk: target_vk,
            }) = snap.live_chat_screen_shortcut
            {
                if vk == target_vk && ctrl == c && alt == a && shift == s && win == w {
                    if gen_if_known.is_none() {
                        INPUT_GENERATION.fetch_add(1, Ordering::AcqRel);
                    }
                    reset_word(t);
                    t.prev_was_word_char = false;
                    if is_mouse {
                        t.swallowed_mouse_vk = Some(vk);
                    } else {
                        t.swallowed_vk = Some(vk);
                    }
                    if alt {
                        send_alt_menu_mask();
                    }
                    if live_chat::is_active() {
                        live_chat::toggle_screen_share(cur_hwnd);
                    } else {
                        t.voice_held_shortcut = None;
                        t.voice_press_started = None;
                        voice::cancel_active();
                        live_chat::start_session(cur_hwnd, true);
                    }
                    return true;
                }
            }
        }
        if snap.translate_enabled {
            if let Some(ParsedShortcut::Chord {
                ctrl: c,
                alt: a,
                shift: s,
                win: w,
                vk: target_vk,
            }) = snap.translate_shortcut
            {
                if vk == target_vk && ctrl == c && alt == a && shift == s && win == w {
                    let input_gen = gen_if_known
                        .unwrap_or_else(|| INPUT_GENERATION.fetch_add(1, Ordering::AcqRel) + 1);
                    reset_word(t);
                    t.prev_was_word_char = false;
                    if is_mouse {
                        t.swallowed_mouse_vk = Some(vk);
                    } else {
                        t.swallowed_vk = Some(vk);
                    }
                    if alt {
                        send_alt_menu_mask();
                    }
                    translate::trigger_translate_selection(
                        cur_hwnd,
                        t.last_click,
                        input_gen,
                        false,
                    );
                    return true;
                }
            }
        }
        if snap.paste_file_enabled {
            if let Some(ParsedShortcut::Chord {
                ctrl: c,
                alt: a,
                shift: s,
                win: w,
                vk: target_vk,
            }) = snap.paste_file_shortcut
            {
                if vk == target_vk && ctrl == c && alt == a && shift == s && win == w {
                    let input_gen = gen_if_known
                        .unwrap_or_else(|| INPUT_GENERATION.fetch_add(1, Ordering::AcqRel) + 1);
                    reset_word(t);
                    t.prev_was_word_char = false;
                    if is_mouse {
                        t.swallowed_mouse_vk = Some(vk);
                    } else {
                        t.swallowed_vk = Some(vk);
                    }
                    if alt {
                        send_alt_menu_mask();
                    }
                    injector::paste_as_file(
                        cur_hwnd,
                        t.last_click,
                        input_gen,
                        snap.restore_clipboard,
                        &snap.paste_file_fallback,
                        snap.paste_file_retention_hours,
                    );
                    return true;
                }
            }
        }
        false
    }

    unsafe extern "system" fn keyboard_proc(
        code: i32,
        wparam: usize,
        lparam: isize,
    ) -> isize {
        if code < 0 {
            return CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam);
        }

        let kb = &*(lparam as *const KBDLLHOOKSTRUCT);
        if kb.dwExtraInfo == SELF_STAMP {
            return CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam);
        }
        // Allow external software macros (mouse/keyboard software) to fire shortcuts, not @typing.
        let is_injected = (kb.flags & (LLKHF_INJECTED | LLKHF_LOWER_IL_INJECTED)) != 0;

        let vk = kb.vkCode;
        let is_up = wparam == WM_KEYUP as usize || wparam == WM_SYSKEYUP as usize;
        if is_up {
            let (swallow, should_stop_voice) = TRACK.with(|cell| {
                let mut t = cell.borrow_mut();
                let stop_voice = check_voice_release(&mut t, vk);
                let sw = if t.swallowed_vk == Some(vk) {
                    t.swallowed_vk = None;
                    true
                } else {
                    false
                };
                (sw, stop_voice)
            });
            if should_stop_voice {
                voice::stop_recording(input_generation());
            }
            if swallow {
                return 1;
            }
            return CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam);
        }

        let is_down = wparam == WM_KEYDOWN as usize || wparam == WM_SYSKEYDOWN as usize;
        if !is_down {
            return CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam);
        }

        let repeat_swallow = TRACK.with(|cell| {
            let t = cell.borrow();
            t.swallowed_vk == Some(vk) && vk != 0x26 && vk != 0x28
        });
        if repeat_swallow {
            return 1;
        }

        if is_modifier_vk(vk) {
            return CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam);
        }

        let cur_hwnd = GetForegroundWindow() as isize;
        if is_injected {
            let snap = HOOK_SNAPSHOT
                .get()
                .and_then(|m| m.try_lock().ok().map(|g| Arc::clone(&*g)));
            let swallow = snap.is_some_and(|snap| {
                TRACK.with(|cell| {
                    let mut t = cell.borrow_mut();
                    unsafe { try_chord_shortcut(&mut t, &snap, cur_hwnd, vk, None, false) }
                })
            });
            if swallow {
                return 1;
            }
            return CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam);
        }

        let input_gen = INPUT_GENERATION.fetch_add(1, Ordering::AcqRel) + 1;

        let swallow = TRACK.with(|cell| {
            let mut t = cell.borrow_mut();
            t.swallowed_vk = None;

            if suggest::is_translate_popup_visible() {
                if suggest::handle_translate_popup_key(vk) {
                    t.swallowed_vk = Some(vk);
                    return true;
                }
                suggest::hide_translate_overlay();
            }

            if vk == 0x1B && live_chat::is_active() {
                t.swallowed_vk = Some(vk);
                live_chat::cancel_active();
                return true;
            }

            if vk == 0x1B && voice::is_busy() {
                t.voice_held_shortcut = None;
                t.voice_press_started = None;
                t.swallowed_vk = Some(vk);
                voice::cancel_active();
                return true;
            }

            if vk == 0x1B && translate::is_busy() {
                translate::cancel_active_translation();
            }

            if t.word_id != 0 && t.word_id != suggest::current_word_id() {
                t.buffer.clear();
                t.word_id = 0;
                t.prev_was_word_char = false;
            }

            if cur_hwnd != t.last_hwnd {
                reset_word(&mut t);
                t.last_hwnd = cur_hwnd;
                t.prev_was_word_char = false;
                t.last_click = None;
                t.last_ctrl_c = None;
            }

            let snap = HOOK_SNAPSHOT
                .get()
                .and_then(|m| m.try_lock().ok().map(|g| Arc::clone(&*g)));

            let Some(snap) = snap else {
                reset_word(&mut t);
                return false;
            };

            if unsafe { try_chord_shortcut(&mut t, &snap, cur_hwnd, vk, Some(input_gen), false) } {
                return true;
            }

            if !snap.paused
                && snap.translate_enabled
                && !RECORDING_SHORTCUT.load(Ordering::Acquire)
                && matches!(snap.translate_shortcut, Some(ParsedShortcut::DoubleCtrlC))
            {
                let (ctrl, alt, shift, win) = unsafe { read_modifier_state() };
                if vk == 0x43 && ctrl && !alt && !shift && !win {
                    let now = std::time::Instant::now();
                    let is_second = t.last_ctrl_c.is_some_and(|(h, ts)| {
                        h == cur_hwnd
                            && now.duration_since(ts).as_millis() <= DOUBLE_COPY_WINDOW_MS
                    });
                    if is_second {
                        t.last_ctrl_c = None;
                        reset_word(&mut t);
                        t.prev_was_word_char = false;
                        t.swallowed_vk = Some(vk);
                        translate::trigger_translate_selection(
                            cur_hwnd,
                            t.last_click,
                            input_gen,
                            true,
                        );
                        return true;
                    }
                    t.last_ctrl_c = Some((cur_hwnd, now));
                } else {
                    t.last_ctrl_c = None;
                }
            }

            if unsafe { is_ctrl_or_alt_pressed() } {
                reset_word(&mut t);
                t.prev_was_word_char = false;
                return false;
            }

            if snap.paused {
                reset_word(&mut t);
                return false;
            }

            let popup_open = snap.suggest_popup && suggest::is_visible_for(t.word_id);
            if popup_open {
                if vk == 0x26 || vk == 0x28 {
                    let delta = if vk == 0x28 { 1 } else { -1 };
                    suggest::move_selection(delta, t.word_id);
                    t.swallowed_vk = Some(vk);
                    return true;
                }
                if vk == 0x1B {
                    reset_word(&mut t);
                    t.prev_was_word_char = false;
                    t.swallowed_vk = Some(vk);
                    return true;
                }
                if is_suggest_accept_key(vk, &snap.suggest_accept_key) {
                    if let Some((erase_count, command_id, restore_clip, fallback, target_hwnd)) =
                        suggest::take_selected_for_word(t.word_id)
                    {
                        t.buffer.clear();
                        t.word_id = suggest::next_word_id();
                        t.prev_was_word_char = false;
                        t.swallowed_vk = Some(vk);
                        injector::expand_command_by_id(
                            erase_count,
                            &command_id,
                            restore_clip,
                            &fallback,
                            target_hwnd,
                        );
                        return true;
                    }
                }
            }

            if vk == 0x08 {
                if !t.buffer.is_empty() {
                    t.buffer.pop();
                    if t.buffer.is_empty() {
                        reset_word(&mut t);
                        t.prev_was_word_char = false;
                    } else {
                        sync_popup_for_buffer(&mut t, &snap, cur_hwnd);
                    }
                } else {
                    t.prev_was_word_char = false;
                }
                return false;
            }

            if vk == 0xE5 || is_navigation_key(vk) {
                reset_word(&mut t);
                t.prev_was_word_char = false;
                t.last_click = None;
                return false;
            }

            if is_terminator_key(vk, &snap.terminator) {
                let mut matched_cmd: Option<(usize, String)> = None;
                if let Some(at_idx) = t.buffer.rfind('@') {
                    let candidate = &t.buffer[at_idx..];
                    if candidate.len() >= 2 && candidate.len() <= 32 {
                        if let Ok(idx) = snap
                            .commands
                            .binary_search_by(|c| c.trigger_lower.as_str().cmp(candidate))
                        {
                            matched_cmd =
                                Some((candidate.chars().count(), snap.commands[idx].id.clone()));
                        }
                    }
                }
                reset_word(&mut t);
                t.prev_was_word_char = false;
                if vk == 0x09 {
                    t.last_click = None;
                }
                if let Some((erase_count, command_id)) = matched_cmd {
                    t.swallowed_vk = Some(vk);
                    injector::expand_command_by_id(
                        erase_count,
                        &command_id,
                        snap.restore_clipboard,
                        &snap.injection_fallback,
                        cur_hwnd,
                    );
                    return true;
                }
                return false;
            }

            if let Some(c) = unsafe { translate_vk_to_char(vk, kb.scanCode, cur_hwnd) } {
                if c == '@' {
                    if !t.prev_was_word_char {
                        t.buffer.clear();
                        t.buffer.push('@');
                        t.word_id = suggest::next_word_id();
                        sync_popup_for_buffer(&mut t, &snap, cur_hwnd);
                    } else {
                        reset_word(&mut t);
                    }
                    t.prev_was_word_char = true;
                } else if !t.buffer.is_empty() {
                    if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                        t.buffer.push(c.to_ascii_lowercase());
                        if t.buffer.len() > 32 {
                            reset_word(&mut t);
                        } else {
                            sync_popup_for_buffer(&mut t, &snap, cur_hwnd);
                        }
                        t.prev_was_word_char = true;
                    } else {
                        reset_word(&mut t);
                        t.prev_was_word_char = c.is_ascii_alphanumeric() || c == '.';
                    }
                } else {
                    t.prev_was_word_char = c.is_ascii_alphanumeric() || c == '.' || c == '_';
                }
            }
            false
        });

        if swallow {
            return 1;
        }
        CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam)
    }

    unsafe extern "system" fn mouse_proc(code: i32, wparam: usize, lparam: isize) -> isize {
        if code >= 0 {
            let msg = wparam as u32;
            let mouse_ev = match msg {
                WM_MBUTTONDOWN => Some((0x04u32, true)),
                WM_MBUTTONUP => Some((0x04u32, false)),
                WM_XBUTTONDOWN | WM_XBUTTONUP => {
                    let ms = &*(lparam as *const MSLLHOOKSTRUCT);
                    let vk = match (ms.mouseData >> 16) & 0xFFFF {
                        1 => Some(0x05u32),
                        2 => Some(0x06u32),
                        _ => None,
                    };
                    vk.map(|v| (v, msg == WM_XBUTTONDOWN))
                }
                _ => None,
            };

            if let Some((mouse_vk, is_down)) = mouse_ev {
                if !is_down {
                    let (swallow, should_stop_voice) = TRACK.with(|cell| {
                        let mut t = cell.borrow_mut();
                        let stop_voice = check_voice_release(&mut t, mouse_vk);
                        let sw = if t.swallowed_mouse_vk == Some(mouse_vk) {
                            t.swallowed_mouse_vk = None;
                            true
                        } else {
                            false
                        };
                        (sw, stop_voice)
                    });
                    if should_stop_voice {
                        voice::stop_recording(input_generation());
                    }
                    if swallow {
                        return 1;
                    }
                } else {
                    let cur_hwnd = GetForegroundWindow() as isize;
                    let snap = HOOK_SNAPSHOT
                        .get()
                        .and_then(|m| m.try_lock().ok().map(|g| Arc::clone(&*g)));
                    let swallow = snap.is_some_and(|snap| {
                        TRACK.with(|cell| {
                            let mut t = cell.borrow_mut();
                            unsafe {
                                try_chord_shortcut(&mut t, &snap, cur_hwnd, mouse_vk, None, true)
                            }
                        })
                    });
                    if swallow {
                        return 1;
                    }
                }
            }
        }

        if code >= 0
            && (wparam == WM_LBUTTONDOWN as usize
                || wparam == WM_RBUTTONDOWN as usize
                || wparam == WM_MBUTTONDOWN as usize)
        {
            if wparam == WM_LBUTTONDOWN as usize && suggest::is_cursor_inside_popup() {
                return CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam);
            }
            INPUT_GENERATION.fetch_add(1, Ordering::AcqRel);
            let cur_hwnd = GetForegroundWindow() as isize;
            let mut pt = POINT { x: 0, y: 0 };
            let has_pt = GetCursorPos(&mut pt) != 0;
            TRACK.with(|cell| {
                let mut t = cell.borrow_mut();
                t.buffer.clear();
                t.prev_was_word_char = false;
                t.word_id = suggest::next_word_id();
                t.last_ctrl_c = None;
                if wparam == WM_LBUTTONDOWN as usize && has_pt && cur_hwnd != 0 {
                    t.last_click = Some((cur_hwnd, pt.x, pt.y));
                }
            });
            if suggest::is_popup_visible() {
                suggest::hide_popup();
            }
            if suggest::is_translate_overlay_active() {
                suggest::hide_translate_overlay();
            }
        }
        CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam)
    }

    unsafe {
        let hmod = GetModuleHandleW(std::ptr::null());
        let kb_hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), hmod, 0);
        let mouse_hook = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), hmod, 0);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        if !kb_hook.is_null() {
            UnhookWindowsHookEx(kb_hook);
        }
        if !mouse_hook.is_null() {
            UnhookWindowsHookEx(mouse_hook);
        }
    }
}

#[cfg(windows)]
fn is_modifier_vk(vk: u32) -> bool {
    matches!(
        vk,
        0x10 | 0x11 | 0x12 | 0x5B | 0x5C | 0xA0 | 0xA1 | 0xA2 | 0xA3 | 0xA4 | 0xA5
    )
}

#[cfg(windows)]
fn is_shortcut_release_vk(vk: u32, shortcut: ParsedShortcut) -> bool {
    let ParsedShortcut::Chord {
        ctrl,
        alt,
        shift,
        win,
        vk: main_vk,
    } = shortcut
    else {
        return false;
    };
    vk == main_vk
        || (ctrl && matches!(vk, 0x11 | 0xA2 | 0xA3))
        || (alt && matches!(vk, 0x12 | 0xA4 | 0xA5))
        || (shift && matches!(vk, 0x10 | 0xA0 | 0xA1))
        || (win && matches!(vk, 0x5B | 0x5C))
}

#[cfg(windows)]
unsafe fn read_modifier_state() -> (bool, bool, bool, bool) {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
    };
    let down = |vk: u16| unsafe { (GetAsyncKeyState(vk as i32) as u16 & 0x8000) != 0 };
    (
        down(VK_CONTROL),
        down(VK_MENU),
        down(VK_SHIFT),
        down(VK_LWIN) || down(VK_RWIN),
    )
}

#[cfg(windows)]
unsafe fn is_ctrl_or_alt_pressed() -> bool {
    let (ctrl, alt, _, win) = read_modifier_state();
    ctrl || alt || win
}

#[cfg(windows)]
unsafe fn send_alt_menu_mask() {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
    };

    // Unassigned VK masks Alt keyup so Windows does not activate the foreground menu bar.
    const VK_ALT_MASK: u16 = 0xE8;
    let inputs = [
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VK_ALT_MASK,
                    wScan: 0,
                    dwFlags: 0,
                    time: 0,
                    dwExtraInfo: SELF_STAMP,
                },
            },
        },
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VK_ALT_MASK,
                    wScan: 0,
                    dwFlags: KEYEVENTF_KEYUP,
                    time: 0,
                    dwExtraInfo: SELF_STAMP,
                },
            },
        },
    ];
    SendInput(
        inputs.len() as u32,
        inputs.as_ptr(),
        std::mem::size_of::<INPUT>() as i32,
    );
}

#[cfg(windows)]
unsafe fn translate_vk_to_char(vk: u32, scan: u32, cur_hwnd: isize) -> Option<char> {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, GetKeyboardLayout, GetKeyboardState, ToUnicodeEx, VK_CAPITAL, VK_SHIFT,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;

    let mut state = [0u8; 256];
    let _ = GetKeyboardState(state.as_mut_ptr());
    if (GetAsyncKeyState(VK_SHIFT as i32) as u16 & 0x8000) != 0 {
        state[VK_SHIFT as usize] = 0x80;
    }
    if (GetAsyncKeyState(VK_CAPITAL as i32) as u16 & 1) != 0 {
        state[VK_CAPITAL as usize] = 0x01;
    }
    let mut buf = [0u16; 4];
    let tid = if cur_hwnd != 0 {
        GetWindowThreadProcessId(cur_hwnd as HWND, std::ptr::null_mut())
    } else {
        0
    };
    let layout = GetKeyboardLayout(tid);
    let len = ToUnicodeEx(vk, scan, state.as_ptr(), buf.as_mut_ptr(), 4, 4, layout);
    if len == 1 {
        char::from_u32(buf[0] as u32)
    } else {
        None
    }
}