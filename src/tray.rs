1-

const ID_TOGGLE_PAUSE: usize = 1003;
const ID_CHECK_UPDATE: usize = 1008;

const ID_TOGGLE_PAUSE: usize = 1003;
const ID_TOGGLE_TRANSLATE: usize = 1010;
const ID_CHECK_UPDATE: usize = 1008;

2-

                    ID_TOGGLE_PAUSE => toggle_pause(),
                    ID_CHECK_UPDATE => crate::updater::trigger_check(false),

                    ID_TOGGLE_PAUSE => toggle_pause(),
                    ID_TOGGLE_TRANSLATE => toggle_translate(),
                    ID_CHECK_UPDATE => crate::updater::trigger_check(false),

3-

        let (paused, code) = {
            let mut s = ctx.state.lock().unwrap();
            let c = s.get_or_create_pair_code();
            (s.settings.paused, c)
        };

        let (paused, translate_enabled, translate_shortcut, code) = {
            let mut s = ctx.state.lock().unwrap();
            let c = s.get_or_create_pair_code();
            (
                s.settings.paused,
                s.settings.translate_enabled,
                s.settings.translate_shortcut.clone(),
                c,
            )
        };

4-

        let pause_lbl: Vec<u16> = if paused {
            "Resume Expansion\0".encode_utf16().collect()
        } else {
            "Pause Expansion\0".encode_utf16().collect()
        };

        let pause_lbl: Vec<u16> = if paused {
            "Resume Expansion\0".encode_utf16().collect()
        } else {
            "Pause Expansion\0".encode_utf16().collect()
        };
        let translate_lbl: Vec<u16> = if translate_enabled {
            format!("Disable Translation ({})\0", translate_shortcut)
                .encode_utf16()
                .collect()
        } else {
            format!("Enable Translation ({})\0", translate_shortcut)
                .encode_utf16()
                .collect()
        };

5-

        AppendMenuW(menu, MF_STRING, ID_TOGGLE_PAUSE, pause_lbl.as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());

        AppendMenuW(menu, MF_STRING, ID_TOGGLE_PAUSE, pause_lbl.as_ptr());
        AppendMenuW(menu, MF_STRING, ID_TOGGLE_TRANSLATE, translate_lbl.as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());

6-

    fn toggle_pause() {
        let Some(ctx) = TRAY_CTX.get() else {
            return;
        };
        let next = {
            let mut s = ctx.state.lock().unwrap();
            s.settings.paused = !s.settings.paused;
            s.save_settings();
            crate::hook::refresh_hook_snapshot(&s);
            s.settings.paused
        };
        ctx.ws_hub
            .broadcast(&json!({ "type": "hook.state", "paused": next }));
    }

    fn toggle_pause() {
        let Some(ctx) = TRAY_CTX.get() else {
            return;
        };
        let next = {
            let mut s = ctx.state.lock().unwrap();
            s.settings.paused = !s.settings.paused;
            s.save_settings();
            crate::hook::refresh_hook_snapshot(&s);
            s.settings.paused
        };
        ctx.ws_hub
            .broadcast(&json!({ "type": "hook.state", "paused": next }));
    }

    fn toggle_translate() {
        let Some(ctx) = TRAY_CTX.get() else {
            return;
        };
        let mut s = ctx.state.lock().unwrap();
        s.settings.translate_enabled = !s.settings.translate_enabled;
        s.save_settings();
        crate::hook::refresh_hook_snapshot(&s);
    }